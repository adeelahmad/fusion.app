//! What something is made from: the words of files, of a whole collection, of what's known about a person or a topic,
//! of the newest files, or of what a search finds; and how much more there is than a model can read at once.
//!
//! References are the app's: `x12` a file, `m3` a recording, `c4` a collection, `v5` a person's voice, `e6` a person,
//! place or topic of the graph.

use std::collections::HashSet;

use fusion_flow::StepError;
use fusion_reads::py::get_or_none;
use fusion_reads::{collect, db, shelf};
use fusion_resources::model::Ref;
use pycompat::Py;

use crate::App;
use crate::finder;
use crate::llm::{self, py_failure};

/// Files one thing is made from.
pub(crate) const MOST_FILES: usize = 60;
/// Lines of recordings that a person or a topic brings.
const MOST_LINES: i64 = 4_000;
/// Files a search brings.
const FOUND: usize = 12;

/// One file's words, for the model.
#[derive(Debug, Clone, Default)]
pub(crate) struct From {
    pub id: String,
    pub title: String,
    pub text: String,
}

/// What was gathered.
#[derive(Debug, Default)]
pub(crate) struct Material {
    pub from: Vec<From>,
    /// What it's all about when one thing was picked: that file's, collection's, person's or topic's name.
    pub name: String,
    /// Files that were left out, because there were too many.
    pub left: usize,
}

fn no_such(r: &str, why: &str) -> StepError {
    StepError::permanent(format!("{r}: {why}")).with_kind("no such file")
}

fn text(v: &Py) -> String {
    match v {
        Py::Str(t) if t != "None" => t.trim().to_string(),
        _ => String::new(),
    }
}

/// The words of what's named, or of the newest files.
pub(crate) fn of(app: &App, refs: &[String], days: i64) -> Result<Material, StepError> {
    let st = app.api.store().map_err(|e| py_failure(&e))?;
    let mut out = Material::default();
    let mut names = Vec::new();
    let mut files: Vec<String> = Vec::new();
    if refs.is_empty() && days > 0 {
        let since = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64())
            - days as f64 * 86_400.0;
        files = db::all(
            &st,
            "SELECT id FROM resources WHERE created >= ? AND origin != 'made' ORDER BY created DESC, id DESC LIMIT ?",
            &[Py::Float(since), Py::Int((MOST_FILES as i64).into())],
        )
        .map_err(|e| py_failure(&e))?
        .iter()
        .filter_map(|r| db::i(db::at(r, "id")))
        .map(|id| format!("x{id}"))
        .collect();
    }
    for r in refs {
        let r = r.trim();
        match (
            r.chars().next(),
            r.get(1..).and_then(|n| n.parse::<i64>().ok()),
        ) {
            (Some('c'), Some(cid)) => {
                let c = collect::get(&st, cid).map_err(|e| no_such(r, &e.message))?;
                names.push(text(db::at(&c, "name")));
                let ids = collect::member_ids(&st, cid).map_err(|e| py_failure(&e))?;
                files.extend(ids.iter().map(|m| format!("m{m}")));
                let other = shelf::files(&st, cid).map_err(|e| py_failure(&e))?;
                files.extend(other.iter().map(|f| format!("x{}", f.id)));
            }
            (Some('v' | 'e'), Some(_)) => {
                let (name, about) = thing(app, r)?;
                names.push(name);
                out.from.extend(about);
            }
            _ => files.push(r.to_string()),
        }
    }
    let mut seen = std::collections::HashSet::new();
    files.retain(|f| seen.insert(f.clone()));
    out.left = files.len().saturating_sub(MOST_FILES);
    let here = fusion_resources::schema::here(&st).map_err(|e| py_failure(&e))?;
    for r in files.iter().take(MOST_FILES) {
        let found = Ref::parse(r)
            .and_then(|r| fusion_resources::read::resolve(&st, &here, r))
            .map_err(|e| no_such(r, &e.message))?;
        let words = llm::text_of_ids(app, found.media_id, found.resource_id)?.text();
        let (table, id) = match (found.media_id, found.resource_id) {
            (Some(m), _) => ("media", m),
            (None, Some(x)) => ("resources", x),
            (None, None) => continue,
        };
        let title = db::one(
            &st,
            &format!("SELECT COALESCE(NULLIF(title, ''), name) AS t FROM {table} WHERE id = ?"),
            &[Py::Int(id.into())],
        )
        .map_err(|e| py_failure(&e))?
        .map(|t| text(db::at(&t, "t")))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| r.clone());
        if refs.iter().any(|x| x.trim() == r) {
            names.push(title.clone());
        }
        if !words.trim().is_empty() {
            out.from.push(From {
                id: r.clone(),
                title,
                text: words,
            });
        }
    }
    if let [one] = names.as_slice() {
        out.name.clone_from(one);
    }
    Ok(out)
}

/// The files a search for `words` finds, the best first.
pub(crate) fn found(app: &App, words: &str) -> Result<Vec<String>, StepError> {
    let st = app.api.store().map_err(|e| py_failure(&e))?;
    let mut ask = finder::Ask::new(words);
    ask.per = FOUND * 2;
    let page = finder::page(&app.api, &st, &ask).map_err(|e| py_failure(&e))?;
    // (what Fusion wrote itself is no source: a summary of a summary drifts from what was said)
    let made: HashSet<String> = db::all(&st, "SELECT id FROM resources WHERE origin = 'made'", &[])
        .map_err(|e| py_failure(&e))?
        .iter()
        .filter_map(|r| db::i(db::at(r, "id")))
        .map(|id| format!("x{id}"))
        .collect();
    Ok(page["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r["ref"].as_str())
        .filter(|r| finder::Doc::parse(r).is_some() && !made.contains(*r))
        .map(str::to_string)
        .take(FOUND)
        .collect())
}

/// A person, place or topic: its name, what's known about it, and in each recording and document the lines around
/// where it comes up (and, of a person, what they said).
fn thing(app: &App, node: &str) -> Result<(String, Vec<From>), StepError> {
    let st = app.api.store().map_err(|e| py_failure(&e))?;
    let d = fusion_reads::dossier::dossier(&st, node, 1, 1, 1, 1)
        .map_err(|e| no_such(node, &e.message))?;
    let name = text(get_or_none(&d, "name"));
    let mut out = Vec::new();
    let said = match get_or_none(&d, "said") {
        Py::List(l) => l.as_slice(),
        _ => &[],
    };
    let known: Vec<String> = said
        .iter()
        .map(|x| text(get_or_none(x, "text")))
        .filter(|t| !t.is_empty())
        .collect();
    if !known.is_empty() {
        out.push(From {
            id: node.to_string(),
            title: format!("What is known about {name}"),
            text: known.join("\n"),
        });
    }
    let entity = get_or_none(&d, "entity_id").clone();
    let voice = get_or_none(&d, "voice_id").clone();
    let rows = db::all(
        &st,
        "SELECT s.media_id, s.text, COALESCE(v.name, s.speaker) AS who, COALESCE(NULLIF(m.title, ''), m.name) AS title \
         FROM segments s JOIN media m ON m.id = s.media_id LEFT JOIN speakers sp ON sp.media_id = s.media_id AND \
         sp.label = s.speaker LEFT JOIN voices v ON v.id = sp.voice_id WHERE \
         (s.media_id IN (SELECT media_id FROM kg_evidence WHERE entity_id = ?1 AND idx >= 0) AND EXISTS (SELECT 1 FROM \
          kg_evidence k WHERE k.entity_id = ?1 AND k.media_id = s.media_id AND k.idx BETWEEN s.idx - 2 AND s.idx + 2 \
          AND k.idx >= 0)) \
         OR (s.media_id IN (SELECT media_id FROM speakers WHERE voice_id = ?2) AND sp.voice_id = ?2) \
         ORDER BY m.dated DESC, s.media_id, s.idx LIMIT ?3",
        &[entity.clone(), voice, Py::Int(MOST_LINES.into())],
    )
    .map_err(|e| py_failure(&e))?;
    let mut last = None;
    for r in &rows {
        let id = db::i(db::at(r, "media_id"));
        if id != last {
            last = id;
            out.push(From {
                id: format!("m{}", id.unwrap_or(0)),
                title: called(&text(db::at(r, "title"))),
                text: String::new(),
            });
        }
        if let Some(f) = out.last_mut() {
            let who = text(db::at(r, "who"));
            if !who.is_empty() {
                f.text.push_str(&format!("{who}: "));
            }
            f.text.push_str(&text(db::at(r, "text")));
            f.text.push('\n');
        }
    }
    let documents = db::all(
        &st,
        "SELECT t.resource_id, t.text, COALESCE(NULLIF(r.title, ''), r.name) AS title FROM resource_text t JOIN \
         resources r ON r.id = t.resource_id WHERE t.id IN (SELECT k.text_id FROM kg_resource_evidence k JOIN \
         kg_entities e ON e.key = k.entity_key WHERE e.id = ?) AND r.media_id IS NULL ORDER BY t.resource_id, t.id \
         LIMIT 400",
        &[entity],
    );
    let documents = match documents {
        Ok(rows) => rows,
        Err(e) if e.message.contains("no such table") => Vec::new(),
        Err(e) => return Err(py_failure(&e)),
    };
    for r in &documents {
        let id = format!("x{}", db::i(db::at(r, "resource_id")).unwrap_or(0));
        if out.last().is_none_or(|f| f.id != id) {
            out.push(From {
                id,
                title: called(&text(db::at(r, "title"))),
                text: String::new(),
            });
        }
        if let Some(f) = out.last_mut() {
            f.text.push_str(&text(db::at(r, "text")));
            f.text.push('\n');
        }
    }
    Ok((name, out))
}

/// Each source's share of `room` characters: short ones whole, what they leave shared by the long ones.
pub(crate) fn shares(sizes: &[usize], room: usize) -> Vec<usize> {
    let mut out = vec![0; sizes.len()];
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by_key(|i| sizes[*i]);
    let mut left = room;
    for (done, i) in order.iter().enumerate() {
        let each = left / (sizes.len() - done);
        out[*i] = sizes[*i].min(each);
        left -= out[*i];
    }
    out
}

/// `from`, none of it more than its share of `room` characters. Says which were cut short.
pub(crate) fn within(from: &mut [From], room: usize) -> Vec<bool> {
    let sizes: Vec<usize> = from.iter().map(|f| f.text.chars().count()).collect();
    let mut cut = Vec::new();
    for ((f, size), share) in from.iter_mut().zip(&sizes).zip(shares(&sizes, room)) {
        cut.push(share < *size);
        if share < *size {
            f.text = f.text.chars().take(share).collect();
        }
    }
    cut
}

/// A file's name as a title: without the ending that says what kind of file it is.
pub(crate) fn called(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, end))
            if !stem.trim().is_empty()
                && (2..=5).contains(&end.len())
                && end.chars().all(|c| c.is_ascii_alphanumeric())
                && end.chars().any(|c| c.is_ascii_alphabetic()) =>
        {
            stem.to_string()
        }
        _ => name.to_string(),
    }
}

/// All of it as one text, in pieces of up to `most` characters. A piece starts where a line or a sentence does, and
/// says which file it's from.
pub(crate) fn pieces(from: &[From], most: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut now = String::new();
    let mut size = 0;
    for f in from {
        let head = format!("From “{}”:\n", f.title);
        let long = head.chars().count();
        let least = most.saturating_sub(long).max(200);
        let mut opened = false;
        for bit in bits(&f.text, least) {
            let n = bit.chars().count() + 1;
            let with = if opened { n } else { n + long };
            if size > 0 && size + with > most {
                out.push(std::mem::take(&mut now));
                size = 0;
                opened = false;
            }
            if !opened {
                now.push_str(&head);
                size += long;
                opened = true;
            }
            now.push_str(&bit);
            now.push('\n');
            size += n;
        }
    }
    if size > 0 {
        out.push(now);
    }
    out
}

/// A text's lines, a line longer than `most` in sentences, and a sentence longer than that wherever it has to be.
fn bits(text: &str, most: usize) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        if line.chars().count() <= most {
            out.push(line.to_string());
            continue;
        }
        let mut now = String::new();
        let mut n = 0;
        for word in line.split_inclusive(char::is_whitespace) {
            let w = word.chars().count();
            let ends = now
                .trim_end()
                .ends_with(['.', '!', '?', '。', '۔', '।', '؟']);
            if n > 0 && (n + w > most || (ends && n * 4 > most * 3)) {
                out.push(std::mem::take(&mut now).trim().to_string());
                n = 0;
            }
            if w > most {
                let c: Vec<char> = word.chars().collect();
                out.extend(c.chunks(most).map(|p| p.iter().collect::<String>()));
                continue;
            }
            now.push_str(word);
            n += w;
        }
        if !now.trim().is_empty() {
            out.push(now.trim().to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from(title: &str, text: &str) -> From {
        From {
            id: String::new(),
            title: title.into(),
            text: text.into(),
        }
    }

    #[test]
    fn a_title_has_no_file_ending() {
        assert_eq!(
            called("2023-11-11 Budget review.wav"),
            "2023-11-11 Budget review"
        );
        assert_eq!(called("Notes.md"), "Notes");
        assert_eq!(called("Version 2.0"), "Version 2.0");
        assert_eq!(called("With Dr. Shah"), "With Dr. Shah");
    }

    #[test]
    fn short_files_come_whole_and_long_ones_share() {
        assert_eq!(shares(&[10, 1000, 5000], 1010), [10, 500, 500]);
        assert_eq!(shares(&[10, 20], 1000), [10, 20]);
        assert_eq!(shares(&[], 10), Vec::<usize>::new());
        let mut f = [from("a", "12345"), from("b", "1234567890")];
        assert_eq!(within(&mut f, 11), [false, true]);
        assert_eq!(f[1].text, "123456");
    }

    #[test]
    fn every_word_is_in_some_piece() {
        let long: String = (0..500).map(|i| format!("word{i} goes here. ")).collect();
        let f = [from("First", "one\ntwo"), from("Second", &long)];
        let p = pieces(&f, 1000);
        assert!(p.len() > 5);
        assert!(p.iter().all(|x| x.chars().count() <= 1000));
        assert!(p[0].starts_with("From “First”:\none\ntwo\n"));
        assert!(p[2..].iter().all(|x| x.starts_with("From “Second”:\n")));
        let all = p.join(" ");
        assert!((0..500).all(|i| all.contains(&format!("word{i} goes"))));
        // a text with no spaces in it is cut where it has to be
        let p = pieces(&[from("t", &"字".repeat(2500))], 1000);
        assert_eq!(
            p.iter().map(|x| x.matches('字').count()).sum::<usize>(),
            2500
        );
        assert!(pieces(&[], 100).is_empty());
    }
}
