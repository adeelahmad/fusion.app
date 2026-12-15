//! A document's layout as Fusion keeps it (the `layout` value `doc.layout` passes on): pages, the regions the
//! layout model found in reading order, tables as rows, the key/value pairs docling linked, and the text layer's
//! lines. Read from docling's own JSON (DoclingDocument, schema 1.x), so the other nodes never depend on
//! docling's Rust types. Boxes are `[x, y, w, h]` as fractions of the page, from its top left (ADR-044's results
//! box).

use serde_json::{Map, Value, json};

/// One page's size in points.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub n: i64,
    pub width: f64,
    pub height: f64,
}

/// A region the layout model found: a heading, a paragraph, a list item, a table, a picture...
#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    /// docling's reference (`texts/3`, `tables/0`, `pictures/1`).
    pub id: String,
    /// docling's label: title, section_header, text, list_item, caption, footnote, page_header, page_footer,
    /// formula, code, checkbox_selected, checkbox_unselected, table, document_index, picture, form,
    /// key_value_region.
    pub label: String,
    pub text: String,
    pub page: i64,
    pub bbox: [f64; 4],
    /// A heading's level (1 the highest).
    pub level: Option<i64>,
    /// Page headers and footers (`furniture`): not read as part of the text.
    pub furniture: bool,
}

/// A table as rows of cells.
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub id: String,
    pub page: i64,
    pub bbox: [f64; 4],
    pub caption: String,
    pub rows: Vec<Vec<String>>,
    /// How many of the first rows are column headings.
    pub header_rows: usize,
}

/// A key and its value as docling's key/value or form items linked them.
#[derive(Clone, Debug, PartialEq)]
pub struct Pair {
    pub key: String,
    pub value: String,
    pub page: i64,
    pub bbox: Option<[f64; 4]>,
}

/// A line of the page's own text (a PDF's text layer, or OCR's), with where it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub page: i64,
    pub text: String,
    pub bbox: [f64; 4],
}

/// The whole layout.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub pages: Vec<Page>,
    /// In docling's reading order (body first, then page headers and footers).
    pub regions: Vec<Region>,
    pub tables: Vec<Table>,
    pub pairs: Vec<Pair>,
    pub lines: Vec<Line>,
    /// Why there is nothing (a document that isn't a PDF), or empty.
    pub note: String,
}

fn f(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(0.0)
}

fn round(x: f64) -> f64 {
    (x * 10_000.0).round() / 10_000.0
}

/// A docling box (`{l, t, r, b, coord_origin}` in points) as fractions of a `width` x `height` page.
pub fn frac_box(b: &Value, width: f64, height: f64) -> [f64; 4] {
    let (w, h) = (width.max(1.0), height.max(1.0));
    let (l, t, r, bot) = (f(b, "l"), f(b, "t"), f(b, "r"), f(b, "b"));
    let bottom_left = b.get("coord_origin").and_then(Value::as_str) == Some("BOTTOMLEFT");
    let (top, bottom) = if bottom_left {
        (h - t, h - bot)
    } else {
        (t, bot)
    };
    let (x0, x1) = (l.min(r), l.max(r));
    let (y0, y1) = (top.min(bottom), top.max(bottom));
    [
        round((x0 / w).clamp(0.0, 1.0)),
        round((y0 / h).clamp(0.0, 1.0)),
        round(((x1 - x0) / w).clamp(0.0, 1.0)),
        round(((y1 - y0) / h).clamp(0.0, 1.0)),
    ]
}

fn pages_of(doc: &Value) -> Vec<Page> {
    let mut pages: Vec<Page> = doc
        .get("pages")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .map(|(k, p)| Page {
                    n: p.get("page_no")
                        .and_then(Value::as_i64)
                        .or_else(|| k.parse().ok())
                        .unwrap_or(1),
                    width: p
                        .pointer("/size/width")
                        .and_then(Value::as_f64)
                        .unwrap_or(612.0),
                    height: p
                        .pointer("/size/height")
                        .and_then(Value::as_f64)
                        .unwrap_or(792.0),
                })
                .collect()
        })
        .unwrap_or_default();
    pages.sort_by_key(|p| p.n);
    pages
}

fn page_size(pages: &[Page], n: i64) -> (f64, f64) {
    pages
        .iter()
        .find(|p| p.n == n)
        .map_or((612.0, 792.0), |p| (p.width, p.height))
}

/// The first place an item is (page, box).
fn where_of(item: &Value, pages: &[Page]) -> (i64, [f64; 4]) {
    let Some(prov) = item
        .get("prov")
        .and_then(Value::as_array)
        .and_then(|p| p.first())
    else {
        return (1, [0.0; 4]);
    };
    let n = prov.get("page_no").and_then(Value::as_i64).unwrap_or(1);
    let (w, h) = page_size(pages, n);
    (n, prov.get("bbox").map_or([0.0; 4], |b| frac_box(b, w, h)))
}

/// A `{"$ref": "#/texts/3"}` as `texts/3`.
fn ref_of(v: &Value) -> Option<&str> {
    v.get("$ref")
        .and_then(Value::as_str)
        .map(|r| r.trim_start_matches("#/"))
}

/// The item a reference names (`texts/3` → `doc.texts[3]`).
fn item<'a>(doc: &'a Value, r: &str) -> Option<&'a Value> {
    let (list, i) = r.split_once('/')?;
    doc.get(list)?.as_array()?.get(i.parse::<usize>().ok()?)
}

/// The references under `node` in reading order, groups opened (a list's items, an inline group's parts).
fn walk(doc: &Value, node: &Value, out: &mut Vec<String>, depth: usize) {
    if depth > 64 {
        return;
    }
    for child in node
        .get("children")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(r) = ref_of(child) else { continue };
        if r.starts_with("groups/") {
            if let Some(g) = item(doc, r) {
                walk(doc, g, out, depth + 1);
            }
        } else {
            out.push(r.to_string());
            // a text's own children (a list item's sub-list, a picture's caption is not a child)
            if let Some(it) = item(doc, r) {
                walk(doc, it, out, depth + 1);
            }
        }
    }
}

fn table_of(id: &str, t: &Value, doc: &Value, pages: &[Page]) -> Table {
    let (page, bbox) = where_of(t, pages);
    let data = t.get("data").cloned().unwrap_or(Value::Null);
    let cells = data
        .get("table_cells")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let idx = |c: &Value, k: &str| c.get(k).and_then(Value::as_u64).unwrap_or(0) as usize;
    let rows_n = data
        .get("num_rows")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or_else(|| {
            cells
                .iter()
                .map(|c| idx(c, "end_row_offset_idx"))
                .max()
                .unwrap_or(0)
        })
        .min(5000);
    let cols_n = data
        .get("num_cols")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or_else(|| {
            cells
                .iter()
                .map(|c| idx(c, "end_col_offset_idx"))
                .max()
                .unwrap_or(0)
        })
        .min(500);
    let mut rows = vec![vec![String::new(); cols_n]; rows_n];
    // a row is a heading row when the model marked any of its cells a column heading
    let mut header = vec![false; rows_n];
    let mut filled = vec![false; rows_n];
    for c in &cells {
        let (r, col) = (
            idx(c, "start_row_offset_idx"),
            idx(c, "start_col_offset_idx"),
        );
        if r >= rows_n || col >= cols_n {
            continue;
        }
        let text = c
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if !text.is_empty() {
            filled[r] = true;
            if c.get("column_header").and_then(Value::as_bool) == Some(true) {
                header[r] = true;
            }
        }
        rows[r][col] = text;
    }
    let header_rows = (0..rows_n).take_while(|&r| filled[r] && header[r]).count();
    let caption = t
        .get("captions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| ref_of(c).and_then(|r| item(doc, r)))
        .filter_map(|c| c.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join(" ");
    Table {
        id: id.to_string(),
        page,
        bbox,
        caption,
        rows,
        header_rows,
    }
}

/// The key/value pairs of docling's `key_value_items` and `form_items` (a graph of key and value cells, linked
/// `to_value`).
fn pairs_of(doc: &Value, pages: &[Page]) -> Vec<Pair> {
    let mut out = Vec::new();
    for list in ["key_value_items", "form_items"] {
        for it in doc
            .get(list)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(graph) = it.get("graph") else {
                continue;
            };
            let cells: Vec<&Value> = graph
                .get("cells")
                .and_then(Value::as_array)
                .map(|c| c.iter().collect())
                .unwrap_or_default();
            let cell = |id: u64| {
                cells
                    .iter()
                    .find(|c| c.get("cell_id").and_then(Value::as_u64) == Some(id))
            };
            for link in graph
                .get("links")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if link.get("label").and_then(Value::as_str) != Some("to_value") {
                    continue;
                }
                let (Some(k), Some(v)) = (
                    link.get("source_cell_id")
                        .and_then(Value::as_u64)
                        .and_then(cell),
                    link.get("target_cell_id")
                        .and_then(Value::as_u64)
                        .and_then(cell),
                ) else {
                    continue;
                };
                let text = |c: &Value| {
                    c.get("text")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string()
                };
                let (key, value) = (text(k), text(v));
                if key.is_empty() {
                    continue;
                }
                let (page, bbox) = match k.get("prov") {
                    Some(p) if p.get("page_no").is_some() => {
                        let n = p.get("page_no").and_then(Value::as_i64).unwrap_or(1);
                        let (w, h) = page_size(pages, n);
                        (n, p.get("bbox").map(|b| frac_box(b, w, h)))
                    }
                    _ => {
                        let (n, b) = where_of(it, pages);
                        (n, Some(b))
                    }
                };
                out.push(Pair {
                    key,
                    value,
                    page,
                    bbox,
                });
            }
        }
    }
    out
}

impl Layout {
    /// The layout of docling's JSON (`DoclingDocument::export_to_json_value`).
    pub fn from_docling(doc: &Value) -> Layout {
        let pages = pages_of(doc);
        let mut order = Vec::new();
        if let Some(body) = doc.get("body") {
            walk(doc, body, &mut order, 0);
        }
        let mut furniture = Vec::new();
        if let Some(fur) = doc.get("furniture") {
            walk(doc, fur, &mut furniture, 0);
        }
        let mut regions = Vec::new();
        let mut tables = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (r, is_furniture) in order
            .iter()
            .map(|r| (r, false))
            .chain(furniture.iter().map(|r| (r, true)))
        {
            if !seen.insert(r.clone()) {
                continue;
            }
            let Some(it) = item(doc, r) else { continue };
            let (page, bbox) = where_of(it, &pages);
            let label = it
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("text")
                .to_string();
            let mut text = it
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if r.starts_with("tables/") {
                let t = table_of(r, it, doc, &pages);
                if text.is_empty() {
                    text = t.caption.clone();
                }
                tables.push(t);
            }
            let furniture = is_furniture
                || matches!(label.as_str(), "page_header" | "page_footer")
                || it.get("content_layer").and_then(Value::as_str) == Some("furniture");
            regions.push(Region {
                id: r.clone(),
                label,
                text,
                page,
                bbox,
                level: it.get("level").and_then(Value::as_i64),
                furniture,
            });
        }
        Layout {
            pairs: pairs_of(doc, &pages),
            pages,
            regions,
            tables,
            lines: Vec::new(),
            note: String::new(),
        }
    }

    /// As the `layout` value nodes pass on.
    pub fn to_json(&self) -> Value {
        json!({
            "pages": self.pages.iter().map(|p| json!({"n": p.n, "width": p.width, "height": p.height})).collect::<Vec<_>>(),
            "regions": self.regions.iter().map(|r| {
                let mut o = Map::new();
                o.insert("id".into(), json!(r.id));
                o.insert("label".into(), json!(r.label));
                o.insert("text".into(), json!(r.text));
                o.insert("page".into(), json!(r.page));
                o.insert("box".into(), json!(r.bbox));
                if let Some(l) = r.level {
                    o.insert("level".into(), json!(l));
                }
                if r.furniture {
                    o.insert("furniture".into(), json!(true));
                }
                Value::Object(o)
            }).collect::<Vec<_>>(),
            "tables": self.tables.iter().map(|t| json!({
                "id": t.id, "page": t.page, "box": t.bbox, "caption": t.caption,
                "header_rows": t.header_rows, "rows": t.rows,
            })).collect::<Vec<_>>(),
            "pairs": self.pairs.iter().map(|p| json!({"key": p.key, "value": p.value, "page": p.page, "box": p.bbox})).collect::<Vec<_>>(),
            "lines": self.lines.iter().map(|l| json!({"page": l.page, "text": l.text, "box": l.bbox})).collect::<Vec<_>>(),
            "note": self.note,
        })
    }

    /// Read back from [`Layout::to_json`] (a node's `layout` input); anything missing is empty.
    pub fn from_json(v: &Value) -> Layout {
        let arr = |k: &str| {
            v.get(k)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        let s = |o: &Value, k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let i = |o: &Value, k: &str| o.get(k).and_then(Value::as_i64).unwrap_or(1);
        let bx = |o: &Value| -> Option<[f64; 4]> {
            let a = o.get("box")?.as_array()?;
            if a.len() != 4 {
                return None;
            }
            Some([
                a[0].as_f64()?,
                a[1].as_f64()?,
                a[2].as_f64()?,
                a[3].as_f64()?,
            ])
        };
        Layout {
            pages: arr("pages")
                .iter()
                .map(|p| Page {
                    n: i(p, "n"),
                    width: f(p, "width"),
                    height: f(p, "height"),
                })
                .collect(),
            regions: arr("regions")
                .iter()
                .map(|r| Region {
                    id: s(r, "id"),
                    label: s(r, "label"),
                    text: s(r, "text"),
                    page: i(r, "page"),
                    bbox: bx(r).unwrap_or([0.0; 4]),
                    level: r.get("level").and_then(Value::as_i64),
                    furniture: r.get("furniture").and_then(Value::as_bool).unwrap_or(false),
                })
                .collect(),
            tables: arr("tables")
                .iter()
                .map(|t| Table {
                    id: s(t, "id"),
                    page: i(t, "page"),
                    bbox: bx(t).unwrap_or([0.0; 4]),
                    caption: s(t, "caption"),
                    header_rows: t.get("header_rows").and_then(Value::as_u64).unwrap_or(0) as usize,
                    rows: t
                        .get("rows")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .map(|row| {
                            row.as_array()
                                .into_iter()
                                .flatten()
                                .map(|c| c.as_str().unwrap_or("").to_string())
                                .collect()
                        })
                        .collect(),
                })
                .collect(),
            pairs: arr("pairs")
                .iter()
                .map(|p| Pair {
                    key: s(p, "key"),
                    value: s(p, "value"),
                    page: i(p, "page"),
                    bbox: bx(p),
                })
                .collect(),
            lines: arr("lines")
                .iter()
                .map(|l| Line {
                    page: i(l, "page"),
                    text: s(l, "text"),
                    bbox: bx(l).unwrap_or([0.0; 4]),
                })
                .collect(),
            note: s(v, "note"),
        }
    }
}
