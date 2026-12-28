//! Names in a draft matched to the people in the graph (plan §"Refine": reconciliation): a person written several ways
//! ("Tom", "Tomas K.", "Tomás Kovar") becomes one name. Two kinds are found: another name the graph knows someone by,
//! and a capitalized name one or two letters away from one. Nothing changes until the owner picks one, and then only
//! the draft's rows, each as an edit with its old text kept.

use std::collections::{BTreeMap, HashMap, HashSet};

use fusion_catalogue::Store;
use fusion_config::Result;
use serde_json::{Value, json};

use crate::edit::{self, Filter};
use crate::mask::name_words;
use crate::rows::Row;
use crate::sql::{get_i, get_s, objs};
use crate::store::{KEPT, REVIEW, Version, value_error};

/// Rows changed in one go.
const PAGE: usize = 1000;
/// Names shown.
const MOST: usize = 200;

struct Person {
    id: i64,
    name: String,
}

struct People {
    all: Vec<Person>,
    /// Every name in lower-case words, and whose it is; None when two people share it.
    by_words: HashMap<String, Option<usize>>,
}

fn people(st: &Store) -> Result<People> {
    let (found, others) = st.with(|db| {
        Ok((
            objs(
                db,
                "SELECT id, name FROM kg_entities WHERE type = 'Person' ORDER BY id",
                &[],
            )?,
            objs(
                db,
                "SELECT a.entity_id AS id, a.alias AS name FROM kg_aliases a JOIN kg_entities e ON e.id = a.entity_id \
                 WHERE e.type = 'Person' ORDER BY a.entity_id",
                &[],
            )?,
        ))
    })?;
    let mut p = People {
        all: Vec::new(),
        by_words: HashMap::new(),
    };
    let mut at: HashMap<i64, usize> = HashMap::new();
    for e in &found {
        if let Some(id) = get_i(e, "id") {
            at.insert(id, p.all.len());
            p.all.push(Person {
                id,
                name: get_s(e, "name"),
            });
        }
    }
    for e in found.iter().chain(&others) {
        let words = name_words(&get_s(e, "name"));
        let Some(who) = get_i(e, "id").and_then(|id| at.get(&id).copied()) else {
            continue;
        };
        if words.chars().count() < 2 {
            continue;
        }
        p.by_words
            .entry(words)
            .and_modify(|w| {
                if *w != Some(who) {
                    *w = None;
                }
            })
            .or_insert(Some(who));
    }
    Ok(p)
}

/// The words of a text as they're written: where each starts and ends.
fn spans(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        if c.is_alphanumeric() {
            start.get_or_insert(i);
        } else if let Some(s) = start.take() {
            out.push((s, i));
        }
    }
    if let Some(s) = start {
        out.push((s, text.len()));
    }
    out
}

/// Whether two names are the same but for a letter or two: one from 5 letters, two from 10.
fn near(a: &str, b: &str) -> bool {
    if a.chars().next() != b.chars().next() || a.len().abs_diff(b.len()) > 8 {
        return false;
    }
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let short = a.len().min(b.len());
    let most = match short {
        0..5 => return false,
        5..10 => 1,
        _ => 2,
    };
    if a.len().abs_diff(b.len()) > most {
        return false;
    }
    let mut last: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut now = vec![i + 1];
        for (j, y) in b.iter().enumerate() {
            let same = last[j] + usize::from(x != y);
            now.push(same.min(last[j + 1] + 1).min(now[j] + 1));
        }
        last = now;
    }
    last[b.len()] <= most
}

#[derive(Default)]
struct Seen {
    rows: usize,
    first: String,
}

/// The names in one text that are somebody's, but not written as the graph writes them: `(as written, who, how)`.
/// `gaps`: what was already worked out for a spelling.
fn in_text<'a>(
    text: &'a str,
    p: &People,
    gaps: &mut HashMap<String, Option<usize>>,
) -> Vec<(&'a str, usize, &'static str)> {
    let mut out = Vec::new();
    let w = spans(text);
    let mut i = 0;
    while i < w.len() {
        let mut step = 1;
        for n in (1..=4.min(w.len() - i)).rev() {
            let (from, to) = (w[i].0, w[i + n - 1].1);
            let written = &text[from..to];
            // one name: its words are parted by a space, a hyphen, an apostrophe or an initial's dot
            let joined = w[i..i + n].windows(2).all(|p| {
                matches!(
                    &text[p[0].1..p[1].0],
                    " " | "-" | "'" | "\u{2019}" | ". " | "\u{a0}"
                )
            });
            if !joined || !written.chars().next().is_some_and(char::is_uppercase) {
                // (a script without capitals still has its exact names)
                if !joined
                    || written
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_lowercase() || c.is_numeric())
                {
                    continue;
                }
            }
            // a mask's own words ([PERSON_1a2b3c]) are nobody's
            if text[..from].ends_with('[') {
                continue;
            }
            let words = name_words(written);
            if let Some(who) = p.by_words.get(&words) {
                step = n;
                if let Some(who) = who
                    && p.all[*who].name != written
                {
                    out.push((written, *who, "other name"));
                }
                break;
            }
            let who = *gaps.entry(words.clone()).or_insert_with(|| {
                let mut found: HashSet<usize> = HashSet::new();
                for (name, who) in &p.by_words {
                    if near(&words, name) {
                        match who {
                            Some(w) => found.insert(*w),
                            None => return None,
                        };
                    }
                }
                (found.len() == 1)
                    .then(|| found.into_iter().next())
                    .flatten()
            });
            if let Some(who) = who {
                out.push((written, who, "looks like"));
                step = n;
                break;
            }
        }
        i += step;
    }
    out
}

fn each(st: &Store, v: &Version, mut f: impl FnMut(&Value) -> Result<()>) -> Result<()> {
    let mut after = 0;
    loop {
        let page = edit::find(st, v.id, &Filter::default(), after, 1000)?;
        for r in page
            .iter()
            .filter(|r| r["state"] == KEPT || r["state"] == REVIEW)
        {
            f(r)?;
        }
        match page.last().and_then(|r| r["seq"].as_i64()) {
            Some(s) if page.len() == PAGE => after = s,
            _ => return Ok(()),
        }
    }
}

/// `[{written, person: {id, name}, how, rows, example}]`, most rows first.
pub fn look(st: &Store, v: &Version) -> Result<Vec<Value>> {
    let p = people(st)?;
    let mut gaps = HashMap::new();
    let mut seen: BTreeMap<(String, usize, &'static str), Seen> = BTreeMap::new();
    each(st, v, |r| {
        let mut here = HashSet::new();
        for k in ["input", "output"] {
            let text = r[k].as_str().unwrap_or_default();
            for (written, who, how) in in_text(text, &p, &mut gaps) {
                if here.insert((written.to_string(), who)) {
                    let s = seen.entry((written.to_string(), who, how)).or_default();
                    s.rows += 1;
                    if s.first.is_empty() {
                        s.first = around(text, written);
                    }
                }
            }
        }
        Ok(())
    })?;
    let mut out: Vec<_> = seen.into_iter().collect();
    out.sort_by_key(|(_, s)| std::cmp::Reverse(s.rows));
    out.truncate(MOST);
    Ok(out
        .into_iter()
        .map(|((written, who, how), s)| {
            json!({"written": written, "person": {"id": p.all[who].id, "name": p.all[who].name}, "how": how,
                   "rows": s.rows, "example": s.first})
        })
        .collect())
}

/// The words around it, for the person to judge by.
fn around(text: &str, written: &str) -> String {
    let at = text.find(written).unwrap_or(0);
    let from = text[..at]
        .char_indices()
        .rev()
        .nth(39)
        .map_or(0, |(i, _)| i);
    let after = at + written.len();
    let to = text[after..]
        .char_indices()
        .nth(40)
        .map_or(text.len(), |(i, _)| after + i);
    let mut out = text[from..to].replace('\n', " ");
    if from > 0 {
        out.insert(0, '…');
    }
    if to < text.len() {
        out.push('…');
    }
    out
}

/// `written` as `name`, where it stands as words of its own; a name already written in full isn't written twice.
pub fn rename(text: &str, written: &str, name: &str) -> String {
    let (mut out, mut rest) = (String::new(), 0);
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let lead = name.find(written);
    let mut from = 0;
    while let Some(i) = text[from..].find(written).map(|i| i + from) {
        let end = i + written.len();
        from = end;
        if word(text[..i].chars().next_back()) || word(text[end..].chars().next()) {
            continue;
        }
        if let Some(l) = lead
            && i >= l
            && text.is_char_boundary(i - l)
            && text[i - l..].starts_with(name)
        {
            continue;
        }
        out.push_str(&text[rest..i]);
        out.push_str(name);
        rest = end;
    }
    out.push_str(&text[rest..]);
    out
}

/// Every row of the draft that writes `written`, changed to write `name`. How many changed, and how many couldn't
/// (a row exactly like the new one is there already).
pub fn set(st: &Store, v: &Version, written: &str, name: &str) -> Result<(usize, usize)> {
    let (written, name) = (written.trim(), name.trim());
    if written.is_empty() || name.is_empty() || name.chars().count() > 200 {
        return Err(value_error(
            "written and name: what it says now, and the name to write",
        ));
    }
    let mut change = Vec::new();
    each(st, v, |r| {
        let old = |k: &str| r[k].as_str().unwrap_or_default();
        let (input, output) = (
            rename(old("input"), written, name),
            rename(old("output"), written, name),
        );
        if input != old("input") || output != old("output") {
            let mut row = Row::new(old("kind"), input, output);
            row.data = r["data"].clone();
            change.push((old("digest").to_string(), row));
        }
        Ok(())
    })?;
    let (mut done, mut same) = (0, 0);
    for (digest, row) in change {
        match edit::edit(st, v, &digest, row, None) {
            Ok(_) => done += 1,
            Err(e) if e.kind == "FileExistsError" => same += 1,
            Err(e) => return Err(e),
        }
    }
    Ok((done, same))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some() -> People {
        let names = ["Tomas Kovar", "Mira", "Sara Khan", "Sara Lund"];
        let mut p = People {
            all: Vec::new(),
            by_words: HashMap::new(),
        };
        for (i, n) in names.iter().enumerate() {
            p.all.push(Person {
                id: i as i64,
                name: (*n).into(),
            });
            p.by_words.insert(name_words(n), Some(i));
        }
        p.by_words.insert("tom".into(), Some(0));
        p.by_words.insert("sara".into(), None);
        p
    }

    fn got(text: &str) -> Vec<(String, usize, &'static str)> {
        in_text(text, &some(), &mut HashMap::new())
            .into_iter()
            .map(|(a, b, c)| (a.to_string(), b, c))
            .collect()
    }

    #[test]
    fn names_written_other_ways() {
        assert_eq!(
            got("Ask Tom, or Tomas Kovarr."),
            [
                ("Tom".to_string(), 0, "other name"),
                ("Tomas Kovarr".to_string(), 0, "looks like")
            ]
        );
        assert_eq!(got("Tomas Kovar and Mira came."), [], "written right");
        assert_eq!(got("Sara said so."), [], "two people's name is nobody's");
        assert_eq!(got("a tom cat [PERSON_1a2b3c]"), []);
        assert_eq!(got("Mora"), [], "too short to guess");
    }

    #[test]
    fn written_as_the_person() {
        let f = |t: &str| rename(t, "Tom", "Tom Kovar");
        assert_eq!(
            f("Tom, Tomorrow and Tom Kovar"),
            "Tom Kovar, Tomorrow and Tom Kovar"
        );
        assert_eq!(
            rename("Is Tomás K here?", "Tomás K", "Tomas Kovar"),
            "Is Tomas Kovar here?"
        );
        assert_eq!(rename("The tea", "Tom", "T"), "The tea");
    }

    #[test]
    fn a_letter_or_two_away() {
        assert!(near("kovar", "kovarr") && near("tomas kovar", "thomas kovarr"));
        assert!(!near("anna", "anne") && !near("marta", "maria k") && !near("bella", "della"));
    }

    #[test]
    fn the_words_around() {
        assert_eq!(around("Ask Tom.", "Tom"), "Ask Tom.");
        let long = format!("{}Tom{}", "é".repeat(60), "ß".repeat(60));
        assert_eq!(around(&long, "Tom").chars().count(), 40 + 3 + 40 + 2);
    }
}
