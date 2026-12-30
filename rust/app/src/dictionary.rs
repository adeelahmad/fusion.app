//! Your dictionary's routes (`/api/dictionary…`, ADR-138): the words and snippets the Mac and iPhone keyboards
//! and Quick Search type for you (fusion-dictionary keeps them, in `dictionary.json` in Fusion's home), lines of
//! the archive to insert, and ideas for new entries read out of the archive.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use fusion_catalogue::Store as Catalogue;
use fusion_dictionary::{Entry, Kind, Problem, Store};
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use pycompat::{Dict, Py};
use serde_json::{Map, Value, json};

pub const ROUTES: [&str; 10] = [
    "GET /api/dictionary",
    "POST /api/dictionary",
    "PATCH /api/dictionary/{id}",
    "DELETE /api/dictionary/{id}",
    "POST /api/dictionary/{id}/used",
    "GET /api/dictionary/changes",
    "POST /api/dictionary/push",
    "GET /api/dictionary/archive",
    "GET /api/dictionary/ideas",
    "POST /api/dictionary/ideas/skip",
];

/// Ideas you said no to, so they aren't offered again.
const SKIPPED: &str = "dictionary-skipped.json";
/// The longest archive line offered to insert.
const LINE: usize = 400;

/// One change at a time: each reads the file, changes it and writes it whole.
static ONE: Mutex<()> = Mutex::new(());

/// A JSON answer.
pub fn answer(v: &impl serde::Serialize) -> Reply {
    Reply::ok(
        serde_json::to_string(v)
            .ok()
            .and_then(|t| pycompat::json_loads(&t).ok())
            .unwrap_or(Py::None),
    )
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

pub fn limit(req: &Request, default: usize, most: usize) -> usize {
    req.q("limit")
        .and_then(|l| l.trim().parse().ok())
        .unwrap_or(default)
        .clamp(1, most)
}

fn file(home: &Path) -> PathBuf {
    home.join(fusion_dictionary::FILE)
}

/// The dictionary, locked when the library is: a snippet may be an address or an account's number.
fn open(home: &Path) -> Result<Store, Problem> {
    Store::open_with(
        &file(home),
        fusion_dictionary::Disk {
            read: |p| fusion_crypt::door::read(p),
            write: |p, b| fusion_crypt::door::put(p, b),
        },
    )
}

fn failed(p: &Problem) -> Reply {
    let code = match p {
        Problem::Missing => 404,
        Problem::Bad(_) => 400,
        Problem::File(_) => 500,
    };
    fusion_reads::api::fail(&p.to_string(), code)
}

/// `/api/dictionary…` (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let home = fusion_reads::api::home(api);
    let q = req.q("q").unwrap_or("").trim();
    Some(match route {
        "GET /api/dictionary/archive" => api
            .store()
            .map(|st| answer(&json!({"items": lines(&st, q, limit(req, 20, 100))}))),
        "GET /api/dictionary/ideas" => {
            api.store()
                .map(|st| match ideas(&st, &home, limit(req, 60, 300)) {
                    Ok(items) => answer(&json!({"items": items})),
                    Err(p) => failed(&p),
                })
        }
        _ => Ok(kept(&home, route, req, q).unwrap_or_else(|p| failed(&p))),
    })
}

/// Every entry, deleted ones too, for the owner's other devices (ADR-143).
pub fn to_send(home: &Path) -> Result<Vec<u8>, String> {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let store = open(home).map_err(|p| p.to_string())?;
    // (its count of changes is this file's own)
    let entries: Vec<Entry> = store
        .all()
        .iter()
        .map(|e| Entry {
            rev: 0,
            ..e.clone()
        })
        .collect();
    serde_json::to_vec(&entries).map_err(|e| format!("The dictionary couldn't be sent: {e}"))
}

/// Another device's entries: for each, the newest edit wins.
pub fn take_in(home: &Path, sent: &[u8]) -> Result<(), String> {
    let entries: Vec<Entry> = serde_json::from_slice(sent)
        .map_err(|e| format!("Another device's dictionary couldn't be read: {e}"))?;
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut store = open(home).map_err(|p| p.to_string())?;
    store
        .push(entries, now())
        .map(|_| ())
        .map_err(|p| p.to_string())
}

/// The entries `q` finds by its shortcut, words or note, best first; for no words, the newest.
pub fn found(home: &Path, q: &str, most: usize) -> Vec<Entry> {
    if !file(home).is_file() {
        return Vec::new();
    }
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let Ok(store) = open(home) else {
        return Vec::new();
    };
    if q.is_empty() {
        let mut all: Vec<Entry> = store.entries().cloned().collect();
        all.sort_by_key(|e| std::cmp::Reverse((e.updated, e.rev)));
        all.truncate(most);
        return all;
    }
    let index = store.index();
    index.suggest(q, most).into_iter().cloned().collect()
}

/// The routes over the file alone.
fn kept(home: &Path, route: &str, req: &Request, q: &str) -> Result<Reply, Problem> {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut store = open(home)?;
    let body = || -> Result<Map<String, Value>, Problem> {
        match serde_json::from_slice(&req.body) {
            Ok(Value::Object(o)) => Ok(o),
            _ => Err(Problem::Bad("Send a JSON object.".into())),
        }
    };
    let id = req.param("id");
    Ok(match route {
        "GET /api/dictionary" => {
            let kind = req.q("kind").unwrap_or("");
            let fits = |e: &&Entry| match kind {
                "word" => e.kind == Kind::Word,
                "snippet" => e.kind == Kind::Snippet,
                _ => true,
            };
            let most = limit(req, 200, 10_000);
            let entries: Vec<&Entry> = store.entries().collect();
            let (total, items): (usize, Vec<&Entry>) = if q.is_empty() {
                let mut all: Vec<&Entry> = entries.iter().copied().filter(fits).collect();
                all.sort_by_key(|e| std::cmp::Reverse((e.updated, e.rev)));
                (all.len(), all.into_iter().take(most).collect())
            } else {
                let index = store.index();
                let found: Vec<String> = index
                    .suggest(q, usize::MAX)
                    .into_iter()
                    .filter(fits)
                    .map(|e| e.id.clone())
                    .collect();
                let by: HashMap<&str, &Entry> =
                    entries.iter().map(|e| (e.id.as_str(), *e)).collect();
                let items = found.iter().filter_map(|i| by.get(i.as_str()).copied());
                (found.len(), items.take(most).collect())
            };
            answer(&json!({"items": items, "total": total, "cursor": store.cursor()}))
        }
        "GET /api/dictionary/changes" => answer(&store.changes(req.q("since").unwrap_or(""))),
        "POST /api/dictionary/push" => {
            let list = body()?.remove("entries").unwrap_or_default();
            let entries: Vec<Entry> = serde_json::from_value(list)
                .map_err(|_| Problem::Bad("Send {\"entries\": [...]}.".into()))?;
            answer(&store.push(entries, now())?)
        }
        "POST /api/dictionary/ideas/skip" => {
            let b = body()?;
            let text = b.get("text").and_then(Value::as_str).unwrap_or("").trim();
            if text.is_empty() {
                return Err(Problem::Bad("Say which idea to skip.".into()));
            }
            let mut skipped = skipped(home);
            skipped.insert(plain(text));
            save_skipped(home, &skipped)?;
            Reply::done()
        }
        "POST /api/dictionary" => {
            let mut b = body()?;
            let at = now();
            // the caller may choose the id (the phone does); else one is made here
            if !b.get("id").is_some_and(Value::is_string) {
                b.insert("id".into(), json!(new_id()));
            }
            b.entry("kind").or_insert(json!("word"));
            b.insert("made".into(), json!(at));
            b.insert("updated".into(), json!(at));
            for k in ["rev", "deleted", "uses"] {
                b.remove(k);
            }
            let e: Entry = serde_json::from_value(Value::Object(b)).map_err(|_| {
                Problem::Bad(
                    "An entry is {\"kind\": \"word\" or \"snippet\", \"text\": \"...\"}.".into(),
                )
            })?;
            let (entry, new) = store.add(e)?;
            answer(&json!({"entry": entry, "new": new}))
        }
        "PATCH /api/dictionary/{id}" => answer(&store.edit(id, &body()?, now())?),
        "DELETE /api/dictionary/{id}" => {
            store.delete(id, now())?;
            Reply::done()
        }
        _ => answer(&json!({"uses": store.used(id)?})),
    })
}

pub fn new_id() -> String {
    // sortable by when it was made, and different on every device
    let mut b = [0u8; 8];
    let salt = match getrandom::fill(&mut b) {
        Ok(()) => u64::from_le_bytes(b),
        Err(_) => u64::from(std::process::id()),
    };
    format!("{:x}-{salt:016x}", now())
}

fn text(r: &Dict, k: &str) -> String {
    match db::at(r, k) {
        Py::None => String::new(),
        v => v.to_str(),
    }
}

fn seconds(r: &Dict, k: &str) -> Option<f64> {
    fusion_reads::py::number(db::at(r, k))
}

/// The words of a search, as they're compared.
fn plain(t: &str) -> String {
    fusion_reads::words::norm(t.trim())
}

/// The sentence of `all` that has the most of `words`, cut to what's worth inserting.
fn sentence(all: &str, words: &[String]) -> String {
    let mut best = (0, "");
    let ends = |c: char| matches!(c, '\n' | '.' | '!' | '?' | '۔' | '؟' | '。');
    for part in all.split_inclusive(ends) {
        let low = plain(part);
        let n = words.iter().filter(|w| low.contains(w.as_str())).count();
        if n > best.0 {
            best = (n, part.trim());
        }
    }
    let picked = if best.0 == 0 { all.trim() } else { best.1 };
    if picked.chars().count() <= LINE {
        return picked.into();
    }
    // no full stop for a long way: the words around the first match
    let low: Vec<&str> = picked.split_whitespace().collect();
    let at = low
        .iter()
        .position(|x| words.iter().any(|w| plain(x).contains(w.as_str())))
        .unwrap_or(0);
    let mut out = String::new();
    for w in low.iter().skip(at.saturating_sub(12)) {
        if out.chars().count() + w.chars().count() + 1 > LINE {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    out
}

/// Lines of recordings, documents, email and pictures that have all of `q`'s words, the best of each in turn:
/// `{text, title, kind, url, t}`.
fn lines(st: &Catalogue, q: &str, most: usize) -> Vec<Value> {
    let words: Vec<String> = plain(q)
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_string())
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() {
        return Vec::new();
    }
    // each word as a phrase, the start of a word enough: nothing typed is read as FTS5's own syntax
    let ask: Vec<String> = words.iter().map(|w| format!("\"{w}\"*")).collect();
    let ask = Py::Str(ask.join(" "));
    let n = Py::Int((most as i64).into());
    let said = db::all(
        st,
        "SELECT s.text, s.t0, s.media_id, COALESCE(NULLIF(m.title, ''), m.name, m.path) AS title FROM segments_fts \
         JOIN segments s ON s.id = segments_fts.rowid JOIN media m ON m.id = s.media_id \
         WHERE segments_fts MATCH ? ORDER BY segments_fts.rank LIMIT ?",
        &[ask.clone(), n.clone()],
    )
    .unwrap_or_default();
    let written = db::all(
        st,
        "SELECT t.text, t.t0, r.id AS rid, r.media_id, r.kind, COALESCE(NULLIF(r.title, ''), NULLIF(m.title, ''), r.name, m.name) AS title \
         FROM resource_fts JOIN resource_text t ON t.id = resource_fts.rowid \
         JOIN resources r ON r.id = t.resource_id LEFT JOIN media m ON m.id = r.media_id \
         WHERE resource_fts MATCH ? ORDER BY resource_fts.rank LIMIT ?",
        &[ask, n],
    )
    .unwrap_or_default();
    let place = |r: &Dict| match db::i(db::at(r, "media_id")) {
        Some(m) => match seconds(r, "t0") {
            Some(t) => format!("/file/{m}?t={}", t.max(0.0) as i64),
            None => format!("/file/{m}"),
        },
        None => format!("/resource/{}", db::i(db::at(r, "rid")).unwrap_or(0)),
    };
    let one = |r: &Dict, kind: String| {
        json!({"text": sentence(&text(r, "text"), &words), "title": text(r, "title"), "kind": kind,
               "url": place(r), "t": seconds(r, "t0")})
    };
    let mut a = said.iter().map(|r| one(r, "recording".into()));
    let mut b = written.iter().map(|r| one(r, text(r, "kind")));
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    loop {
        let (x, y) = (a.next(), b.next());
        if x.is_none() && y.is_none() {
            return out;
        }
        for v in [x, y].into_iter().flatten() {
            let line = plain(v["text"].as_str().unwrap_or(""));
            if line.is_empty() || !seen.insert(line) {
                continue;
            }
            out.push(v);
            if out.len() == most {
                return out;
            }
        }
    }
}

fn skipped(home: &Path) -> BTreeSet<String> {
    std::fs::read(home.join(SKIPPED))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_skipped(home: &Path, all: &BTreeSet<String>) -> Result<(), Problem> {
    let fail = |e: &dyn std::fmt::Display| Problem::File(format!("That wasn't saved: {e}"));
    let part = home.join(format!("{SKIPPED}.part"));
    std::fs::write(&part, serde_json::to_vec(all).map_err(|e| fail(&e))?).map_err(|e| fail(&e))?;
    std::fs::rename(part, home.join(SKIPPED)).map_err(|e| fail(&e))
}

/// A line that's part of a mailing rather than something you write.
fn boilerplate(line: &str) -> bool {
    let low = line.to_lowercase();
    [
        "unsubscribe",
        "http",
        "www.",
        "©",
        "all rights reserved",
        "privacy policy",
        "sent from my",
        "confidential",
        "view this email",
        "wrote:",
    ]
    .iter()
    .any(|w| low.contains(w))
}

/// Words and texts the archive suggests, not in the dictionary yet and not skipped: names in several recordings,
/// people whose voices you named, words you corrected transcripts to, lines you reuse in documents and email.
/// `{kind, text, why}`, the most used first.
fn ideas(st: &Catalogue, home: &Path, most: usize) -> Result<Vec<Value>, Problem> {
    let have: HashSet<String> = open(home)?.entries().map(|e| plain(&e.text)).collect();
    let skipped = skipped(home);
    let mut seen = HashSet::new();
    let mut found: Vec<(i64, Value)> = Vec::new();
    let mut offer = |n: i64, kind: &str, t: &str, why: String| {
        let t = t.trim();
        let key = plain(t);
        if key.chars().count() < 2
            || !t.chars().any(char::is_alphabetic)
            || have.contains(&key)
            || skipped.contains(&key)
            || !seen.insert(key)
        {
            return;
        }
        found.push((n, json!({"kind": kind, "text": t, "why": why})));
    };
    let all = |sql: &str| db::all(st, sql, &[]).unwrap_or_default();
    // someone you named yourself comes before anything counted
    for r in all("SELECT name FROM voices WHERE COALESCE(auto, 0) = 0 ORDER BY name LIMIT 500") {
        offer(
            1_000_000,
            "word",
            &text(&r, "name"),
            "A person you named".into(),
        );
    }
    let mut fixed: HashMap<String, i64> = HashMap::new();
    for r in all("SELECT old, new FROM edits WHERE field = 'text' ORDER BY id DESC LIMIT 5000") {
        let old: HashSet<String> = text(&r, "old").split_whitespace().map(bare).collect();
        let new: HashSet<String> = text(&r, "new").split_whitespace().map(bare).collect();
        for w in new.difference(&old) {
            if w.chars().count() >= 3 && !fusion_reads::words::STOPWORDS.contains(plain(w).as_str())
            {
                *fixed.entry(w.clone()).or_default() += 1;
            }
        }
    }
    for (w, n) in fixed.into_iter().filter(|(_, n)| *n >= 2) {
        offer(
            n * 10,
            "word",
            &w,
            format!("You corrected {n} lines to this"),
        );
    }
    for r in all(
        "SELECT e.name, COUNT(DISTINCT v.media_id) AS n FROM kg_entities e \
         JOIN kg_evidence v ON v.entity_id = e.id WHERE COALESCE(e.hidden, 0) = 0 \
         AND LOWER(e.type) NOT IN ('date', 'time', 'money', 'number', 'quantity', 'percent', 'duration', 'phone') \
         GROUP BY e.id HAVING n >= 2 ORDER BY n DESC LIMIT 500",
    ) {
        let n = db::i(db::at(&r, "n")).unwrap_or(0);
        offer(n, "word", &text(&r, "name"), format!("In {n} recordings"));
    }
    let mut reused: HashMap<String, HashSet<i64>> = HashMap::new();
    for r in all(
        "SELECT resource_id, text FROM resource_text WHERE kind IN ('body', 'page') \
                  ORDER BY id DESC LIMIT 3000",
    ) {
        let rid = db::i(db::at(&r, "resource_id")).unwrap_or(0);
        for line in text(&r, "text").lines().map(str::trim) {
            let n = line.chars().count();
            if (20..=500).contains(&n) && line.split_whitespace().count() >= 4 && !boilerplate(line)
            {
                reused.entry(line.to_string()).or_default().insert(rid);
            }
        }
    }
    for (line, at) in reused.into_iter().filter(|(_, at)| at.len() >= 3) {
        let n = at.len();
        offer(
            n as i64 * 5,
            "snippet",
            &line,
            format!("In {n} documents and emails"),
        );
    }
    found.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1["text"].as_str().cmp(&b.1["text"].as_str()))
    });
    Ok(found.into_iter().take(most).map(|(_, v)| v).collect())
}

/// A word without the marks around it.
fn bare(w: &str) -> String {
    w.trim_matches(|c: char| !c.is_alphanumeric()).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_archive_line_is_the_sentence_with_the_words() {
        let all = "We met on Monday. The boiler code is 4417, ask Hina. Then we left.";
        assert_eq!(
            sentence(all, &["boiler".into(), "code".into()]),
            "The boiler code is 4417, ask Hina."
        );
        let long = format!("{} boiler {}", "word ".repeat(300), "after ".repeat(300));
        let cut = sentence(&long, &["boiler".into()]);
        assert!(
            cut.contains("boiler") && cut.chars().count() <= LINE,
            "{cut}"
        );
        assert_eq!(
            sentence("کل ملتے ہیں۔ دروازہ بند ہے۔", &["دروازہ".into()]),
            "دروازہ بند ہے۔"
        );
    }

    #[test]
    fn mailing_lines_are_not_offered() {
        assert!(boilerplate("Click here to unsubscribe from this list"));
        assert!(!boilerplate("Thanks for coming to the workshop today"));
    }

    #[test]
    fn skipped_ideas_are_kept() -> Result<(), String> {
        let home = std::env::temp_dir().join(format!("fusion-dictionary-{}", std::process::id()));
        std::fs::create_dir_all(&home).map_err(|e| e.to_string())?;
        let mut s = skipped(&home);
        assert!(s.is_empty());
        s.insert(plain("Lahore"));
        save_skipped(&home, &s).map_err(|e| e.to_string())?;
        assert!(skipped(&home).contains("lahore"));
        std::fs::remove_dir_all(home).map_err(|e| e.to_string())?;
        Ok(())
    }
}
