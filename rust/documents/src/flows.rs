//! The built-in document flows.
//!
//! - `document`: for each new document (a watched folder's, an email's attachment, an upload): its details, its
//!   text, OCR of the pages that have none, its pieces, its text kept for search by meaning (`text.embed`), the facts and questions in it (`text.facts`, v3, ADR-118), its language (`lang.detect`) and the names it says (`text.names`, v4, ADR-121), and its page layout with its reading order, tables and fields (`doc.layout`, `doc.reading_order`, `doc.tables`, `doc.fields`, v5, ADR-126). Off for a source whose `flows` say `"document": false`;
//!   only taken from folders whose `kinds` include `document` (ADR-060). Run by hand over older ones.
//! - `document-pdf`: by hand: OCR of pages without text, then a searchable PDF/A of the document.
//! - `dataset-pdf-qa` (ADR-090): by hand: each page drawn, then questions and answers about it from a vision model
//!   (`data.image_qa`), split, reviewed, frozen and exported into the dataset `image-qa`.

use fusion_flow::Flow;
use serde_json::{Value, json};

/// Their ids.
pub const DOCUMENT: &str = "document";
pub const DOCUMENT_PDF: &str = "document-pdf";
pub const DATASET_PDF_QA: &str = "dataset-pdf-qa";

pub fn document_json() -> Value {
    json!({
        "format": 1,
        "id": DOCUMENT,
        "version": 5,
        "title": "Documents (PDF, Word, Excel, PowerPoint, EPUB, Markdown, text)",
        "enabled": true,
        "triggers": ["resource.added", "manual"],
        "takes": {"op": "kind", "any": ["document"]},
        "nodes": [
            {"id": "meta", "step": "doc.meta", "title": "Document details"},
            {"id": "text", "step": "doc.text", "title": "Document text"},
            {"id": "ocr", "step": "doc.ocr", "title": "Read scanned pages (OCR)"},
            {"id": "split", "step": "doc.split", "title": "Split into parts"},
            {"id": "meaning", "step": "text.embed", "title": "Index text by meaning"},
            {"id": "facts", "step": "text.facts", "title": "Facts and questions"},
            {"id": "language", "step": "lang.detect", "title": "Find the language"},
            {"id": "names", "step": "text.names", "title": "Find names (people, places)"},
            {"id": "layout", "step": "doc.layout", "title": "Page layout"},
            {"id": "reading", "step": "doc.reading_order", "title": "Reading order"},
            {"id": "tables", "step": "doc.tables", "title": "Tables"},
            {"id": "fields", "step": "doc.fields", "title": "Fields (keys and values)"}
        ],
        "edges": [
            {"from": "text.pages", "to": "ocr.pages"},
            {"from": "ocr.pages", "to": "split.ocr"},
            {"from": "split.chunks", "to": "meaning.after"},
            {"from": "meaning.passages", "to": "facts.after"},
            {"from": "ocr.pages", "to": "language.after"},
            {"from": "ocr.pages", "to": "names.after"},
            {"from": "layout.layout", "to": "reading.layout"},
            {"from": "layout.layout", "to": "tables.layout"},
            {"from": "layout.layout", "to": "fields.layout"},
            {"from": "ocr.pages", "to": "fields.ocr"}
        ],
        "layout": {"nodes": {"meta": {"x": 0, "y": -140}, "text": {"x": 0, "y": 0}, "ocr": {"x": 260, "y": 0},
                             "split": {"x": 520, "y": 0}, "meaning": {"x": 780, "y": 0},
                             "facts": {"x": 1040, "y": 0},
                             "language": {"x": 520, "y": 140}, "names": {"x": 780, "y": 140},
                             "layout": {"x": 0, "y": 280}, "reading": {"x": 260, "y": 280},
                             "tables": {"x": 520, "y": 280}, "fields": {"x": 780, "y": 280}}}
    })
}

pub fn document_pdf_json() -> Value {
    json!({
        "format": 1,
        "id": DOCUMENT_PDF,
        "version": 1,
        "title": "Make a searchable PDF (PDF/A)",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["document", "webpage"]},
        "nodes": [
            {"id": "text", "step": "doc.text", "title": "Document text"},
            {"id": "ocr", "step": "doc.ocr", "title": "Read scanned pages (OCR)"},
            {"id": "pdf", "step": "doc.to_pdf", "title": "Make a PDF"}
        ],
        "edges": [
            {"from": "text.pages", "to": "ocr.pages"},
            {"from": "ocr.pages", "to": "pdf.ocr"}
        ],
        "layout": {"nodes": {"text": {"x": 0, "y": 0}, "ocr": {"x": 260, "y": 0}, "pdf": {"x": 520, "y": 0}}}
    })
}

pub fn dataset_pdf_qa_json() -> Value {
    json!({
        "format": 1,
        "id": DATASET_PDF_QA,
        "version": 1,
        "title": "Dataset: questions and answers about a PDF's pages",
        "enabled": true,
        "triggers": ["manual"],
        "takes": {"op": "kind", "any": ["document"]},
        "nodes": [
            {"id": "pages", "step": "doc.render", "title": "Draw pages", "params": {"max_pages": 50}},
            {"id": "qa", "step": "data.image_qa", "title": "Questions about each page", "params": {"dataset": "image-qa"}},
            {"id": "split", "step": "data.split", "title": "Split by file"},
            {"id": "review", "step": "data.review", "title": "Your review"},
            {"id": "freeze", "step": "data.version", "title": "Freeze the version"},
            {"id": "jsonl", "step": "data.export.jsonl", "title": "JSON Lines"}
        ],
        "edges": [
            {"from": "pages.pages", "to": "qa.pages"},
            {"from": "qa.examples", "to": "split.examples"},
            {"from": "split.examples", "to": "review.examples"},
            {"from": "review.examples", "to": "freeze.examples"},
            {"from": "freeze.version", "to": "jsonl.version"}
        ],
        "layout": {"nodes": {"pages": {"x": 0, "y": 0}, "qa": {"x": 260, "y": 0}, "split": {"x": 520, "y": 0},
                             "review": {"x": 0, "y": 160}, "freeze": {"x": 260, "y": 160}, "jsonl": {"x": 520, "y": 160}}}
    })
}

/// The flows this crate brings (the app puts them in beside the built-in ones).
pub fn flows() -> Vec<Flow> {
    [document_json(), document_pdf_json(), dataset_pdf_qa_json()]
        .into_iter()
        .filter_map(|j| match Flow::from_json(&j.to_string()) {
            Ok(f) => Some(f),
            Err(p) => {
                fusion_reads::logs::warning(&format!(
                    "documents: a document flow doesn't read: {p:?}"
                ));
                None
            }
        })
        .collect()
}
