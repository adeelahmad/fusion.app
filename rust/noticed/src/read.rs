//! Files read by the rules ([`crate::facts`]) and kept up to date: each once, and again when its words change (a
//! corrected line, a name given to a voice) or the rules do. What the owner called wrong stays so through every read.

use std::collections::HashMap;

use fusion_catalogue::{MUSIC, Store};
use fusion_catchup::when::Day;
use fusion_config::Result;
use pycompat::Py;
use serde_json::Value;

use crate::facts::{Fact, Kind, Line, Page, find};
use crate::schema;
use crate::store::{Obj, all, i, in_txn, now, num, objs, opt_i, opt_t, real, t, table, text};

/// Read again when this changes.
const RULES: i64 = 1;
/// Longer than this and it's a book or a whole mailbox, not a letter.
const MOST_LINES: usize = 3000;

/// A file: a recording by its media id, anything else by its resource id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum File {
    Media(i64),
    Resource(i64),
}

impl File {
    pub fn text(self) -> String {
        match self {
            File::Media(id) => format!("m{id}"),
            File::Resource(id) => format!("x{id}"),
        }
    }
}

const WRITTEN: &str = "r.kind IN ('email', 'document', 'image') AND r.state = 'ok'";

/// How many files were never read (cheap: asked each time the page opens).
pub fn waiting(st: &Store) -> Result<i64> {
    let read = schema::here(st)?;
    let not = |r: &str| {
        if read {
            format!("AND {r} NOT IN (SELECT ref FROM noticed_reads)")
        } else {
            String::new()
        }
    };
    let mut sql = format!(
        "SELECT (SELECT COUNT(*) FROM media m WHERE m.id NOT IN {MUSIC} {} AND EXISTS \
         (SELECT 1 FROM segments s WHERE s.media_id = m.id))",
        not("'m' || m.id")
    );
    if table(st, "resource_text")? {
        sql.push_str(&format!(
            " + (SELECT COUNT(*) FROM resources r WHERE {WRITTEN} {} AND EXISTS \
             (SELECT 1 FROM resource_text x WHERE x.resource_id = r.id))",
            not("'x' || r.id")
        ));
    }
    sql.push_str(" AS n");
    Ok(all(st, &sql, &[])?
        .first()
        .and_then(|r| num(r, "n"))
        .unwrap_or(0))
}

/// The files that need reading, newest first, with what their words are now.
fn stale(st: &Store) -> Result<Vec<(File, String)>> {
    let known: HashMap<String, String> = all(st, "SELECT ref, sig FROM noticed_reads", &[])?
        .iter()
        .map(|r| (text(r, "ref").to_string(), text(r, "sig").to_string()))
        .collect();
    let mut rows = all(
        st,
        &format!(
            "SELECT 'm' AS w, s.media_id AS id, 'r{RULES}:' || COUNT(*) || ':' || SUM(LENGTH(s.text)) || ':' || \
             SUM(LENGTH(COALESCE(s.translation, ''))) || ':' || \
             COALESCE((SELECT MAX(e.at) FROM edits e WHERE e.media_id = s.media_id), '') || ':' || \
             COALESCE((SELECT GROUP_CONCAT(sp.label || sp.voice_id) FROM speakers sp WHERE sp.media_id = s.media_id), '') \
             AS sig FROM segments s WHERE s.media_id NOT IN {MUSIC} GROUP BY s.media_id"
        ),
        &[],
    )?;
    if table(st, "resource_text")? {
        rows.extend(all(
            st,
            &format!(
                "SELECT 'x' AS w, r.id AS id, 'r{RULES}:' || COUNT(*) || ':' || SUM(LENGTH(x.text)) || ':' || MAX(x.id) AS sig \
                 FROM resources r JOIN resource_text x ON x.resource_id = r.id WHERE {WRITTEN} GROUP BY r.id"
            ),
            &[],
        )?);
    }
    let mut out: Vec<(File, String)> = rows
        .iter()
        .filter_map(|r| {
            let id = num(r, "id")?;
            let f = if text(r, "w") == "m" {
                File::Media(id)
            } else {
                File::Resource(id)
            };
            Some((f, text(r, "sig").to_string()))
        })
        .filter(|(f, sig)| known.get(&f.text()) != Some(sig))
        .collect();
    out.reverse();
    Ok(out)
}

fn day_of(r: &Obj) -> Option<Day> {
    Day::parse(text(r, "day"))
}

/// A file as the rules read it.
fn page(st: &Store, f: File) -> Result<Option<Page>> {
    match f {
        File::Media(id) => {
            let m = all(
                st,
                "SELECT COALESCE(NULLIF(title, ''), name) AS title, date(dated, 'unixepoch', 'localtime') AS day \
                 FROM media WHERE id = ?",
                &[i(id)],
            )?;
            let Some(m) = m.first() else { return Ok(None) };
            let lines = all(
                st,
                "SELECT s.t0, s.speaker, s.text, s.translation, v.name FROM segments s \
                 LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker \
                 LEFT JOIN voices v ON v.id = sp.voice_id AND COALESCE(v.auto, 0) = 0 \
                 WHERE s.media_id = ? ORDER BY s.idx",
                &[i(id)],
            )?
            .iter()
            .take(MOST_LINES)
            .map(|r| {
                let english = text(r, "translation").trim();
                Line {
                    t0: real(r, "t0"),
                    page: None,
                    label: r.get("speaker").and_then(Value::as_str).map(str::to_string),
                    by: r.get("name").and_then(Value::as_str).map(str::to_string),
                    text: if english.is_empty() {
                        text(r, "text").to_string()
                    } else {
                        english.to_string()
                    },
                }
            })
            .collect();
            Ok(Some(Page {
                kind: Kind::Recording,
                title: text(m, "title").to_string(),
                day: day_of(m),
                from: None,
                lines,
            }))
        }
        File::Resource(id) => {
            let m = all(
                st,
                "SELECT kind, COALESCE(NULLIF(title, ''), name, '') AS title, COALESCE(name, '') AS name, \
                 date(COALESCE(dated, mtime_ns / 1e9), 'unixepoch', 'localtime') AS day FROM resources WHERE id = ?",
                &[i(id)],
            )?;
            let Some(m) = m.first() else { return Ok(None) };
            let kind = match text(m, "kind") {
                "email" => Kind::Email,
                "image" => Kind::Picture,
                _ => Kind::Document,
            };
            let from = if kind == Kind::Email && table(st, "mail_people")? {
                all(
                    st,
                    "SELECT COALESCE(v.name, a.name, p.address) AS name FROM mail_people p \
                     LEFT JOIN mail_addresses a ON a.address = p.address \
                     LEFT JOIN voices v ON v.id = a.voice_id WHERE p.resource_id = ? AND p.role = 'from'",
                    &[i(id)],
                )?
                .first()
                .map(|r| text(r, "name").to_string())
            } else {
                None
            };
            let mut lines = Vec::new();
            for r in all(
                st,
                "SELECT kind, text, page, t0 FROM resource_text WHERE resource_id = ? \
                 AND kind IN ('page', 'body', 'ocr', 'cell') ORDER BY COALESCE(page, 0), COALESCE(t0, 0), id LIMIT 600",
                &[i(id)],
            )? {
                for l in text(&r, "text").lines() {
                    if l.trim().is_empty() || lines.len() >= MOST_LINES {
                        continue;
                    }
                    lines.push(Line {
                        t0: None,
                        page: num(&r, "page"),
                        label: None,
                        by: None,
                        text: l.trim().to_string(),
                    });
                }
            }
            Ok(Some(Page {
                kind,
                title: text(m, "title").to_string(),
                day: day_of(m),
                from,
                lines,
            }))
        }
    }
}

/// What was found put in place of what was found before; what the owner called wrong isn't found again.
fn put(st: &Store, f: File, sig: &str, found: &[Fact]) -> Result<usize> {
    let (media, resource) = match f {
        File::Media(id) => (Some(id), None),
        File::Resource(id) => (None, Some(id)),
    };
    in_txn(st, |db| {
        let own = [opt_i(media), opt_i(resource)];
        let wrong = objs(
            db,
            "SELECT kind, quote, data FROM noticed_facts WHERE (media_id = ? OR resource_id = ?) AND state = 'no'",
            &own,
        )?;
        db.execute(
            "DELETE FROM noticed_facts WHERE (media_id = ? OR resource_id = ?) AND state = 'ok'",
            &own,
        )?;
        let mut n = 0;
        for x in found {
            let data = x.data.to_string();
            if wrong.iter().any(|w| {
                text(w, "kind") == x.kind
                    && text(w, "quote") == x.quote
                    && (x.kind != "avoid" || text(w, "data") == data)
            }) {
                continue;
            }
            db.execute(
                "INSERT INTO noticed_facts(media_id, resource_id, kind, data, quote, label, t0, page, created) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                &[
                    opt_i(media),
                    opt_i(resource),
                    t(x.kind),
                    t(&data),
                    t(&x.quote),
                    opt_t(x.label.as_deref()),
                    x.t0.map_or(Py::None, Py::Float),
                    opt_i(x.page),
                    Py::Float(now()),
                ],
            )?;
            n += 1;
        }
        db.execute(
            "INSERT INTO noticed_reads(ref, sig, at) VALUES (?, ?, ?) \
             ON CONFLICT(ref) DO UPDATE SET sig = excluded.sig, at = excluded.at",
            &[t(&f.text()), t(sig), Py::Float(now())],
        )?;
        Ok(n)
    })
}

/// Every file that needs it read, and the conversations and documents the other rules know: (how many files, how many
/// facts). `step` hears how far it is, and stops it by answering false (what's done is kept).
pub fn read(st: &Store, me: &[i64], step: &dyn Fn(usize, usize) -> bool) -> Result<(usize, usize)> {
    schema::ensure(st)?;
    fusion_catchup::read::catch_up(st, &|_, _| step(0, 0))?;
    // facts of files that are gone went with them; so do their marks
    in_txn(st, |db| {
        db.execute(
            "DELETE FROM noticed_reads WHERE (ref LIKE 'm%' AND CAST(SUBSTR(ref, 2) AS INTEGER) NOT IN (SELECT id FROM media)) \
             OR (ref LIKE 'x%' AND CAST(SUBSTR(ref, 2) AS INTEGER) NOT IN (SELECT id FROM resources))",
            &[],
        )?;
        Ok(())
    })?;
    let list = stale(st)?;
    let (mut done, mut found) = (0, 0);
    for (n, (f, sig)) in list.iter().enumerate() {
        if !step(n, list.len()) {
            break;
        }
        if let File::Resource(id) = f {
            fusion_papers::look::look(st, *id, me)?;
        }
        let facts = page(st, *f)?.map(|p| find(&p)).unwrap_or_default();
        found += put(st, *f, sig, &facts)?;
        done += 1;
    }
    Ok((done, found))
}
