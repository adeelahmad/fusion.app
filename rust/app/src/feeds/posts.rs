//! What the sites followed wrote, post by post (ADR-206): the `fusion_feeds` catalogue extension, made the first time
//! something comes. A post says whether it was read and starred, and which file of the library holds it, if one does.
//! The words are in that file; they're kept here only while no file has them.

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Extension, Schema, Step};
use fusion_config::Result;
use fusion_reads::db::{self, at, i};
use pycompat::{Dict, Py};
use serde_json::{Value, json};

pub const KEY: &str = "fusion_feeds_schema";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS feed_posts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  feed TEXT NOT NULL,        -- the feed's id in feeds.json
  key TEXT NOT NULL,         -- a hash of the entry's own id: what says it's the same one
  site TEXT NOT NULL,        -- the feed's title when it came: a starred post outlives its feed
  title TEXT NOT NULL,
  link TEXT, author TEXT,
  dated REAL NOT NULL, came REAL NOT NULL,
  snippet TEXT NOT NULL, picture TEXT,
  body TEXT,                 -- the feed's own HTML; NULL when the file holds it
  episode TEXT, episode_kind TEXT,
  path TEXT,                 -- the file it's kept in
  ref TEXT,                  -- x12 or m3: that file in the library, once it's there
  read REAL, starred REAL,
  UNIQUE (feed, key));
CREATE INDEX IF NOT EXISTS feed_posts_dated ON feed_posts(dated);
CREATE INDEX IF NOT EXISTS feed_posts_feed ON feed_posts(feed, dated);
CREATE INDEX IF NOT EXISTS feed_posts_unread ON feed_posts(feed) WHERE read IS NULL;
"#;

pub const SCHEMA: Schema = Schema {
    key: KEY,
    steps: &[Step {
        version: 1,
        sql: V1,
        tolerate: false,
    }],
    columns: &[],
};

/// The extension as salvage knows it.
pub const EXTENSION: Extension = Extension {
    name: "fusion_feeds",
    marker: KEY,
    ensure: ensure_for_salvage,
};

fn ensure_for_salvage(st: &Store) -> Result<()> {
    SCHEMA.ensure(st).map(|_| ())
}

/// Days a post that's in no file, not starred and no longer in its feed is listed.
const LISTED: f64 = 60.0 * 86_400.0;
/// Past posts listed when a feed is followed, beyond those asked for.
pub const PAST: usize = 100;

/// A post as it comes in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct New {
    pub key: String,
    pub title: String,
    pub link: Option<String>,
    pub author: Option<String>,
    pub dated: Option<f64>,
    pub snippet: String,
    pub picture: Option<String>,
    pub body: Option<String>,
    pub episode: Option<(String, String)>,
    pub path: Option<String>,
    /// It was there before the feed was followed, or came before posts were listed.
    pub read: bool,
}

fn text(v: &Option<String>) -> Py {
    v.as_ref().map_or(Py::None, |t| Py::Str(t.clone()))
}

fn some(d: &Dict, k: &str) -> Option<String> {
    match at(d, k) {
        Py::None => None,
        v => Some(v.to_str()).filter(|s| !s.is_empty()),
    }
}

/// The keys listed for a feed.
pub fn keys(st: &Store, feed: &str) -> Result<std::collections::HashSet<String>> {
    if !SCHEMA.present(st)? {
        return Ok(Default::default());
    }
    Ok(db::rows(
        st,
        "SELECT key FROM feed_posts WHERE feed = ?",
        &[Py::Str(feed.into())],
    )?
    .iter()
    .map(|r| r[0].to_str())
    .collect())
}

/// Lists what came, and takes old posts off the list that nothing holds: `still`, the keys in the feed now.
pub fn came(
    st: &Store,
    feed: &str,
    site: &str,
    posts: &[New],
    still: &[String],
    now: f64,
) -> Result<()> {
    SCHEMA.ensure(st)?;
    let rows: Vec<Vec<Py>> = posts
        .iter()
        .map(|p| {
            let (episode, kind) = p.episode.clone().unzip();
            vec![
                Py::Str(feed.into()),
                Py::Str(p.key.clone()),
                Py::Str(site.into()),
                Py::Str(p.title.clone()),
                text(&p.link),
                text(&p.author),
                // (a post dated ahead would stay on top for good)
                Py::Float(p.dated.map_or(now, |d| d.min(now))),
                Py::Float(now),
                Py::Str(p.snippet.clone()),
                text(&p.picture),
                text(&p.body),
                text(&episode),
                text(&kind),
                text(&p.path),
                if p.read { Py::Float(now) } else { Py::None },
            ]
        })
        .collect();
    if !rows.is_empty() {
        db::many(
            st,
            "INSERT OR IGNORE INTO feed_posts(feed, key, site, title, link, author, dated, came, snippet, picture, \
             body, episode, episode_kind, path, read) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            &rows,
        )?;
    }
    let old = db::rows(
        st,
        "SELECT id, key FROM feed_posts WHERE feed = ? AND path IS NULL AND starred IS NULL AND came < ?",
        &[Py::Str(feed.into()), Py::Float(now - LISTED)],
    )?;
    let gone: Vec<Vec<Py>> = old
        .iter()
        .filter(|r| !still.contains(&r[1].to_str()))
        .map(|r| vec![r[0].clone()])
        .collect();
    if !gone.is_empty() {
        db::many(st, "DELETE FROM feed_posts WHERE id = ?", &gone)?;
    }
    db::commit(st)
}

/// The library's file at this path, as `x12` or `m3`.
fn found(st: &Store, path: &str) -> Result<Option<String>> {
    let p = [Py::Str(path.into())];
    let media = db::scalar(st, "SELECT id FROM media WHERE path = ?", &p)?;
    if let Some(n) = i(&media) {
        return Ok(Some(format!("m{n}")));
    }
    if !fusion_resources::schema::SCHEMA.present(st)? {
        return Ok(None);
    }
    Ok(i(&db::scalar(
        st,
        "SELECT id FROM resources WHERE path = ?",
        &p,
    )?)
    .map(|n| format!("x{n}")))
}

/// The file a page followed before posts were listed was kept in, by its address.
pub fn file_of(st: &Store, link: &str, folder: &str) -> Result<Option<String>> {
    if !fusion_resources::schema::SCHEMA.present(st)? {
        return Ok(None);
    }
    Ok(db::rows(
        st,
        "SELECT path FROM resources WHERE url = ?1 AND substr(path, 1, length(?2)) = ?2 LIMIT 1",
        &[Py::Str(link.into()), Py::Str(folder.into())],
    )?
    .first()
    .map(|r| r[0].to_str()))
}

/// Which file of the library holds each post kept since the last time: written down once it's there, so moving the file
/// later doesn't lose it.
pub fn settle(st: &Store) -> Result<()> {
    if !SCHEMA.present(st)? {
        return Ok(());
    }
    let mut new = Vec::new();
    for r in db::rows(
        st,
        "SELECT id, path FROM feed_posts WHERE ref IS NULL AND path IS NOT NULL ORDER BY id DESC LIMIT 500",
        &[],
    )? {
        if let Some(x) = found(st, &r[1].to_str())? {
            new.push(vec![Py::Str(x), r[0].clone()]);
        }
    }
    if new.is_empty() {
        return Ok(());
    }
    db::many(st, "UPDATE feed_posts SET ref = ? WHERE id = ?", &new)?;
    db::commit(st)
}

/// Which posts are asked for.
#[derive(Clone, Debug, Default)]
pub struct Asked {
    /// Of these feeds; None: every one, with what's starred of those not followed any more.
    pub feeds: Option<Vec<String>>,
    pub show: Show,
    pub words: String,
    /// Up to this one: what came after the list was drawn isn't touched.
    pub until: Option<i64>,
    /// Those marked as read at this moment: what Undo puts back.
    pub read_at: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Show {
    #[default]
    All,
    Unread,
    Starred,
}

impl Asked {
    fn sql(&self) -> (String, Vec<Py>) {
        let mut w = vec!["1".to_string()];
        let mut args = Vec::new();
        if let Some(f) = &self.feeds {
            w.push(format!("feed IN ({})", vec!["?"; f.len()].join(", ")));
            args.extend(f.iter().map(|x| Py::Str(x.clone())));
        }
        match self.show {
            Show::All => {}
            Show::Unread => w.push("read IS NULL".into()),
            Show::Starred => w.push("starred IS NOT NULL".into()),
        }
        for word in self.words.split_whitespace().take(8) {
            w.push("(title LIKE ? ESCAPE '\\' OR snippet LIKE ? ESCAPE '\\' OR author LIKE ? ESCAPE '\\' OR site LIKE ? ESCAPE '\\')".into());
            let like = format!(
                "%{}%",
                word.replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            );
            args.extend(std::iter::repeat_n(Py::Str(like), 4));
        }
        if let Some(n) = self.until {
            w.push("id <= ?".into());
            args.push(Py::Int(n.into()));
        }
        if let Some(t) = self.read_at {
            w.push("read = ?".into());
            args.push(Py::Float(t));
        }
        (w.join(" AND "), args)
    }
}

const FIELDS: &str = "id, feed, site, title, link, author, dated, came, snippet, picture, episode, episode_kind, \
     path, ref, read, starred";

fn said(st: &Store, d: &Dict) -> Result<Value> {
    let path = some(d, "path");
    let file = match (some(d, "ref"), &path) {
        (Some(r), _) => Some(r),
        (None, Some(p)) => found(st, p)?,
        (None, None) => None,
    };
    let number = |k: &str| fusion_reads::py::number(at(d, k));
    Ok(json!({
        "id": i(at(d, "id")), "feed": some(d, "feed"), "site": some(d, "site"), "title": some(d, "title"),
        "link": some(d, "link"), "author": some(d, "author"), "dated": number("dated"), "came": number("came"),
        "snippet": some(d, "snippet").unwrap_or_default(), "picture": some(d, "picture"),
        // (what it brings: sound or video, and whether that's what is kept)
        "episode": some(d, "episode_kind").map(|k| if k.starts_with("video/") { "video" } else { "audio" }),
        "kept": path.is_some(), "whole": path.as_deref().is_some_and(|p| !p.ends_with(".html")),
        "ref": file, "read": number("read").is_some(), "starred": number("starred").is_some()}))
}

/// `{posts, total, newest}`: the newest first. `newest` is the last post listed, for "mark all as read".
pub fn list(st: &Store, a: &Asked, offset: i64, limit: i64) -> Result<Value> {
    if !SCHEMA.present(st)? {
        return Ok(json!({"posts": [], "total": 0, "newest": 0}));
    }
    let (w, mut args) = a.sql();
    let n = db::scalar(
        st,
        &format!("SELECT count(*) FROM feed_posts WHERE {w}"),
        &args,
    )?;
    let newest = db::scalar(st, "SELECT max(id) FROM feed_posts", &[])?;
    args.extend([Py::Int(limit.into()), Py::Int(offset.into())]);
    let posts = db::all(
        st,
        &format!(
            "SELECT {FIELDS} FROM feed_posts WHERE {w} ORDER BY dated DESC, id DESC LIMIT ? OFFSET ?"
        ),
        &args,
    )?
    .iter()
    .map(|d| said(st, d))
    .collect::<Result<Vec<_>>>()?;
    Ok(json!({"posts": posts, "total": i(&n).unwrap_or(0), "newest": i(&newest).unwrap_or(0)}))
}

/// One post, as [`list`] gives it.
pub fn one(st: &Store, id: i64) -> Result<Option<Value>> {
    Ok(match row(st, id)? {
        Some(d) => Some(said(st, &d)?),
        None => None,
    })
}

/// One post's row, its words too.
fn row(st: &Store, id: i64) -> Result<Option<Dict>> {
    if !SCHEMA.present(st)? {
        return Ok(None);
    }
    db::one(
        st,
        &format!("SELECT {FIELDS}, key, body FROM feed_posts WHERE id = ?"),
        &[Py::Int(id.into())],
    )
}

/// A post to show or to keep: `(feed, site, the entry)`.
pub fn entry(st: &Store, id: i64) -> Result<Option<(String, String, New)>> {
    Ok(row(st, id)?.map(|d| {
        (
            some(&d, "feed").unwrap_or_default(),
            some(&d, "site").unwrap_or_default(),
            New {
                key: some(&d, "key").unwrap_or_default(),
                title: some(&d, "title").unwrap_or_default(),
                link: some(&d, "link"),
                author: some(&d, "author"),
                dated: fusion_reads::py::number(at(&d, "dated")),
                snippet: some(&d, "snippet").unwrap_or_default(),
                picture: some(&d, "picture"),
                body: some(&d, "body"),
                episode: some(&d, "episode").zip(some(&d, "episode_kind")),
                path: some(&d, "path"),
                read: !matches!(at(&d, "read"), Py::None),
            },
        )
    }))
}

/// Where the file of a post is now: it may have been moved since.
pub fn place(st: &Store, id: i64) -> Result<Option<String>> {
    let Some(d) = row(st, id)? else {
        return Ok(None);
    };
    let of = |sql: &str, n: &str| -> Result<Option<String>> {
        let Ok(n) = n.parse::<i64>() else {
            return Ok(None);
        };
        Ok(match db::scalar(st, sql, &[Py::Int(n.into())])? {
            Py::None => None,
            p => Some(p.to_str()),
        })
    };
    let now = match some(&d, "ref") {
        Some(r) if r.starts_with('x') => of("SELECT path FROM resources WHERE id = ?", &r[1..])?,
        _ => None,
    };
    Ok(now.or_else(|| some(&d, "path")))
}

/// A post is in a file now. Its own words are left out here when the file has them.
pub fn kept(st: &Store, id: i64, path: &str, holds: bool) -> Result<()> {
    SCHEMA.ensure(st)?;
    db::exec(
        st,
        "UPDATE feed_posts SET path = ?1, ref = NULL, body = CASE WHEN ?2 THEN NULL ELSE body END WHERE id = ?3",
        &[
            Py::Str(path.into()),
            Py::Int(i64::from(holds).into()),
            Py::Int(id.into()),
        ],
    )?;
    db::commit(st)
}

/// Marks posts: `read` and `starred` as given; how many it was.
pub fn mark(
    st: &Store,
    ids: Option<&[i64]>,
    a: &Asked,
    read: Option<bool>,
    starred: Option<bool>,
    now: f64,
) -> Result<i64> {
    if !SCHEMA.present(st)? {
        return Ok(0);
    }
    let (w, args) = match ids {
        Some(ids) => (
            "id IN (SELECT value FROM json_each(?))".to_string(),
            vec![Py::Str(db::ids_json(ids))],
        ),
        None => a.sql(),
    };
    let mut n = 0;
    for (column, on) in [("read", read), ("starred", starred)] {
        let Some(on) = on else { continue };
        // (only those that change: marking all as read isn't a write for each post ever read)
        let (to, was) = if on {
            (Py::Float(now), "IS NULL")
        } else {
            (Py::None, "IS NOT NULL")
        };
        let mut all = vec![to];
        all.extend(args.iter().cloned());
        let count = db::scalar(
            st,
            &format!("SELECT count(*) FROM feed_posts WHERE {column} {was} AND {w}"),
            &args,
        )?;
        n = n.max(i(&count).unwrap_or(0));
        db::exec(
            st,
            &format!("UPDATE feed_posts SET {column} = ? WHERE {column} {was} AND {w}"),
            &all,
        )?;
    }
    db::commit(st)?;
    Ok(n)
}

/// Not followed any more: its posts are taken off the list, but the starred.
pub fn forget(st: &Store, feed: &str) -> Result<()> {
    if !SCHEMA.present(st)? {
        return Ok(());
    }
    db::exec(
        st,
        "DELETE FROM feed_posts WHERE feed = ? AND starred IS NULL",
        &[Py::Str(feed.into())],
    )?;
    db::commit(st)
}

/// Unread posts, by feed; and how many are starred.
pub fn counts(st: &Store) -> Result<(std::collections::HashMap<String, i64>, i64)> {
    if !SCHEMA.present(st)? {
        return Ok(Default::default());
    }
    let unread = db::rows(
        st,
        "SELECT feed, count(*) FROM feed_posts WHERE read IS NULL GROUP BY feed",
        &[],
    )?
    .iter()
    .map(|r| (r[0].to_str(), i(&r[1]).unwrap_or(0)))
    .collect();
    let starred = db::scalar(
        st,
        "SELECT count(*) FROM feed_posts WHERE starred IS NOT NULL",
        &[],
    )?;
    Ok((unread, i(&starred).unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn post(key: &str) -> New {
        New {
            key: key.into(),
            title: format!("About {key}"),
            ..New::default()
        }
    }

    #[test]
    fn what_is_listed_and_what_leaves_the_list() {
        let dir = std::env::temp_dir().join(format!("fusion-posts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        fusion_catalogue::extend::register(EXTENSION);
        let st = Store::new(&dir.join("c.db").to_string_lossy())
            .and_then(Store::open)
            .unwrap();
        let none = Asked::default();
        assert_eq!(list(&st, &none, 0, 10).unwrap()["total"], 0);
        let day = 86_400.0;
        let keys = ["a", "b", "c", "d"].map(str::to_string);
        let mut kept_one = post("d");
        kept_one.path = Some("/library/d.html".into());
        came(
            &st,
            "f",
            "Garden",
            &[post("a"), post("b"), post("c"), kept_one],
            &keys,
            day,
        )
        .unwrap();
        // (the same one again is the same one)
        came(&st, "f", "Garden", &[post("a")], &keys, 2.0 * day).unwrap();
        let v = list(&st, &none, 0, 10).unwrap();
        assert_eq!(v["total"], 4);
        let id = |t: &str| {
            v["posts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["title"] == t)
                .unwrap()["id"]
                .as_i64()
                .unwrap()
        };
        mark(
            &st,
            Some(&[id("About b")]),
            &none,
            None,
            Some(true),
            3.0 * day,
        )
        .unwrap();
        mark(
            &st,
            Some(&[id("About a")]),
            &none,
            Some(true),
            None,
            3.0 * day,
        )
        .unwrap();
        // all marked at once and taken back: the one read before stays read
        assert_eq!(
            mark(&st, None, &none, Some(true), None, 4.0 * day).unwrap(),
            3
        );
        let undo = Asked {
            read_at: Some(4.0 * day),
            ..Asked::default()
        };
        assert_eq!(
            mark(&st, None, &undo, Some(false), None, 5.0 * day).unwrap(),
            3
        );
        assert_eq!(counts(&st).unwrap().0["f"], 3);
        // long after: a and c are gone from the feed, b is starred, d is in a file
        came(&st, "f", "Garden", &[], &["c".to_string()], 100.0 * day).unwrap();
        let left = |v: &Value| {
            v["posts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p["title"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        let mut now = left(&list(&st, &none, 0, 10).unwrap());
        now.sort();
        assert_eq!(now, ["About b", "About c", "About d"]);
        forget(&st, "f").unwrap();
        assert_eq!(left(&list(&st, &none, 0, 10).unwrap()), ["About b"]);
        // (a % in what's looked for is a %)
        let odd = Asked {
            words: "100%".into(),
            ..Asked::default()
        };
        assert_eq!(list(&st, &odd, 0, 10).unwrap()["total"], 0);
        // Windows keeps a file that is still open
        drop(st);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
