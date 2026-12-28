//! What a topic's prompts and answers are grounded in: passages of the owner's own archive.
//!
//! - A graph thing (`e<id>`): the lines its evidence points at (a line either side), in the order the graph found
//!   them.
//! - A graph group (`g<id>`): its things' evidence the same way.
//! - Anything else (an ontology topic, words the owner typed), and to top up: full-text search over the transcripts
//!   (`segments_fts`) and over the text found in files (`resource_fts`: documents, email, OCR), on the topic's name.
//!
//! A passage is `{n, ref, resource, text}`: `ref` is `m<recording>:<first>-<last>` (lines) or `x<resource>:<text
//! id>`; `resource` the resource it belongs to (None for a recording catalogued before resources).

use std::collections::HashSet;

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::Py;
use serde_json::{Value, json};

use crate::store::{Obj, objs};

/// The most characters a passage keeps.
pub const MOST_CHARS: usize = 1500;

fn i(v: i64) -> Py {
    Py::Int(v.into())
}

fn has_table(st: &Store, name: &str) -> Result<bool> {
    st.with(|db| {
        Ok(db
            .first(
                "SELECT 1 FROM sqlite_master WHERE name = ?",
                &[Py::Str(name.into())],
            )?
            .is_some())
    })
}

fn q(st: &Store, sql: &str, args: &[Py]) -> Result<Vec<Obj>> {
    st.with(|db| objs(db, sql, args))
}

fn int(o: &Obj, k: &str) -> Option<i64> {
    o.get(k).and_then(Value::as_i64)
}

fn text(o: &Obj, k: &str) -> String {
    o.get(k)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn cut(s: &str) -> String {
    if s.chars().count() <= MOST_CHARS {
        return s.to_string();
    }
    let mut t: String = s.chars().take(MOST_CHARS).collect();
    t.push('…');
    t
}

struct Found {
    out: Vec<Value>,
    seen: HashSet<String>,
    k: usize,
}

impl Found {
    fn full(&self) -> bool {
        self.out.len() >= self.k
    }

    fn push(&mut self, r: String, resource: Option<i64>, body: &str) {
        if self.full() || body.trim().is_empty() || !self.seen.insert(r.clone()) {
            return;
        }
        self.out.push(json!({"n": self.out.len() + 1, "ref": r, "resource": resource, "text": cut(body.trim())}));
    }
}

fn resource_of_media(st: &Store, media: i64) -> Result<Option<i64>> {
    if !has_table(st, "resources")? {
        return Ok(None);
    }
    Ok(q(
        st,
        "SELECT id FROM resources WHERE media_id = ?",
        &[i(media)],
    )?
    .first()
    .and_then(|o| int(o, "id")))
}

/// A recording's lines `first..=last` as `Speaker: text` lines.
fn lines(st: &Store, media: i64, first: i64, last: i64) -> Result<(i64, i64, String)> {
    let rows = q(
        st,
        "SELECT idx, speaker, text FROM segments WHERE media_id = ? AND idx BETWEEN ? AND ? ORDER BY idx",
        &[i(media), i(first), i(last)],
    )?;
    let lo = rows.first().and_then(|r| int(r, "idx")).unwrap_or(first);
    let hi = rows.last().and_then(|r| int(r, "idx")).unwrap_or(last);
    let body = rows
        .iter()
        .map(|r| {
            let who = text(r, "speaker");
            let said = text(r, "text");
            if who.is_empty() {
                said
            } else {
                format!("{who}: {said}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    Ok((lo, hi, body))
}

/// Where a passage of a recording is: the recording, its first and last lines, their start and end times.
pub type Span = (i64, i64, i64, Option<f64>, Option<f64>);

/// Where a passage's ref `m<recording>:<first>-<last>` is; None for a file's text.
pub fn span(st: &Store, r: &str) -> Result<Option<Span>> {
    let Some((m, ls)) = r.strip_prefix('m').and_then(|x| x.split_once(':')) else {
        return Ok(None);
    };
    let Some((lo, hi)) = ls.split_once('-') else {
        return Ok(None);
    };
    let (Ok(m), Ok(lo), Ok(hi)) = (m.parse::<i64>(), lo.parse::<i64>(), hi.parse::<i64>()) else {
        return Ok(None);
    };
    let rows = q(
        st,
        "SELECT MIN(t0) AS t0, MAX(t1) AS t1 FROM segments WHERE media_id = ? AND idx BETWEEN ? AND ?",
        &[i(m), i(lo), i(hi)],
    )?;
    let t = |k: &str| rows.first().and_then(|o| o.get(k)).and_then(Value::as_f64);
    Ok(Some((m, lo, hi, t("t0"), t("t1"))))
}

fn from_evidence(st: &Store, entities: &[i64], f: &mut Found) -> Result<()> {
    if entities.is_empty() || !has_table(st, "kg_evidence")? {
        return Ok(());
    }
    let marks = vec!["?"; entities.len()].join(", ");
    let args: Vec<Py> = entities.iter().map(|e| i(*e)).collect();
    for ev in q(
        st,
        &format!(
            "SELECT media_id, idx, a, b, quote FROM kg_evidence WHERE entity_id IN ({marks}) ORDER BY id LIMIT 200"
        ),
        &args,
    )? {
        if f.full() {
            break;
        }
        let Some(media) = int(&ev, "media_id") else {
            continue;
        };
        // idx is the line; a and b are character offsets inside it (they once were taken for lines, so a
        // passage held only the thing's name). A thing from a file's metadata (idx -1) has no line: no passage.
        let Some(idx) = int(&ev, "idx").filter(|x| *x >= 0) else {
            continue;
        };
        let (lo, hi, mut body) = lines(st, media, (idx - 1).max(0), idx + 1)?;
        if body.trim().is_empty() {
            body = text(&ev, "quote");
        }
        // a bare name is no passage: nothing to ground a model in
        if body.split_whitespace().count() < 4 {
            continue;
        }
        let res = resource_of_media(st, media)?;
        f.push(format!("m{media}:{lo}-{hi}"), res, &body);
    }
    Ok(())
}

/// The words of a topic's name worth searching for, as an FTS5 query (`"a" OR "b"`); None when there are none.
pub fn fts_query(topic: &str) -> Option<String> {
    let name = topic.split([':', '(']).next().unwrap_or(topic);
    let words: Vec<String> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3)
        .take(8)
        .map(|w| format!("\"{}\"", w.to_lowercase()))
        .collect();
    (!words.is_empty()).then(|| words.join(" OR "))
}

fn from_search(st: &Store, topic: &str, f: &mut Found) -> Result<()> {
    let Some(query) = fts_query(topic) else {
        return Ok(());
    };
    if has_table(st, "segments_fts")? {
        let hits = q(
            st,
            "SELECT s.media_id, s.idx FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid \
             WHERE segments_fts MATCH ? ORDER BY rank LIMIT 40",
            &[Py::Str(query.clone())],
        )
        .unwrap_or_default();
        for h in hits {
            if f.full() {
                break;
            }
            let (Some(media), Some(idx)) = (int(&h, "media_id"), int(&h, "idx")) else {
                continue;
            };
            // one passage for nearby hits of a recording
            if f.seen.iter().any(|r| near(r, media, idx)) {
                continue;
            }
            let (lo, hi, body) = lines(st, media, (idx - 2).max(0), idx + 2)?;
            let res = resource_of_media(st, media)?;
            f.push(format!("m{media}:{lo}-{hi}"), res, &body);
        }
    }
    if !f.full() && has_table(st, "resource_fts")? {
        let hits = q(
            st,
            &format!(
                "SELECT t.id, t.resource_id, t.text FROM resource_fts JOIN resource_text t ON t.id = resource_fts.rowid \
                 WHERE resource_fts MATCH ? AND NOT {} ORDER BY rank LIMIT 20",
                fusion_reads::rag_texts::IS_LIST
            ),
            &[Py::Str(query)],
        )
        .unwrap_or_default();
        for h in hits {
            let (Some(id), Some(res)) = (int(&h, "id"), int(&h, "resource_id")) else {
                continue;
            };
            f.push(format!("x{res}:{id}"), Some(res), &text(&h, "text"));
        }
    }
    Ok(())
}

/// Whether a passage ref `m<media>:<lo>-<hi>` is within two lines of `idx` in `media`.
fn near(r: &str, media: i64, idx: i64) -> bool {
    let Some(rest) = r.strip_prefix('m') else {
        return false;
    };
    let Some((m, span)) = rest.split_once(':') else {
        return false;
    };
    let Some((lo, hi)) = span.split_once('-') else {
        return false;
    };
    match (m.parse::<i64>(), lo.parse::<i64>(), hi.parse::<i64>()) {
        (Ok(m), Ok(lo), Ok(hi)) => m == media && idx >= lo - 2 && idx <= hi + 2,
        _ => false,
    }
}

/// Up to `k` passages for a topic (its key and its text as shown), numbered from 1.
pub fn for_topic(st: &Store, topic_ref: &str, topic: &str, k: usize) -> Result<Vec<Value>> {
    let mut f = Found {
        out: Vec::new(),
        seen: HashSet::new(),
        k: k.max(1),
    };
    if let Some(id) = topic_ref
        .strip_prefix('e')
        .and_then(|x| x.parse::<i64>().ok())
    {
        from_evidence(st, &[id], &mut f)?;
    } else if let Some(id) = topic_ref
        .strip_prefix('g')
        .and_then(|x| x.parse::<i64>().ok())
        && has_table(st, "kg_group_members")?
    {
        let ents: Vec<i64> = q(
            st,
            "SELECT node FROM kg_group_members WHERE group_id = ?",
            &[i(id)],
        )?
        .iter()
        .filter_map(|o| {
            let n = text(o, "node");
            n.strip_prefix('e')
                .or_else(|| n.strip_prefix("entity:"))
                .and_then(|x| x.parse::<i64>().ok())
        })
        .take(50)
        .collect();
        from_evidence(st, &ents, &mut f)?;
    }
    if !f.full() {
        from_search(st, topic, &mut f)?;
    }
    Ok(f.out)
}

/// Passages written out for a model: `[n] text` blocks.
pub fn numbered(passages: &[Value]) -> String {
    passages
        .iter()
        .map(|p| {
            format!(
                "[{}] {}",
                p["n"].as_i64().unwrap_or(0),
                p["text"].as_str().unwrap_or("")
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}
