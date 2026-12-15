//! Tests on invented documents: docling's JSON shape, reading order, tables, fields. The models run only in the
//! ignored test at the end (`cargo test -- --ignored`, models in DOCLING_RS_MODELS_DIR, ONNX Runtime found).

use serde_json::{Value, json};

use crate::fields::{self, key_ok, split_line};
use crate::model::{Layout, Line, frac_box};
use crate::order;
use crate::steps;
use crate::tables;

fn bl(l: f64, t: f64, r: f64, b: f64) -> Value {
    json!({"l": l, "t": t, "r": r, "b": b, "coord_origin": "BOTTOMLEFT"})
}

fn prov(page: i64, b: Value) -> Value {
    json!([{"page_no": page, "bbox": b, "charspan": [0, 0]}])
}

/// docling's JSON of an invented invoice (as docling.rs 2.100.1 writes it: the table last in the body).
fn invoice() -> Value {
    json!({
        "schema_name": "DoclingDocument", "version": "1.8.0", "name": "invoice",
        "furniture": {"self_ref": "#/furniture", "children": [{"$ref": "#/texts/6"}]},
        "body": {"self_ref": "#/body", "children": [
            {"$ref": "#/texts/0"}, {"$ref": "#/texts/1"}, {"$ref": "#/texts/2"}, {"$ref": "#/groups/0"},
            {"$ref": "#/texts/4"}, {"$ref": "#/texts/5"}, {"$ref": "#/tables/0"}
        ]},
        "groups": [{"self_ref": "#/groups/0", "label": "list", "children": [{"$ref": "#/texts/3"}]}],
        "texts": [
            {"label": "title", "text": "Invoice 2041", "prov": prov(1, bl(100.0, 760.0, 480.0, 740.0))},
            {"label": "section_header", "level": 1, "text": "Customer details", "prov": prov(1, bl(78.0, 726.0, 190.0, 712.0))},
            {"label": "text", "text": "Name: Jane Example Invoice date: 3 March 2026", "prov": prov(1, bl(78.0, 703.0, 300.0, 669.0))},
            {"label": "list_item", "text": "• Paid by card", "prov": prov(1, bl(78.0, 660.0, 200.0, 650.0))},
            {"label": "section_header", "level": 1, "text": "Notes", "prov": prov(1, bl(78.0, 500.0, 120.0, 486.0))},
            {"label": "checkbox_selected", "text": "Deliver on Tuesday", "prov": prov(1, bl(78.0, 470.0, 220.0, 460.0))},
            {"label": "page_footer", "text": "Page 1", "content_layer": "furniture", "prov": prov(1, bl(280.0, 30.0, 320.0, 20.0))}
        ],
        "pictures": [],
        "tables": [{
            "label": "table", "prov": prov(1, bl(215.0, 623.0, 380.0, 531.0)), "captions": [],
            "data": {"num_rows": 3, "num_cols": 2, "table_cells": [
                {"start_row_offset_idx": 0, "end_row_offset_idx": 1, "start_col_offset_idx": 0, "end_col_offset_idx": 1, "text": "Item", "column_header": true},
                {"start_row_offset_idx": 0, "end_row_offset_idx": 1, "start_col_offset_idx": 1, "end_col_offset_idx": 2, "text": "Price", "column_header": true},
                {"start_row_offset_idx": 1, "end_row_offset_idx": 2, "start_col_offset_idx": 0, "end_col_offset_idx": 1, "text": "Seeds, tomato"},
                {"start_row_offset_idx": 1, "end_row_offset_idx": 2, "start_col_offset_idx": 1, "end_col_offset_idx": 2, "text": "2.50"},
                {"start_row_offset_idx": 2, "end_row_offset_idx": 3, "start_col_offset_idx": 0, "end_col_offset_idx": 1, "text": "Total"},
                {"start_row_offset_idx": 2, "end_row_offset_idx": 3, "start_col_offset_idx": 1, "end_col_offset_idx": 2, "text": "95.90"}
            ]}
        }],
        "key_value_items": [{
            "label": "key_value_region", "prov": prov(1, bl(300.0, 703.0, 500.0, 690.0)),
            "graph": {
                "cells": [
                    {"cell_id": 0, "label": "key", "text": "Account number"},
                    {"cell_id": 1, "label": "value", "text": "55-1234"}
                ],
                "links": [{"label": "to_value", "source_cell_id": 0, "target_cell_id": 1}]
            }
        }],
        "form_items": [],
        "pages": {"1": {"size": {"width": 595.0, "height": 842.0}, "page_no": 1}}
    })
}

#[test]
fn boxes_are_fractions_from_the_top_left() {
    let b = frac_box(&bl(59.5, 842.0, 119.0, 757.8), 595.0, 842.0);
    assert_eq!(b, [0.1, 0.0, 0.1, 0.1]);
    let t = frac_box(
        &json!({"l": 59.5, "t": 84.2, "r": 119.0, "b": 168.4, "coord_origin": "TOPLEFT"}),
        595.0,
        842.0,
    );
    assert_eq!(t, [0.1, 0.1, 0.1, 0.1]);
}

#[test]
fn docling_json_reads_as_a_layout() {
    let l = Layout::from_docling(&invoice());
    assert_eq!(l.pages.len(), 1);
    let labels: Vec<&str> = l.regions.iter().map(|r| r.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "title",
            "section_header",
            "text",
            "list_item",
            "section_header",
            "checkbox_selected",
            "table",
            "page_footer"
        ]
    );
    assert!(l.regions.last().is_some_and(|r| r.furniture));
    assert_eq!(l.tables.len(), 1);
    assert_eq!(
        l.tables[0].rows,
        [
            ["Item", "Price"],
            ["Seeds, tomato", "2.50"],
            ["Total", "95.90"]
        ]
    );
    assert_eq!(l.tables[0].header_rows, 1);
    assert_eq!(l.pairs.len(), 1);
    assert_eq!(
        (l.pairs[0].key.as_str(), l.pairs[0].value.as_str()),
        ("Account number", "55-1234")
    );
    // and back through the value nodes pass on
    assert_eq!(Layout::from_json(&l.to_json()), l);
}

#[test]
fn reading_order_puts_a_table_where_it_stands() {
    let l = Layout::from_docling(&invoice());
    let ids: Vec<String> = order::ordered(&l).iter().map(|r| r.label.clone()).collect();
    // the table (top 219 pt from the top) comes before "Notes" (342 pt), after the list item; the footer is gone
    assert_eq!(
        ids,
        [
            "title",
            "section_header",
            "text",
            "list_item",
            "table",
            "section_header",
            "checkbox_selected"
        ]
    );
    let md = order::markdown(&l, &order::ordered(&l));
    assert!(
        md.starts_with("# Invoice 2041\n\n## Customer details\n\n"),
        "{md}"
    );
    assert!(md.contains("- Paid by card"), "{md}");
    assert!(
        md.contains("| Item | Price |\n|---|---|\n| Seeds, tomato | 2.50 |"),
        "{md}"
    );
    assert!(md.contains("- [x] Deliver on Tuesday"), "{md}");
    assert!(!md.contains("Page 1"), "{md}");
    let out = steps::reading_outputs(&l, None).unwrap();
    assert_eq!(
        out.values
            .get("blocks")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(7)
    );
}

#[test]
fn tables_come_out_as_rows_csv_and_markdown() {
    let l = Layout::from_docling(&invoice());
    let t = tables::tables(&l);
    assert_eq!(t.len(), 1);
    assert_eq!(
        t[0]["csv"],
        "Item,Price\r\n\"Seeds, tomato\",2.50\r\nTotal,95.90\r\n"
    );
    assert_eq!(t[0]["label"], "Item, Price (3 x 2)");
    let out = steps::tables_outputs(&l);
    assert_eq!(out.derivatives.len(), 1);
    assert_eq!(out.derivatives[0].kind, "table");
    assert_eq!(out.derivatives[0].key, "page=00001;n=001");
}

#[test]
fn keys_and_values_in_lines() {
    assert_eq!(
        split_line("Name: Jane Example"),
        [("Name".into(), "Jane Example".into())]
    );
    assert_eq!(
        split_line("Invoice date: 3 March 2026 Account number: 55-1234"),
        [
            ("Invoice date".to_string(), "3 March 2026".to_string()),
            ("Account number".to_string(), "55-1234".to_string())
        ]
    );
    assert_eq!(
        split_line("Date: 3 March Ref: 55"),
        [
            ("Date".into(), "3 March".into()),
            ("Ref".into(), "55".into())
        ]
    );
    assert_eq!(
        split_line("Signature:"),
        [("Signature".into(), String::new())]
    );
    // not keys: a time, a web address, a sentence
    assert!(split_line("Meet at 10:30 tomorrow").is_empty());
    assert!(split_line("see https://example.org/page").is_empty());
    assert!(split_line("We would like to note the following: none").is_empty());
    assert!(key_ok("Account no"));
    assert!(!key_ok("Room 12"));
}

#[test]
fn fields_from_pairs_boxes_and_lines() {
    let mut l = Layout::from_docling(&invoice());
    l.lines = vec![
        Line {
            page: 1,
            text: "Name: Jane Example".into(),
            bbox: [0.13, 0.16, 0.16, 0.012],
        },
        Line {
            page: 1,
            text: "Signature:".into(),
            bbox: [0.13, 0.30, 0.1, 0.012],
        },
        Line {
            page: 1,
            text: "J. Example".into(),
            bbox: [0.30, 0.30, 0.1, 0.012],
        },
        // inside the table: the table's own
        Line {
            page: 1,
            text: "Total: 95.90".into(),
            bbox: [0.37, 0.33, 0.2, 0.012],
        },
    ];
    let f = fields::fields(&l, &[]);
    let got: Vec<(String, String, &str)> = f
        .iter()
        .map(|f| (f.key.clone(), f.value.clone(), f.source))
        .collect();
    assert_eq!(
        got,
        [
            ("Account number".to_string(), "55-1234".to_string(), "pair"),
            (
                "Deliver on Tuesday".to_string(),
                "yes".to_string(),
                "checkbox"
            ),
            ("Name".to_string(), "Jane Example".to_string(), "line"),
            ("Signature".to_string(), "J. Example".to_string(), "label"),
        ]
    );
    // OCR's lines (a scan) are read the same way
    let ocr = json!([{"n": 2, "text": "", "lines": [{"text": "Policy number: X-77", "box": [0.1, 0.1, 0.3, 0.02]}]}]);
    let lines = fields::ocr_lines(Some(&ocr));
    let f = fields::fields(&Layout::default(), &lines);
    assert_eq!(
        (f[0].key.as_str(), f[0].value.as_str(), f[0].page),
        ("Policy number", "X-77", 2)
    );
    // the node's outputs: per page derivatives, facts, and the least sure dropped
    let out = steps::fields_outputs(&l, None, 0.6);
    assert_eq!(
        out.values
            .get("fields")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(3)
    );
    assert_eq!(out.facts[0].data["fields"]["Name"], "Jane Example");
    assert_eq!(out.derivatives[0].kind, "fields");
}

#[test]
fn a_scan_without_lines_reads_its_paragraphs() {
    let l = Layout::from_docling(&invoice());
    let f = fields::fields(&l, &[]);
    let got: Vec<(&str, &str, &str)> = f
        .iter()
        .map(|f| (f.key.as_str(), f.value.as_str(), f.source))
        .collect();
    assert!(got.contains(&("Name", "Jane Example", "region")), "{got:?}");
    assert!(
        got.contains(&("Invoice date", "3 March 2026", "region")),
        "{got:?}"
    );
}

#[test]
fn a_document_that_isnt_a_pdf_has_an_empty_layout() {
    let out = steps::layout_outputs(
        &Layout {
            note: "x".into(),
            ..Layout::default()
        },
        None,
    );
    assert!(out.derivatives.is_empty());
    assert_eq!(
        out.values.get("layout").and_then(|v| v.get("note")),
        Some(&json!("x"))
    );
}

#[test]
fn the_flow_reads_and_names_the_nodes() {
    let flows = crate::flows::flows();
    assert_eq!(flows.len(), 1);
    let kinds: Vec<String> = steps::steps()
        .iter()
        .map(|s| s.spec().kind.clone())
        .collect();
    assert_eq!(
        kinds,
        [
            "doc.layout",
            "doc.reading_order",
            "doc.tables",
            "doc.fields"
        ]
    );
}

#[test]
fn model_pins_check_size_and_hash() {
    use crate::models::{LAYOUT, check};
    assert!(check(LAYOUT[0].size, LAYOUT[0].sha256, &LAYOUT[0]).is_ok());
    assert!(check(LAYOUT[0].size - 1, LAYOUT[0].sha256, &LAYOUT[0]).is_err());
    assert!(check(LAYOUT[0].size, &"0".repeat(64), &LAYOUT[0]).is_err());
}

/// The real models over an invented invoice: `DOCLING_RS_MODELS_DIR` (the models), `FUSION_LAYOUT_PDF` (the PDF)
/// and ONNX Runtime where fusion-ml finds it (`ORT_DYLIB_PATH`).
#[cfg(unix)]
#[test]
#[ignore = "needs the models and ONNX Runtime"]
fn the_models_lay_out_an_invoice() {
    use crate::engine::{Ocr, Options, Tables, run};
    let Some(pdf) = std::env::var_os("FUSION_LAYOUT_PDF") else {
        return;
    };
    let opts = Options {
        tables: Tables::Model,
        ocr: Ocr::Auto,
        max_pages: 10,
    };
    let (layout, _) = run(
        std::path::Path::new(&pdf),
        opts,
        docling_pdf::CancelToken::new(),
        std::sync::Arc::new(|_| {}),
    )
    .unwrap();
    assert!(layout.regions.iter().any(|r| r.label == "section_header"));
    let t = tables::tables(&layout);
    assert!(!t.is_empty(), "{:?}", layout.regions);
    let f = fields::fields(&layout, &[]);
    eprintln!("{}", order::markdown(&layout, &order::ordered(&layout)));
    eprintln!("{t:?}\n{f:?}");
    assert!(f.iter().any(|f| f.key == "Invoice date"), "{f:?}");
}
