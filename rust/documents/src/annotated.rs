//! A copy of a PDF with its highlights and comments as the PDF format's own annotations (ADR-177): any PDF reader shows
//! them and can change them. The highlights are appended to the file's own bytes (an incremental update, as PDF programs
//! save), so everything that was in it is still there as it was. The file itself is never written.

use fusion_resources::highlights::Place;
use lopdf::{Dictionary, Document, IncrementalDocument, Object, ObjectId, Stream, dictionary};

use crate::read::ReadError;

/// A highlight to write: where, its colour, and the comments on it.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    pub id: i64,
    pub at: Place,
    pub color: String,
    pub comments: Vec<String>,
}

/// How much of a highlight's colour covers the page.
const COVER: f32 = 0.42;

/// The colours as the web app draws them (web/src/pages/file/Highlights.tsx, HL_SOLID).
fn rgb(color: &str) -> [f32; 3] {
    let hex: u32 = match color {
        "green" => 0x40_c057,
        "blue" => 0x33_9af0,
        "pink" => 0xf0_6595,
        "purple" => 0x84_5ef7,
        _ => 0xfc_c419,
    };
    [16, 8, 0].map(|by| ((hex >> by) & 0xff) as f32 / 255.0)
}

fn nums(n: &[f64]) -> Object {
    Object::Array(n.iter().map(|x| Object::Real(*x as f32)).collect())
}

fn around(rects: &[[f64; 4]]) -> Option<[f64; 4]> {
    rects.iter().copied().reduce(|a, b| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    })
}

/// What a reader that doesn't draw annotations by itself shows: the colour over the words, or a frame round the area.
fn look(m: &Mark, bounds: [f64; 4]) -> Stream {
    let [r, g, b] = rgb(&m.color);
    let mut draw = format!("/G gs {r:.4} {g:.4} {b:.4} rg {r:.4} {g:.4} {b:.4} RG 1.5 w\n");
    for [x0, y0, x1, y1] in &m.at.rects {
        // (a frame's line is drawn inside its area)
        let (inset, paint) = if m.at.area { (0.75, "S") } else { (0.0, "f") };
        draw.push_str(&format!(
            "{:.2} {:.2} {:.2} {:.2} re {paint}\n",
            x0 + inset,
            y0 + inset,
            (x1 - x0 - 2.0 * inset).max(0.1),
            (y1 - y0 - 2.0 * inset).max(0.1),
        ));
    }
    let (mode, cover) = if m.at.area {
        ("Normal", 1.0)
    } else {
        ("Multiply", COVER)
    };
    Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form", "FormType" => 1, "BBox" => nums(&bounds),
            "Group" => dictionary! { "S" => "Transparency" },
            "Resources" => dictionary! { "ExtGState" => dictionary! { "G" => dictionary! {
                "Type" => "ExtGState", "BM" => mode, "ca" => cover, "CA" => cover } } },
        },
        draw.into_bytes(),
    )
}

fn annotation(m: &Mark, page: ObjectId, bounds: [f64; 4], look: ObjectId) -> Dictionary {
    let mut d = dictionary! {
        "Type" => "Annot",
        "Subtype" => if m.at.area { "Square" } else { "Highlight" },
        "Rect" => nums(&bounds),
        "C" => Object::Array(rgb(&m.color).map(Object::Real).to_vec()),
        "CA" => if m.at.area { 1.0 } else { COVER },
        // (4: it's printed too)
        "F" => 4,
        "P" => page,
        "NM" => Object::string_literal(format!("fusion-highlight-{}", m.id)),
        "T" => Object::string_literal("Fusion"),
        "AP" => dictionary! { "N" => look },
    };
    if m.at.area {
        d.set("BS", dictionary! { "W" => 1.5 });
    } else {
        // (each rectangle's corners in the order PDF programs write them: top left, top right, bottom left, bottom right)
        let quads: Vec<f64> =
            m.at.rects
                .iter()
                .flat_map(|[x0, y0, x1, y1]| [*x0, *y1, *x1, *y1, *x0, *y0, *x1, *y0])
                .collect();
        d.set("QuadPoints", nums(&quads));
    }
    if !m.comments.is_empty() {
        d.set(
            "Contents",
            lopdf::text_string(&fusion_reads::pages::plain(&m.comments.join("\n\n"))),
        );
    }
    d
}

/// `bytes`, a PDF, with `marks` on it. One on a page the PDF doesn't have (any more) is left out.
pub fn with_marks(bytes: Vec<u8>, marks: &[Mark]) -> Result<Vec<u8>, ReadError> {
    let broken =
        |e: lopdf::Error| ReadError::broken(format!("the PDF doesn't take highlights: {e}"));
    let doc = Document::load_mem(&bytes).map_err(broken)?;
    if doc.is_encrypted() {
        return Err(ReadError::locked("the PDF is locked with a password"));
    }
    let pages = doc.get_pages();
    let mut out = IncrementalDocument::create_from(bytes, doc);
    for m in marks {
        let page = u32::try_from(m.at.page).ok().and_then(|n| pages.get(&n));
        let (Some(&page), Some(bounds)) = (page, around(&m.at.rects)) else {
            continue;
        };
        let look = out.new_document.add_object(look(m, bounds));
        let it = out
            .new_document
            .add_object(annotation(m, page, bounds, look));
        out.opt_clone_object_to_new_document(page).map_err(broken)?;
        // the page's list of annotations: its own, one it points to (shared by no other page, but copied all the same
        // so nothing else changes), or none yet
        let old = out
            .new_document
            .get_dictionary(page)
            .ok()
            .and_then(|d| d.get(b"Annots").ok().cloned());
        let mut list = match old {
            Some(Object::Array(a)) => a,
            Some(Object::Reference(id)) => out
                .get_prev_documents()
                .get_object(id)
                .and_then(Object::as_array)
                .cloned()
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        list.push(Object::Reference(it));
        out.new_document
            .get_dictionary_mut(page)
            .map_err(broken)?
            .set("Annots", Object::Array(list));
    }
    let mut to = Vec::new();
    out.save_to(&mut to)
        .map_err(|e| ReadError::broken(format!("the copy can't be written: {e}")))?;
    Ok(to)
}
