//! The picture of a highlight on a PDF (ADR-177): `GET /api/resource-highlights/{id}/image` draws the highlighted part
//! of the page from the PDF itself each time, so nothing more is kept than where it is. And the copy of a PDF with its
//! highlights in it: `GET /api/resources/{id}/annotated`.

use std::io::Cursor;
use std::sync::Arc;

use fusion_config::{PyError, Result};
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use fusion_resources::{Ref, highlights};
use pycompat::Py;

use crate::annotated::Mark;
use crate::pdf::Pages;

pub const ROUTES: [&str; 2] = [
    "GET /api/resource-highlights/{id}/image",
    "GET /api/resources/{id}/annotated",
];

/// Sharp on a screen with two pixels to a point, and no bigger than a note needs.
const DPI: f32 = 180.0;
const MAX_SIDE: u32 = 4000;

pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    match route {
        "GET /api/resource-highlights/{id}/image" => Some(image(api, req)),
        "GET /api/resources/{id}/annotated" => Some(copy(api, req)),
        _ => None,
    }
}

fn not_here() -> PyError {
    PyError::new(
        "LookupError",
        "The PDF isn't on this computer now. Connect the disk it's on, or bring it back from its store, and try again.",
    )
}

/// The PDF as it is, with its highlights and comments added as PDF annotations, to download.
fn copy(api: &Arc<Api>, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    let r = Ref::parse(req.param("id"))?;
    let marks = highlights::list(&st, r)?
        .iter()
        .map(|h| {
            let (id, color, comments) = said(h)?;
            Ok(Mark {
                id,
                at: highlights::place(&st, id)?,
                color,
                comments,
            })
        })
        .collect::<Result<Vec<Mark>>>()?;
    let Ref::Resource(rid) = r else {
        return Err(PyError::new("ValueError", "This isn't a PDF."));
    };
    let file = fusion_steps::pictures::file_of(api, &st, rid).ok_or_else(not_here)?;
    let bytes = std::fs::read(file.path())
        .map_err(|e| PyError::new("OSError", format!("The PDF can't be read: {e}.")))?;
    let body = crate::annotated::with_marks(bytes, &marks)
        .map_err(|e| PyError::new("ValueError", format!("The copy can't be made: {e}.")))?;
    let name = db::one(
        &st,
        "SELECT name FROM resources WHERE id = ?",
        &[Py::Int(rid.into())],
    )?
    .map(|r| fusion_reads::py::str_or_empty(db::at(&r, "name")))
    .filter(|n| !n.is_empty())
    .unwrap_or_else(|| format!("{r}.pdf"));
    let stem = match name.char_indices().rev().nth(3) {
        Some((i, _)) if name[i..].eq_ignore_ascii_case(".pdf") => &name[..i],
        _ => name.as_str(),
    };
    Ok(Reply::Raw {
        status: 200,
        headers: vec![
            ("Content-Type".into(), "application/pdf".into()),
            ("Cache-Control".into(), "private, no-store".into()),
            (
                "Content-Disposition".into(),
                named(&format!("{stem} (annotated).pdf")),
            ),
        ],
        body,
    })
}

/// A highlight's number, its colour and the words of its comments.
fn said(h: &Py) -> Result<(i64, String, Vec<String>)> {
    let Py::Dict(d) = h else {
        return Err(PyError::new("RuntimeError", "a highlight that isn't one"));
    };
    let comments = match db::at(d, "comments") {
        Py::List(l) => l
            .iter()
            .filter_map(|c| match c {
                Py::Dict(c) => Some(db::at(c, "text").to_str()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    Ok((
        db::i(db::at(d, "id")).unwrap_or(0),
        db::at(d, "color").to_str(),
        comments,
    ))
}

/// A download's name: plain letters for every browser, and as it's written for those that take any language.
fn named(name: &str) -> String {
    let plain: String = name
        .chars()
        .map(|c| match c {
            ' '..='~' if !matches!(c, '"' | '\\' | '%') => c,
            _ => '_',
        })
        .collect();
    let mut any = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-._".contains(&b) {
            any.push(char::from(b));
        } else {
            any.push_str(&format!("%{b:02X}"));
        }
    }
    format!("attachment; filename=\"{plain}\"; filename*=UTF-8''{any}")
}

fn image(api: &Arc<Api>, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    let at = highlights::place(&st, req.int_param("id")?)?;
    let file = fusion_steps::pictures::file_of(api, &st, at.resource_id).ok_or_else(not_here)?;
    let all = at.rects.iter().copied().reduce(|a, b| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    });
    let rect = all.ok_or_else(|| PyError::new("LookupError", "This highlight has no place."))?;
    let page = usize::try_from(at.page).unwrap_or(0);
    let drawn = Pages::open(file.path())
        .and_then(|p| p.draw_part(page, rect, DPI, MAX_SIDE))
        .map_err(|e| PyError::new("ValueError", format!("The picture can't be drawn: {e}.")))?;
    let mut png = Cursor::new(Vec::new());
    drawn
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|e| PyError::new("RuntimeError", format!("The picture can't be made: {e}.")))?;
    Ok(Reply::Raw {
        status: 200,
        headers: vec![
            ("Content-Type".into(), "image/png".into()),
            ("Cache-Control".into(), "private, max-age=3600".into()),
        ],
        body: png.into_inner(),
    })
}
