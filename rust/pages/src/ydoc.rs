//! The editor's page (a Yjs document) read without its editor: as Markdown, and as plain words. Blocks lie in a map
//! by id, each with its flavour, properties and children.

use std::collections::HashSet;

use fusion_config::Result;
use fusion_notes::md;
use fusion_reads::db;
use serde_json::Value;
use yrs::types::text::YChange;
use yrs::types::{Attrs, ToJson};
use yrs::updates::decoder::Decode;
use yrs::{
    Any, Array, Doc, GetString, Map, MapRef, Out, ReadTxn, StateVector, Text, Transact, Update,
};

/// How deep blocks are followed.
const DEEP: usize = 40;

fn unreadable() -> fusion_config::PyError {
    db::value_error("This page can't be read here. Open it in Fusion.")
}

fn open(state: &[u8]) -> Result<Doc> {
    let doc = Doc::new();
    let update = Update::decode_v1(state).map_err(|_| unreadable())?;
    doc.transact_mut()
        .apply_update(update)
        .map_err(|_| unreadable())?;
    Ok(doc)
}

/// Two copies of a page as one with everything written in either, and whether the first had something the second
/// hadn't (whoever sent the second is behind).
pub fn together(had: &[u8], new: &[u8]) -> Result<(Vec<u8>, bool)> {
    if had.is_empty() || had == new {
        return Ok((new.to_vec(), false));
    }
    let doc = open(new)?;
    let update = Update::decode_v1(had).map_err(|_| unreadable())?;
    let mut txn = doc.transact_mut();
    let what = |txn: &yrs::TransactionMut| -> Result<_> {
        let all = txn.encode_state_as_update_v1(&StateVector::default());
        let is = Update::decode_v1(&all).map_err(|_| unreadable())?;
        Ok((all, is.state_vector(), is.delete_set().clone()))
    };
    let (_, written, erased) = what(&txn)?;
    txn.apply_update(update).map_err(|_| unreadable())?;
    // (the same changes may be put down in another order: what counts is whether there are more)
    let (both, w, e) = what(&txn)?;
    let behind = w != written || e != erased;
    Ok((both, behind))
}

/// Where a page's links and attachments go in the Markdown.
pub trait Places {
    /// An address as it's written.
    fn link(&mut self, href: &str) -> String;
    /// Something put in the page (a file, a collection, a site's card): the whole line, or None for a plain link.
    fn shown(&mut self, href: &str, title: &str) -> Option<String>;
    /// The address of an attachment kept with the page; None when it isn't there.
    fn blob(&mut self, key: &str, name: &str) -> Option<String>;
}

struct Page<'a, T: ReadTxn> {
    txn: &'a T,
    blocks: MapRef,
    places: &'a mut dyn Places,
    seen: HashSet<String>,
}

/// The page as Markdown, without its title.
pub fn markdown(state: &[u8], places: &mut dyn Places) -> Result<String> {
    if state.is_empty() {
        return Ok(String::new());
    }
    let doc = open(state)?;
    let txn = doc.transact();
    let Some(blocks) = txn.get_map("blocks") else {
        return Ok(String::new());
    };
    let roots: Vec<String> = blocks
        .iter(&txn)
        .filter_map(|(id, b)| match b {
            Out::YMap(b) if word(&b, &txn, "sys:flavour").as_deref() == Some("affine:page") => {
                Some(id.to_string())
            }
            _ => None,
        })
        .collect();
    let mut p = Page {
        txn: &txn,
        blocks,
        places,
        seen: HashSet::new(),
    };
    let mut parts = Vec::new();
    for id in roots {
        parts.extend(p.under(&id, 0));
    }
    let mut t = join(&parts);
    if !t.is_empty() {
        t.push('\n');
    }
    Ok(t)
}

/// A block of the Markdown, and whether it's a line of a list (lists stay together).
struct Part {
    text: String,
    list: bool,
}

fn join(parts: &[Part]) -> String {
    let mut out = String::new();
    let mut before: Option<&Part> = None;
    for p in parts.iter().filter(|p| !p.text.trim().is_empty()) {
        if let Some(b) = before {
            out.push_str(if b.list && p.list { "\n" } else { "\n\n" });
        }
        out.push_str(&p.text);
        before = Some(p);
    }
    out
}

fn word<T: ReadTxn>(b: &MapRef, txn: &T, key: &str) -> Option<String> {
    match b.get(txn, key)? {
        Out::Any(Any::String(s)) => Some(s.to_string()),
        Out::YText(t) => Some(t.get_string(txn)),
        _ => None,
    }
}

fn json<T: ReadTxn>(b: &MapRef, txn: &T, key: &str) -> Value {
    b.get(txn, key)
        .and_then(|v| serde_json::to_value(v.to_json(txn)).ok())
        .unwrap_or(Value::Null)
}

fn indent(t: &str, by: usize) -> String {
    let pad = " ".repeat(by);
    t.split('\n')
        .map(|l| {
            if l.trim().is_empty() {
                String::new()
            } else {
                format!("{pad}{l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn quoted(t: &str) -> String {
    t.split('\n')
        .map(|l| {
            if l.is_empty() {
                ">".into()
            } else {
                format!("> {l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

impl<T: ReadTxn> Page<'_, T> {
    fn block(&self, id: &str) -> Option<MapRef> {
        match self.blocks.get(self.txn, id) {
            Some(Out::YMap(b)) => Some(b),
            _ => None,
        }
    }

    fn kids(&self, id: &str) -> Vec<String> {
        let Some(Out::YArray(kids)) = self.block(id).and_then(|b| b.get(self.txn, "sys:children"))
        else {
            return Vec::new();
        };
        kids.iter(self.txn)
            .filter_map(|k| match k {
                Out::Any(Any::String(s)) => Some(s.to_string()),
                _ => None,
            })
            .collect()
    }

    fn under(&mut self, id: &str, deep: usize) -> Vec<Part> {
        let mut out = Vec::new();
        if deep > DEEP {
            return out;
        }
        let mut n = 0;
        for k in self.kids(id) {
            if !self.seen.insert(k.clone()) {
                continue;
            }
            let Some(b) = self.block(&k) else { continue };
            let numbered = word(&b, self.txn, "sys:flavour").as_deref() == Some("affine:list")
                && word(&b, self.txn, "prop:type").as_deref() == Some("numbered");
            n = if numbered { n + 1 } else { 0 };
            self.one(&k, &b, n, deep, &mut out);
        }
        out
    }

    fn one(&mut self, id: &str, b: &MapRef, n: usize, deep: usize, out: &mut Vec<Part>) {
        let mut put = |text: String| out.push(Part { text, list: false });
        let get = |k: &str| word(b, self.txn, k).unwrap_or_default();
        match get("sys:flavour").as_str() {
            "affine:surface" => {}
            "affine:paragraph" => {
                let text = self.words(b, "prop:text");
                put(match get("prop:type").as_str() {
                    "quote" => quoted(&text),
                    h if h.len() == 2 && h.starts_with('h') => {
                        let n = h[1..].parse::<usize>().unwrap_or(1).clamp(1, 6);
                        format!(
                            "{} {}",
                            "#".repeat(n),
                            text.replace("  \n", " ").replace('\n', " ")
                        )
                    }
                    _ => starts(&text),
                });
                out.extend(self.under(id, deep + 1));
            }
            "affine:list" => {
                let mark = match get("prop:type").as_str() {
                    "numbered" => format!("{n}. "),
                    "todo" if json(b, self.txn, "prop:checked") == Value::Bool(true) => {
                        "- [x] ".into()
                    }
                    "todo" => "- [ ] ".into(),
                    _ => "- ".into(),
                };
                // (what's under a box lines up with the box, as its reader wants it)
                let by = if mark.starts_with("- ") {
                    2
                } else {
                    mark.len()
                };
                let text = self.words(b, "prop:text");
                let mut line = format!("{mark}{}", indent(&starts(&text), by).trim_start());
                let kids = self.under(id, deep + 1);
                if !kids.is_empty() {
                    line.push_str(if kids[0].list { "\n" } else { "\n\n" });
                    line.push_str(&indent(&join(&kids), by));
                }
                out.push(Part {
                    text: line,
                    list: true,
                });
            }
            "affine:code" => put(md::fence(
                &get("prop:text"),
                &md::language(&get("prop:language")),
            )),
            "affine:divider" => put("---".into()),
            "affine:latex" => {
                let t = get("prop:latex");
                if !t.trim().is_empty() {
                    put(format!("$$\n{}\n$$", t.trim()));
                }
            }
            "affine:image" | "affine:attachment" => {
                let picture = get("sys:flavour") == "affine:image";
                let caption = get("prop:caption");
                let name = get("prop:name");
                let key = get("prop:sourceId");
                if key.is_empty() {
                    return;
                }
                let said = [&caption, &name]
                    .into_iter()
                    .find(|t| !t.trim().is_empty())
                    .map_or(if picture { "Picture" } else { "File" }, |t| t.as_str())
                    .to_string();
                if let Some(to) = self.places.blob(&key, &name) {
                    put(format!(
                        "{}[{}]({to})",
                        if picture { "!" } else { "" },
                        md::escape(&said)
                    ));
                }
            }
            "affine:database" => {
                let title = self.words(b, "prop:title");
                if let Some(t) = self.table(id, b) {
                    if !title.trim().is_empty() {
                        put(format!("**{}**", title.trim()));
                    }
                    put(t);
                }
            }
            "affine:embed-html" => {}
            f => {
                // a card of any kind: a thing of Fusion's, or a site
                let url = get("prop:url");
                if url.is_empty() {
                    out.extend(self.under(id, deep + 1));
                    return;
                }
                let title = [get("prop:title"), get("prop:caption"), url.clone()]
                    .into_iter()
                    .find(|t| !t.trim().is_empty())
                    .unwrap_or_default();
                let line = match self.places.shown(&url, &title) {
                    Some(l) if f == "affine:bookmark" => l,
                    _ => {
                        let to = self.places.link(&url);
                        format!("[{}]({to})", md::escape(title.trim()))
                    }
                };
                put(line);
            }
        }
    }

    /// A text with its marks.
    fn words(&mut self, b: &MapRef, key: &str) -> String {
        let Some(Out::YText(t)) = b.get(self.txn, key) else {
            return word(b, self.txn, key).unwrap_or_default();
        };
        self.text(&t)
    }

    fn text(&mut self, t: &yrs::TextRef) -> String {
        let mut out = String::new();
        for d in t.diff(self.txn, YChange::identity) {
            let Out::Any(Any::String(said)) = &d.insert else {
                continue;
            };
            let none = Attrs::new();
            let a = d.attributes.as_deref().unwrap_or(&none);
            let on = |k: &str| matches!(a.get(k), Some(Any::Bool(true)));
            let of = |k: &str| match a.get(k) {
                Some(Any::String(s)) if !s.is_empty() => Some(s.to_string()),
                _ => None,
            };
            if let Some(tex) = of("latex") {
                out.push_str(&format!("${}$", tex.trim()));
                continue;
            }
            let mut w = if on("code") {
                let t = said.replace('\n', " ");
                if t.contains('`') {
                    format!("`` {} ``", t.trim())
                } else {
                    format!("`{t}`")
                }
            } else {
                md::escape(said).replace('\n', "  \n")
            };
            for (k, mark) in [("strike", "~~"), ("italic", "*"), ("bold", "**")] {
                if on(k) {
                    w = marked(&w, mark);
                }
            }
            if let Some(href) = of("link") {
                let to = self.places.link(&href);
                w = format!("[{}]({to})", w.trim_end_matches('\n'));
            }
            out.push_str(&w);
        }
        out.trim_end().to_string()
    }

    /// A table: its columns' names, then a row for each of its blocks.
    fn table(&mut self, id: &str, b: &MapRef) -> Option<String> {
        let columns = json(b, self.txn, "prop:columns");
        let columns = columns.as_array()?;
        let cells = match b.get(self.txn, "prop:cells") {
            Some(Out::YMap(m)) => Some(m),
            _ => None,
        };
        let titled = columns.iter().any(|c| c["type"] == "title");
        let mut head: Vec<String> = Vec::new();
        if !titled {
            head.push("Name".into());
        }
        head.extend(
            columns
                .iter()
                .map(|c| md::cell(&md::escape(c["name"].as_str().unwrap_or_default()))),
        );
        let mut rows = vec![head];
        for k in self.kids(id) {
            let Some(row) = self.block(&k) else { continue };
            let title = md::cell(&self.words(&row, "prop:text"));
            let mine = cells.as_ref().and_then(|c| match c.get(self.txn, &k) {
                Some(Out::YMap(m)) => Some(m),
                _ => None,
            });
            let mut r = Vec::new();
            if !titled {
                r.push(title.clone());
            }
            for c in columns {
                if c["type"] == "title" {
                    r.push(title.clone());
                    continue;
                }
                let value = mine.as_ref().and_then(|m| {
                    match m.get(self.txn, c["id"].as_str().unwrap_or_default()) {
                        Some(Out::YMap(v)) => v.get(self.txn, "value"),
                        _ => None,
                    }
                });
                r.push(match value {
                    Some(Out::YText(t)) => md::cell(&self.text(&t)),
                    Some(v) => serde_json::to_value(v.to_json(self.txn))
                        .map(|v| md::cell(&md::escape(&shown(c, &v))))
                        .unwrap_or_default(),
                    None => String::new(),
                });
            }
            rows.push(r);
        }
        md::rows_table(&rows)
    }
}

/// A table's value as it's read.
fn shown(column: &Value, v: &Value) -> String {
    let choice = |id: &Value| {
        column["data"]["options"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|o| o["id"] == *id)
            .and_then(|o| o["value"].as_str())
            .map(str::to_string)
    };
    match (column["type"].as_str().unwrap_or_default(), v) {
        (_, Value::Null) => String::new(),
        ("select", v) => choice(v).unwrap_or_default(),
        ("multi-select", Value::Array(a)) => {
            a.iter().filter_map(choice).collect::<Vec<_>>().join(", ")
        }
        ("date", v) => v
            .as_f64()
            .map(|t| fusion_notes::when::iso((t / 1000.0) as i64)[..10].to_string())
            .unwrap_or_default(),
        ("checkbox", v) => if v.as_bool() == Some(true) { "Yes" } else { "" }.into(),
        ("progress", v) => format!("{v}%"),
        (_, Value::String(s)) => s.clone(),
        (_, v) => v.to_string(),
    }
}

/// `**words**`, the space around them left outside, each line by itself.
fn marked(t: &str, mark: &str) -> String {
    t.split('\n')
        .map(|l| {
            let w = l.trim();
            if w.is_empty() {
                return l.to_string();
            }
            let from = l.len() - l.trim_start().len();
            format!("{}{mark}{w}{mark}{}", &l[..from], &l[from + w.len()..])
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Words that would start a heading, a list or a quote by accident.
fn starts(p: &str) -> String {
    p.split('\n')
        .map(|l| {
            let l = l.trim_start();
            let b = l.as_bytes();
            let digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
            let next = |i: usize| b.get(i).is_none_or(|c| *c == b' ');
            if (matches!(b.first(), Some(b'-' | b'+')) && next(1))
                || b.first() == Some(&b'>')
                || (b.first() == Some(&b'#') && next(b.iter().take_while(|c| **c == b'#').count()))
                || (b.len() >= 3 && b.iter().all(|c| *c == b'-' || *c == b'='))
            {
                format!("\\{l}")
            } else if digits > 0
                && digits < 10
                && matches!(b.get(digits), Some(b'.' | b')'))
                && next(digits + 1)
            {
                format!("{}\\{}", &l[..digits], &l[digits..])
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The page with another title, by the same edit the editor makes: an open page takes it in beside what's being typed.
pub fn titled(state: &[u8], title: &str) -> Result<Vec<u8>> {
    let doc = open(state)?;
    let blocks = doc.get_or_insert_map("blocks");
    let mut txn = doc.transact_mut();
    let root = blocks.iter(&txn).find_map(|(_, b)| match b {
        Out::YMap(b) if word(&b, &txn, "sys:flavour").as_deref() == Some("affine:page") => Some(b),
        _ => None,
    });
    if let Some(Out::YText(t)) = root.and_then(|b| b.get(&txn, "prop:title"))
        && t.get_string(&txn) != title
    {
        let n = t.len(&txn);
        t.remove_range(&mut txn, 0, n);
        t.insert(&mut txn, 0, title);
    }
    Ok(txn.encode_state_as_update_v1(&StateVector::default()))
}

/// Every text people wrote in the page's blocks: paragraphs, lists, code, tables' titles and cells. Not its title.
fn texts<T: ReadTxn>(txn: &T) -> Vec<yrs::TextRef> {
    let Some(blocks) = txn.get_map("blocks") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (_, b) in blocks.iter(txn) {
        let Out::YMap(b) = b else { continue };
        for key in ["prop:text", "prop:title"] {
            if key == "prop:title" && word(&b, txn, "sys:flavour").as_deref() == Some("affine:page")
            {
                continue;
            }
            if let Some(Out::YText(t)) = b.get(txn, key) {
                out.push(t);
            }
        }
        let Some(Out::YMap(rows)) = b.get(txn, "prop:cells") else {
            continue;
        };
        for (_, row) in rows.iter(txn) {
            let Out::YMap(row) = row else { continue };
            for (_, cell) in row.iter(txn) {
                if let Out::YMap(cell) = cell
                    && let Some(Out::YText(t)) = cell.get(txn, "value")
                {
                    out.push(t);
                }
            }
        }
    }
    out
}

/// How often the page says these words, each time within one paragraph.
pub fn count(state: &[u8], find: &str) -> Result<usize> {
    let doc = open(state)?;
    let txn = doc.transact();
    Ok(texts(&txn)
        .iter()
        .map(|t| t.get_string(&txn).matches(find).count())
        .sum())
}

/// The page with these words for those, wherever it says them, by the edits an editor would make. The new words look
/// as the first of the old ones did.
pub fn swapped(state: &[u8], find: &str, with: &str) -> Result<Vec<u8>> {
    let doc = open(state)?;
    let mut txn = doc.transact_mut();
    for t in texts(&txn) {
        let said = t.get_string(&txn);
        let mut places: Vec<(usize, Attrs)> = Vec::new();
        for (at, _) in said.match_indices(find) {
            let mut from = 0;
            let mut look = Attrs::new();
            for d in t.diff(&txn, YChange::identity) {
                let Out::Any(Any::String(w)) = &d.insert else {
                    continue;
                };
                if at < from + w.len() {
                    look = d.attributes.as_deref().cloned().unwrap_or_default();
                    break;
                }
                from += w.len();
            }
            places.push((at, look));
        }
        // (from the end, so the places before stay where they are)
        for (at, look) in places.into_iter().rev() {
            t.remove_range(&mut txn, at as u32, find.len() as u32);
            if !with.is_empty() {
                t.insert_with_attributes(&mut txn, at as u32, with, look);
            }
        }
    }
    Ok(txn.encode_state_as_update_v1(&StateVector::default()))
}

/// Whether something is drawn on the page's canvas.
pub fn drawn(state: &[u8]) -> Result<bool> {
    let doc = open(state)?;
    let txn = doc.transact();
    let Some(blocks) = txn.get_map("blocks") else {
        return Ok(false);
    };
    Ok(blocks.iter(&txn).any(|(_, b)| {
        let Out::YMap(b) = b else { return false };
        matches!(b.get(&txn, "prop:elements"), Some(Out::YMap(e))
            if matches!(e.get(&txn, "value"), Some(Out::YMap(v)) if v.len(&txn) > 0))
    }))
}
