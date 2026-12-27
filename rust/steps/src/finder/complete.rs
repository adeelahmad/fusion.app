//! Suggestions while a search is typed (ADR-141): an operator's values (`person:al`), the owner's recent searches,
//! people, collections, titles and operators. All from the catalogue: nothing typed leaves this computer.

use std::collections::HashSet;

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::catalog::like_pattern;
use fusion_reads::py::s;
use fusion_reads::{db, rules as rl};
use pycompat::Py;
use serde_json::{Value, json};

use super::{files, language};

fn names(st: &Store, sql: &str, like: &str, limit: usize) -> Result<Vec<String>> {
    Ok(
        db::rows(st, sql, &[s(like), Py::Int((limit as i64).into())])?
            .into_iter()
            .filter_map(|r| r.into_iter().next())
            .filter(|v| v.truthy())
            .map(|v| v.to_str())
            .collect(),
    )
}

const PEOPLE: &str = "SELECT v.name FROM voices v WHERE COALESCE(v.auto, 0) = 0 AND v.name LIKE ?1 ESCAPE '\\' \
     ORDER BY (SELECT COUNT(*) FROM speakers sp WHERE sp.voice_id = v.id) DESC, v.name LIMIT ?2";
const COLLECTIONS: &str = "SELECT name FROM collections WHERE name LIKE ?1 ESCAPE '\\' ORDER BY updated DESC, name LIMIT ?2";
const TAGS: &str = "SELECT x.value FROM resource_facts f, json_each(CASE WHEN json_valid(f.data) THEN f.data ELSE '{}' \
     END, '$.tags') x WHERE f.source = 'user' AND f.producer = 'user' AND x.type = 'text' AND x.value LIKE ?1 ESCAPE \
     '\\' GROUP BY lower(x.value) ORDER BY COUNT(*) DESC, x.value LIMIT ?2";
const FORMATS: &str = "SELECT lower(ltrim(ext, '.')) AS e FROM (SELECT ext FROM media UNION ALL SELECT ext FROM \
     resources WHERE media_id IS NULL) WHERE ext != '' AND ltrim(ext, '.') LIKE ?1 ESCAPE '\\' GROUP BY e \
     ORDER BY COUNT(*) DESC, e LIMIT ?2";
const LANGUAGES: &str = "SELECT language FROM (SELECT language FROM results UNION ALL SELECT language FROM resources \
     WHERE media_id IS NULL) WHERE language != '' AND language LIKE ?1 ESCAPE '\\' GROUP BY language \
     ORDER BY COUNT(*) DESC, language LIMIT ?2";
const FOLDERS: &str = "SELECT dir FROM media WHERE dir LIKE ?1 ESCAPE '\\' GROUP BY dir ORDER BY COUNT(*) DESC LIMIT ?2";

/// The values an operator can take, that start with (or have) what's typed.
fn values(st: &Store, operator: &str, typed: &str, limit: usize) -> Result<Vec<String>> {
    let fixed = |list: &[&str]| -> Vec<String> {
        list.iter()
            .filter(|v| v.starts_with(&typed.to_lowercase()))
            .map(|v| (*v).to_string())
            .collect()
    };
    let like = like_pattern(typed);
    Ok(match operator {
        "person" | "speaker" | "voice" => names(st, PEOPLE, &like, limit)?,
        "in" | "collection" => names(st, COLLECTIONS, &like, limit)?,
        "tag" => names(st, TAGS, &like, limit)?,
        "filetype" | "ext" | "format" => names(st, FORMATS, &like[1..], limit)?,
        "lang" | "language" => names(st, LANGUAGES, &like[1..], limit)?,
        "folder" => names(st, FOLDERS, &like, limit)?
            .into_iter()
            .map(|d| d.rsplit(['/', '\\']).next().unwrap_or(&d).to_string())
            .filter(|d| !d.is_empty())
            .collect(),
        "type" => fixed(&["recording", "video", "picture", "document", "page", "email"]),
        "is" => fixed(&["edited", "partial", "translated"]),
        _ => Vec::new(),
    })
}

/// `GET /api/search/complete`: `{suggestions: [{kind, text, q, about?}]}`, `q` being the whole search with it taken.
pub fn suggest(st: &Store, q: &str, limit: usize) -> Result<Value> {
    fusion_resources::schema::ensure(st)?;
    let mut out: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut add = |out: &mut Vec<Value>, kind: &str, text: &str, q: String, about: &str| {
        if out.len() < limit && seen.insert(q.trim().to_lowercase()) {
            out.push(json!({"kind": kind, "text": text, "q": q, "about": about}));
        }
    };
    // the piece being typed is the last one, unless a space ended it
    let pieces = rl::typed(q);
    let typing = (!q.ends_with(char::is_whitespace))
        .then(|| pieces.last())
        .flatten();
    let before = typing.map_or(q, |t| q.strip_suffix(t.text.as_str()).unwrap_or(q));
    let quoted = |v: &str| {
        if v.contains(char::is_whitespace) {
            format!("\"{v}\"")
        } else {
            v.to_string()
        }
    };
    if let Some(t) = typing {
        let bare = t.text.trim_start_matches(['-', '+']);
        let sign = &t.text[..t.text.len() - bare.len()];
        if let Some((name, value)) = bare.split_once(':') {
            for v in values(st, &name.to_lowercase(), value.trim_matches('"'), limit)? {
                add(
                    &mut out,
                    "value",
                    &format!("{name}:{v}"),
                    format!("{before}{sign}{name}:{} ", quoted(&v)),
                    "",
                );
            }
            if !out.is_empty() {
                return Ok(json!({"q": q, "suggestions": out}));
            }
        } else if bare.chars().count() > 1 {
            for (name, about) in language::starting(bare) {
                add(
                    &mut out,
                    "operator",
                    name,
                    format!("{before}{sign}{name}"),
                    about,
                );
            }
        }
    }
    let typed = q.trim();
    let recent = db::rows(
        st,
        "SELECT json_extract(detail, '$.q') AS q FROM activity WHERE action = 'search' AND json_valid(detail) AND \
         q LIKE ? ESCAPE '\\' GROUP BY lower(q) ORDER BY MAX(at) DESC LIMIT 6",
        &[s(&like_pattern(typed)[1..])],
    )?;
    for r in recent {
        let v = r.first().map(Py::to_str).unwrap_or_default();
        if v != typed && !v.is_empty() {
            add(&mut out, "recent", &v, v.clone(), "");
        }
    }
    if typed.chars().count() < 2 {
        return Ok(json!({"q": q, "suggestions": out}));
    }
    let like = like_pattern(typed);
    for v in names(st, PEOPLE, &like, 3)? {
        add(&mut out, "person", &v, format!("person:{}", quoted(&v)), "");
    }
    for v in names(st, COLLECTIONS, &like, 2)? {
        add(&mut out, "collection", &v, format!("in:{}", quoted(&v)), "");
    }
    if files::tables(st)?.contains("resources") {
        for v in names(
            st,
            "SELECT title FROM (SELECT title, dated FROM media UNION ALL SELECT title, dated FROM resources WHERE \
             media_id IS NULL AND state = 'ok') WHERE title LIKE ?1 ESCAPE '\\' GROUP BY title ORDER BY MAX(dated) DESC \
             LIMIT ?2",
            &like,
            4,
        )? {
            add(&mut out, "title", &v, v.replace('"', ""), "");
        }
    }
    Ok(json!({"q": q, "suggestions": out}))
}
