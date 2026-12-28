//! What a page of results shows of each file (ADR-141): its title, where it is, who is in it, a picture of it, and the
//! passages that matched, their words marked. Marks are pieces of text (`{t, hit}`), never HTML.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::catalog::{self, HIT_CLOSE, HIT_OPEN, Query};
use fusion_reads::py::{get_or_none, number, s, str_or_empty};
use fusion_reads::rag_texts::IS_LIST;
use fusion_reads::{db, rules as rl};
use pycompat::{Dict, Py};
use serde_json::{Value, json};

use super::{Ask, Doc, Moment, files, language};

/// How many passages of one file are shown.
const PASSAGES: usize = 3;
/// A passage found by meaning, cut to this many characters.
const PASSAGE_CHARS: usize = 280;

/// The answer to a search for nothing.
pub fn nothing(a: &Ask) -> Result<Value> {
    Ok(json!({
        "q": a.q, "tab": a.tab,
        "tabs": language::TABS.iter().map(|(id, label)| json!({"id": id, "label": label, "count": 0})).collect::<Vec<_>>(),
        "total": 0, "page": 1, "per": a.per, "more": false, "sort": "newest", "results": [], "people": [], "things": [],
        "chips": [], "words": [], "dropped": [], "variants": [], "warning": "",
        "meaning": {"state": "not_asked", "problem": ""},
    }))
}

/// A marked text in pieces: `a [b] c` as `a `, `b` (a hit), ` c`.
fn pieces(text: &str, open: &str, close: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let mut put = |t: &str, hit: bool| {
        if !t.is_empty() {
            out.push(json!({"t": t, "hit": hit}));
        }
    };
    let mut rest = text;
    while let Some((before, after)) = rest.split_once(open) {
        put(before, false);
        let (hit, after) = after.split_once(close).unwrap_or((after, ""));
        put(hit, true);
        rest = after;
    }
    put(rest, false);
    out
}

/// The same from the HTML the recordings' search writes.
fn from_html(html: &str) -> Vec<Value> {
    let mut out = pieces(html, "<mark>", "</mark>");
    for p in &mut out {
        if let Some(t) = p["t"].as_str() {
            let plain = t
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&#x27;", "'")
                .replace("&#39;", "'")
                .replace("&amp;", "&");
            p["t"] = json!(plain);
        }
    }
    out
}

fn cut(text: &str) -> String {
    first(&pycompat::split_words(text).join(" "), PASSAGE_CHARS)
}

/// A text's first `chars` characters, ending at a whole word.
pub fn first(text: &str, chars: usize) -> String {
    if text.chars().count() <= chars {
        return text.to_string();
    }
    let short: String = text.chars().take(chars).collect();
    let end = short.rfind(' ').unwrap_or(short.len());
    format!("{}…", &short[..end])
}

fn text(r: &Dict, k: &str) -> String {
    str_or_empty(db::at(r, k))
}

pub fn type_of(kind: &str) -> &'static str {
    match kind {
        "audio" => "recording",
        "video" => "video",
        "image" | "sequence" => "picture",
        "webpage" => "page",
        "email" | "mailbox" => "email",
        _ => "document",
    }
}

/// A web address's site, without `www.`.
fn site(url: &str) -> Option<String> {
    let host = url
        .split_once("://")?
        .1
        .split(['/', '?', '#'])
        .next()?
        .rsplit('@')
        .next()?;
    let host = host.strip_prefix("www.").unwrap_or(host);
    (!host.is_empty()).then(|| host.to_lowercase())
}

fn ids_of(page: &[Doc], recordings: bool) -> Vec<i64> {
    page.iter()
        .filter(|d| matches!(d, Doc::Recording(_)) == recordings)
        .map(|d| d.id())
        .collect()
}

/// A page's files, in its order.
pub fn results(
    st: &Arc<Store>,
    looked: Option<&mut Query>,
    words: &[String],
    page: &[Doc],
    moments: &HashMap<Doc, Moment>,
    by_words: &HashSet<Doc>,
    variants: &mut Vec<String>,
) -> Result<Vec<Value>> {
    let mut cards: HashMap<Doc, Value> = HashMap::new();
    recordings(st, looked, &ids_of(page, true), &mut cards, variants)?;
    others(st, &ids_of(page, false), &mut cards)?;
    // each file as a resource: what hangs off that (text read in it, faces, a picture) is asked for once for them all
    let mut resources: HashMap<i64, Doc> = ids_of(page, false)
        .into_iter()
        .map(|i| (i, Doc::File(i)))
        .collect();
    for r in db::rows(
        st,
        "SELECT id, media_id FROM resources WHERE media_id IN (SELECT value FROM json_each(?))",
        &[s(db::ids_json(&ids_of(page, true)))],
    )? {
        if let (Some(id), Some(m)) = (r.first().and_then(db::i), r.get(1).and_then(db::i)) {
            resources.insert(id, Doc::Recording(m));
        }
    }
    let of = |r: &Dict| db::i(db::at(r, "rid")).and_then(|i| Some((i, *resources.get(&i)?)));
    let mut ids: Vec<i64> = resources.keys().copied().collect();
    ids.sort_unstable();
    let ids = s(db::ids_json(&ids));
    passages(st, words, &ids, &of, &mut cards)?;
    faces(st, &ids, &of, &mut cards)?;
    images(st, &ids, &of, moments, &mut cards)?;
    labels(st, &ids, &of, &mut cards)?;
    let mut out = Vec::new();
    for d in page {
        let Some(mut card) = cards.remove(d) else {
            continue;
        };
        if let Doc::File(i) = d {
            card["resource"] = json!(format!("x{i}"));
        } else if let Some((i, _)) = resources.iter().find(|(_, x)| *x == d) {
            card["resource"] = json!(format!("x{i}"));
        }
        let mut by = Vec::new();
        if by_words.contains(d) {
            by.push("words");
        }
        if let Some(m) = moments.get(d) {
            by.push("meaning");
            card["moment"] = json!({"t0": m.t0, "page": m.page});
            let shown = card["snippets"].as_array_mut();
            if let Some(shown) = shown
                && shown.is_empty()
                && !m.text.trim().is_empty()
            {
                shown.push(json!({
                    "parts": [{"t": cut(&m.text), "hit": false}], "t0": m.t0, "page": m.page, "source": "meaning",
                }));
            }
        }
        card["by"] = json!(by);
        out.push(card);
    }
    Ok(out)
}

fn recordings(
    st: &Arc<Store>,
    looked: Option<&mut Query>,
    ids: &[i64],
    cards: &mut HashMap<Doc, Value>,
    variants: &mut Vec<String>,
) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    // the same words, asked of this page's recordings alone: their lines, marked
    let mut q = match looked {
        Some(q) => q.clone(),
        None => Query::new("", catalog::Ask::default()),
    };
    q.rule = None;
    q.boolean = true;
    q.path_like = String::new();
    q.media_ids = Some(ids.to_vec());
    q.page = 1;
    q.per_page = 200;
    let found = catalog::search(st, &mut q, false, PASSAGES)?;
    if let Py::List(v) = get_or_none(&found, "variants") {
        variants.extend(v.iter().map(Py::to_str));
    }
    let Py::List(rows) = get_or_none(&found, "results") else {
        return Ok(());
    };
    for r in rows {
        let g = |k: &str| get_or_none(r, k);
        let Some(id) = db::i(g("id")) else {
            continue;
        };
        let list = |k: &str| match g(k) {
            Py::List(l) => l.clone(),
            _ => Vec::new(),
        };
        let mut snippets: Vec<Value> = list("snippets")
            .iter()
            .map(|x| {
                json!({
                    "parts": from_html(&str_or_empty(get_or_none(x, "html"))),
                    "t0": number(get_or_none(x, "t0")), "line": db::i(get_or_none(x, "idx")),
                    "speaker": str_or_empty(get_or_none(x, "speaker")), "source": "said",
                })
            })
            .collect();
        for x in list("elsewhere") {
            if snippets.len() < PASSAGES {
                snippets.push(json!({
                    "parts": from_html(&str_or_empty(get_or_none(&x, "html"))),
                    "label": str_or_empty(get_or_none(&x, "label")), "source": str_or_empty(get_or_none(&x, "kind")),
                }));
            }
        }
        let name = str_or_empty(g("name"));
        let title = str_or_empty(g("title"));
        cards.insert(
            Doc::Recording(id),
            json!({
                "ref": format!("m{id}"),
                "type": if g("has_video").truthy() { "video" } else { "recording" },
                "title": if title.is_empty() { &name } else { &title }, "name": name,
                "path": str_or_empty(g("path")), "href": format!("/file/{id}"),
                "dated": number(g("dated")), "duration": number(g("duration")), "size": db::i(g("size")),
                "language": str_or_empty(g("language")), "status": str_or_empty(g("kind")),
                "people": list("voices").iter().map(|v| json!({"name": v.to_str(), "how": "voice"})).collect::<Vec<_>>(),
                "snippets": snippets, "labels": [], "image": Value::Null,
            }),
        );
    }
    Ok(())
}

fn others(st: &Store, ids: &[i64], cards: &mut HashMap<Doc, Value>) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    for r in db::all(
        st,
        "SELECT r.id, r.kind, r.name, r.title, r.description, r.author, r.path, r.url, r.dated, r.duration, r.size, \
         r.pages, r.items, r.language, r.width, r.height, r.parent_id, r.first_seen, \
         (SELECT json_extract(f.data, '$.email') FROM resource_facts f WHERE f.resource_id = r.id AND r.kind = 'email' \
          AND json_valid(f.data) AND json_extract(f.data, '$.email') IS NOT NULL LIMIT 1) AS email \
         FROM resources r WHERE r.id IN (SELECT value FROM json_each(?))",
        &[s(db::ids_json(ids))],
    )? {
        let Some(id) = db::i(db::at(&r, "id")) else {
            continue;
        };
        let kind = text(&r, "kind");
        let (name, title, url) = (text(&r, "name"), text(&r, "title"), text(&r, "url"));
        let email: Value = serde_json::from_str(&text(&r, "email")).unwrap_or(Value::Null);
        let mut card = json!({
            "ref": format!("x{id}"), "type": type_of(&kind), "kind": kind,
            "title": if title.is_empty() { &name } else { &title }, "name": name,
            "description": cut(&text(&r, "description")), "author": text(&r, "author"),
            "path": text(&r, "path"), "url": url, "site": site(&url), "href": format!("/resource/x{id}"),
            "dated": number(db::at(&r, "dated")), "added": number(db::at(&r, "first_seen")),
            "duration": number(db::at(&r, "duration")),
            "size": db::i(db::at(&r, "size")), "pages": db::i(db::at(&r, "pages")),
            "width": db::i(db::at(&r, "width")), "height": db::i(db::at(&r, "height")),
            "language": text(&r, "language"), "people": [], "snippets": [], "labels": [],
            "image": (kind == "image").then(|| format!("/api/resources/x{id}/file")),
        });
        if email.is_object() {
            card["email"] = json!({
                "from": email["from"], "to": email["to"], "subject": email["subject"],
                "attachments": email["attachments"].as_array().map_or(0, Vec::len),
            });
        }
        cards.insert(Doc::File(id), card);
    }
    Ok(())
}

/// The passages of text read in these files (pages, an email's body, signs in a video) with the words in them.
fn passages(
    st: &Store,
    words: &[String],
    ids: &Py,
    of: &dyn Fn(&Dict) -> Option<(i64, Doc)>,
    cards: &mut HashMap<Doc, Value>,
) -> Result<()> {
    if words.is_empty() {
        return Ok(());
    }
    let rows = if super::fts_here(st)? {
        db::all(
            st,
            &format!(
                "SELECT t.resource_id AS rid, t.kind, t.page, t.t0, \
                 snippet(resource_fts, 0, '{HIT_OPEN}', '{HIT_CLOSE}', '…', 28) AS snip, resource_fts.rank AS score \
                 FROM resource_fts JOIN resource_text t ON t.id = resource_fts.rowid WHERE resource_fts MATCH ? AND \
                 t.resource_id IN (SELECT value FROM json_each(?)) ORDER BY {IS_LIST}, score LIMIT 1000"
            ),
            &[s(rl::search_fts(words)), ids.clone()],
        )?
    } else {
        db::all(
            st,
            "SELECT t.resource_id AS rid, t.kind, t.page, t.t0, substr(t.text, 1, 280) AS snip FROM resource_text t \
             WHERE t.text LIKE ? ESCAPE '\\' AND t.resource_id IN (SELECT value FROM json_each(?)) LIMIT 1000",
            &[
                s(catalog::like_pattern(words[0].trim_matches('"'))),
                ids.clone(),
            ],
        )?
    };
    for r in rows {
        let Some(shown) = of(&r)
            .and_then(|(_, d)| cards.get_mut(&d))
            .and_then(|c| c["snippets"].as_array_mut())
        else {
            continue;
        };
        if shown.len() < PASSAGES {
            let snip = text(&r, "snip").replace(['\n', '\r', '\t'], " ");
            shown.push(json!({
                "parts": pieces(&snip, HIT_OPEN, HIT_CLOSE), "t0": number(db::at(&r, "t0")),
                "page": db::i(db::at(&r, "page")), "source": text(&r, "kind"),
            }));
        }
    }
    Ok(())
}

/// Who is seen, tagged or meant in these files, beside who speaks.
fn faces(
    st: &Store,
    ids: &Py,
    of: &dyn Fn(&Dict) -> Option<(i64, Doc)>,
    cards: &mut HashMap<Doc, Value>,
) -> Result<()> {
    let people = files::people_sql(&files::tables(st)?);
    if people.is_empty() {
        return Ok(());
    }
    for r in db::all(
        st,
        &format!(
            "SELECT DISTINCT w.rid, v.name FROM ({people}) w JOIN voices v ON v.id = w.vid WHERE w.rid IN (SELECT value \
             FROM json_each(?)) ORDER BY v.name"
        ),
        std::slice::from_ref(ids),
    )? {
        let name = text(&r, "name");
        if let Some(l) = of(&r)
            .and_then(|(_, d)| cards.get_mut(&d))
            .and_then(|c| c["people"].as_array_mut())
            && !l.iter().any(|p| p["name"] == json!(name))
        {
            l.push(json!({"name": name, "how": "seen"}));
        }
    }
    Ok(())
}

/// A picture of each file that has one kept: the moment found, else its thumbnail, a keyframe or its first page.
fn images(
    st: &Store,
    ids: &Py,
    of: &dyn Fn(&Dict) -> Option<(i64, Doc)>,
    moments: &HashMap<Doc, Moment>,
    cards: &mut HashMap<Doc, Value>,
) -> Result<()> {
    for r in db::all(
        st,
        "SELECT resource_id AS rid, id, kind, key FROM derivatives WHERE resource_id IN (SELECT value FROM json_each(?)) \
         AND kind IN ('thumb', 'keyframe', 'page_image') AND file IS NOT NULL ORDER BY resource_id, \
         CASE kind WHEN 'thumb' THEN 0 WHEN 'page_image' THEN 1 ELSE 2 END, t0, page, id",
        std::slice::from_ref(ids),
    )? {
        let (Some((rid, d)), Some(did)) = (of(&r), db::i(db::at(&r, "id"))) else {
            continue;
        };
        let Some(card) = cards.get_mut(&d) else {
            continue;
        };
        let found = moments
            .get(&d)
            .is_some_and(|m| !m.key.is_empty() && m.key == text(&r, "key"));
        if card["image"].is_null() || found {
            card["image"] = json!(format!("/api/resources/x{rid}/derivatives/{did}/file"));
        }
    }
    Ok(())
}

/// Where the owner put these files: their homes, collections and tags.
fn labels(
    st: &Store,
    ids: &Py,
    of: &dyn Fn(&Dict) -> Option<(i64, Doc)>,
    cards: &mut HashMap<Doc, Value>,
) -> Result<()> {
    const WITHIN: &str = "IN (SELECT value FROM json_each(?1))";
    let mut parts = vec![format!(
        "SELECT f.resource_id AS rid, 2 AS o, 'tag' AS kind, x.value AS name, NULL AS id FROM resource_facts f, \
         json_each(CASE WHEN json_valid(f.data) THEN f.data ELSE '{{}}' END, '$.tags') x \
         WHERE f.source = 'user' AND f.producer = 'user' AND x.type = 'text' AND f.resource_id {WITHIN}"
    )];
    parts.push(format!(
        "SELECT r.id, 1, 'collection', c.name, c.id FROM resources r JOIN collection_members m ON m.media_id = r.media_id \
         JOIN collections c ON c.id = m.collection_id WHERE r.id {WITHIN}"
    ));
    let here = files::tables(st)?;
    if here.contains("collection_resources") {
        parts.push(format!(
            "SELECT m.resource_id, 1, 'collection', c.name, c.id FROM collection_resources m \
             JOIN collections c ON c.id = m.collection_id WHERE m.how <> 'excluded' AND m.resource_id {WITHIN}"
        ));
    }
    if here.contains("filings") {
        parts.push(format!(
            "SELECT r.id, 0, 'home', h.name, h.id FROM resources r JOIN filings g ON g.confirmed = 1 AND (g.target = 'x' || r.id \
             OR (r.media_id IS NOT NULL AND g.target = 'm' || r.media_id)) JOIN homes h ON h.id = g.home_id WHERE r.id {WITHIN}"
        ));
    }
    for r in db::all(
        st,
        &format!("{} ORDER BY 1, 2, 4", parts.join(" UNION ")),
        std::slice::from_ref(ids),
    )? {
        let (kind, name, id) = (text(&r, "kind"), text(&r, "name"), db::i(db::at(&r, "id")));
        let href = match (kind.as_str(), id) {
            ("home", Some(i)) => format!("/homes/{i}"),
            ("collection", Some(i)) => format!("/collections/{i}"),
            _ => format!("/tags/{}", percent(&name)),
        };
        if let Some(l) = of(&r)
            .and_then(|(_, d)| cards.get_mut(&d))
            .and_then(|c| c["labels"].as_array_mut())
        {
            l.push(json!({"kind": kind, "name": name, "href": href}));
        }
    }
    Ok(())
}

/// The people a search names: their whole name is in it, or everything typed is in their name.
pub fn people(st: &Store, a: &Ask, terms: &[String]) -> Result<Vec<Value>> {
    let mut wanted: Vec<String> = terms.to_vec();
    if wanted.is_empty() && !a.tools.person.is_empty() {
        wanted = pycompat::split_words(&a.tools.person.to_lowercase())
            .into_iter()
            .map(str::to_string)
            .collect();
    }
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let seen = files::people_sql(&files::tables(st)?);
    let seen = if seen.is_empty() {
        "0".to_string()
    } else {
        format!("(SELECT COUNT(DISTINCT w.rid) FROM ({seen}) w WHERE w.vid = v.id)")
    };
    let mut out: Vec<(usize, i64, Value)> = Vec::new();
    for r in db::all(
        st,
        "SELECT v.id, v.name FROM voices v WHERE COALESCE(v.auto, 0) = 0",
        &[],
    )? {
        let name = text(&r, "name");
        let low = name.to_lowercase();
        let parts = pycompat::split_words(&low);
        let typed = |p: &&str| wanted.iter().any(|w| w == p);
        let named = !parts.is_empty() && parts.iter().all(&typed);
        let within = wanted
            .iter()
            .all(|w| w.split(' ').all(|w| parts.iter().any(|p| p.starts_with(w))));
        if !named && !within {
            continue;
        }
        let id = db::at(&r, "id").clone();
        let n = db::one(
            st,
            &format!(
                "SELECT (SELECT COUNT(DISTINCT sp.media_id) FROM speakers sp WHERE sp.voice_id = v.id) AS heard, \
                 {seen} AS seen FROM voices v WHERE v.id = ?"
            ),
            &[id],
        )?
        .unwrap_or_default();
        let (heard, seen) = (
            db::i(db::at(&n, "heard")).unwrap_or(0),
            db::i(db::at(&n, "seen")).unwrap_or(0),
        );
        out.push((
            parts.iter().filter(|p| typed(p)).count(),
            heard + seen,
            json!({
                "name": name, "href": format!("/people/{}", percent(&name)), "recordings": heard, "files": seen,
                "search": format!("person:{}", if name.contains(' ') { format!("\"{name}\"") } else { name.clone() }),
            }),
        ));
    }
    out.sort_by_key(|x| std::cmp::Reverse((x.0, x.1)));
    Ok(out.into_iter().take(8).map(|x| x.2).collect())
}

fn percent(name: &str) -> String {
    name.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Topics, places and organisations of the graph whose name is what was typed.
pub fn things(st: &Store, a: &Ask, terms: &[String]) -> Result<Vec<Value>> {
    if terms.is_empty() || !files::tables(st)?.contains("kg_entities") {
        return Ok(Vec::new());
    }
    let whole = a.q.trim().trim_matches('"').to_string();
    Ok(db::all(
        st,
        "SELECT e.id, e.name, e.type, e.description FROM kg_entities e WHERE COALESCE(e.hidden, 0) = 0 AND (e.name = ?1 \
         COLLATE NOCASE OR e.id IN (SELECT entity_id FROM kg_aliases WHERE alias = ?1 COLLATE NOCASE)) \
         ORDER BY e.kept DESC, e.id LIMIT 3",
        &[s(whole)],
    )?
    .iter()
    .filter_map(|r| {
        let id = db::i(db::at(r, "id"))?;
        Some(json!({
            "name": text(r, "name"), "type": text(r, "type"), "description": text(r, "description"),
            "href": format!("/graph/node/{id}"),
        }))
    })
    .collect())
}

/// What narrows the search, each with how to take it off: a tool's parameter, or the search without that operator.
pub fn chips(a: &Ask, tools: &[(&'static str, String)]) -> Vec<Value> {
    let mut out: Vec<Value> = tools
        .iter()
        .map(|(key, label)| json!({"param": key, "label": label}))
        .collect();
    if a.exact {
        out.push(json!({"param": "exact", "label": "Exact words only"}));
    }
    let typed = rl::typed(&a.q);
    for (i, t) in typed.iter().enumerate() {
        if t.field.is_none() {
            continue;
        }
        let without: Vec<&str> = typed
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(_, t)| t.text.as_str())
            .collect();
        out.push(
            json!({"text": t.text, "label": t.text.replace('"', ""), "without": without.join(" ")}),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_as_pieces() {
        assert_eq!(
            json!(from_html(
                "the <mark>rent</mark> &amp; &lt;b&gt; <mark>paid</mark>"
            )),
            json!([{"t": "the ", "hit": false}, {"t": "rent", "hit": true}, {"t": " & <b> ", "hit": false},
                   {"t": "paid", "hit": true}])
        );
        assert_eq!(
            json!(pieces("no marks", "\u{2}", "\u{3}")),
            json!([{"t": "no marks", "hit": false}])
        );
    }

    #[test]
    fn a_sites_name() {
        assert_eq!(
            site("https://www.Example.com/a?b").as_deref(),
            Some("example.com")
        );
        assert_eq!(site("not a url"), None);
        assert_eq!(percent("Ali Khan"), "Ali%20Khan");
    }

    #[test]
    fn what_narrows_it_can_be_taken_off() {
        let a = Ask::new("rent type:document -person:\"Ali Khan\"");
        let c = chips(&a, &[("when", "Past week".into())]);
        assert_eq!(c[0], json!({"param": "when", "label": "Past week"}));
        assert_eq!(c[1]["without"], json!("rent -person:\"Ali Khan\""));
        assert_eq!(
            c[2],
            json!({"text": "-person:\"Ali Khan\"", "label": "-person:Ali Khan", "without": "rent type:document"})
        );
    }
}
