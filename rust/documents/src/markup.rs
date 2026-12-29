//! Markdown (pulldown-cmark; YAML front matter as metadata) and HTML (scraper: the article or main part when the page
//! has one, scripts, styles, menus and footers left out). Headings start sections.

use pulldown_cmark::{Event, HeadingLevel, MetadataBlockKind, Options, Parser, Tag, TagEnd};
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::{Value, json};

use crate::read::{Block, Doc, Format, Meta, iso_seconds, sections};

// ------------------------------------------------------------------------------------------------ Markdown

pub fn markdown(text: &str) -> Doc {
    let opts = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
        | Options::ENABLE_FOOTNOTES;
    let mut meta = Meta::default();
    let mut blocks = Vec::new();
    let mut cur = String::new();
    let mut heading: Option<u8> = None;
    let mut in_meta = false;
    let mut front = String::new();
    let flush = |cur: &mut String, blocks: &mut Vec<Block>| {
        if !cur.trim().is_empty() {
            blocks.push(Block::Para(std::mem::take(cur).trim_end().to_string()));
        }
        cur.clear();
    };
    for ev in Parser::new_ext(text, opts) {
        match ev {
            Event::Start(Tag::MetadataBlock(MetadataBlockKind::YamlStyle)) => in_meta = true,
            Event::End(TagEnd::MetadataBlock(_)) => in_meta = false,
            Event::Text(t) if in_meta => front.push_str(&t),
            Event::Start(Tag::Heading { level, .. }) => {
                flush(&mut cur, &mut blocks);
                heading = Some(match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    HeadingLevel::H4 => 4,
                    HeadingLevel::H5 => 5,
                    HeadingLevel::H6 => 6,
                });
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some(l) = heading.take() {
                    blocks.push(Block::Heading(
                        l,
                        std::mem::take(&mut cur).trim().to_string(),
                    ));
                }
            }
            Event::Text(t) | Event::Code(t) => cur.push_str(&t),
            Event::InlineMath(t) | Event::DisplayMath(t) => cur.push_str(&t),
            Event::TaskListMarker(done) => cur.push_str(if done { "[x] " } else { "[ ] " }),
            // (in a table's cell a new line can only be written so)
            Event::InlineHtml(t) if t.starts_with("<br") => cur.push(' '),
            Event::SoftBreak => cur.push(' '),
            Event::HardBreak => cur.push('\n'),
            Event::End(
                TagEnd::Paragraph
                | TagEnd::Item
                | TagEnd::CodeBlock
                | TagEnd::TableRow
                | TagEnd::TableHead,
            ) => flush(&mut cur, &mut blocks),
            Event::End(TagEnd::TableCell) => cur.push('\t'),
            Event::Start(Tag::Item) => {
                flush(&mut cur, &mut blocks);
                cur.push_str("- ");
            }
            _ => {}
        }
    }
    flush(&mut cur, &mut blocks);
    front_matter(&front, &mut meta);
    if meta.title.is_none()
        && let Some(Block::Heading(1, t)) =
            blocks.iter().find(|b| matches!(b, Block::Heading(1, _)))
    {
        meta.title = Some(t.clone());
    }
    Doc {
        format: Format::Markdown,
        meta,
        parts: sections(blocks),
    }
}

/// `key: value` lines of YAML front matter (title, author, date, tags, keywords, lang, description, and the rest
/// as they are). Not a YAML parser: nested values are left out.
fn front_matter(y: &str, m: &mut Meta) {
    let mut list_key: Option<String> = None;
    let mut list: Vec<String> = Vec::new();
    let unq = |v: &str| v.trim().trim_matches(['"', '\'']).to_string();
    let finish = |key: &Option<String>, list: &mut Vec<String>, m: &mut Meta| {
        if let Some(k) = key
            && !list.is_empty()
        {
            match k.as_str() {
                "tags" | "keywords" => m.keywords.append(list),
                "authors" | "author" => m.author = Some(list.join(", ")),
                _ => {
                    m.extra.insert(k.clone(), json!(list.clone()));
                }
            }
        }
        list.clear();
    };
    for line in y.lines() {
        if let Some(item) = line.trim_start().strip_prefix("- ")
            && list_key.is_some()
        {
            list.push(unq(item));
            continue;
        }
        if line.starts_with([' ', '\t']) {
            continue;
        }
        finish(&list_key, &mut list, m);
        list_key = None;
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let k = k.trim().to_ascii_lowercase();
        let v = v.trim();
        if v.is_empty() {
            list_key = Some(k);
            continue;
        }
        let items = || -> Vec<String> {
            v.trim_matches(['[', ']'])
                .split(',')
                .map(unq)
                .filter(|s| !s.is_empty())
                .collect()
        };
        match k.as_str() {
            "title" => m.title = Some(unq(v)),
            "author" | "authors" => m.author = Some(items().join(", ")),
            "date" | "created" => m.created = iso_seconds(&unq(v)),
            "updated" | "modified" | "lastmod" => m.modified = iso_seconds(&unq(v)),
            "tags" | "keywords" | "categories" => m.keywords.extend(items()),
            "lang" | "language" => m.language = Some(unq(v)),
            "subject" => m.subject = Some(unq(v)),
            _ => {
                m.extra.insert(k, json!(unq(v)));
            }
        }
    }
    finish(&list_key, &mut list, m);
}

// ------------------------------------------------------------------------------------------------ HTML

const SKIP: [&str; 14] = [
    "script", "style", "noscript", "template", "nav", "footer", "aside", "form", "button", "svg",
    "iframe", "head", "select", "canvas",
];
const BLOCK: [&str; 22] = [
    "p",
    "div",
    "section",
    "article",
    "main",
    "li",
    "ul",
    "ol",
    "dl",
    "dt",
    "dd",
    "blockquote",
    "pre",
    "table",
    "tr",
    "figure",
    "figcaption",
    "header",
    "address",
    "hr",
    "body",
    "details",
];

fn sel(s: &str) -> Option<Selector> {
    Selector::parse(s).ok()
}

pub fn html(text: &str) -> Doc {
    let page = Html::parse_document(text);
    let mut meta = Meta::default();
    let first = |s: &str| sel(s).and_then(|q| page.select(&q).next());
    let content = |s: &str| {
        first(s)
            .and_then(|e| e.value().attr("content"))
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    meta.title = content("meta[property='og:title']").or_else(|| {
        first("title")
            .map(|t| t.text().collect::<String>().trim().to_string())
            .filter(|t| !t.is_empty())
    });
    meta.author =
        content("meta[name='author']").or_else(|| content("meta[property='article:author']"));
    meta.language = first("html")
        .and_then(|h| h.value().attr("lang"))
        .map(str::to_string);
    if let Some(k) = content("meta[name='keywords']") {
        meta.keywords = crate::office::keywords(&k);
    }
    if let Some(d) =
        content("meta[name='description']").or_else(|| content("meta[property='og:description']"))
    {
        meta.extra.insert("description".into(), json!(d));
    }
    meta.created = content("meta[property='article:published_time']")
        .or_else(|| content("meta[name='date']"))
        .and_then(|d| iso_seconds(&d));
    meta.modified = content("meta[property='article:modified_time']").and_then(|d| iso_seconds(&d));
    if let Some(s) = content("meta[property='og:site_name']") {
        meta.extra.insert("site".into(), json!(s));
    }
    let ld = linked_data(&page);
    if meta.title.is_none() {
        meta.title = ld.title;
    }
    if meta.author.as_ref().is_none_or(|a| a.starts_with("http")) {
        meta.author = ld.author.or(meta.author.take());
    }
    if meta.created.is_none() {
        meta.created = ld.published;
    }
    if meta.modified.is_none() {
        meta.modified = ld.modified;
    }
    let link = first("link[rel='canonical']")
        .and_then(|e| e.value().attr("href"))
        .map(str::to_string);
    if let Some(u) = saved_from(text)
        .into_iter()
        .chain(link)
        .chain(content("meta[property='og:url']"))
        .find(|u| u.starts_with("http://") || u.starts_with("https://"))
    {
        meta.extra.insert("url".into(), json!(u));
    }
    if let Some(t) = content("meta[property='og:type']").or(ld.kind) {
        meta.extra.insert("type".into(), json!(t.to_lowercase()));
    }
    let root = first("article")
        .or_else(|| first("main"))
        .or_else(|| first("[role='main']"))
        .or_else(|| first("body"))
        .unwrap_or_else(|| page.root_element());
    let doc = html_blocks(root);
    Doc {
        format: Format::Html,
        meta,
        parts: sections(doc),
    }
}

/// The address in the note browsers leave at the top of a page they save (`<!-- saved from url=(0023)https://… -->`),
/// which Fusion leaves too.
fn saved_from(text: &str) -> Option<String> {
    let head: String = text.chars().take(4096).collect();
    let at = head.split_once("saved from url=(")?.1;
    let url = at.split_once(')')?.1.split_whitespace().next()?;
    Some(url.trim_end_matches("-->").to_string()).filter(|u| !u.is_empty())
}

/// The note for a page Fusion saves itself.
pub fn saved_note(url: &str) -> String {
    let url: String = url
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '<' | '>'))
        .collect();
    // ("--" would end the note early)
    let url = url.replace("--", "%2D%2D");
    format!("<!-- saved from url=({:04}){url} -->\n", url.len())
}

/// What a page says of itself in schema.org's JSON.
#[derive(Default)]
struct Linked {
    title: Option<String>,
    author: Option<String>,
    published: Option<f64>,
    modified: Option<f64>,
    kind: Option<String>,
}

fn linked_data(page: &Html) -> Linked {
    fn words(v: &Value) -> Option<String> {
        match v {
            Value::String(s) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
            Value::Array(a) => {
                let all: Vec<String> = a.iter().filter_map(words).collect();
                (!all.is_empty()).then(|| all.join(", "))
            }
            Value::Object(o) => o.get("name").and_then(words),
            _ => None,
        }
    }
    let Some(q) = sel("script[type='application/ld+json']") else {
        return Linked::default();
    };
    for script in page.select(&q).take(20) {
        let raw: String = script.text().collect();
        let Ok(v) = serde_json::from_str::<Value>(raw.trim()) else {
            continue;
        };
        let things: Vec<&Value> = match &v {
            Value::Array(a) => a.iter().collect(),
            _ => match v["@graph"].as_array() {
                Some(a) => a.iter().collect(),
                None => vec![&v],
            },
        };
        for t in things {
            let title = words(&t["headline"]);
            let published = t["datePublished"].as_str().and_then(iso_seconds);
            if title.is_none() && published.is_none() {
                continue;
            }
            return Linked {
                title,
                author: words(&t["author"]),
                published,
                modified: t["dateModified"].as_str().and_then(iso_seconds),
                kind: words(&t["@type"]),
            };
        }
    }
    Linked::default()
}

/// Headings and paragraphs of an element (used for EPUB chapters too).
pub fn html_blocks(root: ElementRef<'_>) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut cur = String::new();
    walk(root, &mut cur, &mut blocks);
    if !cur.trim().is_empty() {
        blocks.push(Block::Para(squash(&cur)));
    }
    blocks
}

fn squash(s: &str) -> String {
    s.split('\n')
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn walk(el: ElementRef<'_>, cur: &mut String, blocks: &mut Vec<Block>) {
    for child in el.children() {
        match child.value() {
            Node::Text(t) => cur.push_str(t),
            Node::Element(e) => {
                let name = e.name();
                if SKIP.contains(&name)
                    || e.attr("hidden").is_some()
                    || e.attr("aria-hidden") == Some("true")
                {
                    continue;
                }
                let Some(c) = ElementRef::wrap(child) else {
                    continue;
                };
                if let Some(level) = name
                    .strip_prefix('h')
                    .and_then(|l| l.parse::<u8>().ok())
                    .filter(|l| (1..=6).contains(l))
                {
                    if !cur.trim().is_empty() {
                        blocks.push(Block::Para(squash(cur)));
                    }
                    cur.clear();
                    let t = squash(&c.text().collect::<String>()).replace('\n', " ");
                    blocks.push(Block::Heading(level, t));
                    continue;
                }
                match name {
                    "br" => cur.push('\n'),
                    "td" | "th" => {
                        walk(c, cur, blocks);
                        cur.push('\t');
                        continue;
                    }
                    "img" => {
                        if let Some(alt) = e.attr("alt").filter(|a| !a.trim().is_empty()) {
                            cur.push_str(alt.trim());
                            cur.push(' ');
                        }
                        continue;
                    }
                    _ => {}
                }
                let block = BLOCK.contains(&name);
                if block && !cur.trim().is_empty() && name != "tr" {
                    blocks.push(Block::Para(squash(cur)));
                    cur.clear();
                }
                if name == "li" {
                    cur.push_str("- ");
                }
                walk(c, cur, blocks);
                if block && !cur.trim().is_empty() {
                    blocks.push(Block::Para(squash(cur).trim_end_matches('\t').to_string()));
                    cur.clear();
                }
            }
            _ => {}
        }
    }
}
