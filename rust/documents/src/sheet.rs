//! Spreadsheets (.xlsx, .xlsm, .xlsb, .xls, .ods) with calamine: one part per sheet, its rows as tab-separated
//! lines (empty rows and trailing empty cells left out), at most [`Limits::sheet_rows`] rows a sheet.

use std::path::Path;

use calamine::{Data, Reader, open_workbook_auto};
use serde_json::json;

use crate::read::{Doc, Format, Limits, Part, ReadError};
use crate::zipped::Zipped;

pub fn read(path: &Path, limits: &Limits, format: Format) -> Result<Doc, ReadError> {
    let mut wb = open_workbook_auto(path).map_err(|e| {
        let m = e.to_string();
        if m.to_ascii_lowercase().contains("password") || m.contains("ncrypt") {
            ReadError::locked("the spreadsheet is locked with a password")
        } else {
            ReadError::broken(format!("the spreadsheet doesn't read: {m}"))
        }
    })?;
    let mut parts = Vec::new();
    let mut cut = Vec::new();
    for (i, name) in wb.sheet_names().into_iter().enumerate() {
        let range = match wb.worksheet_range(&name) {
            Ok(r) => r,
            Err(e) => {
                log::warn!("documents: sheet {name} doesn't read: {e}");
                continue;
            }
        };
        let mut lines = Vec::new();
        for (r, row) in range.rows().enumerate() {
            if r >= limits.sheet_rows {
                cut.push(name.clone());
                break;
            }
            let mut cells: Vec<String> = row.iter().map(cell).collect();
            while cells.last().is_some_and(String::is_empty) {
                cells.pop();
            }
            if !cells.is_empty() {
                lines.push(cells.join("\t"));
            }
        }
        parts.push(Part {
            n: i as i64 + 1,
            title: Some(name),
            level: 0,
            text: lines.join("\n"),
        });
    }
    let mut meta = match format {
        Format::Ods => Zipped::open(path, limits)
            .and_then(|mut z| crate::office::odf_meta(&mut z))
            .unwrap_or_default(),
        _ => Zipped::open(path, limits)
            .and_then(|mut z| crate::office::core_props(&mut z))
            .unwrap_or_default(),
    };
    meta.pages = Some(parts.len() as i64);
    if !cut.is_empty() {
        meta.extra.insert(
            "rows_cut".into(),
            json!({"sheets": cut, "at": limits.sheet_rows}),
        );
    }
    Ok(Doc {
        format,
        meta,
        parts,
    })
}

pub(crate) fn cell(d: &Data) -> String {
    match d {
        Data::Empty => String::new(),
        Data::String(s) => s.replace(['\t', '\n', '\r'], " "),
        Data::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", *f as i64),
        Data::DateTime(t) if t.is_datetime() => {
            let (y, mo, da, h, mi, s, _) = t.to_ymd_hms_milli();
            if (h, mi, s) == (0, 0, 0) {
                format!("{y:04}-{mo:02}-{da:02}")
            } else {
                format!("{y:04}-{mo:02}-{da:02} {h:02}:{mi:02}:{s:02}")
            }
        }
        other => other.to_string(),
    }
}
