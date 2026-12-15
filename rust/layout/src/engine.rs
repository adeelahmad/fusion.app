//! docling.rs run in this process (Linux and macOS): its layout model, TableFormer, reading order and OCR of
//! scanned pages over a PDF, on the binary's ONNX Runtime (fusion-ml loads it and owns the one environment;
//! docling's sessions share it). The pipeline loads once, counted against Fusion's memory limit (ADR-053), and is
//! let go when the room is needed or it has been idle.

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use docling_pdf::{CancelToken, PageProgress, Pipeline};
use serde_json::Value;

use crate::model::{Layout, Line};
use crate::models::{self, Part};

/// How tables are read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tables {
    /// TableFormer reads each table's rows and columns (the best).
    Model,
    /// Rows and columns from where the words are (no TableFormer: faster, simpler tables only).
    Grid,
    /// Tables aren't read: their regions stay.
    Off,
}

/// Which pages are read by OCR.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ocr {
    /// Pages and regions with no text of their own (docling's default).
    Auto,
    /// None: scanned pages come out empty.
    Off,
    /// Every page, even one with text (a wrong text layer).
    Every,
}

/// What to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Options {
    pub tables: Tables,
    pub ocr: Ocr,
    /// At most this many pages, from the first.
    pub max_pages: usize,
}

impl Options {
    /// The model files these options need.
    pub fn parts(&self) -> Vec<Part> {
        let mut p = vec![Part::Layout];
        if self.tables == Tables::Model {
            p.push(Part::Tables);
        }
        if self.ocr != Ocr::Off {
            p.push(Part::Ocr);
        }
        p
    }
}

type Loaded = (Options, Pipeline, fusion_memory::Resident);

static LOADED: OnceLock<Mutex<Option<Loaded>>> = OnceLock::new();

fn loaded() -> &'static Mutex<Option<Loaded>> {
    LOADED.get_or_init(|| Mutex::new(None))
}

/// Let the pipeline go when the memory limit needs the room: not while it runs (its lock is held then).
fn unload() -> bool {
    match loaded().try_lock() {
        Ok(mut l) => l.take().is_some(),
        Err(_) => false,
    }
}

/// What the pipeline takes loaded: its ONNX files and as much again for ONNX Runtime and the pages drawn.
fn estimate(dir: &Path, opts: &Options) -> u64 {
    let files: u64 = opts
        .parts()
        .iter()
        .flat_map(|p| models::files(*p).iter())
        .map(|p| std::fs::metadata(dir.join(p.path)).map_or(p.size, |m| m.len()))
        .sum();
    2 * files + 400 * fusion_memory::MIB
}

fn pipeline(opts: &Options) -> Result<Pipeline, String> {
    let p = Pipeline::new().map_err(|e| format!("the page layout models didn't load: {e}"))?;
    let p = match opts.tables {
        Tables::Model => p,
        Tables::Grid => p.geometric_tables(true),
        Tables::Off => p.no_table_former(true),
    };
    let p = match opts.ocr {
        Ocr::Auto => p,
        Ocr::Off => p.skip_ocr(true),
        Ocr::Every => p.force_full_page_ocr(true),
    };
    Ok(p)
}

/// The text layer's lines (pages from 1), boxes as fractions of their page.
fn lines_of(bytes: &[u8], max_pages: usize) -> Vec<Line> {
    let mut out = Vec::new();
    for (i, (w, h, cells)) in docling_pdf::textparse::pdf_textlines(bytes)
        .into_iter()
        .take(max_pages)
        .enumerate()
    {
        let (w, h) = (f64::from(w).max(1.0), f64::from(h).max(1.0));
        for c in cells {
            let text = c.text.trim();
            if text.is_empty() {
                continue;
            }
            let (l, r) = (f64::from(c.l.min(c.r)), f64::from(c.l.max(c.r)));
            let (t, b) = (f64::from(c.t.min(c.b)), f64::from(c.t.max(c.b)));
            let fr = |x: f64| ((x * 10_000.0).round() / 10_000.0).clamp(0.0, 1.0);
            out.push(Line {
                page: i as i64 + 1,
                text: text.to_string(),
                bbox: [fr(l / w), fr(t / h), fr((r - l) / w), fr((b - t) / h)],
            });
        }
    }
    out
}

/// The layout of the PDF at `path`, and docling's own JSON of it. `progress` gets the share of pages done;
/// `cancel` stops it at the next page.
pub fn run(
    path: &Path,
    opts: Options,
    cancel: CancelToken,
    progress: Arc<dyn Fn(f64) + Send + Sync>,
) -> Result<(Layout, Value), String> {
    let dir = models::dir().ok_or_else(|| {
        "this build of Fusion doesn't say where the page layout models live (DOCLING_RS_MODELS_DIR)".to_string()
    })?;
    if !opts.parts().iter().all(|p| models::present(&dir, *p)) {
        return Err("the page layout models aren't downloaded yet".into());
    }
    // the binary's ONNX Runtime and its one environment, before docling makes a session
    fusion_ml::environment().map_err(|e| e.0)?;
    let bytes = std::fs::read(path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
    let pages = docling_pdf::page_count(&bytes, None)
        .map_err(|e| format!("this PDF can't be read: {e}"))?;
    let last = pages.min(opts.max_pages.max(1));

    let here = loaded()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .is_some_and(|(o, _, _)| *o == opts);
    let lease = if here {
        None
    } else {
        Some(
            fusion_memory::admit(
                "the page layout models",
                estimate(&dir, &opts),
                std::time::Duration::from_secs(15 * 60),
            )
            .map_err(|e| e.to_string())?,
        )
    };
    let mut slot = loaded()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(lease) = lease {
        // another options set (or none) was loaded: this one replaces it
        *slot = None;
        let p = pipeline(&opts)?;
        let kept = lease.keep(unload);
        *slot = Some((opts, p, kept));
    }
    let Some((_, pipe, kept)) = slot.as_mut() else {
        return Err("the page layout models didn't load".into());
    };
    kept.touch();
    pipe.set_cancel(Some(cancel));
    pipe.set_pages(Some((1, last)));
    let hook: docling_pdf::PageProgressHook = Arc::new(move |p: PageProgress| {
        progress(p.pages_done as f64 / p.pages_selected.max(1) as f64);
    });
    pipe.set_progress(Some(hook));
    let name = path.file_name().map_or_else(
        || "document.pdf".to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let done = pipe.convert(&bytes, None, &name);
    pipe.set_progress(None);
    pipe.set_cancel(None);
    let doc = done.map_err(|e| format!("the page layout couldn't be read: {e}"))?;
    drop(slot);
    let json = doc.export_to_json_value();
    let mut layout = Layout::from_docling(&json);
    layout.lines = lines_of(&bytes, last);
    Ok((layout, json))
}
