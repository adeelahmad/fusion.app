//! The page layout workflow (ADR-126): `document-layout`, by hand over any document (the `document` flow runs
//! the same nodes on each new one): Page layout, then Reading order, Tables and Fields side by side.

use fusion_flow::Flow;
use serde_json::{Value, json};

pub const DOCUMENT_LAYOUT: &str = "document-layout";

pub fn document_layout_json() -> Value {
    json!({
        "format": 1,
        "id": DOCUMENT_LAYOUT,
        "version": 1,
        "title": "Page layout: reading order, tables and fields",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["document"]},
        "nodes": [
            {"id": "text", "step": "doc.text", "title": "Document text"},
            {"id": "ocr", "step": "doc.ocr", "title": "Read scanned pages (OCR)"},
            {"id": "layout", "step": "doc.layout", "title": "Page layout"},
            {"id": "reading", "step": "doc.reading_order", "title": "Reading order"},
            {"id": "tables", "step": "doc.tables", "title": "Tables"},
            {"id": "fields", "step": "doc.fields", "title": "Fields (keys and values)"}
        ],
        "edges": [
            {"from": "text.pages", "to": "ocr.pages"},
            {"from": "layout.layout", "to": "reading.layout"},
            {"from": "layout.layout", "to": "tables.layout"},
            {"from": "layout.layout", "to": "fields.layout"},
            {"from": "ocr.pages", "to": "fields.ocr"}
        ],
        "layout": {"nodes": {"text": {"x": 0, "y": 140}, "ocr": {"x": 260, "y": 140},
                             "layout": {"x": 0, "y": 0}, "reading": {"x": 260, "y": -140},
                             "tables": {"x": 260, "y": 0}, "fields": {"x": 520, "y": 70}}}
    })
}

/// The page layout flows.
pub fn flows() -> Vec<Flow> {
    match Flow::from_json(&document_layout_json().to_string()) {
        Ok(f) => vec![f],
        Err(p) => {
            fusion_reads::logs::warning(&format!("page layout: its flow doesn't read: {p:?}"));
            Vec::new()
        }
    }
}
