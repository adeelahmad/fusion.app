//! Any document as a searchable PDF/A-3a, made by the owner's anytopdf (`anytopdf-pdf`'s PDF/A renderer, krilla
//! underneath, DejaVu Sans bundled): a flowing document's parts become tagged text pages; a PDF's pages (or a picture)
//! become page images with their text laid invisibly on top, where each line was read (OCR) or as a page's own text,
//! so the file is searchable and copyable in any PDF viewer.

use std::path::{Path, PathBuf};

use anytopdf_core::{
    Annotation, AnnotationKind, DocumentGraph, JobContext, Region, Renderer, SourceRecord, Unit,
};
use anytopdf_pdf::PdfARenderer;

use crate::read::Doc;

/// A page drawn as a picture, with its text: lines with a box (fractions of the page), or one block with none.
#[derive(Clone, Debug, Default)]
pub struct PageImage {
    pub n: i64,
    pub file: PathBuf,
    pub lines: Vec<(String, Option<[f64; 4]>)>,
}

/// What goes into the PDF.
pub enum Content<'a> {
    /// A flowing document's parts, as text pages.
    Text(&'a Doc),
    /// Pages as pictures with their text on top.
    Pages(Vec<PageImage>),
}

/// What was made.
#[derive(Clone, Debug, PartialEq)]
pub struct Made {
    pub pages: usize,
    pub warnings: Vec<String>,
}

/// Makes `out` from `content`; `source` is the file it came from (named in the PDF's own manifest); `provenance`
/// adds anytopdf's last page saying where each page came from.
pub fn make(
    content: Content<'_>,
    source: &Path,
    provenance: bool,
    work: &Path,
    out: &Path,
) -> anyhow::Result<Made> {
    let src = SourceRecord::new(source.to_path_buf());
    let mut graph = DocumentGraph {
        sources: vec![],
        units: Vec::new(),
        metadata: Default::default(),
    };
    match content {
        Content::Text(doc) => {
            for p in &doc.parts {
                let mut t = String::new();
                if let Some(title) = &p.title
                    && !p.text.starts_with(title.as_str())
                {
                    t.push_str(title);
                    t.push_str("\n\n");
                }
                t.push_str(p.text.trim());
                if t.trim().is_empty() {
                    continue;
                }
                graph.units.push(Unit::text(src.id, t));
            }
        }
        Content::Pages(pages) => {
            for p in pages {
                let mut u = Unit::visual(src.id, p.file.clone());
                for (text, bbox) in p.lines {
                    if text.trim().is_empty() {
                        continue;
                    }
                    let mut a = Annotation::text(AnnotationKind::Ocr, "fusion", text);
                    a.region = bbox.map(|[x, y, w, h]| Region {
                        x: x as f32,
                        y: y as f32,
                        width: w as f32,
                        height: h as f32,
                    });
                    u.annotations.push(a);
                }
                u.metadata.insert("pdf.page".into(), p.n.to_string());
                graph.units.push(u);
            }
        }
    }
    anyhow::ensure!(
        !graph.units.is_empty(),
        "the document has nothing to put in a PDF"
    );
    graph.sources.push(src);
    if !provenance {
        graph
            .metadata
            .insert("anytopdf.provenance-page".into(), "off".into());
    }
    std::fs::create_dir_all(work)?;
    let ctx = JobContext {
        workspace: work.to_path_buf(),
        quiet: true,
    };
    let report = PdfARenderer::default().render(&ctx, &graph, out)?;
    Ok(Made {
        pages: report.pages,
        warnings: report.warnings,
    })
}
