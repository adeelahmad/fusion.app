//! XPS (`.xps`, `.oxps`: Windows' own printed pages) and Visio (`.vsdx`): zip files of XML, read for their text.

use std::path::Path;

use crate::office::core_props;
use crate::read::{Doc, Format, Limits, Part, ReadError, tidy};
use crate::xml::Node;
use crate::zipped::{Zipped, dir_of, resolve};

fn numbered(names: &[String], under: &str, start: &str, end: &str) -> Vec<String> {
    let mut found: Vec<(u32, String)> = names
        .iter()
        .filter_map(|n| {
            let at = n.find(under)?;
            let k = n[at + under.len()..]
                .strip_prefix(start)?
                .strip_suffix(end)?
                .parse()
                .ok()?;
            Some((k, n.clone()))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, n)| n).collect()
}

/// An XPS file's text, page by page, in the order its pages are listed.
pub fn xps(path: &Path, limits: &Limits) -> Result<Doc, ReadError> {
    let mut z = Zipped::open(path, limits)?;
    let names = z.names();
    let mut pages: Vec<String> = Vec::new();
    let mut docs: Vec<&String> = names.iter().filter(|n| n.ends_with(".fdoc")).collect();
    docs.sort();
    for d in docs {
        if let Some(x) = z.xml(d)? {
            let mut found = Vec::new();
            x.find_all("PageContent", &mut found);
            pages.extend(
                found
                    .iter()
                    .filter_map(|p| p.attr("Source"))
                    .map(|s| resolve(dir_of(d), s)),
            );
        }
    }
    if pages.is_empty() {
        pages = names
            .iter()
            .filter(|n| n.ends_with(".fpage"))
            .cloned()
            .collect();
        pages.sort();
    }
    let mut parts = Vec::new();
    for p in &pages {
        let Some(x) = z.xml(p)? else { continue };
        parts.push(Part {
            n: parts.len() as i64 + 1,
            title: None,
            level: 0,
            text: tidy(&page_text(&x)),
        });
    }
    if parts.is_empty() {
        return Err(ReadError::broken("this XPS file has no pages"));
    }
    let mut meta = core_props(&mut z)?;
    meta.pages = Some(parts.len() as i64);
    Ok(Doc {
        format: Format::Xps,
        meta,
        parts,
    })
}

/// Runs of glyphs as lines: a new line where the baseline moves.
fn page_text(page: &Node) -> String {
    let mut runs = Vec::new();
    page.find_all("Glyphs", &mut runs);
    let mut out = String::new();
    let mut last: Option<f64> = None;
    for g in runs {
        let Some(t) = g.attr("UnicodeString") else {
            continue;
        };
        // ("{}" in front only says that what follows isn't markup)
        let t = t.strip_prefix("{}").unwrap_or(t);
        let y = g.attr("OriginY").and_then(|y| y.parse::<f64>().ok());
        if let (Some(a), Some(b)) = (last, y) {
            if (a - b).abs() > 1.0 {
                out.push('\n');
            } else if !out.ends_with(' ') && !t.starts_with(' ') {
                out.push(' ');
            }
        }
        out.push_str(t);
        last = y.or(last);
    }
    out
}

/// A Visio drawing's words, page by page, with its pages' names.
pub fn visio(path: &Path, limits: &Limits) -> Result<Doc, ReadError> {
    let mut z = Zipped::open(path, limits)?;
    let files = numbered(&z.names(), "visio/pages/", "page", ".xml");
    if files.is_empty() {
        return Err(ReadError::broken("this isn't a Visio drawing (no pages)"));
    }
    let titles: Vec<Option<String>> = z
        .xml("visio/pages/pages.xml")?
        .map(|x| {
            x.elems()
                .filter(|p| p.is("Page"))
                .map(|p| {
                    p.attr("Name")
                        .or_else(|| p.attr("NameU"))
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    let mut parts = Vec::new();
    for (i, f) in files.iter().enumerate() {
        let Some(x) = z.xml(f)? else { continue };
        let mut texts = Vec::new();
        x.find_all("Text", &mut texts);
        let words: Vec<String> = texts
            .iter()
            .map(|t| t.text().trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        parts.push(Part {
            n: i as i64 + 1,
            title: titles.get(i).cloned().flatten(),
            level: 0,
            text: tidy(&words.join("\n")),
        });
    }
    let mut meta = core_props(&mut z)?;
    meta.pages = Some(parts.len() as i64);
    Ok(Doc {
        format: Format::Visio,
        meta,
        parts,
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    fn made(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("fusion-pages-{}-{name}", std::process::id()));
        let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
        for (n, b) in files {
            z.start_file(*n, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(b.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        p
    }

    #[test]
    fn xps_pages_in_their_listed_order() {
        let p = made(
            "a.xps",
            &[
                (
                    "Documents/1/FixedDocument.fdoc",
                    r#"<FixedDocument><PageContent Source="Pages/2.fpage"/><PageContent Source="Pages/1.fpage"/></FixedDocument>"#,
                ),
                (
                    "Documents/1/Pages/1.fpage",
                    r#"<FixedPage><Glyphs OriginY="10" UnicodeString="last"/></FixedPage>"#,
                ),
                (
                    "Documents/1/Pages/2.fpage",
                    r#"<FixedPage><Canvas><Glyphs OriginY="10" UnicodeString="Rent"/><Glyphs OriginY="10.2" UnicodeString="due"/></Canvas><Glyphs OriginY="30" UnicodeString="{}{1}"/></FixedPage>"#,
                ),
            ],
        );
        let d = crate::read::read(&p).unwrap();
        std::fs::remove_file(&p).unwrap();
        assert_eq!(d.parts[0].text, "Rent due\n{1}");
        assert_eq!(d.parts[1].text, "last");
        assert_eq!(d.facts()["document"]["pages"], serde_json::json!(2));
    }

    #[test]
    fn a_visio_drawings_words() {
        let p = made(
            "a.vsdx",
            &[
                (
                    "visio/pages/pages.xml",
                    r#"<Pages><Page ID="0" Name="Plan"/></Pages>"#,
                ),
                (
                    "visio/pages/page1.xml",
                    "<PageContents><Shapes><Shape><Text><cp IX='0'/>Start\n</Text></Shape><Shape><Text>End</Text></Shape></Shapes></PageContents>",
                ),
            ],
        );
        let d = crate::read::read(&p).unwrap();
        std::fs::remove_file(&p).unwrap();
        assert_eq!(d.parts[0].title.as_deref(), Some("Plan"));
        assert_eq!(d.parts[0].text, "Start\nEnd");
    }
}
