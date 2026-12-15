//! Reading order (`doc.reading_order`): the layout's regions as one reads them, and as Markdown.
//!
//! docling orders the text regions; a table or a picture it puts after them (as it can, on a page where it
//! found the text first) is moved to where it stands on the page: before the first region below it in its
//! column.

use crate::model::{Layout, Region, Table};

/// Tables and pictures: what is placed by where it stands.
fn floats(label: &str) -> bool {
    matches!(label, "table" | "document_index" | "picture" | "chart")
}

fn overlaps_x(a: &[f64; 4], b: &[f64; 4]) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2]
}

/// Whether `r` stands in the other column of a two-column page from `f` (`f` on one half, `r` on the other and
/// not under it). A float across the middle has no column: any region below it follows it.
fn other_column(r: &[f64; 4], f: &[f64; 4]) -> bool {
    let left = |b: &[f64; 4]| b[0] + b[2] <= 0.55;
    let right = |b: &[f64; 4]| b[0] >= 0.45;
    !overlaps_x(r, f) && ((left(f) && right(r)) || (right(f) && left(r)))
}

/// The regions in reading order, page headers and footers left out.
pub fn ordered(layout: &Layout) -> Vec<Region> {
    let (fl, mut out): (Vec<Region>, Vec<Region>) = layout
        .regions
        .iter()
        .filter(|r| !r.furniture)
        .cloned()
        .partition(|r| floats(&r.label));
    for f in fl {
        let at = out.iter().position(|r| {
            r.page > f.page
                || (r.page == f.page && r.bbox[1] >= f.bbox[1] && !other_column(&r.bbox, &f.bbox))
        });
        match at {
            Some(i) => out.insert(i, f),
            None => out.push(f),
        }
    }
    out
}

fn cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

/// A table as a Markdown table (the header row is the first, or an empty one).
pub fn table_markdown(t: &Table) -> String {
    let cols = t.rows.iter().map(Vec::len).max().unwrap_or(0);
    if cols == 0 {
        return String::new();
    }
    let line = |row: &[String]| {
        let mut cells: Vec<String> = row.iter().map(|c| cell(c)).collect();
        cells.resize(cols, String::new());
        format!("| {} |", cells.join(" | "))
    };
    let mut out = Vec::new();
    let (head, body) = if t.header_rows > 0 {
        (t.rows[0].clone(), &t.rows[1..])
    } else {
        (vec![String::new(); cols], &t.rows[..])
    };
    out.push(line(&head));
    out.push(format!("|{}|", vec!["---"; cols].join("|")));
    for r in body {
        out.push(line(r));
    }
    out.join("\n")
}

/// The regions as Markdown, in order.
pub fn markdown(layout: &Layout, regions: &[Region]) -> String {
    let mut out: Vec<String> = Vec::new();
    for r in regions {
        let text = r.text.trim();
        let block = match r.label.as_str() {
            "title" => format!("# {text}"),
            "section_header" => {
                let level = r.level.unwrap_or(1).clamp(1, 5) as usize;
                format!("{} {text}", "#".repeat(level + 1))
            }
            "list_item" => format!("- {}", text.trim_start_matches(['-', '•', '*', '·']).trim()),
            "checkbox_selected" => format!("- [x] {text}"),
            "checkbox_unselected" => format!("- [ ] {text}"),
            "code" => format!("```\n{text}\n```"),
            "formula" => format!("$${text}$$"),
            "table" | "document_index" => {
                let md = layout
                    .tables
                    .iter()
                    .find(|t| t.id == r.id)
                    .map(table_markdown)
                    .unwrap_or_default();
                if md.is_empty() {
                    continue;
                }
                md
            }
            "picture" | "chart" => {
                if text.is_empty() {
                    "<!-- picture -->".to_string()
                } else {
                    format!("<!-- picture: {text} -->")
                }
            }
            _ if text.is_empty() => continue,
            _ => text.to_string(),
        };
        out.push(block);
    }
    out.join("\n\n")
}
