//! fusion-documents: documents (plan P13). Every format is read inside the binary, in pure Rust: PDF (lopdf for
//! text and metadata, hayro to draw pages), Word, PowerPoint and OpenDocument (zip and XML), spreadsheets
//! (calamine), Markdown (pulldown-cmark), HTML (scraper), EPUB (zip, its OPF and XHTML) and plain text in any
//! encoding (chardetng, encoding_rs). Nothing to install, nothing run outside the binary.
//!
//! - [`read`] reads a file into a [`read::Doc`]: its format, metadata and parts (pages, slides, sheets, sections).
//! - [`pdf`] reads PDFs and draws their pages; [`office`], [`sheet`], [`epub`], [`markup`] and [`plain`] the rest.
//! - [`chats`] reads WhatsApp's and Telegram's exports, a part a day; [`older`] Word and PowerPoint 97-2003 and RTF;
//!   [`archives`] opens zip, tar and gz (`archive.split`).
//! - [`pages`] reads XPS and Visio; [`records`] a table's rows (`doc.records`) and a PDF's own files (`doc.embedded`);
//!   [`webpages`] pages saved by Chrome and Safari.
//! - [`excerpt`] draws a highlighted part of a PDF; [`annotated`] makes a copy of a PDF with its highlights in it.
//! - [`show`] is a document to look at on a page: a PDF's pages as pictures, a sheet's rows, the parts of the rest.
//! - [`split`] cuts a document into pages, sections or chunks of a size.
//! - [`topdf`] makes any document (or a scanned PDF with its OCR) into a searchable PDF/A-3a with anytopdf-pdf.
//! - [`steps`] holds the nodes `doc.meta`, `doc.text`, `doc.render`, `doc.ocr`, `doc.split`, `doc.to_pdf`;
//!   [`flows`] the built-in flows `document`, `web-page`, `archive` and `document-pdf`.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::todo,
        clippy::unimplemented
    )
)]

pub mod annotated;
pub mod archives;
pub mod chats;
pub mod epub;
pub mod excerpt;
pub mod flows;
pub mod markup;
pub mod office;
pub mod older;
pub mod pages;
pub mod pdf;
pub mod plain;
pub mod read;
pub mod records;
pub mod sheet;
pub mod show;
pub mod split;
pub mod steps;
pub mod topdf;
pub mod webpages;
mod xml;
mod zipped;

#[cfg(test)]
mod tests;
