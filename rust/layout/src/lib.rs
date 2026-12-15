//! Fusion's page layout of documents (ADR-126): what is where on a PDF's pages, found on this computer by
//! docling.rs (docling's own Rust port: the heron layout model, TableFormer, reading order, OCR of scans), and
//! the atomic nodes that read it: `doc.layout`, `doc.reading_order`, `doc.tables` and `doc.fields`.

#[cfg(unix)]
pub mod engine;
pub mod fields;
pub mod flows;
pub mod model;
pub mod models;
pub mod order;
pub mod steps;
pub mod tables;

#[cfg(test)]
mod tests;
