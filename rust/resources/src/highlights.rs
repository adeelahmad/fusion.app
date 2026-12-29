//! Highlights on a PDF, with comments on them (ADR-177), beside the file and never in it: words marked in one of the
//! five colours a transcript's highlights have, or an area of a page (a figure, a table, a scan's lines).
//!
//! - Where one is, is kept as the PDF counts: the page from 1, and rectangles `[x0, y0, x1, y1]` in the page's own
//!   user space (points, the origin bottom left on most pages), before the page is turned. No screen, zoom or viewer
//!   is in it, and a PDF annotation's QuadPoints are the same numbers.
//! - A highlight's number is never used again: notes hold it (`/resource/x12?highlight=7#ref=x12`).
//! - A comment is also a piece of the file's text (`resource_text`, kind `comment`), so search finds it.
//!
//! The tables are `resource_highlights` and `resource_comments` (schema v9). An area's picture is drawn from the PDF
//! when it's asked for (fusion-documents' `highlights`), not kept.

use fusion_catalogue::Store;
use fusion_catalogue::store::Db;
use fusion_config::Result;
use fusion_reads::db;
use pycompat::{Dict, Py};

use crate::model::{self, NewText, Ref};
use crate::read::resolve;
use crate::schema;

/// The colours, as a transcript's.
pub const COLORS: [&str; 5] = ["yellow", "green", "blue", "pink", "purple"];
/// The kind of a comment's piece of text.
pub const COMMENT: &str = "comment";
/// The most rectangles one highlight has: pages of small print stay far under it.
const MOST_RECTS: usize = 2000;
/// The longest quote or comment, in characters.
const LONGEST: usize = 20_000;
/// The furthest a point can be from the page's origin (a PDF page is at most 14,400 units a side).
const FURTHEST: f64 = 1_000_000.0;

fn s(x: impl Into<String>) -> Py {
    Py::Str(x.into())
}

fn int(n: i64) -> Py {
    Py::Int(n.into())
}

fn now() -> Py {
    Py::Float(fusion_catalogue::clock::time())
}

/// Where a highlight is: its file, its page (from 1) and its rectangles there.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub resource_id: i64,
    pub area: bool,
    pub page: i64,
    pub rects: Vec<[f64; 4]>,
}

fn here(st: &Store) -> Result<bool> {
    Ok(schema::here(st)?.has(schema::HIGHLIGHTS_STEP))
}

fn no_highlight() -> fusion_config::PyError {
    db::lookup_error("This highlight isn't there any more.")
}

/// The PDF `r` names: its number.
fn a_pdf(st: &Store, r: Ref) -> Result<i64> {
    let found = resolve(st, &schema::here(st)?, r)?;
    let not = || db::value_error("Only PDFs can be highlighted this way.");
    let id = found.resource_id.ok_or_else(not)?;
    let row = db::one(
        st,
        "SELECT mime, ext FROM resources WHERE id = ?",
        &[int(id)],
    )?
    .ok_or_else(|| db::lookup_error("no such resource"))?;
    let is = |k: &str, want: &str| matches!(db::at(&row, k), Py::Str(v) if v.trim_start_matches('.').eq_ignore_ascii_case(want));
    if is("mime", "application/pdf") || is("ext", "pdf") {
        Ok(id)
    } else {
        Err(not())
    }
}

fn number(v: &Py) -> Option<f64> {
    let n = match v {
        Py::Float(f) => *f,
        Py::Int(_) => db::i(v)? as f64,
        _ => return None,
    };
    (n.is_finite() && n.abs() <= FURTHEST).then_some(n)
}

/// Rectangles as sent, each with its lower corner first, to a hundredth of a point.
fn rects_of(v: Option<&Py>) -> Result<Vec<[f64; 4]>> {
    let bad = || {
        db::value_error("rects: where it is on the page, a list of [x0, y0, x1, y1] in PDF points")
    };
    let Some(Py::List(all)) = v else {
        return Err(bad());
    };
    if all.is_empty() || all.len() > MOST_RECTS {
        return Err(bad());
    }
    all.iter()
        .map(|r| {
            let Py::List(r) = r else { return Err(bad()) };
            let n: Vec<f64> = r.iter().filter_map(number).collect();
            let (&[a, b, c, d], 4) = (n.as_slice(), r.len()) else {
                return Err(bad());
            };
            let round = |x: f64| (x * 100.0).round() / 100.0;
            let out = [a.min(c), b.min(d), a.max(c), b.max(d)].map(round);
            if out[2] > out[0] && out[3] > out[1] {
                Ok(out)
            } else {
                Err(bad())
            }
        })
        .collect()
}

fn rects_py(rects: &[[f64; 4]]) -> Py {
    Py::List(
        rects
            .iter()
            .map(|r| Py::List(r.iter().map(|n| Py::Float(*n)).collect()))
            .collect(),
    )
}

fn color_of(v: &Py) -> Result<String> {
    match v {
        Py::Str(c) if COLORS.contains(&c.as_str()) => Ok(c.clone()),
        _ => Err(db::value_error(format!(
            "color: one of {}",
            COLORS.join(", ")
        ))),
    }
}

fn words(v: Option<&Py>, what: &str) -> Result<Option<String>> {
    let text = match v {
        None | Some(Py::None) => return Ok(None),
        Some(Py::Str(t)) => t.trim(),
        Some(_) => return Err(db::value_error(format!("{what}: text"))),
    };
    if text.chars().count() > LONGEST {
        return Err(db::value_error(format!(
            "{what}: at most {LONGEST} characters. Put a longer one in the file's notes."
        )));
    }
    Ok((!text.is_empty()).then(|| text.to_string()))
}

/// Rows as they're answered: rectangles as numbers, the area's picture's address, the comments.
fn shown(st: &Store, rows: Vec<Dict>) -> Result<Vec<Py>> {
    let ids: Vec<i64> = rows.iter().filter_map(|r| db::i(db::at(r, "id"))).collect();
    let mut said: std::collections::HashMap<i64, Vec<Py>> = std::collections::HashMap::new();
    for some in ids.chunks(500) {
        for mut c in db::all(
            st,
            &format!(
                "SELECT highlight_id, id, text, created, updated FROM resource_comments WHERE highlight_id IN ({}) \
                 ORDER BY id",
                db::marks(some.len())
            ),
            &db::ints(some),
        )? {
            let of = db::i(db::at(&c, "highlight_id")).unwrap_or(0);
            c.remove_str("highlight_id");
            said.entry(of).or_default().push(Py::Dict(c));
        }
    }
    Ok(rows
        .into_iter()
        .map(|mut r| {
            let id = db::i(db::at(&r, "id")).unwrap_or(0);
            let rid = db::i(db::at(&r, "resource_id")).unwrap_or(0);
            let rects = db::loads(db::at(&r, "rects")).unwrap_or(Py::List(Vec::new()));
            db::set(&mut r, "rects", rects);
            db::set(&mut r, "ref", s(format!("x{rid}")));
            let image = if *db::at(&r, "kind") == s("area") {
                s(format!("/api/resource-highlights/{id}/image"))
            } else {
                Py::None
            };
            db::set(&mut r, "image", image);
            db::set(
                &mut r,
                "comments",
                Py::List(said.remove(&id).unwrap_or_default()),
            );
            Py::Dict(r)
        })
        .collect())
}

const COLUMNS: &str = "h.id, h.resource_id, COALESCE(r.title, r.name) AS title, h.kind, h.page, h.rects, h.quote, h.color, \
                       h.created, h.updated FROM resource_highlights h JOIN resources r ON r.id = h.resource_id";

/// A PDF's highlights, in the order of its pages, each from the top down (as the rectangles say, on a page that
/// isn't turned).
pub fn list(st: &Store, r: Ref) -> Result<Vec<Py>> {
    let found = resolve(st, &schema::here(st)?, r)?;
    let Some(id) = found.resource_id.filter(|_| here(st).unwrap_or(false)) else {
        return Ok(Vec::new());
    };
    let mut rows = db::all(
        st,
        &format!("SELECT {COLUMNS} WHERE h.resource_id = ? ORDER BY h.page, h.id"),
        &[int(id)],
    )?;
    let top = |r: &Dict| -> (i64, f64) {
        let first = match db::loads(db::at(r, "rects")) {
            Some(Py::List(l)) => l.iter().find_map(|x| match x {
                Py::List(x) => x.get(3).and_then(number),
                _ => None,
            }),
            _ => None,
        };
        (db::i(db::at(r, "page")).unwrap_or(0), -first.unwrap_or(0.0))
    };
    rows.sort_by(|a, b| {
        let (a, b) = (top(a), top(b));
        a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
    });
    shown(st, rows)
}

/// One highlight.
pub fn get(st: &Store, id: i64) -> Result<Py> {
    if !here(st)? {
        return Err(no_highlight());
    }
    let row = db::one(st, &format!("SELECT {COLUMNS} WHERE h.id = ?"), &[int(id)])?
        .ok_or_else(no_highlight)?;
    shown(st, vec![row])?.pop().ok_or_else(no_highlight)
}

/// Where a highlight is, for its picture.
pub fn place(st: &Store, id: i64) -> Result<Place> {
    if !here(st)? {
        return Err(no_highlight());
    }
    let row = db::one(
        st,
        "SELECT resource_id, kind, page, rects FROM resource_highlights WHERE id = ?",
        &[int(id)],
    )?
    .ok_or_else(no_highlight)?;
    Ok(Place {
        resource_id: db::i(db::at(&row, "resource_id")).unwrap_or(0),
        area: *db::at(&row, "kind") == s("area"),
        page: db::i(db::at(&row, "page")).unwrap_or(0),
        rects: rects_of(db::loads(db::at(&row, "rects")).as_ref())?,
    })
}

/// A new highlight on a PDF: `{kind: text or area, page, rects, quote (for words), color?, comment?}`.
pub fn add(st: &Store, r: Ref, d: &Dict) -> Result<Py> {
    let rid = a_pdf(st, r)?;
    let kind = match d.get_str("kind") {
        None | Some(Py::None) => "text",
        Some(Py::Str(k)) if k == "text" => "text",
        Some(Py::Str(k)) if k == "area" => "area",
        Some(_) => return Err(db::value_error("kind: text or area")),
    };
    let page = d
        .get_str("page")
        .and_then(db::i)
        .filter(|p| (1..=100_000).contains(p))
        .ok_or_else(|| db::value_error("page: the page's number, from 1"))?;
    let rects = rects_of(d.get_str("rects"))?;
    if kind == "area" && rects.len() != 1 {
        return Err(db::value_error("rects: an area is one rectangle"));
    }
    let quote = words(d.get_str("quote"), "quote")?;
    if kind == "text" && quote.is_none() {
        return Err(db::value_error("quote: the words that are highlighted"));
    }
    let color = match d.get_str("color") {
        None | Some(Py::None) => "yellow".to_string(),
        Some(c) => color_of(c)?,
    };
    let comment = words(d.get_str("comment"), "comment")?;
    schema::ensure(st)?;
    let id = model::in_txn(st, |tx| {
        let id = tx
            .execute(
                "INSERT INTO resource_highlights(resource_id, kind, page, rects, quote, color, created) \
                 VALUES (?, ?, ?, ?, ?, ?, ?)",
                &[
                    int(rid),
                    s(kind),
                    int(page),
                    s(db::dumps(&rects_py(&rects))),
                    quote.map_or(Py::None, s),
                    s(color),
                    now(),
                ],
            )?
            .lastrowid;
        if let Some(text) = &comment {
            comment_in(tx, id, rid, page, text)?;
        }
        Ok(id)
    })?;
    get(st, id)
}

fn comment_in(tx: &mut Db, highlight: i64, rid: i64, page: i64, text: &str) -> Result<()> {
    let piece = model::add_text_in(
        tx,
        &NewText {
            resource_id: rid,
            derivative_id: None,
            kind: COMMENT.into(),
            t0: None,
            page: Some(page),
            lang: None,
            // (found by the words as they read: `@Anna`, not the link a mention is kept as)
            text: fusion_reads::pages::plain(text),
        },
    )?;
    tx.execute(
        "INSERT INTO resource_comments(highlight_id, text_id, text, created) VALUES (?, ?, ?, ?)",
        &[int(highlight), int(piece), s(text), now()],
    )?;
    Ok(())
}

/// A highlight's colour changed.
pub fn recolor(st: &Store, id: i64, d: &Dict) -> Result<Py> {
    get(st, id)?;
    let color = color_of(d.get_str("color").unwrap_or(&Py::None))?;
    db::exec(
        st,
        "UPDATE resource_highlights SET color = ?, updated = ? WHERE id = ?",
        &[s(color), now(), int(id)],
    )?;
    db::commit(st)?;
    get(st, id)
}

/// A highlight taken off, with its comments: what it was.
pub fn remove(st: &Store, id: i64) -> Result<Py> {
    let was = get(st, id)?;
    model::in_txn(st, |tx| {
        tx.execute(
            "DELETE FROM resource_text WHERE id IN (SELECT text_id FROM resource_comments WHERE highlight_id = ?)",
            &[int(id)],
        )?;
        tx.execute(
            "DELETE FROM resource_comments WHERE highlight_id = ?",
            &[int(id)],
        )?;
        tx.execute("DELETE FROM resource_highlights WHERE id = ?", &[int(id)])?;
        Ok(())
    })?;
    Ok(was)
}

fn comment_text(d: &Dict) -> Result<String> {
    words(d.get_str("text"), "text")?.ok_or_else(|| db::value_error("Write the comment first."))
}

/// A comment on a highlight: the highlight as it is now.
pub fn comment(st: &Store, highlight: i64, d: &Dict) -> Result<Py> {
    let text = comment_text(d)?;
    let at = place(st, highlight)?;
    model::in_txn(st, |tx| {
        comment_in(tx, highlight, at.resource_id, at.page, &text)
    })?;
    get(st, highlight)
}

/// The highlight a comment is on, and its piece of text.
fn comment_row(st: &Store, id: i64) -> Result<(i64, Py)> {
    let gone = || db::lookup_error("This comment isn't there any more.");
    if !here(st)? {
        return Err(gone());
    }
    let row = db::one(
        st,
        "SELECT highlight_id, text_id FROM resource_comments WHERE id = ?",
        &[int(id)],
    )?
    .ok_or_else(gone)?;
    Ok((
        db::i(db::at(&row, "highlight_id")).ok_or_else(gone)?,
        db::at(&row, "text_id").clone(),
    ))
}

/// A comment's words changed: its highlight as it is now.
pub fn comment_edit(st: &Store, id: i64, d: &Dict) -> Result<Py> {
    let text = comment_text(d)?;
    let (highlight, piece) = comment_row(st, id)?;
    model::in_txn(st, |tx| {
        tx.execute(
            "UPDATE resource_comments SET text = ?, updated = ? WHERE id = ?",
            &[s(text.clone()), now(), int(id)],
        )?;
        tx.execute(
            "UPDATE resource_text SET text = ? WHERE id = ?",
            &[s(fusion_reads::pages::plain(&text)), piece],
        )?;
        Ok(())
    })?;
    get(st, highlight)
}

/// A comment deleted: its highlight as it is now.
pub fn comment_remove(st: &Store, id: i64) -> Result<Py> {
    let (highlight, piece) = comment_row(st, id)?;
    model::in_txn(st, |tx| {
        tx.execute("DELETE FROM resource_text WHERE id = ?", &[piece])?;
        tx.execute("DELETE FROM resource_comments WHERE id = ?", &[int(id)])?;
        Ok(())
    })?;
    get(st, highlight)
}
