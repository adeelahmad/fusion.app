//! A document to look at, read from the file itself, so it shows whether or not a workflow has read it:
//!
//! - `GET /api/resources/{id}/shown`: what it is and what to draw: a PDF's page sizes, a spreadsheet's rows, or the
//!   parts of anything else with words (slides, chapters, sections). `chars`: the most characters of it.
//! - `GET /api/resources/{id}/pages/{n}/image?w=900`: page `n` of a PDF as a picture, `w` pixels wide. Small ones (a
//!   list's) are kept in memory for a while; nothing is written.

use std::collections::VecDeque;
use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use fusion_config::{PyError, Result};
use fusion_reads::api::{Api, Reply, Request};
use fusion_resources::Ref;
use fusion_resources::model::py_of_json;
use serde_json::{Value, json};

use crate::pdf::Pages;
use crate::read::{Format, ReadError, format_of, read};

pub const ROUTES: [&str; 2] = [
    "GET /api/resources/{id}/shown",
    "GET /api/resources/{id}/pages/{n}/image",
];

/// The most characters shown of a document unless fewer are asked for: a long book's first chapters.
const CHARS: usize = 400_000;
/// The most rows shown of one sheet (fewer when few characters are asked for), and columns of one row.
const ROWS: usize = 500;
const COLUMNS: usize = 60;
/// The widest and tallest a page is drawn.
const WIDEST: i64 = 2400;
const TALLEST: u32 = 6000;
/// Pages drawn no wider than this are kept, this many of them.
const SMALL: i64 = 480;
const KEPT: usize = 240;

/// Which page of which file, as it was then, and how wide.
type Drawn = (i64, String, usize, i64);
static PAGES: Mutex<VecDeque<(Drawn, Vec<u8>)>> = Mutex::new(VecDeque::new());

pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    match route {
        "GET /api/resources/{id}/shown" => Some(shown(api, req)),
        "GET /api/resources/{id}/pages/{n}/image" => Some(page(api, req)),
        _ => None,
    }
}

fn not_here() -> PyError {
    PyError::new(
        "LookupError",
        "The file isn't on this computer now. Connect the disk it's on, or bring it back from its store, and try again.",
    )
}

/// What `read` couldn't do, in words for the page.
fn cannot(e: &ReadError) -> PyError {
    PyError::new("ValueError", format!("It can't be shown: {}.", e.message))
}

fn file(api: &Arc<Api>, req: &Request) -> Result<(i64, fusion_crypt::door::Readable)> {
    let Ref::Resource(id) = Ref::parse(req.param("id"))? else {
        return Err(PyError::new("ValueError", "This isn't a document."));
    };
    let st = api.store()?;
    Ok((
        id,
        fusion_steps::pictures::file_of(api, &st, id).ok_or_else(not_here)?,
    ))
}

fn shown(api: &Arc<Api>, req: &Request) -> Result<Reply> {
    let (_, file) = file(api, req)?;
    let chars = usize::try_from(req.int_query("chars", CHARS as i64)?).unwrap_or(0);
    let v = look(file.path(), chars.min(CHARS)).map_err(|e| cannot(&e))?;
    Ok(Reply::ok(py_of_json(&v)))
}

/// What to draw of the document at `path`, at most `chars` characters of it.
pub(crate) fn look(path: &Path, chars: usize) -> std::result::Result<Value, ReadError> {
    let format = format_of(path)?;
    let most = ROWS.min(chars / 60 + 2);
    match format {
        Format::Pdf => {
            let sizes = Pages::open(path)?.sizes();
            Ok(json!({"as": "pages", "format": format.as_str(), "pages": sizes}))
        }
        Format::Csv => {
            let sheets: Vec<Value> = crate::records::tables(path, most)?
                .into_iter()
                .map(|t| {
                    let cells = |r: &Value| -> Vec<String> {
                        t.columns
                            .iter()
                            .take(COLUMNS)
                            .map(|c| match r.get(c) {
                                None | Some(Value::Null) => String::new(),
                                Some(Value::String(s)) => s.clone(),
                                Some(v) => v.to_string(),
                            })
                            .collect()
                    };
                    let head = t.columns.iter().take(COLUMNS).cloned().collect();
                    let rows: Vec<Vec<String>> =
                        std::iter::once(head).chain(t.rows.iter().map(cells)).collect();
                    json!({"name": t.name, "rows": rows, "more": t.cut || t.columns.len() > COLUMNS})
                })
                .collect();
            Ok(json!({"as": "sheets", "format": format.as_str(), "sheets": sheets}))
        }
        Format::Xlsx | Format::Ods => {
            let sheets: Vec<Value> = read(path)?
                .parts
                .iter()
                .map(|p| {
                    let mut more = false;
                    let mut rows: Vec<Vec<&str>> = Vec::new();
                    for line in p.text.lines() {
                        if rows.len() == most {
                            more = true;
                            break;
                        }
                        let mut cells: Vec<&str> = line.split('\t').collect();
                        more |= cells.len() > COLUMNS;
                        cells.truncate(COLUMNS);
                        rows.push(cells);
                    }
                    json!({"name": p.title, "rows": rows, "more": more})
                })
                .collect();
            Ok(json!({"as": "sheets", "format": format.as_str(), "sheets": sheets}))
        }
        _ => {
            let doc = read(path)?;
            let mut left = chars;
            let mut more = false;
            let mut parts = Vec::new();
            for p in &doc.parts {
                if left == 0 {
                    more = true;
                    break;
                }
                let text: String = p.text.chars().take(left).collect();
                more |= text.len() < p.text.len();
                left -= text.chars().count();
                parts.push(json!({"n": p.n, "title": p.title, "level": p.level, "text": text}));
            }
            let kind = doc.part_kind().as_str();
            Ok(
                json!({"as": "text", "format": format.as_str(), "part": kind, "parts": parts, "more": more}),
            )
        }
    }
}

fn page(api: &Arc<Api>, req: &Request) -> Result<Reply> {
    let (id, file) = file(api, req)?;
    let n = usize::try_from(req.int_param("n")?).unwrap_or(0);
    let wide = req.int_query("w", 900)?.clamp(80, WIDEST);
    let known = std::fs::metadata(file.path())
        .map(|m| format!("{}-{:?}", m.len(), m.modified().ok()))
        .unwrap_or_default();
    let key = (id, known, n, wide);
    let kept = PAGES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, b)| b.clone());
    let body = match kept {
        Some(b) => b,
        None => {
            let b = draw(file.path(), n, wide).map_err(|e| cannot(&e))?;
            if wide <= SMALL {
                let mut all = PAGES.lock().unwrap_or_else(PoisonError::into_inner);
                if all.len() >= KEPT {
                    all.pop_front();
                }
                all.push_back((key, b.clone()));
            }
            b
        }
    };
    Ok(Reply::Raw {
        status: 200,
        headers: vec![
            ("Content-Type".into(), "image/jpeg".into()),
            ("Cache-Control".into(), "private, max-age=300".into()),
        ],
        body,
    })
}

/// Page `n` of the PDF at `path` as a JPEG, `wide` pixels wide.
pub(crate) fn draw(path: &Path, n: usize, wide: i64) -> std::result::Result<Vec<u8>, ReadError> {
    if format_of(path)? != Format::Pdf {
        return Err(ReadError::unsupported("only a PDF has pages to draw"));
    }
    let pages = Pages::open(path)?;
    let [w, _] = n
        .checked_sub(1)
        .and_then(|i| pages.sizes().get(i).copied())
        .ok_or_else(|| ReadError::broken(format!("the PDF has no page {n}")))?;
    let img = pages.draw(n, 72.0 * wide as f32 / w.max(1.0), TALLEST)?;
    let mut out = Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85)
        .encode_image(&img)
        .map_err(|e| ReadError::broken(format!("the picture can't be made: {e}")))?;
    Ok(out.into_inner())
}
