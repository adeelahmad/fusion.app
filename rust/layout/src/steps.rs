//! The page layout nodes (ADR-126). `doc.layout` runs the models; the other three only read what it found, so
//! each can be used, swapped or left out on its own.
//!
//! - `doc.layout` (extract): each page's regions (title, headings, paragraphs, lists, tables, pictures, captions,
//!   page headers and footers, formulas, check boxes, forms), tables read by TableFormer, scanned pages by OCR.
//! - `doc.reading_order` (derive): the regions as one reads them, as Markdown and as blocks.
//! - `doc.tables` (extract): each table as rows, CSV and Markdown.
//! - `doc.fields` (extract): keys and values (`Invoice date: 3 March 2026`), ticked and empty boxes.

use std::path::PathBuf;
use std::sync::Arc;

use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewFacts, Readiness, Step, StepCtx, StepEnv, StepOutputs,
    StepSpec,
};
use fusion_flow::{FactSource, Port, PortType, Predicate, Role, StepError};
#[cfg(unix)]
use fusion_steps::meta::file_of;
use serde_json::{Map, Value, json};

use crate::fields;
use crate::model::Layout;
use crate::models;
use crate::order;
use crate::tables;

/// The page layout nodes.
pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(LayoutStep::new()),
        Arc::new(ReadingOrder::new()),
        Arc::new(Tables::new()),
        Arc::new(Fields::new()),
    ]
}

const GROUP: &str = "take-in/document";

fn documents() -> Predicate {
    Predicate::Kind {
        any: vec!["document".into()],
    }
}

fn page_key(n: i64) -> String {
    format!("page={n:05}")
}

fn layout_input(inputs: &Inputs) -> Result<Layout, StepError> {
    inputs.get("layout").map(Layout::from_json).ok_or_else(|| {
        StepError::permanent("no layout came in: connect Page layout's layout output")
            .with_kind("no input")
    })
}

fn work_dir(ctx: &StepCtx<'_>) -> Result<PathBuf, StepError> {
    std::fs::create_dir_all(&ctx.work_dir).map_err(|e| {
        StepError::transient(format!(
            "can't make the work folder {}: {e}",
            ctx.work_dir.display()
        ))
    })?;
    Ok(ctx.work_dir.clone())
}

#[cfg(unix)]
fn is_pdf(path: &std::path::Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 1024];
    let n = std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);
    head[..n].windows(5).any(|w| w == b"%PDF-")
}

fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(n).collect();
        t.push('…');
        t
    }
}

// ------------------------------------------------------------------------------------------------ doc.layout

/// `doc.layout`.
pub struct LayoutStep {
    spec: StepSpec,
}

impl LayoutStep {
    pub fn new() -> LayoutStep {
        LayoutStep {
            spec: StepSpec::new("doc.layout", 1, Class::Cpu)
                .title("Page layout")
                .doc(
                    "Finds what is where on each page of a PDF, on this computer: the title, headings, paragraphs, \
                     lists, tables, pictures and their captions, page headers and footers, formulas, check boxes \
                     and forms (docling's layout model). Tables are read into rows and columns (TableFormer) and \
                     scanned pages are read by OCR. Reading order, Tables and Fields take what it finds. The \
                     models (about 310 MB) download the first time.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .output(Port::new("layout", PortType::Json).doc(
                    "{pages, regions: [{id, label, text, page, box}], tables: [{rows}], pairs: [{key, value}], lines}",
                ))
                .accepts(documents())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "tables": {"type": "string", "enum": ["model", "grid", "off"], "default": "model",
                                   "title": "Tables",
                                   "description": "model: read with TableFormer (best). grid: from where the words are (faster, simple tables). off: keep table regions only."},
                        "ocr": {"type": "string", "enum": ["auto", "off", "every"], "default": "auto",
                                "title": "Scanned pages",
                                "description": "auto: read pages and regions with no text of their own. off: never. every: every page, even one with text."},
                        "max_pages": {"type": "integer", "minimum": 1, "maximum": 5000, "default": 200,
                                      "title": "At most", "description": "Pages laid out at most, from the first."}
                    }
                })),
        }
    }
}

impl Default for LayoutStep {
    fn default() -> LayoutStep {
        LayoutStep::new()
    }
}

/// `doc.layout`'s outputs for a layout (and docling's JSON of it, kept as a file).
pub fn layout_outputs(layout: &Layout, docling: Option<PathBuf>) -> StepOutputs {
    let mut out = StepOutputs::default();
    for p in &layout.pages {
        let items: Vec<Value> = layout
            .regions
            .iter()
            .filter(|r| r.page == p.n)
            .map(|r| {
                let text = if r.text.is_empty() {
                    r.label.replace('_', " ")
                } else {
                    short(&r.text, 300)
                };
                json!({"label": r.label, "text": text, "box": r.bbox})
            })
            .collect();
        if items.is_empty() {
            continue;
        }
        out.derivatives.push(NewDerivative {
            kind: "layout".into(),
            key: page_key(p.n),
            page: Some(p.n),
            data: Some(json!({"items": items})),
            ..NewDerivative::default()
        });
    }
    if let Some(file) = docling {
        out.derivatives.push(NewDerivative {
            kind: "layout".into(),
            key: "docling".into(),
            mime: Some("application/json".into()),
            file: Some(file),
            ..NewDerivative::default()
        });
    }
    out.value("layout", layout.to_json())
}

#[cfg(unix)]
fn options(ctx: &StepCtx<'_>) -> crate::engine::Options {
    use crate::engine::{Ocr, Options, Tables};
    let s = |k: &str, d: &str| {
        ctx.params
            .get(k)
            .and_then(Value::as_str)
            .unwrap_or(d)
            .to_string()
    };
    Options {
        tables: match s("tables", "model").as_str() {
            "grid" => Tables::Grid,
            "off" => Tables::Off,
            _ => Tables::Model,
        },
        ocr: match s("ocr", "auto").as_str() {
            "off" => Ocr::Off,
            "every" => Ocr::Every,
            _ => Ocr::Auto,
        },
        max_pages: ctx
            .params
            .get("max_pages")
            .and_then(Value::as_u64)
            .map_or(200, |n| n.clamp(1, 5000) as usize),
    }
}

#[async_trait::async_trait]
impl Step for LayoutStep {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn ready(&self, _env: &StepEnv) -> Readiness {
        if !cfg!(unix) {
            return Readiness::Blocked("page layout (not on Windows yet)".into());
        }
        match models::dir() {
            None => Readiness::Blocked("page layout models".into()),
            Some(d)
                if fusion_steps::vision::download_allowed()
                    || models::present(&d, models::Part::Layout) =>
            {
                Readiness::Ready
            }
            Some(_) => Readiness::Blocked("page layout models".into()),
        }
    }

    #[cfg(not(unix))]
    async fn run(&self, _ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        Err(StepError::blocked(
            "page layout (not on Windows yet)",
            "Page layout runs on macOS and Linux for now",
        ))
    }

    #[cfg(unix)]
    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let path = file_of(&ctx).ok_or_else(|| {
            StepError::permanent("this document has no file to read").with_kind("no file")
        })?;
        if !is_pdf(&path) {
            (ctx.progress)(1.0);
            let layout = Layout {
                note: "Only PDFs have a page layout to read; this document keeps its own headings and tables."
                    .into(),
                ..Layout::default()
            };
            return Ok(layout_outputs(&layout, None));
        }
        let opts = options(&ctx);
        let dir = models::dir().ok_or_else(|| {
            StepError::blocked(
                "page layout models",
                "this build doesn't say where the page layout models live",
            )
        })?;
        let parts = opts.parts();
        let download = fusion_steps::vision::download_allowed();
        if models::missing_bytes(&dir, &parts) > 0 {
            ctx.log(
                "info",
                "downloading the page layout models",
                json!({"bytes": models::missing_bytes(&dir, &parts)}),
            );
            let d = dir.clone();
            let p = parts.clone();
            let task = tokio::task::spawn_blocking(move || models::ensure(&d, &p, download));
            tokio::select! {
                () = ctx.cancel.cancelled() => return Err(StepError::cancelled()),
                done = task => done
                    .map_err(|e| StepError::crash(format!("the download stopped: {e}")))?
                    .map_err(|e| if download { StepError::transient(e) } else { StepError::blocked("page layout models", e) })?,
            }
        }
        let work = work_dir(&ctx)?;
        let cancel = docling_pdf::CancelToken::new();
        let (tx, mut rx) = tokio::sync::watch::channel(0.0f64);
        let progress: Arc<dyn Fn(f64) + Send + Sync> = Arc::new(move |x| {
            let _ = tx.send(x);
        });
        let c = cancel.clone();
        let task = tokio::task::spawn_blocking(move || -> Result<(Layout, PathBuf), String> {
            let (layout, json) = crate::engine::run(&path, opts, c, progress)?;
            let file = work.join("docling.json");
            let text = serde_json::to_vec(&json).map_err(|e| e.to_string())?;
            std::fs::write(&file, text)
                .map_err(|e| format!("can't write {}: {e}", file.display()))?;
            Ok((layout, file))
        });
        tokio::pin!(task);
        let done = loop {
            tokio::select! {
                () = ctx.cancel.cancelled() => {
                    cancel.cancel();
                    let _ = (&mut task).await;
                    return Err(StepError::cancelled());
                }
                done = &mut task => break done,
                changed = rx.changed() => {
                    if changed.is_err() {
                        break (&mut task).await;
                    }
                    (ctx.progress)(*rx.borrow());
                }
            }
        };
        let (layout, file) = done
            .map_err(|e| StepError::crash(format!("the step's work stopped: {e}")))?
            .map_err(|e| StepError::transient(e).with_kind("layout"))?;
        (ctx.progress)(1.0);
        Ok(layout_outputs(&layout, Some(file)))
    }
}

// ------------------------------------------------------------------------------------------------ doc.reading_order

/// `doc.reading_order`.
pub struct ReadingOrder {
    spec: StepSpec,
}

impl ReadingOrder {
    pub fn new() -> ReadingOrder {
        ReadingOrder {
            spec: StepSpec::new("doc.reading_order", 1, Class::Cpu)
                .title("Reading order")
                .doc(
                    "Puts what Page layout found in the order one reads it: columns one after another, a table or \
                     picture where it stands, page headers and footers left out. Gives the document as Markdown \
                     (headings, lists, tables) and as blocks, ready for models, datasets and splitting.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(Port::new("layout", PortType::Json).doc("from Page layout"))
                .output(Port::new("text", PortType::Text).doc("the document as Markdown, in reading order"))
                .output(Port::new("blocks", PortType::TextBlocks).doc("[{n, label, text, page, box}] in reading order"))
                .accepts(documents()),
        }
    }
}

impl Default for ReadingOrder {
    fn default() -> ReadingOrder {
        ReadingOrder::new()
    }
}

/// `doc.reading_order`'s outputs (the Markdown kept as `reading.md` in `work`, when given).
pub fn reading_outputs(layout: &Layout, work: Option<PathBuf>) -> Result<StepOutputs, StepError> {
    let regions = order::ordered(layout);
    let md = order::markdown(layout, &regions);
    let blocks: Vec<Value> = regions
        .iter()
        .enumerate()
        .map(|(i, r)| json!({"n": i + 1, "label": r.label, "text": r.text, "page": r.page, "box": r.bbox}))
        .collect();
    let mut out = StepOutputs::default();
    if let Some(dir) = work
        && !md.is_empty()
    {
        let file = dir.join("reading.md");
        std::fs::write(&file, &md)
            .map_err(|e| StepError::transient(format!("can't write {}: {e}", file.display())))?;
        out.derivatives.push(NewDerivative {
            kind: "reading".into(),
            key: "markdown".into(),
            mime: Some("text/markdown".into()),
            file: Some(file),
            ..NewDerivative::default()
        });
    }
    Ok(out.value("text", json!(md)).value("blocks", json!(blocks)))
}

#[async_trait::async_trait]
impl Step for ReadingOrder {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let layout = layout_input(&inputs)?;
        let work = if layout.regions.is_empty() {
            None
        } else {
            Some(work_dir(&ctx)?)
        };
        (ctx.progress)(1.0);
        reading_outputs(&layout, work)
    }
}

// ------------------------------------------------------------------------------------------------ doc.tables

/// `doc.tables`.
pub struct Tables {
    spec: StepSpec,
}

impl Tables {
    pub fn new() -> Tables {
        Tables {
            spec: StepSpec::new("doc.tables", 1, Class::Cpu)
                .title("Tables")
                .doc(
                    "Each table Page layout found, as rows and columns: kept with the document as CSV and \
                     Markdown, findable in Search › Results (kind:table) and ready for datasets and spreadsheets.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(Port::new("layout", PortType::Json).doc("from Page layout"))
                .output(Port::new("tables", PortType::Json).doc(
                    "[{n, page, box, caption, label, header_rows, rows, csv, markdown}]",
                ))
                .accepts(documents()),
        }
    }
}

impl Default for Tables {
    fn default() -> Tables {
        Tables::new()
    }
}

/// `doc.tables`'s outputs.
pub fn tables_outputs(layout: &Layout) -> StepOutputs {
    let list = tables::tables(layout);
    let mut out = StepOutputs::default();
    for t in &list {
        let n = t.get("n").and_then(Value::as_u64).unwrap_or(0);
        let page = t.get("page").and_then(Value::as_i64).unwrap_or(1);
        let bbox = t.get("box").and_then(Value::as_array).and_then(|a| {
            let v: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
            (v.len() == 4).then(|| [v[0], v[1], v[2], v[3]])
        });
        out.derivatives.push(NewDerivative {
            kind: "table".into(),
            key: format!("{};n={n:03}", page_key(page)),
            page: Some(page),
            r#box: bbox,
            data: Some(json!({
                "label": t.get("label"), "rows": t.get("rows"), "header_rows": t.get("header_rows"),
                "csv": t.get("csv"), "markdown": t.get("markdown"),
            })),
            ..NewDerivative::default()
        });
    }
    out.value("tables", Value::Array(list))
}

#[async_trait::async_trait]
impl Step for Tables {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let layout = layout_input(&inputs)?;
        (ctx.progress)(1.0);
        Ok(tables_outputs(&layout))
    }
}

// ------------------------------------------------------------------------------------------------ doc.fields

/// `doc.fields`.
pub struct Fields {
    spec: StepSpec,
}

impl Fields {
    pub fn new() -> Fields {
        Fields {
            spec: StepSpec::new("doc.fields", 1, Class::Cpu)
                .title("Fields (keys and values)")
                .doc(
                    "A form's or a letter's fields: keys and their values (Invoice date: 3 March 2026, Name, \
                     Account number), ticked and empty boxes, and the pairs the layout model linked. Read from \
                     Page layout and, for a scan, Read scanned pages' lines. Kept as the document's facts \
                     (fields) and findable in Search › Results (kind:fields).",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(Port::new("layout", PortType::Json).doc("from Page layout"))
                .input(
                    Port::new("ocr", PortType::Pages)
                        .optional()
                        .doc("from Read scanned pages: its lines, for scans"),
                )
                .output(Port::new("fields", PortType::Json).doc("[{key, value, page, box, source, confidence}]"))
                .accepts(documents())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "min_confidence": {"type": "number", "minimum": 0, "maximum": 1, "default": 0.5,
                                           "title": "Least sure",
                                           "description": "Fields found less surely than this are left out (pairs 0.9, check boxes 0.8, Key: value lines 0.7, a scan's paragraphs 0.6, a key with its value on the next line 0.5)."}
                    }
                })),
        }
    }
}

impl Default for Fields {
    fn default() -> Fields {
        Fields::new()
    }
}

/// `doc.fields`'s outputs.
pub fn fields_outputs(layout: &Layout, ocr: Option<&Value>, min_confidence: f64) -> StepOutputs {
    let found: Vec<fields::Field> = fields::fields(layout, &fields::ocr_lines(ocr))
        .into_iter()
        .filter(|f| f.confidence + 1e-9 >= min_confidence)
        .collect();
    let mut out = StepOutputs::default();
    let mut pages: Vec<i64> = found.iter().map(|f| f.page).collect();
    pages.sort_unstable();
    pages.dedup();
    for n in pages {
        let items: Vec<Value> = found
            .iter()
            .filter(|f| f.page == n)
            .map(|f| {
                json!({"label": format!("{}: {}", f.key, f.value), "key": f.key, "value": f.value,
                       "box": f.bbox, "confidence": f.confidence, "source": f.source})
            })
            .collect();
        out.derivatives.push(NewDerivative {
            kind: "fields".into(),
            key: page_key(n),
            page: Some(n),
            data: Some(json!({"items": items})),
            ..NewDerivative::default()
        });
    }
    if !found.is_empty() {
        let mut map = Map::new();
        for f in &found {
            if !map.contains_key(&f.key) {
                map.insert(f.key.clone(), json!(f.value));
            }
        }
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: json!({"fields": Value::Object(map)}),
            confidence: None,
        });
    }
    out.value(
        "fields",
        Value::Array(found.iter().map(fields::Field::to_json).collect()),
    )
}

#[async_trait::async_trait]
impl Step for Fields {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let layout = layout_input(&inputs)?;
        let min = ctx
            .params
            .get("min_confidence")
            .and_then(Value::as_f64)
            .unwrap_or(0.5)
            .clamp(0.0, 1.0);
        (ctx.progress)(1.0);
        Ok(fields_outputs(&layout, inputs.get("ocr"), min))
    }
}
