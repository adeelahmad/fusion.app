//! Words spelled otherwise or cut short (what pytts/sonic.py asked of Sonic, ADR-019: no server beside pytts):
//! the catalogue's own words - the vocabulary of its FTS indexes, kept in fst maps (word -> how many lines or
//! recordings hold it) - give, for a searched word, the words like it (itself, the words it begins, the ones
//! within its typos: Sonic's typo_factor_word_lengths), and the indexes give the lines and recordings that hold
//! them. Built again when the catalogue's revision moves on, in the background; until the first build is done
//! search is the words as written.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use fst::automaton::Automaton as _;
use fst::{IntoStreamer, Streamer};
use fusion_catalogue::Store;
use fusion_config::{PyError, Result, Settings};
use indexmap::IndexMap;

use crate::db::{self, at};
use crate::py::s;

/// What the index was built from, and its words.
pub struct Index {
    pub revision: String,
    lines: fst::Map<Vec<u8>>,
    recs: fst::Map<Vec<u8>>,
    pub words: usize,
    pub built: f64,
    pub seconds: f64,
}

static INDEX: RwLock<Option<Arc<Index>>> = RwLock::new(None);
static BUILDING: AtomicBool = AtomicBool::new(false);

/// `wanted(cfg)`: search_engine auto or sonic (sqlite: the words as written only).
pub fn wanted(cfg: &Settings) -> bool {
    let engine = pycompat::lower(&crate::py::str_or_empty(cfg.get("search_engine")));
    engine != "sqlite"
}

/// The index, once built.
pub fn active() -> Option<Arc<Index>> {
    INDEX.read().unwrap_or_else(|e| e.into_inner()).clone()
}

fn revision(st: &Store) -> String {
    db::scalar(st, "SELECT value FROM meta WHERE key = 'revision'", &[])
        .map_or_else(|_| String::new(), |v| v.to_str())
}

fn vocab(st: &Store, table: &str) -> Result<fst::Map<Vec<u8>>> {
    let rows = st.with(|d| {
        d.execute(&format!("CREATE VIRTUAL TABLE IF NOT EXISTS temp.{table}_vocab USING fts5vocab(main, {table}, 'row')"), &[])?;
        d.all(&format!("SELECT term, doc FROM temp.{table}_vocab"), &[])
    })?;
    let mut terms: Vec<(Vec<u8>, u64)> = rows
        .into_iter()
        .filter_map(|r| {
            let t = r.values.first()?.to_str();
            let n = r.values.get(1).and_then(db::i).unwrap_or(0);
            (!t.is_empty()).then(|| (t.into_bytes(), u64::try_from(n).unwrap_or(0)))
        })
        .collect();
    terms.sort_by(|a, b| a.0.cmp(&b.0));
    terms.dedup_by(|a, b| a.0 == b.0);
    fst::Map::from_iter(terms)
        .map_err(|e| PyError::new("RuntimeError", format!("search words: {e}")))
}

/// The index built now from the catalogue's words.
pub fn build(st: &Store) -> Result<Arc<Index>> {
    let start = std::time::Instant::now();
    let rev = revision(st);
    let lines = vocab(st, "segments_fts")?;
    let recs = vocab(st, "extra_fts")?;
    let idx = Arc::new(Index {
        revision: rev,
        words: lines.len() + recs.len(),
        lines,
        recs,
        built: fusion_catalogue::clock::time(),
        seconds: start.elapsed().as_secs_f64(),
    });
    *INDEX.write().unwrap_or_else(|e| e.into_inner()) = Some(idx.clone());
    Ok(idx)
}

/// The index brought up to date with the catalogue, in the background (once at a time); search uses what's there.
pub fn refresh(st: &Arc<Store>, cfg: &Settings) {
    if !wanted(cfg) || !st.fts() {
        return;
    }
    if active().is_some_and(|i| i.revision == revision(st)) {
        return;
    }
    if BUILDING.swap(true, Ordering::SeqCst) {
        return;
    }
    let st = st.clone();
    std::thread::spawn(move || {
        if let Err(e) = st.side().and_then(|side| build(&side)) {
            crate::logs::info(&format!(
                "search: the words spelled otherwise: {}: {}",
                e.kind, e.message
            ));
        }
        BUILDING.store(false, Ordering::SeqCst);
    });
}

/// The index kept in step with the catalogue: looked at every 15 seconds (only a changed revision builds it
/// again); let go of when search_engine says sqlite.
pub fn keep(api: Arc<crate::api::Api>) {
    std::thread::spawn(move || {
        loop {
            if let (Ok(cfg), Ok(st)) = (api.cfg(), api.store()) {
                if wanted(&cfg) {
                    refresh(&st, &cfg);
                } else {
                    *INDEX.write().unwrap_or_else(|e| e.into_inner()) = None;
                }
            }
            std::thread::sleep(std::time::Duration::from_secs(15));
        }
    });
}

/// The index built again now (Reindex).
pub fn rebuild(st: &Arc<Store>) -> Result<Arc<Index>> {
    st.side().and_then(|side| build(&side))
}

/// `_typos(n)`: Sonic's typo_factor_word_lengths [4, 7, 10]: 1 typo from 4 letters, 2 from 7, 3 from 10.
pub fn typos(n: usize) -> u32 {
    [4, 7, 10].iter().filter(|&&k| n >= k).count() as u32
}

/// `distance(a, b, limit)`: Levenshtein, given up past `limit`.
pub fn distance(a: &str, b: &str, limit: usize) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > limit {
        return limit + 1;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        let mut best = cur[0];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j + 1] + 1)
                .min(cur[j] + 1)
                .min(prev[j] + usize::from(ca != cb));
            best = best.min(cur[j + 1]);
        }
        if best > limit {
            return limit + 1;
        }
        prev = cur;
    }
    prev[b.len()]
}

/// `like(word, token)`: a token taken for this word - the word itself, a word it begins, or within its typos.
pub fn like(word: &str, token: &str) -> bool {
    let (w, t) = (pycompat::lower(word), pycompat::lower(token));
    if t == w || (w.chars().count() >= 2 && t.starts_with(&w)) {
        return true;
    }
    let k = typos(w.chars().count()) as usize;
    k > 0 && distance(&w, &t, k) <= k
}

/// Sonic's query_alternates_try: the words like a word that are tried besides it.
const ALTERNATES: usize = 4;

/// The words a word is looked for as, Sonic's way: itself (when it's a word here, score 1), then - while it finds
/// fewer than 1000 - up to four others: the words it begins (alphabetical, 0.8), then the ones within its typos
/// (the closest first, 0.5).
fn alternates(map: &fst::Map<Vec<u8>>, word: &str) -> Vec<(String, f64)> {
    let n = word.chars().count();
    let mut out: Vec<(String, f64)> = Vec::new();
    let mut st = map
        .search(fst::automaton::Str::new(word).starts_with())
        .into_stream();
    while let Some((t, _)) = st.next() {
        if let Ok(t) = std::str::from_utf8(t)
            && t != word
        {
            out.push((t.to_string(), 0.8));
            if out.len() >= ALTERNATES {
                return out;
            }
        }
    }
    let k = typos(n);
    if k == 0 {
        return out;
    }
    let mut typo: Vec<(usize, String)> = Vec::new();
    let mut take = |t: &[u8]| {
        if let Ok(t) = std::str::from_utf8(t)
            && t != word
            && !t.starts_with(word)
            && t.chars().count().abs_diff(n) <= k as usize
        {
            let d = distance(word, t, k as usize);
            if d <= k as usize {
                typo.push((d, t.to_string()));
            }
        }
    };
    match fst::automaton::Levenshtein::new(word, k) {
        Ok(aut) => {
            let mut st = map.search(aut).into_stream();
            while let Some((t, _)) = st.next() {
                take(t);
            }
        }
        Err(_) => {
            // (too many states for the automaton: every word looked at)
            let mut st = map.stream();
            while let Some((t, _)) = st.next() {
                take(t);
            }
        }
    }
    typo.sort();
    out.extend(typo.into_iter().map(|(_, t)| (t, 0.5)));
    out.truncate(ALTERNATES);
    out
}

/// FTS5's query for one word.
fn quoted(word: &str) -> String {
    format!("\"{}\"", word.replace('"', "\"\""))
}

/// `clean(text).lower()`: what Sonic took inside its quotes.
fn clean(word: &str) -> String {
    let t: String = word
        .chars()
        .map(|c| {
            if c == '"' || c == '\\' || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    pycompat::lower(&t.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Lines (recording -> line numbers, best first) and recordings found for one word.
pub type Found = (IndexMap<i64, Vec<i64>>, Vec<i64>);

/// Objects as Sonic ranks them: by score, then the last pushed first. Sonic was given the recordings newest
/// first (`ORDER BY dated DESC, id DESC`), each one's lines in order: so here the oldest recordings come first
/// and, in each, its last lines. Copies (their lines are their original's) aren't among them.
const LINES_OF: &str = "SELECT s.media_id, s.idx FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid \
    JOIN media m ON m.id = s.media_id LEFT JOIN results r ON r.media_id = m.id WHERE segments_fts MATCH ? \
    AND r.reused_from IS NULL ORDER BY m.dated, m.id, s.idx DESC LIMIT ?";
const RECS_OF: &str = "SELECT m.id FROM media m LEFT JOIN results r ON r.media_id = m.id WHERE r.reused_from IS NULL \
    AND m.id IN (SELECT CAST(media_id AS INTEGER) FROM extra_fts WHERE extra_fts MATCH ? AND kind != 'version') \
    ORDER BY m.dated, m.id LIMIT ?";

/// One bucket asked for a word: its objects, best first (`QUERY ... LIMIT(most)`).
fn query<K: Clone + Eq + std::hash::Hash>(
    st: &Store,
    map: &fst::Map<Vec<u8>>,
    word: &str,
    sql: &str,
    most: usize,
    key: impl Fn(&[pycompat::Py]) -> Option<K>,
) -> Result<Vec<K>> {
    let mut scores: IndexMap<K, (f64, usize)> = IndexMap::new();
    let mut seen = 0usize;
    let mut add = |w: &str, score: f64, scores: &mut IndexMap<K, (f64, usize)>| -> Result<()> {
        for r in db::rows(
            st,
            sql,
            &[
                s(quoted(w)),
                crate::py::int(i64::try_from(most).unwrap_or(1000)),
            ],
        )? {
            if let Some(k) = key(&r) {
                seen += 1;
                let e = scores.entry(k).or_insert((0.0, seen));
                e.0 += score;
            }
        }
        Ok(())
    };
    if map.contains_key(word) {
        add(word, 1.0, &mut scores)?;
    }
    if scores.len() < 1000 {
        for (w, score) in alternates(map, word) {
            add(&w, score, &mut scores)?;
        }
    }
    let mut ranked: Vec<(K, (f64, usize))> = scores.into_iter().collect();
    // (the place each was first met keeps the oldest-first order the rows came in)
    ranked.sort_by(|a, b| b.1.0.total_cmp(&a.1.0).then(a.1.1.cmp(&b.1.1)));
    ranked.truncate(most);
    Ok(ranked.into_iter().map(|x| x.0).collect())
}

/// `find(word, most)`: the lines with this word or one like it, and the recordings whose details have it; copies
/// of a recording come with it.
pub fn find(st: &Store, idx: &Index, word: &str, most: usize) -> Result<Found> {
    let w = clean(word);
    let mut lines: IndexMap<i64, Vec<i64>> = IndexMap::new();
    let mut recs: Vec<i64> = Vec::new();
    if w.is_empty() {
        return Ok((lines, recs));
    }
    let objs = query(st, &idx.lines, &w, LINES_OF, most, |r| {
        Some((r.first().and_then(db::i)?, r.get(1).and_then(db::i)?))
    })?;
    for (mid, i) in objs {
        lines.entry(mid).or_default().push(i);
    }
    recs.extend(query(st, &idx.recs, &w, RECS_OF, 200, |r| {
        r.first().and_then(db::i)
    })?);
    let mut ids: Vec<i64> = lines.keys().copied().collect();
    for r in &recs {
        if !ids.contains(r) {
            ids.push(*r);
        }
    }
    if !ids.is_empty() {
        let copies = db::all(
            st,
            "SELECT media_id, reused_from FROM results WHERE reused_from IN (SELECT value FROM json_each(?))",
            &[s(db::ids_json(&ids))],
        )?;
        for c in copies {
            let (Some(mid), Some(src)) = (db::i(at(&c, "media_id")), db::i(at(&c, "reused_from")))
            else {
                continue;
            };
            if let Some(l) = lines.get(&src).cloned()
                && !lines.contains_key(&mid)
            {
                lines.insert(mid, l);
            }
            if recs.contains(&src) && !recs.contains(&mid) {
                recs.push(mid);
            }
        }
    }
    Ok((lines, recs))
}

/// `suggest(word, limit)`: words in the transcripts that begin like this one (as you type), as Sonic's SUGGEST
/// gives them: in order, not the word itself.
pub fn suggest(idx: &Index, word: &str, limit: usize) -> Vec<String> {
    let w = clean(word);
    if w.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<String> = Vec::new();
    let mut st = idx
        .lines
        .search(fst::automaton::Str::new(&w).starts_with())
        .into_stream();
    while let Some((t, _)) = st.next() {
        if let Ok(t) = std::str::from_utf8(t)
            && t != w
        {
            found.push(t.to_string());
            if found.len() >= limit.clamp(1, 20) {
                break;
            }
        }
    }
    found
}

/// `marked(text, words)`: a line as HTML with the words like the searched ones in <mark>, and those words.
pub fn marked(text: &str, words: &[String]) -> (String, Vec<String>) {
    let words: Vec<String> = words
        .iter()
        .filter(|w| !w.is_empty())
        .map(|w| pycompat::lower(w))
        .collect();
    let mut found: Vec<String> = Vec::new();
    let mut out = String::new();
    let mut pos = 0;
    for m in pycompat::re!(r"[^\W_]+(?:['’][^\W_]+)*").find_iter(text) {
        let tok = m.as_str();
        if words.iter().any(|w| like(w, tok)) {
            out.push_str(&pycompat::html_escape(&text[pos..m.start], true));
            out.push_str(&format!(
                "<mark>{}</mark>",
                pycompat::html_escape(tok, true)
            ));
            pos = m.end;
            let low = pycompat::lower(tok);
            if !found.contains(&low) {
                found.push(low);
            }
        }
    }
    out.push_str(&pycompat::html_escape(&text[pos..], true));
    (out, found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_taken_as_sonic_took_them() {
        assert_eq!(typos(3), 0);
        assert_eq!(typos(4), 1);
        assert_eq!(typos(7), 2);
        assert_eq!(typos(10), 3);
        assert!(like("tarekh", "tareekh"));
        assert!(like("lahre", "lahore"));
        assert!(like("lah", "lahore"));
        assert!(!like("cat", "cut"));
        assert_eq!(distance("kitten", "sitting", 3), 3);
        assert_eq!(distance("abc", "abcdefgh", 2), 3);
        let (html, found) = marked("Tareekh <b> in Lahore", &["tarekh".into()]);
        assert_eq!(html, "<mark>Tareekh</mark> &lt;b&gt; in Lahore");
        assert_eq!(found, vec!["tareekh".to_string()]);
    }
}
