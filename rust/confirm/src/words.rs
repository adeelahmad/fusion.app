//! "Did they say “quay”?": the words transcription wasn't sure of (`fusion_reads::unsure`), asked about with the line
//! that has them, the ones doubted most often first.
//!
//! A yes means every place it was doubted is right, now and in recordings to come. Another word puts the line shown
//! right, and the other doubted places that are surely the same mistake: all of them when it's a word Fusion was never
//! sure of anywhere (a name it doesn't know), else those with the same word beside it. Lines are changed as they are on
//! the recording's own page: kept in its history, the files beside it written again.

use std::collections::BTreeMap;

use fusion_catalogue::Store;
use fusion_catalogue::store::Db;
use fusion_config::Result;
use fusion_reads::db::{self, at, i as int_of};
use fusion_reads::{catalog, near, stopwords, unsure, versions, words};
use pycompat::{Dict, Py};
use serde_json::{Value, json};

use crate::kinds::{Asked, Kind, Said, Settled, Want};
use crate::names::{line, may_show, only, put_off};
use crate::store::{self, Entry, i, lookup_error, t, value_error};

pub struct Word;

/// Who changed a line, in its history.
const SOURCE: &str = "review";
/// What's around a word that isn't part of it.
const AROUND: &str = ".,!?:;…\"“”‘’()[]–—- ";
/// Shorter ones ("a", "to") say little by themselves.
const SHORTEST: usize = 3;
/// Names tried for "something else", and how many are offered.
const OFFERED: usize = 4;

/// A word as it's compared: small letters, nothing around it.
fn plain(w: &str) -> String {
    w.trim_matches(|c: char| AROUND.contains(c) || !c.is_alphanumeric())
        .to_lowercase()
}

/// A doubted word where it was heard.
#[derive(Debug, Clone)]
struct Doubt {
    id: i64,
    media: i64,
    word: String,
    before: String,
    after: String,
    p: f64,
}

/// A doubted word in the line that still has it: from which letter to which.
struct Place {
    doubt: Doubt,
    idx: i64,
    text: String,
    from: usize,
    to: usize,
}

/// In SQL: somebody said it. *Gunshot* and [music] are a model's own notes about a sound.
pub fn spoken(col: &str) -> String {
    format!(
        "(substr(trim({col}), 1, 1) NOT IN ('*', '[', '(', '♪') AND substr(trim({col}), -1) NOT IN ('*', ']', ')', '♪'))"
    )
}

struct Group {
    /// The first of its doubts: the question's number.
    id: i64,
    word: String,
    finds: i64,
    files: i64,
    later: bool,
}

/// The words that wait, the most doubted first.
fn waiting(db: &Db, only: Option<i64>) -> Result<Vec<Group>> {
    let this = only.map_or(String::new(), |m| format!(" AND media_id = {m}"));
    let rows = db.dicts(
        &format!(
            "SELECT MIN(id) AS id, lower(trim(word, ?)) AS w, COUNT(*) AS n, COUNT(DISTINCT media_id) AS files \
             FROM unsure_words WHERE {}{this} GROUP BY w",
            spoken("word")
        ),
        &[t(AROUND)],
    )?;
    let said: BTreeMap<String, (bool, bool)> = db
        .dicts(
            "SELECT concept, yes_at IS NOT NULL AS yes, later IS NOT NULL AS later FROM confirm_groups WHERE topic = 'words' \
             AND who = ''",
            &[],
        )?
        .iter()
        .map(|r| {
            let on = |k: &str| int_of(at(r, k)) == Some(1);
            (at(r, "concept").to_str(), (on("yes"), on("later")))
        })
        .collect();
    let stop = stopwords::words("clouds");
    let mut all: BTreeMap<String, Group> = BTreeMap::new();
    for r in &rows {
        let word = plain(&at(r, "w").to_str());
        let (yes, later) = said.get(&word).copied().unwrap_or_default();
        if yes || word.chars().count() < SHORTEST || stop.contains(&words::norm(&word)) {
            continue;
        }
        let n = |k: &str| int_of(at(r, k)).unwrap_or(0);
        // (the same word with an accent's capital, or a mark SQLite doesn't take off)
        let g = all.entry(word.clone()).or_insert(Group {
            id: n("id"),
            word,
            finds: 0,
            files: 0,
            later,
        });
        g.id = g.id.min(n("id"));
        g.finds += n("n");
        g.files += n("files");
    }
    let mut all: Vec<Group> = all.into_values().collect();
    all.sort_by_key(|g| (g.later, std::cmp::Reverse(g.finds), g.id));
    Ok(all)
}

/// Every doubt about a word.
fn doubts(db: &Db, word: &str, only: Option<i64>) -> Result<Vec<Doubt>> {
    let this = only.map_or(String::new(), |m| format!(" AND media_id = {m}"));
    Ok(db
        .dicts(
            &format!(
                "SELECT id, media_id, word, before, after, p FROM unsure_words WHERE instr(lower(word), ?) > 0{this} \
                 ORDER BY p, id"
            ),
            // (letters SQLite doesn't make small are looked at below)
            &[t(&ascii_part(word))],
        )?
        .iter()
        .map(|r| {
            let s = |k: &str| at(r, k).to_str();
            Doubt {
                id: int_of(at(r, "id")).unwrap_or(0),
                media: int_of(at(r, "media_id")).unwrap_or(0),
                word: s("word"),
                before: s("before"),
                after: s("after"),
                p: store::number(at(r, "p")).unwrap_or(0.0),
            }
        })
        .filter(|d| plain(&d.word) == word)
        .collect())
}

/// The longest run of plain letters in a word: what SQLite can look for whatever its capitals.
fn ascii_part(word: &str) -> String {
    word.split(|c: char| !c.is_ascii())
        .max_by_key(|p| p.len())
        .unwrap_or("")
        .to_string()
}

/// A line's words, each with where it is (its marks included).
fn spans(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut from = None;
    for (n, c) in text
        .char_indices()
        .chain(std::iter::once((text.len(), ' ')))
    {
        match (c.is_whitespace(), from) {
            (false, None) => from = Some(n),
            (true, Some(f)) => {
                out.push((f, n));
                from = None;
            }
            _ => {}
        }
    }
    out
}

/// The word itself in its span, without the marks around it.
fn inside(text: &str, (a, b): (usize, usize)) -> (usize, usize) {
    let w = &text[a..b];
    let left = w.len() - w.trim_start_matches(|c: char| !c.is_alphanumeric()).len();
    let right = w.len() - w.trim_end_matches(|c: char| !c.is_alphanumeric()).len();
    (a + left, (b - right).max(a + left))
}

/// Where each doubt is now, by the words beside it; one whose line was put right since isn't anywhere.
fn places(db: &Db, word: &str, doubts: Vec<Doubt>, enough: usize) -> Result<Vec<Place>> {
    let mut out: Vec<Place> = Vec::new();
    let mut lines: BTreeMap<i64, Vec<(i64, String)>> = BTreeMap::new();
    for d in doubts {
        if out.len() >= enough {
            break;
        }
        if let std::collections::btree_map::Entry::Vacant(v) = lines.entry(d.media) {
            v.insert(
                db.dicts(
                    "SELECT idx, text FROM segments WHERE media_id = ? AND instr(lower(text), ?) > 0 ORDER BY idx",
                    &[i(d.media), t(&ascii_part(word))],
                )?
                .iter()
                .map(|r| (int_of(at(r, "idx")).unwrap_or(0), at(r, "text").to_str()))
                .collect(),
            );
        }
        let (before, after) = (plain(&d.before), plain(&d.after));
        let mut best: Option<(u8, i64, usize, usize, &str)> = None;
        for (idx, text) in lines.get(&d.media).into_iter().flatten() {
            let all = spans(text);
            for (n, s) in all.iter().enumerate() {
                let (a, b) = inside(text, *s);
                if text[a..b].to_lowercase() != word
                    || out
                        .iter()
                        .any(|p| p.doubt.media == d.media && p.idx == *idx && p.from == a)
                {
                    continue;
                }
                let beside = |k: Option<usize>| {
                    k.and_then(|k| all.get(k))
                        .map(|s| plain(&text[s.0..s.1]))
                        .unwrap_or_default()
                };
                // (lines are split and joined after they're heard: one of its two neighbours is enough)
                let same = |heard: &str, now: String| u8::from(!heard.is_empty() && heard == now);
                let score =
                    same(&before, beside(n.checked_sub(1))) + same(&after, beside(Some(n + 1)));
                if (score > 0 || (before.is_empty() && after.is_empty()))
                    && best.is_none_or(|x| score > x.0)
                {
                    best = Some((score, *idx, a, b, text));
                }
            }
        }
        if let Some((_, idx, from, to, text)) = best {
            let text = text.to_string();
            out.push(Place {
                doubt: d,
                idx,
                text,
                from,
                to,
            });
        }
    }
    Ok(out)
}

/// The line a doubt is in, as a clip, with where the word is (counted in letters).
fn clip(db: &Db, p: &Place) -> Result<Option<Value>> {
    let Some(r) = db.one(
        "SELECT s.media_id AS id, s.media_id, s.t0 AS t, s.t1, s.text AS said, m.name, m.title, m.has_video FROM segments s \
         JOIN media m ON m.id = s.media_id WHERE s.media_id = ? AND s.idx = ?",
        &[i(p.doubt.media), i(p.idx)],
    )?
    else {
        return Ok(None);
    };
    let mut c = line(&r);
    let at = |b: usize| p.text[..b].chars().count();
    c["find"] = json!(p.doubt.id);
    c["confidence"] = json!(p.doubt.p);
    c["node"] = json!("transcription");
    c["word"] = json!([at(p.from), at(p.to)]);
    Ok(Some(c))
}

/// What it may be instead: the names of people, places and things that look like it, the nearest first.
fn others(db: &Db, word: &str) -> Result<Vec<String>> {
    let long = word.chars().count();
    let limit = (long / 3).clamp(1, 3);
    let rows = db.all(
        "SELECT name FROM voices WHERE COALESCE(auto, 0) = 0 UNION SELECT name FROM kg_entities WHERE COALESCE(hidden, 0) = 0 \
         AND type != 'Date'",
        &[],
    )?;
    let mut near: Vec<(usize, String)> = Vec::new();
    for r in rows {
        let name = r.values.first().map(Py::to_str).unwrap_or_default();
        for w in name.split_whitespace() {
            let w = w.trim_matches(|c: char| !c.is_alphanumeric());
            let far = near::distance(word, &w.to_lowercase(), limit);
            if far > 0 && far <= limit && !near.iter().any(|x| x.1 == w) {
                near.push((far, w.to_string()));
            }
        }
    }
    near.sort();
    near.truncate(OFFERED);
    Ok(near.into_iter().map(|x| x.1).collect())
}

/// Whether Fusion heard this word and was sure of it somewhere: a word of its own, then, not one it never knows.
fn known(st: &Store, db: &Db, word: &str, doubted: i64) -> bool {
    if !st.fts() {
        return true;
    }
    let ask = format!("text : \"{}\"", word.replace('"', "\"\""));
    store::count(
        db,
        "SELECT COUNT(*) FROM segments_fts WHERE segments_fts MATCH ?",
        &[t(&ask)],
    )
    .is_ok_and(|n| n > doubted)
}

fn asked(word: &str) -> String {
    format!("Did they say “{word}”?")
}

/// The doubts taken out (answered), as they were.
fn answered(db: &mut Db, l: &[&Doubt]) -> Result<Value> {
    for d in l {
        db.execute("DELETE FROM unsure_words WHERE id = ?", &[i(d.id)])?;
    }
    Ok(json!(
        l.iter()
            .map(|d| json!([d.id, d.media, d.word, d.before, d.after, d.p]))
            .collect::<Vec<_>>()
    ))
}

fn files(l: &[&Doubt]) -> i64 {
    let mut f: Vec<i64> = l.iter().map(|d| d.media).collect();
    f.sort_unstable();
    f.dedup();
    f.len() as i64
}

/// A line's new words: `edits` as (recording, line, was, now), the ones of a recording after each other.
fn put_right(st: &Store, edits: &[(i64, i64, String, String)]) -> Result<()> {
    let batch = catalog::new_batch();
    for (n, (media, idx, _, now)) in edits.iter().enumerate() {
        versions::ensure_original(st, *media)?;
        let last = edits.get(n + 1).is_none_or(|e| e.0 != *media);
        catalog::edit_segment(
            st,
            *media,
            *idx,
            Some(now.clone()),
            None,
            Some(&batch),
            SOURCE,
            last,
        )?;
    }
    Ok(())
}

/// `word` in the capitals the one it replaces has at that place: a name keeps its own.
fn dressed(new: &str, old: &str) -> String {
    let up = |s: &str| s.chars().next().is_some_and(char::is_uppercase);
    if up(old) && !up(new) {
        let mut c = new.chars();
        return c.next().map_or(String::new(), |f| {
            f.to_uppercase().collect::<String>() + c.as_str()
        });
    }
    new.to_string()
}

impl Kind for Word {
    fn ask(&self) -> &'static str {
        "word"
    }

    fn topics(&self) -> &'static [&'static str] {
        &["words"]
    }

    fn questions(&self, st: &Store, want: &Want) -> Result<Asked> {
        if !unsure::SCHEMA.present(st)? || !may_show(want).0 {
            return Ok(Asked::default());
        }
        st.with(|db| {
            let only = only(db, want)?.map(|x| x.0);
            let groups = waiting(db, only)?;
            let mut out = Asked {
                total: groups.len() as i64,
                finds: groups.iter().map(|g| g.finds).sum(),
                ..Asked::default()
            };
            for g in &groups {
                if out.questions.len() >= want.n {
                    break;
                }
                // (the one it was least sure of asks)
                let Some(p) = places(db, &g.word, doubts(db, &g.word, only)?, 1)?.pop() else {
                    continue;
                };
                let Some(c) = clip(db, &p)? else { continue };
                let word = &p.text[p.from..p.to];
                out.questions.push((
                    if g.later { 0 } else { g.finds },
                    json!({"id": format!("word-{}", g.id), "ask": "word", "topic": "words", "question": asked(word),
                           "guess": word, "why": format!("Heard with {}% certainty.", (p.doubt.p * 100.0).round() as i64),
                           "person": null, "others": others(db, &g.word)?, "clip": c,
                           "covers": {"finds": g.finds, "files": g.files, "kinds": {"sound": g.finds}}}),
                ));
            }
            Ok(out)
        })
    }

    fn answer(&self, st: &Store, id: i64, said: &Said) -> Result<Settled> {
        let gone = || lookup_error(format!("there's no question word-{id}"));
        if !unsure::SCHEMA.present(st)? {
            return Err(gone());
        }
        let (word, all, here, known) = st.with(|db| {
            let word = db
                .first("SELECT word FROM unsure_words WHERE id = ?", &[i(id)])?
                .and_then(|r| r.values.first().map(|w| plain(&w.to_str())))
                .ok_or_else(gone)?;
            let all = doubts(db, &word, None)?;
            let here = places(db, &word, all.clone(), usize::MAX)?;
            let known = known(st, db, &word, here.len() as i64);
            Ok((word, all, here, known))
        })?;
        let shown = match said.find {
            Some(f) => here.iter().find(|p| p.doubt.id == f),
            None => here.first(),
        }
        .ok_or_else(|| {
            value_error("that line was changed since it was asked: ask for the next one")
        })?;
        let was = shown.text[shown.from..shown.to].to_string();
        let value = said
            .value
            .as_deref()
            .map(|v| pycompat::split_words(v).join(" "))
            .filter(|v| !v.is_empty());
        let (settled, edits): (Vec<&Doubt>, Vec<_>) = match said.answer.as_str() {
            "yes" => (all.iter().collect(), Vec::new()),
            "other" => {
                let v = value
                    .as_deref()
                    .ok_or_else(|| value_error("value: what they said instead"))?;
                if v == was {
                    return Err(value_error(format!("“{v}” is what was asked: answer yes")));
                }
                let beside = |a: &str, b: &str| !plain(a).is_empty() && plain(a) == plain(b);
                let mut same: Vec<&Place> = here
                    .iter()
                    .filter(|p| {
                        p.doubt.id == shown.doubt.id
                            || (!said.leave_out.contains(&p.doubt.id)
                                && (!known
                                    || beside(&p.doubt.before, &shown.doubt.before)
                                    || beside(&p.doubt.after, &shown.doubt.after)))
                    })
                    .collect();
                // (from the end of each line, so the places before stay where they are)
                same.sort_by_key(|p| (p.doubt.media, p.idx, std::cmp::Reverse(p.from)));
                let mut edits: Vec<(i64, i64, String, String)> = Vec::new();
                for p in &same {
                    let new = dressed(v, &p.text[p.from..p.to]);
                    match edits.last_mut() {
                        Some(e) if e.0 == p.doubt.media && e.1 == p.idx => {
                            e.3.replace_range(p.from..p.to, &new);
                        }
                        _ => {
                            let mut now = p.text.clone();
                            now.replace_range(p.from..p.to, &new);
                            edits.push((p.doubt.media, p.idx, p.text.clone(), now));
                        }
                    }
                }
                (same.iter().map(|p| &p.doubt).collect(), edits)
            }
            "unsure" => (Vec::new(), Vec::new()),
            a => {
                return Err(value_error(format!(
                    "answer: yes, other with the right word as the value, or unsure, not {a}"
                )));
            }
        };
        put_right(st, &edits)?;
        store::in_txn(st, |db| {
            put_off(db, "words", &word, said.answer == "unsure")?;
            let mut before = json!({"doubts": answered(db, &settled)?, "lines": edits});
            if said.answer == "unsure" {
                before["later"] = json!(word);
            }
            if said.answer == "yes" {
                let g = store::group(db, "words", &word, "")?;
                db.execute("UPDATE confirm_groups SET yes_at = 0 WHERE id = ?", &[i(g)])?;
                before["yes"] = json!(word);
            }
            store::log(
                db,
                &Entry {
                    ask: "word",
                    question: &asked(&was),
                    topic: "words",
                    answer: &said.answer,
                    value: value.as_deref(),
                    guess: json!({"value": was, "confidence": shown.doubt.p, "node": "transcription"}),
                    settled: settled.len() as i64,
                    files: files(&settled),
                    before,
                    via: &said.via,
                },
            )
        })
    }

    fn undo(&self, st: &Store, before: &Value) -> Result<()> {
        // (a line changed again since keeps what it says now)
        let mut back = Vec::new();
        for e in before["lines"].as_array().into_iter().flatten() {
            let word = |k: usize| e[k].as_str().unwrap_or("").to_string();
            let (media, idx) = (e[0].as_i64().unwrap_or(0), e[1].as_i64().unwrap_or(0));
            let now: Option<Dict> = db::one(
                st,
                "SELECT text FROM segments WHERE media_id = ? AND idx = ?",
                &[i(media), i(idx)],
            )?;
            if now.is_some_and(|r| at(&r, "text").to_str() == word(3)) {
                back.push((media, idx, word(3), word(2)));
            }
        }
        put_right(st, &back)?;
        store::in_txn(st, |db| {
            for d in before["doubts"].as_array().into_iter().flatten() {
                let word = |k: usize| t(d[k].as_str().unwrap_or(""));
                db.execute(
                    "INSERT OR IGNORE INTO unsure_words(id, media_id, word, before, after, p) SELECT ?1, ?2, ?3, ?4, ?5, ?6 \
                     WHERE EXISTS (SELECT 1 FROM media WHERE id = ?2)",
                    &[
                        i(d[0].as_i64().unwrap_or(0)),
                        i(d[1].as_i64().unwrap_or(0)),
                        word(2),
                        word(3),
                        word(4),
                        Py::Float(d[5].as_f64().unwrap_or(0.0)),
                    ],
                )?;
            }
            if let Some(w) = before["yes"].as_str() {
                db.execute(
                    "UPDATE confirm_groups SET yes_at = NULL WHERE topic = 'words' AND concept = ? AND who = ''",
                    &[t(w)],
                )?;
            }
            if let Some(w) = before["later"].as_str() {
                put_off(db, "words", w, false)?;
            }
            Ok(())
        })
    }
}
