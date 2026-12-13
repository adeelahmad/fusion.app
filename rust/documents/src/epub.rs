//! EPUB: its container names the package (OPF), whose metadata is the book's (Dublin Core) and whose spine is the
//! reading order; each chapter's XHTML is read as HTML. One part per spine item that has text, titled by its first
//! heading.

use std::path::Path;

use scraper::Html;
use serde_json::json;

use crate::read::{Block, Doc, Format, Limits, Meta, Part, ReadError, iso_seconds, tidy};
use crate::xml::local;
use crate::zipped::{Zipped, dir_of, resolve};

pub fn read(path: &Path, limits: &Limits) -> Result<Doc, ReadError> {
    let mut z = Zipped::open(path, limits)?;
    if z.has("META-INF/encryption.xml")
        && let Some(enc) = z.xml("META-INF/encryption.xml")?
        && enc.find("EncryptedData").is_some()
    {
        // font obfuscation is fine; locked chapters (DRM) aren't
        let mut refs = Vec::new();
        enc.find_all("CipherReference", &mut refs);
        if refs.iter().any(|r| {
            r.attr("URI")
                .is_some_and(|u| u.ends_with("html") || u.ends_with(".htm"))
        }) {
            return Err(ReadError::locked(
                "this book is locked (DRM): Fusion can't read its chapters",
            ));
        }
    }
    let container = z
        .xml("META-INF/container.xml")?
        .ok_or_else(|| ReadError::broken("this isn't an EPUB (no META-INF/container.xml)"))?;
    let opf_path = container
        .find("rootfile")
        .and_then(|r| r.attr("full-path"))
        .map(str::to_string)
        .ok_or_else(|| ReadError::broken("the EPUB names no package file"))?;
    let opf = z
        .xml(&opf_path)?
        .ok_or_else(|| ReadError::broken(format!("the EPUB's package {opf_path} is missing")))?;
    let base = dir_of(&opf_path).to_string();

    let mut meta = Meta::default();
    if let Some(md) = opf.child("metadata") {
        let mut authors = Vec::new();
        for n in md.elems() {
            let v = n.text().trim().to_string();
            if v.is_empty() {
                continue;
            }
            match local(&n.name) {
                "title" if meta.title.is_none() => meta.title = Some(v),
                "creator" => authors.push(v),
                "language" if meta.language.is_none() => meta.language = Some(v),
                "subject" => meta.keywords.push(v),
                "date" if meta.created.is_none() => meta.created = iso_seconds(&v),
                "description" => {
                    meta.extra.insert("description".into(), json!(tidy(&v)));
                }
                "publisher" => {
                    meta.extra.insert("publisher".into(), json!(v));
                }
                "identifier" => {
                    meta.extra.entry("identifier").or_insert(json!(v));
                }
                "rights" => {
                    meta.extra.insert("rights".into(), json!(v));
                }
                "meta" if n.attr("property") == Some("dcterms:modified") => {
                    meta.modified = iso_seconds(&v)
                }
                _ => {}
            }
        }
        if !authors.is_empty() {
            meta.author = Some(authors.join(", "));
        }
    }
    let manifest: Vec<(String, String, String)> = opf
        .child("manifest")
        .map(|m| {
            m.elems()
                .filter(|i| i.is("item"))
                .filter_map(|i| {
                    Some((
                        i.attr("id")?.to_string(),
                        resolve(&base, i.attr("href")?),
                        i.attr("media-type").unwrap_or("").to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let spine: Vec<String> = opf
        .child("spine")
        .map(|s| {
            s.elems()
                .filter(|i| i.is("itemref"))
                .filter_map(|i| i.attr("idref").map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut parts = Vec::new();
    for id in spine {
        let Some((_, href, mt)) = manifest.iter().find(|(i, _, _)| *i == id) else {
            continue;
        };
        if !(mt.contains("html") || href.ends_with("html") || href.ends_with(".htm")) {
            continue;
        }
        let Some(bytes) = z.get(href)? else { continue };
        let (text, _) = crate::plain::decode(&bytes);
        let page = Html::parse_document(&text);
        let body = scraper::Selector::parse("body")
            .ok()
            .and_then(|s| page.select(&s).next())
            .unwrap_or_else(|| page.root_element());
        let blocks = crate::markup::html_blocks(body);
        let title = blocks.iter().find_map(|b| match b {
            Block::Heading(_, t) if !t.is_empty() => Some(t.clone()),
            _ => None,
        });
        let body_text = blocks
            .into_iter()
            .map(|b| match b {
                Block::Heading(_, t) | Block::Para(t) => t,
            })
            .collect::<Vec<_>>()
            .join("\n");
        let body_text = tidy(&body_text);
        if body_text.is_empty() {
            continue;
        }
        parts.push(Part {
            n: parts.len() as i64 + 1,
            title,
            level: 1,
            text: body_text,
        });
    }
    meta.pages = Some(parts.len() as i64);
    Ok(Doc {
        format: Format::Epub,
        meta,
        parts,
    })
}
