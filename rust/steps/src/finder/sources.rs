//! What an AI answer over a search is written from: the best files for the words, each with the passage that matters
//! (the lines around what was said, the part of the page, the email's body). Nothing here calls a model.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::api::Api;
use fusion_reads::db;
use fusion_reads::py::{number, str_or_empty};
use fusion_reads::rag_texts::IS_LIST;
use fusion_reads::rules as rl;
use pycompat::Py;
use serde_json::{Value, json};

use super::{Ask, Doc, find, fts_here};
use crate::finder::show;

/// How many lines before the one that matched are read with it.
const BEFORE: i64 = 3;

fn s(t: impl Into<String>) -> Py {
    Py::Str(t.into())
}

/// The best files for a search and what each says, at most `chars` characters in all. A question asked in words finds
/// files with all of them first, then files with any.
pub fn sources(
    api: &Api,
    st: &Arc<Store>,
    a: &Ask,
    limit: usize,
    chars: usize,
) -> Result<Vec<Value>> {
    let mut a = a.clone();
    // a question mark is how it's asked, not a word looked for
    a.q = a.q.trim_end_matches(['?', '؟', '？']).trim().to_string();
    a.page = 1;
    a.per = limit.max(1);
    let mut found = list(&find(api, st, &a)?);
    if found.len() < limit && !a.exact && !rl::has_operators(&a.q) {
        let words: Vec<String> = pycompat::split_words(&a.q)
            .into_iter()
            .map(str::to_string)
            .collect();
        let words = fusion_reads::stopwords::drop_from_query(&words);
        if words.len() > 1 {
            let mut any = a.clone();
            any.q = words.join(" OR ");
            any.meaning = false;
            for r in list(&find(api, st, &any)?) {
                if found.len() < limit && !found.iter().any(|f| f["ref"] == r["ref"]) {
                    found.push(r);
                }
            }
        }
    }
    let each = (chars / found.len().max(1)).clamp(200, 2400);
    let terms = terms(&a.q);
    let mut out = Vec::new();
    for r in found {
        let Some(doc) = r["ref"].as_str().and_then(Doc::parse) else {
            continue;
        };
        let (said, t0, page) = match doc {
            Doc::Recording(id) => recording(st, id, &r, each)?,
            Doc::File(id) => file(st, id, &r, &terms, each)?,
        };
        let shown = snippet(&r);
        let said = if said.is_empty() { shown.clone() } else { said };
        let mut one = json!({
            "ref": r["ref"], "type": r["type"], "title": r["title"], "name": r["name"], "href": r["href"],
            "dated": r["dated"], "duration": r["duration"], "people": r["people"], "image": r["image"],
            "t0": t0, "page": page, "snippet": shown, "text": said,
        });
        for k in ["email", "url", "site"] {
            if !r[k].is_null() && r[k] != "" {
                one[k] = r[k].clone();
            }
        }
        out.push(one);
    }
    Ok(out)
}

fn list(v: &Value) -> Vec<Value> {
    v["results"].as_array().cloned().unwrap_or_default()
}

fn snippet(r: &Value) -> String {
    r["snippets"][0]["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["t"].as_str())
        .collect()
}

/// The words looked for, in small letters and without their operators.
fn terms(q: &str) -> Vec<String> {
    let words: Vec<String> = pycompat::split_words(q)
        .into_iter()
        .map(str::to_string)
        .collect();
    fusion_reads::stopwords::drop_from_query(&words)
        .iter()
        .flat_map(|w| rl::terms(&s(w.clone())).unwrap_or_default())
        .map(|(t, _)| t.to_lowercase())
        .collect()
}

type Passage = (String, Option<f64>, Option<i64>);

/// The lines around the one found, with who says each.
fn recording(st: &Store, id: i64, r: &Value, chars: usize) -> Result<Passage> {
    let first = &r["snippets"][0];
    let at = match (first["line"].as_i64(), r["moment"]["t0"].as_f64()) {
        (Some(line), _) => line,
        (None, Some(t0)) => db::rows(
            st,
            "SELECT idx FROM segments WHERE media_id = ? AND t0 <= ? ORDER BY idx DESC LIMIT 1",
            &[Py::Int(id.into()), Py::Float(t0 + 0.01)],
        )?
        .first()
        .and_then(|r| r.first().and_then(db::i))
        .unwrap_or(0),
        _ => 0,
    };
    let rows = db::all(
        st,
        "SELECT s.idx, s.t0, COALESCE(v.name, s.speaker) AS speaker, s.text FROM segments s LEFT JOIN speakers sp ON \
         sp.media_id = s.media_id AND sp.label = s.speaker LEFT JOIN voices v ON v.id = sp.voice_id \
         WHERE s.media_id = ? AND s.idx >= ? ORDER BY s.idx LIMIT 60",
        &[Py::Int(id.into()), Py::Int((at - BEFORE).max(0).into())],
    )?;
    let mut out = String::new();
    let mut last = String::new();
    let mut t0 = None;
    for row in &rows {
        let text = str_or_empty(db::at(row, "text"));
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        if db::i(db::at(row, "idx")) == Some(at) || t0.is_none() {
            t0 = number(db::at(row, "t0")).or(t0);
        }
        let speaker = str_or_empty(db::at(row, "speaker"));
        let line = if speaker.is_empty() || speaker == last {
            text.to_string()
        } else {
            format!("{speaker}: {text}")
        };
        if !out.is_empty() && out.chars().count() + line.chars().count() > chars {
            break;
        }
        if !out.is_empty() {
            out.push(if speaker == last { ' ' } else { '\n' });
        }
        out.push_str(&line);
        last = speaker;
    }
    Ok((show::first(&out, chars), t0, None))
}

/// The part of a file's text the words are in; with none of them there, where its meaning was found, else its start.
fn file(st: &Store, id: i64, r: &Value, terms: &[String], chars: usize) -> Result<Passage> {
    let rid = Py::Int(id.into());
    let mut rows = Vec::new();
    if !terms.is_empty() && fts_here(st)? {
        rows = db::all(
            st,
            &format!(
                "SELECT t.text, t.t0, t.page, t.kind FROM resource_fts JOIN resource_text t ON t.id = resource_fts.rowid \
                 WHERE resource_fts MATCH ? AND t.resource_id = ? ORDER BY {IS_LIST}, resource_fts.rank LIMIT 1"
            ),
            &[s(rl::search_fts(terms)), rid.clone()],
        )?;
    }
    if rows.is_empty()
        && let Some(page) = r["moment"]["page"].as_i64()
    {
        rows = db::all(
            st,
            &format!(
                "SELECT t.text, t.t0, t.page, t.kind FROM resource_text t WHERE t.resource_id = ? AND t.page = ? \
                 ORDER BY {IS_LIST}, t.id LIMIT 1"
            ),
            &[rid.clone(), Py::Int(page.into())],
        )?;
    }
    if rows.is_empty() {
        rows = db::all(
            st,
            &format!(
                "SELECT t.text, t.t0, t.page, t.kind FROM resource_text t WHERE t.resource_id = ? \
                 ORDER BY {IS_LIST}, length(t.text) > 40 DESC, t.id LIMIT 1"
            ),
            std::slice::from_ref(&rid),
        )?;
    }
    // an email found by its subject alone: what it says is in its body
    if rows
        .first()
        .is_some_and(|r| str_or_empty(db::at(r, "kind")) == "subject")
    {
        let body = db::all(
            st,
            "SELECT t.text, t.t0, t.page, t.kind FROM resource_text t WHERE t.resource_id = ? AND t.kind = 'body' \
             AND trim(t.text) <> '' ORDER BY t.id LIMIT 1",
            &[rid],
        )?;
        if !body.is_empty() {
            rows = body;
        }
    }
    let Some(row) = rows.first() else {
        return Ok((
            r["description"].as_str().unwrap_or_default().to_string(),
            None,
            None,
        ));
    };
    Ok((
        around(&str_or_empty(db::at(row, "text")), terms, chars),
        number(db::at(row, "t0")),
        db::i(db::at(row, "page")),
    ))
}

/// `chars` characters of a text, beginning a little before the first of the words in it.
fn around(text: &str, terms: &[String], chars: usize) -> String {
    let words = pycompat::split_words(text);
    let hit = words
        .iter()
        .position(|w| {
            let w = w.to_lowercase();
            terms.iter().any(|t| w.contains(t.as_str()))
        })
        .unwrap_or(0);
    let mut from = hit;
    let mut before = 0;
    while from > 0 && before < chars / 3 {
        from -= 1;
        before += words[from].chars().count() + 1;
    }
    let cut = show::first(&words[from..].join(" "), chars);
    if from > 0 { format!("…{cut}") } else { cut }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_part_that_matters() {
        let text = format!(
            "{} the rent is 900 a month {}",
            "x ".repeat(400),
            "y ".repeat(400)
        );
        let cut = around(&text, &["rent".into()], 120);
        assert!(cut.contains("the rent is 900 a month"), "{cut}");
        assert!(cut.chars().count() <= 122, "{}", cut.chars().count());
        assert_eq!(around("short text", &[], 100), "short text");
    }
}
