//! Clips on their way to the owner's other devices, and from them (fusion-sync, ADR-143).

use rusqlite::{OptionalExtension, params};

use super::{
    App, Clips, INLINE, Kind, MAX_BYTES, Result, app_id, disk, head, hex, sql, unhex, write_once,
};

/// A clip with all the database keeps of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Shared {
    pub id: String,
    pub kind: Kind,
    /// The text (a long one's start), or a picture's words.
    pub text: String,
    /// The content is a file of its own: [`Clips::content`].
    pub file: bool,
    pub app: App,
    pub made: i64,
    pub last: i64,
    pub mime: String,
}

impl Clips {
    /// The clips last copied since then, the oldest first.
    pub fn since(&self, last: i64) -> Result<Vec<Shared>> {
        self.db
            .prepare(
                "SELECT c.hash, c.kind, c.text, c.file, a.bundle, a.name, c.made, c.last, c.mime FROM clips c \
                 LEFT JOIN apps a ON a.id = c.app WHERE c.last >= ? ORDER BY c.place",
            )
            .and_then(|mut s| {
                s.query_map([last], |r| {
                    Ok(Shared {
                        id: hex(&r.get::<_, Vec<u8>>(0)?),
                        kind: Kind::of(r.get(1)?),
                        text: r.get(2)?,
                        file: r.get(3)?,
                        app: App {
                            id: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                            name: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                        },
                        made: r.get(6)?,
                        last: r.get(7)?,
                        mime: r.get(8)?,
                    })
                })?
                .collect()
            })
            .map_err(sql)
    }

    /// Takes in a clip of another device: `content` when it's a file of its own. False: it's here already, and as new.
    /// The history's order is put right after the last one ([`Clips::in_order`]).
    pub fn take_in(&mut self, c: &Shared, content: Option<&[u8]>) -> Result<bool> {
        let bad = || "A clip from another device isn't whole.".to_string();
        let hash = unhex(&c.id).ok_or_else(bad)?;
        // its id is made from what's in it, so what came must fit it
        let whole = content.unwrap_or(c.text.as_bytes());
        if whole.is_empty()
            || whole.len() > MAX_BYTES
            || c.file != content.is_some()
            || super::digest(whole)[..16] != hash[..]
        {
            return Err(bad());
        }
        if !c.file && whole.len() > INLINE {
            return Err(bad());
        }
        let old: Option<(i64, i64, i64)> = self
            .db
            .query_row(
                "SELECT last, made, uses FROM clips WHERE hash = ?",
                [&hash],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(sql)?;
        if old.is_some_and(|(last, ..)| last >= c.last) {
            return Ok(false);
        }
        if let Some(b) = content {
            write_once(&self.file(&c.id, c.kind, &c.mime), b)?;
        }
        let text = if c.kind == Kind::Picture || !c.file {
            head(c.text.as_bytes())?
        } else {
            head(whole)?
        };
        let tx = self.db.transaction().map_err(sql)?;
        let app = app_id(&tx, &c.app)?;
        tx.execute("DELETE FROM clips WHERE hash = ?", [&hash])
            .map_err(sql)?;
        tx.execute(
            "INSERT INTO clips(hash, kind, text, app, made, last, uses, bytes, mime, file) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                hash,
                c.kind.code(),
                text,
                app,
                old.map_or(c.made, |(_, made, _)| made.min(c.made)),
                c.last,
                old.map_or(0, |(.., uses)| uses),
                whole.len() as i64,
                c.mime,
                c.file
            ],
        )
        .map_err(sql)?;
        tx.commit().map_err(sql)?;
        Ok(true)
    }

    /// Puts the clips last copied since then in the order they were copied: a clip's row is its place, and what comes
    /// from another device comes later than it was copied.
    pub fn in_order(&mut self, since: i64) -> Result<()> {
        let tx = self.db.transaction().map_err(sql)?;
        let rows: Vec<(i64, i64)> = tx
            .prepare(
                "SELECT place, last FROM clips WHERE place >= (SELECT min(place) FROM clips WHERE last >= ?) ORDER BY place",
            )
            .and_then(|mut s| {
                s.query_map([since], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            })
            .map_err(sql)?;
        // from the first one out of its order on
        let mut sorted = rows.clone();
        sorted.sort_by_key(|(place, last)| (*last, *place));
        let same = rows.iter().zip(&sorted).take_while(|(a, b)| a == b).count();
        for (place, _) in &sorted[same..] {
            let (hash, kind, text, app): (Vec<u8>, i64, String, Option<i64>) = tx
                .query_row(
                    "SELECT hash, kind, text, app FROM clips WHERE place = ?",
                    [place],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .map_err(sql)?;
            let (made, last, uses, bytes, mime, file): (i64, i64, i64, i64, String, bool) = tx
                .query_row(
                    "SELECT made, last, uses, bytes, mime, file FROM clips WHERE place = ?",
                    [place],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                        ))
                    },
                )
                .map_err(sql)?;
            tx.execute("DELETE FROM clips WHERE place = ?", [place])
                .map_err(sql)?;
            tx.execute(
                "INSERT INTO clips(hash, kind, text, app, made, last, uses, bytes, mime, file) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![hash, kind, text, app, made, last, uses, bytes, mime, file],
            )
            .map_err(sql)?;
        }
        tx.commit().map_err(sql)
    }

    /// The history's file, to see whether it changed.
    pub fn stamp(home: &std::path::Path) -> Result<Vec<(u64, std::time::SystemTime)>> {
        ["", "-wal"]
            .iter()
            .filter_map(|e| {
                match home
                    .join(super::DIR)
                    .join(format!("{}{e}", super::DB))
                    .metadata()
                {
                    Ok(m) => Some(m.modified().map(|t| (m.len(), t)).map_err(disk)),
                    Err(_) => None,
                }
            })
            .collect()
    }
}
