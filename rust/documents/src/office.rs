//! Word (.docx), PowerPoint (.pptx) and OpenDocument text and slides (.odt, .odp): zip files of XML, read here
//! (anytopdf sent these through LibreOffice, an outside program; Fusion reads their text itself, text only, as
//! the plan's single-binary rule says). The metadata is the files' own `docProps/core.xml` or `meta.xml`.

use std::path::Path;

use serde_json::json;

use crate::read::{Block, Doc, Format, Limits, Meta, Part, ReadError, iso_seconds, sections, tidy};
use crate::xml::{Node, local};
use crate::zipped::{Zipped, dir_of, resolve};

// ------------------------------------------------------------------------------------------------ metadata

/// Office Open XML's `docProps/core.xml` (and `app.xml`'s page and slide counts).
pub fn core_props(z: &mut Zipped) -> Result<Meta, ReadError> {
    let mut m = Meta::default();
    if let Some(core) = z.xml("docProps/core.xml")? {
        for n in core.elems() {
            let v = n.text().trim().to_string();
            if v.is_empty() {
                continue;
            }
            match local(&n.name) {
                "title" => m.title = Some(v),
                "creator" => m.author = Some(v),
                "subject" => m.subject = Some(v),
                "keywords" => m.keywords = keywords(&v),
                "language" => m.language = Some(v),
                "created" => m.created = iso_seconds(&v),
                "modified" => m.modified = iso_seconds(&v),
                "description" => {
                    m.extra.insert("description".into(), json!(v));
                }
                "lastModifiedBy" => {
                    m.extra.insert("last_modified_by".into(), json!(v));
                }
                "category" => {
                    m.extra.insert("category".into(), json!(v));
                }
                _ => {}
            }
        }
    }
    if let Some(app) = z.xml("docProps/app.xml")? {
        for n in app.elems() {
            let v = n.text().trim().to_string();
            match local(&n.name) {
                "Pages" | "Slides" => m.pages = v.parse().ok().or(m.pages),
                "Application" if !v.is_empty() => {
                    m.extra.insert("application".into(), json!(v));
                }
                "Company" if !v.is_empty() => {
                    m.extra.insert("company".into(), json!(v));
                }
                _ => {}
            }
        }
    }
    Ok(m)
}

/// `a, b; c` as a list.
pub fn keywords(v: &str) -> Vec<String> {
    v.split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

// ------------------------------------------------------------------------------------------------ docx

/// A Word document: its paragraphs, headings (Heading 1..9 styles, Title, or an outline level) starting sections,
/// tables as tab-separated rows.
pub fn docx(path: &Path, limits: &Limits) -> Result<Doc, ReadError> {
    let mut z = Zipped::open(path, limits)?;
    let main = main_part(&mut z, "word/document.xml")?;
    let body = z
        .xml(&main)?
        .ok_or_else(|| ReadError::broken("this isn't a Word document (no word/document.xml)"))?;
    let styles = z
        .xml("word/styles.xml")?
        .map(|s| heading_styles(&s))
        .unwrap_or_default();
    let mut blocks = Vec::new();
    let root = body.child("body").unwrap_or(&body);
    word_blocks(root, &styles, &mut blocks);
    let meta = core_props(&mut z)?;
    Ok(Doc {
        format: Format::Docx,
        meta,
        parts: sections(blocks),
    })
}

/// The main document part, by the package's relationships (some files name it otherwise).
fn main_part(z: &mut Zipped, default: &str) -> Result<String, ReadError> {
    if z.has(default) {
        return Ok(default.to_string());
    }
    if let Some(rels) = z.xml("_rels/.rels")? {
        for r in rels.elems() {
            if r.attr("Type")
                .is_some_and(|t| t.ends_with("/officeDocument"))
                && let Some(t) = r.attr("Target")
            {
                return Ok(resolve("", t));
            }
        }
    }
    Ok(default.to_string())
}

/// Style ids that are headings, with their levels (from their names and outline levels in styles.xml).
fn heading_styles(styles: &Node) -> Vec<(String, u8)> {
    let mut out = Vec::new();
    for s in styles.elems().filter(|n| n.is("style")) {
        let Some(id) = s.attr("styleId") else {
            continue;
        };
        let name = s.child("name").and_then(|n| n.attr("val")).unwrap_or(id);
        let level = s
            .child("pPr")
            .and_then(|p| p.child("outlineLvl"))
            .and_then(|o| o.attr("val"))
            .and_then(|v| v.parse::<u8>().ok())
            .map(|v| v + 1)
            .or_else(|| heading_level(name))
            .or_else(|| heading_level(id));
        if let Some(l) = level {
            out.push((id.to_string(), l.min(6)));
        }
    }
    out
}

/// `Heading 2`, `heading2`, `Title`: the level.
fn heading_level(name: &str) -> Option<u8> {
    let n = name.to_ascii_lowercase().replace(' ', "");
    if n == "title" {
        return Some(1);
    }
    let rest = n.strip_prefix("heading")?;
    rest.parse::<u8>().ok().filter(|l| (1..=9).contains(l))
}

fn word_blocks(n: &Node, styles: &[(String, u8)], out: &mut Vec<Block>) {
    for c in n.elems() {
        match local(&c.name) {
            "p" => {
                let text = word_para(c);
                let level = c.child("pPr").and_then(|p| {
                    let by_style = p.child("pStyle").and_then(|s| s.attr("val")).and_then(|v| {
                        styles
                            .iter()
                            .find(|(id, _)| id == v)
                            .map(|(_, l)| *l)
                            .or_else(|| heading_level(v))
                    });
                    let by_outline = p
                        .child("outlineLvl")
                        .and_then(|o| o.attr("val"))
                        .and_then(|v| v.parse::<u8>().ok())
                        .filter(|l| *l < 9)
                        .map(|l| l + 1);
                    by_style.or(by_outline)
                });
                match level {
                    Some(l) if !text.trim().is_empty() => out.push(Block::Heading(l.min(6), text)),
                    _ => out.push(Block::Para(text)),
                }
            }
            "tbl" => {
                for row in c.elems().filter(|r| r.is("tr")) {
                    let cells: Vec<String> = row
                        .elems()
                        .filter(|t| t.is("tc"))
                        .map(|tc| {
                            let mut inner = Vec::new();
                            word_blocks(tc, styles, &mut inner);
                            inner
                                .into_iter()
                                .map(|b| match b {
                                    Block::Para(t) | Block::Heading(_, t) => t,
                                })
                                .filter(|t| !t.trim().is_empty())
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .collect();
                    out.push(Block::Para(cells.join("\t")));
                }
            }
            // content controls, inserted text, smart tags: their paragraphs are inside
            "sdt" | "sdtContent" | "ins" | "customXml" | "smartTag" | "txbxContent" => {
                word_blocks(c, styles, out)
            }
            _ => {}
        }
    }
}

/// A paragraph's text: runs, tabs, breaks; deleted text left out.
fn word_para(p: &Node) -> String {
    let mut s = String::new();
    run_text(p, &mut s);
    s
}

fn run_text(n: &Node, s: &mut String) {
    for c in n.elems() {
        match local(&c.name) {
            "t" => s.push_str(&c.text()),
            "tab" => s.push('\t'),
            "br" | "cr" => s.push('\n'),
            "noBreakHyphen" => s.push('-'),
            "del" | "pPr" | "rPr" | "instrText" | "delText" => {}
            _ => run_text(c, s),
        }
    }
}

// ------------------------------------------------------------------------------------------------ pptx

/// A PowerPoint deck: one part per slide in the deck's order, its title from the title placeholder, its speaker
/// notes after its text.
pub fn pptx(path: &Path, limits: &Limits) -> Result<Doc, ReadError> {
    let mut z = Zipped::open(path, limits)?;
    let pres = z.xml("ppt/presentation.xml")?.ok_or_else(|| {
        ReadError::broken("this isn't a PowerPoint deck (no ppt/presentation.xml)")
    })?;
    let rels = rels_of(&mut z, "ppt/presentation.xml")?;
    let mut order = Vec::new();
    if let Some(list) = pres.child("sldIdLst") {
        for s in list.elems() {
            if let Some(id) = s
                .attr_q("r:id")
                .or_else(|| s.attr("id").filter(|v| v.starts_with("rId")))
                && let Some((_, target)) = rels.iter().find(|(rid, _)| rid == id)
            {
                order.push(target.clone());
            }
        }
    }
    if order.is_empty() {
        let mut names: Vec<(u32, String)> = z
            .names()
            .into_iter()
            .filter_map(|n| {
                let k = n
                    .strip_prefix("ppt/slides/slide")?
                    .strip_suffix(".xml")?
                    .parse()
                    .ok()?;
                Some((k, n))
            })
            .collect();
        names.sort();
        order = names.into_iter().map(|(_, n)| n).collect();
    }
    let mut parts = Vec::new();
    for (i, name) in order.iter().enumerate() {
        let Some(slide) = z.xml(name)? else { continue };
        let (title, text) = slide_text(&slide);
        let mut body = text;
        let notes = rels_of(&mut z, name)?
            .into_iter()
            .find(|(_, t)| t.contains("notesSlide"))
            .map(|(_, t)| t);
        if let Some(n) = notes
            && let Some(ns) = z.xml(&n)?
        {
            let (_, nt) = slide_text(&ns);
            let nt = nt.trim();
            // the notes page repeats the slide number as text: no words, no notes
            if nt.chars().any(char::is_alphabetic) {
                body.push_str("\n\nNotes: ");
                body.push_str(nt);
            }
        }
        parts.push(Part {
            n: i as i64 + 1,
            title,
            level: 0,
            text: tidy(&body),
        });
    }
    let mut meta = core_props(&mut z)?;
    meta.pages = Some(parts.len() as i64);
    Ok(Doc {
        format: Format::Pptx,
        meta,
        parts,
    })
}

/// A part's relationships: (id, target resolved to a zip path).
fn rels_of(z: &mut Zipped, part: &str) -> Result<Vec<(String, String)>, ReadError> {
    let dir = dir_of(part);
    let file = part.rsplit('/').next().unwrap_or(part);
    let rels = if dir.is_empty() {
        format!("_rels/{file}.rels")
    } else {
        format!("{dir}/_rels/{file}.rels")
    };
    let Some(x) = z.xml(&rels)? else {
        return Ok(Vec::new());
    };
    Ok(x.elems()
        .filter(|r| r.attr("TargetMode") != Some("External"))
        .filter_map(|r| Some((r.attr("Id")?.to_string(), resolve(dir, r.attr("Target")?))))
        .collect())
}

/// A slide's (or notes page's) title and text: each shape's paragraphs, tables' rows.
fn slide_text(slide: &Node) -> (Option<String>, String) {
    let mut title = None;
    let mut lines = Vec::new();
    let mut shapes = Vec::new();
    slide.find_all("sp", &mut shapes);
    let mut frames = Vec::new();
    slide.find_all("graphicFrame", &mut frames);
    for sp in shapes {
        let ph = sp.find("ph").and_then(|p| p.attr("type")).unwrap_or("");
        if ph == "sldNum" || ph == "dt" || ph == "ftr" {
            continue;
        }
        let Some(body) = sp.child("txBody") else {
            continue;
        };
        let paras: Vec<String> = body
            .elems()
            .filter(|p| p.is("p"))
            .map(drawing_para)
            .filter(|t| !t.trim().is_empty())
            .collect();
        if paras.is_empty() {
            continue;
        }
        if (ph == "title" || ph == "ctrTitle") && title.is_none() {
            title = Some(paras.join(" "));
        }
        lines.push(paras.join("\n"));
    }
    for f in frames {
        let mut rows = Vec::new();
        f.find_all("tr", &mut rows);
        for r in rows {
            let cells: Vec<String> = r
                .elems()
                .filter(|c| c.is("tc"))
                .map(|c| {
                    let mut ps = Vec::new();
                    c.find_all("p", &mut ps);
                    ps.into_iter()
                        .map(drawing_para)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect();
            lines.push(cells.join("\t"));
        }
    }
    (title, lines.join("\n"))
}

fn drawing_para(p: &Node) -> String {
    let mut s = String::new();
    for c in p.elems() {
        match local(&c.name) {
            "r" | "fld" => {
                if let Some(t) = c.child("t") {
                    s.push_str(&t.text());
                }
            }
            "br" => s.push('\n'),
            _ => {}
        }
    }
    s
}

// ------------------------------------------------------------------------------------------------ OpenDocument

/// OpenDocument text (`text:h` headings start sections) or slides (one part per `draw:page`).
pub fn odf(path: &Path, limits: &Limits, format: Format) -> Result<Doc, ReadError> {
    let mut z = Zipped::open(path, limits)?;
    let content = z
        .xml("content.xml")?
        .ok_or_else(|| ReadError::broken("this isn't an OpenDocument file (no content.xml)"))?;
    let meta = odf_meta(&mut z)?;
    let office_body = content.child("body").unwrap_or(&content);
    let parts = if format == Format::Odp {
        let mut pages = Vec::new();
        office_body.find_all("page", &mut pages);
        pages
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let mut paras = Vec::new();
                p.find_all("p", &mut paras);
                let text = paras
                    .iter()
                    .map(|n| odf_text(n))
                    .collect::<Vec<_>>()
                    .join("\n");
                Part {
                    n: i as i64 + 1,
                    title: p.attr("name").map(str::to_string),
                    level: 0,
                    text: tidy(&text),
                }
            })
            .collect()
    } else {
        let mut blocks = Vec::new();
        odf_blocks(office_body, &mut blocks);
        sections(blocks)
    };
    Ok(Doc {
        format,
        meta,
        parts,
    })
}

fn odf_blocks(n: &Node, out: &mut Vec<Block>) {
    for c in n.elems() {
        match local(&c.name) {
            "h" => {
                let level = c
                    .attr("outline-level")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1u8);
                out.push(Block::Heading(level.clamp(1, 6), odf_text(c)));
            }
            "p" => out.push(Block::Para(odf_text(c))),
            "table-row" => {
                let cells: Vec<String> = c
                    .elems()
                    .filter(|t| t.is("table-cell"))
                    .map(|t| {
                        let mut ps = Vec::new();
                        t.find_all("p", &mut ps);
                        ps.iter().map(|p| odf_text(p)).collect::<Vec<_>>().join(" ")
                    })
                    .collect();
                out.push(Block::Para(cells.join("\t")));
            }
            "tracked-changes" | "annotation" => {}
            _ => odf_blocks(c, out),
        }
    }
}

fn odf_text(n: &Node) -> String {
    let mut s = String::new();
    for c in &n.children {
        match c {
            crate::xml::Child::Text(t) => s.push_str(t),
            crate::xml::Child::Elem(e) => match local(&e.name) {
                "tab" => s.push('\t'),
                "line-break" => s.push('\n'),
                "s" => {
                    let k = e.attr("c").and_then(|v| v.parse().ok()).unwrap_or(1usize);
                    s.push_str(&" ".repeat(k.min(64)));
                }
                "note" | "annotation" => {}
                _ => s.push_str(&odf_text(e)),
            },
        }
    }
    s
}

/// OpenDocument's `meta.xml`.
pub fn odf_meta(z: &mut Zipped) -> Result<Meta, ReadError> {
    let mut m = Meta::default();
    let Some(x) = z.xml("meta.xml")? else {
        return Ok(m);
    };
    let Some(meta) = x.find("meta") else {
        return Ok(m);
    };
    let mut kw = Vec::new();
    for n in meta.elems() {
        let v = n.text().trim().to_string();
        match local(&n.name) {
            "title" if !v.is_empty() => m.title = Some(v),
            "initial-creator" if !v.is_empty() => m.author = Some(v),
            "creator" if !v.is_empty() => {
                if m.author.is_none() {
                    m.author = Some(v.clone());
                }
                m.extra.insert("last_modified_by".into(), json!(v));
            }
            "subject" if !v.is_empty() => m.subject = Some(v),
            "keyword" if !v.is_empty() => kw.push(v),
            "language" if !v.is_empty() => m.language = Some(v),
            "creation-date" => m.created = iso_seconds(&v),
            "date" => m.modified = iso_seconds(&v),
            "description" if !v.is_empty() => {
                m.extra.insert("description".into(), json!(v));
            }
            "generator" if !v.is_empty() => {
                m.extra.insert("application".into(), json!(v));
            }
            "document-statistic" => {
                if let Some(p) = n.attr("page-count").and_then(|v| v.parse().ok()) {
                    m.pages = Some(p);
                }
            }
            _ => {}
        }
    }
    m.keywords = kw;
    Ok(m)
}
