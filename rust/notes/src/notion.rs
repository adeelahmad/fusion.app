//! Notion's export: pages as HTML, or as Markdown with databases as CSV. A page's file and its folder end in the page's
//! own id (`Trip plan 0123…cdef.md`, `Trip plan 0123…cdef/`), or the folder has the name alone in newer exports. The id
//! is what makes a page the same one in every export.

use std::collections::{HashMap, HashSet};

use scraper::{ElementRef, Html};
use serde_json::Value;

use crate::files::Files;
use crate::plain::{Folders, join, parts, scheme};
use crate::{About, Item, Looked, Plan, Reader, Trouble, Words, md, when};

/// A name without the id at its end, and the id.
pub fn id_of(stem: &str) -> (&str, Option<String>) {
    let s = stem.strip_suffix("_all").unwrap_or(stem);
    if s.len() >= 32 && s.is_char_boundary(s.len() - 32) {
        let (t, id) = s.split_at(s.len() - 32);
        if id.bytes().all(|c| c.is_ascii_hexdigit()) && (t.is_empty() || t.ends_with([' ', '-'])) {
            return (t.trim_end_matches([' ', '-']), Some(id.to_lowercase()));
        }
    }
    (stem, None)
}

/// A database's columns, and what its rows say.
#[derive(Default)]
struct Table {
    head: Vec<String>,
    kinds: HashMap<String, &'static str>,
    /// A row's title in small letters: its page's key, when there's one of that title only.
    rows: HashMap<String, Option<String>>,
}

pub struct Notion {
    tables: HashMap<String, Table>,
}

const LONG: u64 = 256 << 20;

fn csv_rows(text: &str) -> Vec<Vec<String>> {
    csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes())
        .records()
        .flatten()
        .map(|r| r.iter().map(|c| c.trim().to_string()).collect())
        .collect()
}

pub fn plan(f: &mut Files, known: &HashSet<String>) -> Result<(Notion, Plan), Trouble> {
    let mut plan = Plan::default();
    // pages, by the path of their folder
    let mut pages: HashMap<String, String> = HashMap::new();
    let mut ids: HashSet<String> = HashSet::new();
    let mut csvs: HashMap<String, usize> = HashMap::new();
    let mut is_page: HashMap<usize, String> = HashMap::new();
    let mut folders_seen: HashSet<String> = HashSet::new();
    for e in &f.all {
        let mut d = e.path.as_str();
        while let Some((up, _)) = d.rsplit_once('/') {
            if !folders_seen.insert(up.to_string()) {
                break;
            }
            d = up;
        }
    }
    let mut stand = |path: &str, title: &str, dir: &str, key: &str| {
        let (_, _, ext) = parts(path);
        let whole = path[..path.len() - ext.len()]
            .trim_end_matches("_all")
            .to_string();
        pages.insert(whole, key.to_string());
        let short = if dir.is_empty() {
            title.to_string()
        } else {
            format!("{dir}/{title}")
        };
        pages.entry(short).or_insert_with(|| key.to_string());
    };
    for (i, e) in f.all.iter().enumerate() {
        let (dir, stem, ext) = parts(&e.path);
        let (title, id) = id_of(stem);
        let page = matches!(ext.as_str(), ".md" | ".html" | ".htm");
        if ext == ".csv"
            && let Some(id) = &id
        {
            let whole = stem.ends_with("_all");
            if whole || !csvs.contains_key(id) {
                csvs.insert(id.clone(), i);
            }
            continue;
        }
        if !page {
            continue;
        }
        // (a list of everything that Notion puts beside the pages)
        if dir.is_empty() && id.is_none() && stem == "index" && f.all.len() > 1 {
            is_page.insert(i, String::new());
            continue;
        }
        let key = match &id {
            Some(id) => format!("notion:{id}"),
            None => format!("notion:{}", e.path),
        };
        if let Some(id) = id {
            ids.insert(id);
        }
        stand(&e.path, title, dir, &key);
        is_page.insert(i, key);
    }
    // databases with no page of their own: Markdown exports
    let mut lone: HashMap<usize, String> = HashMap::new();
    for (id, i) in &csvs {
        if !ids.contains(id) {
            let key = format!("notion:{id}");
            let e = &f.all[*i];
            let (dir, stem, _) = parts(&e.path);
            stand(&e.path, id_of(stem).0, dir, &key);
            lone.insert(*i, key);
        }
    }
    drop(stand);
    let mut tables: HashMap<String, Table> = HashMap::new();
    let mut of_csv: Vec<(String, usize)> = csvs
        .iter()
        .map(|(id, i)| (format!("notion:{id}"), *i))
        .collect();
    of_csv.sort_by_key(|x| x.1);
    for (key, i) in of_csv {
        match f.text(i, LONG) {
            Ok(text) => {
                tables.insert(key, table(&csv_rows(&text)));
            }
            Err(Trouble::This(why)) => plan.left.push((f.all[i].path.clone(), why)),
            Err(e) => return Err(e),
        }
    }
    let own = |dir: &str| {
        pages.get(dir).cloned().or_else(|| {
            id_of(dir.rsplit('/').next().unwrap_or(dir))
                .1
                .filter(|id| ids.contains(id) || csvs.contains_key(id))
                .map(|id| format!("notion:{id}"))
                .or_else(|| {
                    // (a page that came with another part)
                    let id = id_of(dir.rsplit('/').next().unwrap_or(dir)).1?;
                    Some(format!("notion:{id}")).filter(|k| known.contains(k))
                })
        })
    };
    let mut folders = Folders::default();
    for (i, e) in f.all.iter().enumerate() {
        let (dir, stem, ext) = parts(&e.path);
        let (title, id) = id_of(stem);
        // (what Notion puts a whole workspace's pages in says nothing)
        let dir = match dir.split_once('/') {
            Some(("Private & Shared", _)) => dir,
            None if dir == "Private & Shared" => "",
            _ => dir,
        };
        let key = if let Some(k) = is_page.get(&i) {
            if k.is_empty() {
                continue;
            }
            k.clone()
        } else if let Some(k) = lone.get(&i) {
            k.clone()
        } else if ext == ".csv" && id.is_some() {
            // the same table again, or the one its page shows
            if let Some(id) = id {
                plan.paths.insert(e.path.clone(), format!("notion:{id}"));
            }
            continue;
        } else {
            String::new()
        };
        let parent = folders.at(dir, &mut plan, "notion:", None, &|d| {
            if d == "Private & Shared" {
                None
            } else {
                own(d)
            }
        });
        let parent = parent.filter(|p| *p != key && p != "notion:Private & Shared/");
        let file = key.is_empty();
        let key = if file {
            let of = parent.as_deref().unwrap_or("notion:");
            format!("{}/{stem}{ext}", of.trim_end_matches('/'))
        } else {
            key
        };
        plan.paths.insert(e.path.clone(), key.clone());
        let words = match ext.as_str() {
            _ if file => None,
            ".html" | ".htm" => Some(Words::Html),
            _ => Some(Words::Markdown),
        };
        let table = tables.contains_key(&key);
        plan.items.push(Item {
            key,
            at: Some(i),
            words,
            title: if title.trim().is_empty() {
                "Untitled".into()
            } else {
                title.trim().into()
            },
            ext: if file { ext } else { String::new() },
            parent,
            also: Vec::new(),
            about: About::default(),
            table,
        });
    }
    plan.items.retain(|i| i.key != "notion:Private & Shared/");
    for i in &mut plan.items {
        if i.at.is_none() {
            i.title = id_of(&i.title).0.to_string();
        }
    }
    let mut plan = in_order(plan);
    // a row's page, by its title
    for it in &plan.items {
        if let Some(t) = it.parent.as_ref().and_then(|p| tables.get_mut(p))
            && it.words.is_some()
        {
            t.rows
                .entry(short(&it.title))
                .and_modify(|k| *k = None)
                .or_insert_with(|| Some(it.key.clone()));
        }
    }
    for it in &mut plan.items {
        it.table |= tables.contains_key(&it.key);
    }
    Ok((Notion { tables }, plan))
}

/// A page before what's under it: a file sorts after its folder's things.
fn in_order(mut plan: Plan) -> Plan {
    let mut under: HashMap<Option<String>, Vec<usize>> = HashMap::new();
    let keys: HashSet<&String> = plan.items.iter().map(|i| &i.key).collect();
    for (n, i) in plan.items.iter().enumerate() {
        let p = i.parent.clone().filter(|p| keys.contains(p));
        under.entry(p).or_default().push(n);
    }
    let mut order = Vec::with_capacity(plan.items.len());
    let mut todo: Vec<usize> = under.remove(&None).unwrap_or_default();
    todo.reverse();
    while let Some(n) = todo.pop() {
        order.push(n);
        if let Some(mut c) = under.remove(&Some(plan.items[n].key.clone())) {
            c.reverse();
            todo.append(&mut c);
        }
    }
    let mut old: Vec<Option<Item>> = std::mem::take(&mut plan.items)
        .into_iter()
        .map(Some)
        .collect();
    plan.items = order.into_iter().filter_map(|n| old[n].take()).collect();
    // (two pages that say they're in each other)
    plan.items.extend(old.into_iter().flatten().map(|mut i| {
        i.parent = None;
        i
    }));
    plan
}

/// A title as it is in a file's name: cut short, and without what a name can't have.
fn short(t: &str) -> String {
    t.chars()
        .filter(|c| c.is_alphanumeric())
        .take(40)
        .collect::<String>()
        .to_lowercase()
}

/// What each column holds, from what's in it.
fn table(rows: &[Vec<String>]) -> Table {
    let head: Vec<String> = rows.first().cloned().unwrap_or_default();
    let mut kinds = HashMap::new();
    for (c, name) in head.iter().enumerate().skip(1) {
        let v: Vec<&str> = rows[1..]
            .iter()
            .filter_map(|r| r.get(c))
            .map(String::as_str)
            .filter(|v| !v.is_empty())
            .collect();
        kinds.insert(name.clone(), kind(name, &v));
    }
    Table {
        head,
        kinds,
        rows: HashMap::new(),
    }
}

fn is_tags(name: &str) -> bool {
    matches!(
        name.trim().to_lowercase().as_str(),
        "tags" | "tag" | "labels"
    )
}

fn kind(name: &str, v: &[&str]) -> &'static str {
    let all = |f: &dyn Fn(&str) -> bool| !v.is_empty() && v.iter().all(|x| f(x));
    if is_tags(name) {
        return "multichoice";
    }
    if all(&|x| matches!(x, "Yes" | "No")) {
        return "boolean";
    }
    if all(&|x| plain_number(x).is_some()) {
        return "number";
    }
    if all(&|x| when::field(x).is_some()) {
        return "date";
    }
    if all(&|x| x.starts_with("http://") || x.starts_with("https://")) {
        return "url";
    }
    if v.iter().any(|x| x.contains(".md)") || x.contains(".csv)")) {
        return "relation";
    }
    let pieces: Vec<&str> = v.iter().flat_map(|x| x.split(", ")).collect();
    let few: HashSet<&&str> = pieces.iter().collect();
    let brief = pieces
        .iter()
        .all(|p| p.chars().count() <= 40 && !p.contains('\n'));
    if brief && v.len() >= 3 && few.len() * 2 <= pieces.len() {
        return if v.iter().any(|x| x.contains(", ")) {
            "multichoice"
        } else {
            "choice"
        };
    }
    if v.iter()
        .any(|x| x.contains('\n') || x.chars().count() > 200)
    {
        "longtext"
    } else {
        "text"
    }
}

/// `1,234.5`, `12%`, `$9.99` say a number; `2024-01` and a phone number don't.
fn plain_number(t: &str) -> Option<f64> {
    let t = t
        .trim()
        .trim_start_matches(['$', '€', '£'])
        .trim_end_matches('%');
    let digits = t.replace(',', "");
    let n = digits.trim_start_matches('-');
    if n.is_empty()
        || n.starts_with('+')
        || (n.len() > 1 && n.starts_with('0') && !n.starts_with("0."))
    {
        return None;
    }
    if !n.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
        return None;
    }
    digits.parse().ok()
}

/// A column's value put on the note. `kind` is a field's type, or one of Notion's that means something of its own.
fn put(about: &mut About, name: &str, kind: &str, t: &str) {
    let t = t.trim();
    if t.is_empty() {
        return;
    }
    let low = name.trim().to_lowercase();
    if matches!(
        low.as_str(),
        "created time" | "created" | "date created" | "created at" | "created on"
    ) || kind == "created_time"
    {
        if let Some((n, _)) = when::of_words(t) {
            about.created = about.created.or(Some(n));
            if kind == "created_time" || low == "created time" {
                return;
            }
        }
    } else if (matches!(
        low.as_str(),
        "last edited time" | "last edited" | "updated" | "updated at" | "last updated" | "modified"
    ) || kind == "last_edited_time")
        && let Some((n, _)) = when::of_words(t)
    {
        about.changed = about.changed.max(Some(n));
        if kind == "last_edited_time" || low == "last edited time" {
            return;
        }
    }
    let list = || -> Vec<String> {
        t.split(", ")
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(Into::into)
            .collect()
    };
    let (v, kind): (Value, &str) = match kind {
        "number" => match plain_number(t) {
            Some(n) if !t.contains(['%', '$', '€', '£']) => {
                (crate::trilium::number(n), "number")
            }
            _ => (t.into(), "text"),
        },
        "boolean" => ((t == "Yes" || t == "true").into(), "boolean"),
        "date" | "created_time" | "last_edited_time" => match when::field(t) {
            Some(v) => (v, "date"),
            None => (t.into(), "text"),
        },
        "multichoice" => (list().into(), "multichoice"),
        "person" => match list() {
            one if one.len() == 1 => (t.into(), "person"),
            many => (many.into(), "person"),
        },
        k @ ("choice" | "url" | "longtext") => (t.into(), k),
        _ if t.len() > 200 || t.contains('\n') => (t.into(), "longtext"),
        _ => (t.into(), "text"),
    };
    if is_tags(name) && matches!(kind, "multichoice" | "choice") {
        for x in list() {
            if !about.tags.contains(&x) {
                about.tags.push(x);
            }
        }
    }
    about.fields.insert(name.to_string(), v);
    about.types.insert(name.to_string(), kind.into());
}

impl Notion {
    /// The rows as a table, each row's first column a link to its page.
    fn as_table(&self, key: &str, text: &str) -> String {
        let mut rows = csv_rows(text);
        let t = self.tables.get(key);
        let more = rows.len().saturating_sub(5001);
        rows.truncate(5001);
        for (n, r) in rows.iter_mut().enumerate() {
            for (c, v) in r.iter_mut().enumerate() {
                let page = (n > 0 && c == 0)
                    .then(|| t.and_then(|t| t.rows.get(&short(v))))
                    .flatten()
                    .and_then(Option::as_ref);
                let words = md::cell(&md::escape(&without_paths(v)));
                *v = match page {
                    Some(k) => format!("[{words}](<{k}>)"),
                    None => words,
                };
            }
        }
        let mut out = md::rows_table(&rows).unwrap_or_default();
        if more > 0 {
            out.push_str(&format!(
                "\n\n{more} more rows are in this database, each as its own note."
            ));
        }
        out
    }

    /// The lines under the title that say its columns.
    fn columns<'a>(&self, parent: &str, body: &'a str, about: &mut About) -> &'a str {
        let Some(t) = self.tables.get(parent) else {
            return body;
        };
        let body = body.trim_start_matches(['\r', '\n']);
        let mut found: Vec<(&String, String)> = Vec::new();
        let mut at = 0;
        for l in body.split_inclusive('\n') {
            let line = l.trim_end();
            let head = t.head.iter().filter(|h| !h.is_empty()).find_map(|h| {
                line.strip_prefix(h.as_str())?
                    .strip_prefix(':')
                    .map(|v| (h, v))
            });
            match head {
                Some((h, v)) => found.push((h, v.trim().to_string())),
                None if line.is_empty() => {
                    break;
                }
                None => match found.last_mut() {
                    Some((_, v)) => {
                        v.push('\n');
                        v.push_str(line);
                    }
                    None => return body,
                },
            }
            at += l.len();
        }
        // in the database's own order
        for h in &t.head {
            let Some((_, v)) = found.iter().find(|(x, _)| *x == h) else {
                continue;
            };
            let kind = t.kinds.get(h).copied().unwrap_or("text");
            let to = related(v);
            if kind == "relation" || !to.is_empty() {
                for (name, link) in to {
                    about.relations.push((h.clone(), format!("{name}\n{link}")));
                }
            } else {
                put(about, h, kind, v);
            }
        }
        body[at..].trim_start_matches(['\r', '\n'])
    }
}

/// `Trip plan (Trip%20plan%200123.md), Budget (…)`: names and where they are.
fn related(v: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = v;
    while let Some(z) = [".md)", ".csv)", ".html)"]
        .iter()
        .filter_map(|e| rest.find(e).map(|i| i + e.len()))
        .min()
    {
        let piece = &rest[..z - 1];
        // (the address has its spaces as %20, so it starts after the last " (")
        if let Some((name, link)) = piece.rsplit_once(" (") {
            let name = name.trim_start_matches([',', ' ']).trim();
            out.push((name.to_string(), link.to_string()));
        }
        rest = &rest[z..];
    }
    out
}

fn without_paths(v: &str) -> String {
    let r = related(v);
    if r.is_empty() {
        v.to_string()
    } else {
        r.into_iter().map(|(n, _)| n).collect::<Vec<_>>().join(", ")
    }
}

impl Reader for Notion {
    fn look(&self, item: &Item, text: String, about: &mut About) -> Looked {
        match item.words {
            Some(Words::Html) => page(&text, about),
            _ if self.tables.contains_key(&item.key) && !text.trim_start().starts_with("# ") => {
                Looked {
                    title: None,
                    text: self.as_table(&item.key, &text),
                }
            }
            _ => {
                let t = text.trim_start_matches(['\r', '\n']);
                let (title, body) = match t.strip_prefix("# ") {
                    Some(r) => {
                        let (l, rest) = r.split_once('\n').unwrap_or((r, ""));
                        (Some(l.trim().to_string()).filter(|t| !t.is_empty()), rest)
                    }
                    None => (None, t),
                };
                let body = match &item.parent {
                    Some(p) => self.columns(p, body, about),
                    None => body,
                };
                Looked {
                    title,
                    text: md::asides(body),
                }
            }
        }
    }

    fn find(&self, plan: &Plan, from: &str, link: &str) -> Option<String> {
        if link.starts_with("notion:") {
            return plan.has(link).then(|| link.to_string());
        }
        let place = link.split(['?', '#']).next().unwrap_or_default();
        if scheme(link) {
            let host = link.split("//").nth(1)?.split('/').next()?;
            if !["notion.so", "notion.site", "notion.com"]
                .iter()
                .any(|h| host == *h || host.ends_with(&format!(".{h}")))
            {
                return None;
            }
        } else if let Some(k) = join(from, link).and_then(|p| plan.paths.get(&p)) {
            return Some(k.clone());
        }
        let last = md::decode(place.rsplit('/').next()?);
        let id = id_of(parts(&last).1).1.or_else(|| {
            let flat = last.replace('-', "");
            (flat.len() == 32).then(|| id_of(&flat).1).flatten()
        })?;
        let key = format!("notion:{id}");
        plan.has(&key).then_some(key)
    }
}

/// A page of the HTML export: its title, its columns and its body.
fn page(text: &str, about: &mut About) -> Looked {
    let page = Html::parse_document(text);
    let pick = |s: &str| md::select(s).and_then(|s| page.select(&s).next());
    let words = |e: ElementRef| {
        e.text()
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let title = pick("h1.page-title")
        .or_else(|| pick("title"))
        .map(words)
        .filter(|t| !t.is_empty());
    let rows = md::select("table.properties > tbody > tr, table.properties > tr");
    for r in rows.iter().flat_map(|s| page.select(s)) {
        let kind = r
            .value()
            .classes()
            .find_map(|c| c.strip_prefix("property-row-"))
            .unwrap_or("text")
            .to_string();
        let one = |s: &str| md::select(s).and_then(|s| r.select(&s).next());
        let (Some(name), Some(v)) = (one("th").map(words), one("td")) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let many = |s: &str| -> Vec<String> {
            md::select(s)
                .map(|s| v.select(&s).map(words).filter(|t| !t.is_empty()).collect())
                .unwrap_or_default()
        };
        match kind.as_str() {
            "relation" => {
                if let Some(s) = md::select("a[href]") {
                    for a in v.select(&s) {
                        let href = a.value().attr("href").unwrap_or_default();
                        about
                            .relations
                            .push((name.clone(), format!("{}\n{href}", words(a))));
                    }
                }
            }
            "checkbox" => {
                let on = one("td .checkbox-on").is_some() || words(v) == "Yes";
                put(about, &name, "boolean", if on { "Yes" } else { "No" });
            }
            "multi_select" => put(
                about,
                &name,
                "multichoice",
                &many(".selected-value").join(", "),
            ),
            "select" | "status" => put(about, &name, "choice", &words(v)),
            "person" | "created_by" | "last_edited_by" => {
                let who = many(".user");
                let t = if who.is_empty() {
                    words(v)
                } else {
                    who.join(", ")
                };
                put(about, &name, "person", &t);
            }
            "url" => {
                let href = md::select("a[href]")
                    .and_then(|s| v.select(&s).next())
                    .and_then(|a| a.value().attr("href").map(str::to_string));
                put(about, &name, "url", &href.unwrap_or_else(|| words(v)));
            }
            "file" => {
                if let Some(s) = md::select("a[href], img[src]") {
                    for a in v.select(&s) {
                        let e = a.value();
                        if let Some(l) = e.attr("href").or_else(|| e.attr("src")) {
                            about
                                .relations
                                .push((name.clone(), format!("{}\n{l}", md::last_name(l))));
                        }
                    }
                }
            }
            "date" => {
                put(about, &name, "date", words(v).trim_start_matches('@'));
            }
            "number" | "created_time" | "last_edited_time" => put(about, &name, &kind, &words(v)),
            _ => {
                let t = words(v);
                put(about, &name, "text", &t);
            }
        }
    }
    let mut out = String::new();
    if let Some(d) = pick("p.page-description") {
        out.push_str(&d.html());
    }
    match pick("div.page-body") {
        Some(b) => out.push_str(&b.inner_html()),
        None => {
            if let Some(b) = pick("article").or_else(|| pick("body")) {
                out.push_str(&b.inner_html());
            }
        }
    }
    Looked { title, text: out }
}
