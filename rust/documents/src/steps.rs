//! The document nodes (plan §11 and §12, P13). Each reads the resource's own file, so they don't depend on each
//! other; the ones that can use what another found take it on an optional input (OCR reads only the pages
//! `doc.text` found empty; splitting and making a PDF use the OCR's text).
//!
//! - `doc.meta` (meta): title, author, dates, pages, words, language, keywords as facts.
//! - `doc.text` (extract): the text, page by page (or section by section), kept for search.
//! - `doc.render` (derive): each page drawn as a picture (PDFs drawn by hayro; other documents made into a PDF
//!   first), for the picture nodes.
//! - `doc.ocr` (extract): the text of pages that have none (scans), read by OCR (`image.ocr`'s models).
//! - `doc.split` (derive): pages, sections or chunks of a size, for models, embeddings and datasets.
//! - `doc.to_pdf` (derive): a searchable PDF/A-3a of any document (anytopdf-pdf).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_flow::step::{
    Class, Inputs, NewDerivative, NewFacts, NewText, Readiness, Step, StepCtx, StepEnv,
    StepOutputs, StepSpec,
};
use fusion_flow::{FactSource, Port, PortType, Predicate, Role, StepError};
use fusion_steps::app_of;
use fusion_steps::meta::file_of;
use fusion_vision::models;
use fusion_vision::ocr::Ocr;
use serde_json::{Value, json};

use crate::pdf::{self, Pages};
use crate::read::{self, Doc, Format, PartKind, ReadError};
use crate::split::{self, By};
use crate::topdf::{self, Content, PageImage};

/// The document nodes.
pub fn steps(
    recordings: Option<crate::archives::TakeRecording>,
    notes: Option<crate::archives::TakeNotes>,
) -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Meta::new()),
        Arc::new(Text::new()),
        Arc::new(Render::new()),
        Arc::new(ReadPages::new()),
        Arc::new(Split::new()),
        Arc::new(ToPdf::new()),
        crate::archives::step(recordings, notes),
        Arc::new(crate::records::Records::new()),
        Arc::new(crate::records::Embedded::new()),
        Arc::new(ChatPeople::new()),
    ]
}

/// Documents, and web pages kept as files (`.html` in a watched folder).
fn documents() -> Predicate {
    Predicate::Kind {
        any: vec!["document".into(), "webpage".into()],
    }
}

const GROUP: &str = "take-in/document";

pub(crate) fn step_error(e: ReadError) -> StepError {
    if e.permanent {
        StepError::permanent(e.message).with_kind(e.kind)
    } else {
        StepError::transient(e.message).with_kind(e.kind)
    }
}

fn the_file(ctx: &StepCtx<'_>) -> Result<PathBuf, StepError> {
    file_of(ctx).ok_or_else(|| {
        StepError::permanent("this document has no file to read").with_kind("no file")
    })
}

/// Runs blocking work off the async threads; the item's cancel drops it.
async fn blocking<T: Send + 'static>(
    ctx: &StepCtx<'_>,
    f: impl FnOnce() -> Result<T, StepError> + Send + 'static,
) -> Result<T, StepError> {
    let task = tokio::task::spawn_blocking(f);
    tokio::select! {
        () = ctx.cancel.cancelled() => Err(StepError::cancelled()),
        done = task => match done {
            Ok(r) => r,
            Err(e) => Err(StepError::crash(format!("the step's work stopped: {e}"))),
        },
    }
}

/// The document, read off its file.
async fn read_doc(ctx: &StepCtx<'_>) -> Result<(PathBuf, Doc), StepError> {
    let path = the_file(ctx)?;
    let p = path.clone();
    let doc = blocking(ctx, move || read::read(&p).map_err(step_error)).await?;
    Ok((path, doc))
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

fn derivative_ref(kind: &str, key: &str) -> Value {
    json!({"derivative": {"kind": kind, "key": key}})
}

fn page_key(n: i64) -> String {
    format!("page={n:05}")
}

/// `"1-3, 7"` (or a list of numbers) as page numbers from 1; `None` is every page.
pub fn page_list(v: Option<&Value>, count: usize) -> Vec<usize> {
    let all = || (1..=count).collect::<Vec<_>>();
    let Some(v) = v else { return all() };
    let mut out = Vec::new();
    match v {
        Value::Array(a) => out.extend(a.iter().filter_map(Value::as_u64).map(|n| n as usize)),
        Value::String(s) if !s.trim().is_empty() && s.trim() != "all" => {
            for bit in s.split(',') {
                let bit = bit.trim();
                match bit.split_once('-') {
                    Some((a, b)) => {
                        let a = a.trim().parse::<usize>().unwrap_or(1);
                        let b = b.trim().parse::<usize>().unwrap_or(count);
                        out.extend(a..=b.min(count));
                    }
                    None => out.extend(bit.parse::<usize>().ok()),
                }
            }
        }
        _ => return all(),
    }
    out.retain(|n| (1..=count).contains(n));
    out.sort_unstable();
    out.dedup();
    out
}

fn u64_param(ctx: &StepCtx<'_>, key: &str, default: u64, lo: u64, hi: u64) -> u64 {
    ctx.params
        .get(key)
        .and_then(Value::as_u64)
        .map_or(default, |n| n.clamp(lo, hi))
}

// ------------------------------------------------------------------------------------------------ doc.meta

/// `doc.meta`.
pub struct Meta {
    spec: StepSpec,
}

impl Meta {
    pub fn new() -> Meta {
        Meta {
            spec: StepSpec::new("doc.meta", 1, Class::Cpu)
                .title("Document details")
                .doc(
                    "A document's own details: its title, author, subject and keywords, when it was made and last \
                     changed, its language, how many pages (slides, sheets, chapters) and words it has. Read from \
                     the file itself (a PDF's info, a Word or PowerPoint file's properties, an EPUB's package, a \
                     Markdown file's front matter, a web page's <meta>).",
                )
                .group(GROUP)
                .role(Role::Meta)
                .output(Port::new("facts", PortType::Facts).doc("title, author, dated, language; document: format, pages, words, ..."))
                .accepts(documents()),
        }
    }
}

impl Default for Meta {
    fn default() -> Meta {
        Meta::new()
    }
}

#[async_trait::async_trait]
impl Step for Meta {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let (_, doc) = read_doc(&ctx).await?;
        let facts = doc.facts();
        Ok(StepOutputs {
            facts: vec![NewFacts {
                source: FactSource::Embedded,
                data: facts.clone(),
                confidence: None,
            }],
            ..StepOutputs::default()
        }
        .value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ chat.people

/// `chat.people`.
pub struct ChatPeople {
    spec: StepSpec,
}

impl ChatPeople {
    pub fn new() -> ChatPeople {
        ChatPeople {
            spec: StepSpec::new("chat.people", 1, Class::Io)
                .title("Who wrote in a chat")
                .doc(
                    "Links the people who wrote in a chat (from Mattermost, WhatsApp or Telegram) to the people Fusion \
                     knows: by an email address you've linked to someone, or a name that's exactly theirs. The chat is \
                     then on their page, and is found by who wrote in it. Other documents pass by.",
                )
                .group("take-in/people")
                .role(Role::Meta)
                .output(Port::new("facts", PortType::Facts).doc("people: the people's names"))
                .memo(false)
                .accepts(documents()),
        }
    }
}

impl Default for ChatPeople {
    fn default() -> ChatPeople {
        ChatPeople::new()
    }
}

#[async_trait::async_trait]
impl Step for ChatPeople {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let none = || StepOutputs::default().value("facts", json!({"people": []}));
        // (asked of every document: one that isn't a chat isn't read again for it)
        let path = the_file(&ctx)?;
        let ext = path.extension().map(|e| e.to_ascii_lowercase());
        if ext.is_none_or(|e| e != "json" && e != "txt") {
            return Ok(none());
        }
        let (_, doc) = read_doc(&ctx).await?;
        let Some(chat) = doc.meta.extra.get("chat") else {
            return Ok(none());
        };
        let who: Vec<(String, Option<String>)> = chat["people"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|n| {
                let address = chat["addresses"][n].as_str().map(str::to_string);
                (n.to_string(), address)
            })
            .collect();
        let app = app_of(ctx.env)
            .ok_or_else(|| StepError::permanent("chat.people runs only in the app"))?;
        let st = app
            .api
            .store()
            .map_err(|e| StepError::transient(format!("the catalogue: {}", e.message)))?;
        let id = ctx.resource.id;
        let people = blocking(&ctx, move || {
            fusion_resources::people::wrote(&st, id, &who)
                .map_err(|e| StepError::transient(format!("the catalogue: {}", e.message)))
        })
        .await?;
        let facts = json!({"people": people});
        let mut out = StepOutputs::default();
        if !people.is_empty() {
            out.facts.push(NewFacts {
                source: FactSource::Derived,
                data: facts.clone(),
                confidence: None,
            });
        }
        Ok(out.value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ doc.text

/// `doc.text`.
pub struct Text {
    spec: StepSpec,
}

impl Text {
    pub fn new() -> Text {
        Text {
            spec: StepSpec::new("doc.text", 1, Class::Cpu)
                .title("Document text")
                .doc(
                    "The text of a PDF, Word, PowerPoint, Excel, OpenDocument, EPUB, Markdown, HTML or text file, \
                     page by page (slides, sheets, chapters) or heading by heading, kept for search by words (and by \
                     meaning through Index text by meaning, last in the document flow). Pages with no text of their own (a scan) are listed for Read scanned pages.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .output(Port::new("text", PortType::Text).doc("all the text"))
                .output(
                    Port::new("pages", PortType::Pages)
                        .doc("[{n, kind, title, chars, needs_ocr}]: each page, slide, sheet, chapter or section"),
                )
                .accepts(documents()),
        }
    }
}

impl Default for Text {
    fn default() -> Text {
        Text::new()
    }
}

/// `doc.text`'s outputs for a document.
pub fn text_outputs(doc: &Doc) -> StepOutputs {
    let kind = doc.part_kind();
    let paged = kind != PartKind::Section;
    let mut texts = Vec::new();
    let mut pages = Vec::new();
    let mut items = Vec::new();
    for p in &doc.parts {
        let empty = doc.format == Format::Pdf && pdf::needs_ocr(&p.text);
        pages.push(json!({"n": p.n, "kind": kind.as_str(), "title": p.title, "chars": p.text.chars().count(),
                          "needs_ocr": empty}));
        let label = p
            .title
            .clone()
            .unwrap_or_else(|| format!("{} {}", capital(kind.as_str()), p.n));
        let mut item = json!({"label": label, "chars": p.text.chars().count()});
        if paged && let Some(o) = item.as_object_mut() {
            o.insert("page".into(), json!(p.n));
        }
        if p.level > 0
            && let Some(o) = item.as_object_mut()
        {
            o.insert("level".into(), json!(p.level));
        }
        items.push(item);
        let mut t = String::new();
        if let Some(title) = &p.title
            && !p.text.starts_with(title.as_str())
        {
            t.push_str(title);
            t.push('\n');
        }
        t.push_str(&p.text);
        if t.trim().is_empty() || (doc.format == Format::Pdf && empty) {
            continue;
        }
        texts.push(NewText {
            kind: if paged { "page".into() } else { "body".into() },
            text: t,
            page: paged.then_some(p.n),
            lang: doc.meta.language.clone(),
            derivative: Some("pages:text".into()),
            ..NewText::default()
        });
    }
    StepOutputs {
        derivatives: vec![NewDerivative {
            kind: "pages".into(),
            key: "text".into(),
            data: Some(json!({"format": doc.format.as_str(), "items": items})),
            ..NewDerivative::default()
        }],
        texts,
        ..StepOutputs::default()
    }
    .value("text", json!(doc.text()))
    .value("pages", json!(pages))
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

#[async_trait::async_trait]
impl Step for Text {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let (_, doc) = read_doc(&ctx).await?;
        (ctx.progress)(1.0);
        Ok(text_outputs(&doc))
    }
}

// ------------------------------------------------------------------------------------------------ doc.render

/// `doc.render`.
pub struct Render {
    spec: StepSpec,
}

impl Render {
    pub fn new() -> Render {
        Render {
            spec: StepSpec::new("doc.render", 1, Class::Cpu)
                .title("Draw pages")
                .doc(
                    "Draws a document's pages as pictures on this computer, for the picture nodes (faces, objects, \
                     captions) and to look at. A PDF is drawn as it is; any other document is made into a PDF first \
                     (its text laid out on plain pages: Word's own layout would need Microsoft Office or LibreOffice).",
                )
                .group(GROUP)
                .role(Role::Derive)
                .output(Port::new("pages", PortType::List(Box::new(PortType::Image))).doc("each page drawn (page_image)"))
                .accepts(documents())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "dpi": {"type": "integer", "minimum": 36, "maximum": 600, "default": 144, "title": "Sharpness (dpi)",
                                "description": "Dots per inch: 144 is sharp on screen, 300 for small print."},
                        "pages": {"type": "string", "default": "all", "title": "Pages",
                                  "description": "Which pages: all, or like 1-3, 7."},
                        "max_pages": {"type": "integer", "minimum": 1, "maximum": 10000, "default": 500,
                                      "title": "At most", "description": "Pages drawn at most."}
                    }
                })),
        }
    }
}

impl Default for Render {
    fn default() -> Render {
        Render::new()
    }
}

/// The PDF to draw: the file itself, or one made from it into `work`.
fn as_pdf(path: &Path, work: &Path) -> Result<PathBuf, StepError> {
    if read::format_of(path).map_err(step_error)? == Format::Pdf {
        return Ok(path.to_path_buf());
    }
    let doc = read::read(path).map_err(step_error)?;
    let out = work.join("document.pdf");
    topdf::make(Content::Text(&doc), path, false, &work.join("pdf"), &out).map_err(|e| {
        StepError::permanent(format!("can't make the document into a PDF: {e:#}"))
            .with_kind("no pdf")
    })?;
    Ok(out)
}

/// Draws the pages `which` of `pdf_path` into `work`, as PNG files.
pub fn draw_pages(
    pdf_path: &Path,
    which: &[usize],
    dpi: f32,
    work: &Path,
    cancel: &tokio_util::sync::CancellationToken,
    done: &dyn Fn(usize),
) -> Result<Vec<(i64, PathBuf)>, StepError> {
    let pages = Pages::open(pdf_path).map_err(step_error)?;
    std::fs::create_dir_all(work).map_err(|e| {
        StepError::transient(format!("can't make the folder {}: {e}", work.display()))
    })?;
    let mut out = Vec::new();
    for (i, &n) in which.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(StepError::cancelled());
        }
        match pages.draw(n, dpi, 10_000) {
            Ok(img) => {
                let file = work.join(format!("page-{n:05}.png"));
                img.save(&file)
                    .map_err(|e| StepError::transient(format!("can't save page {n}: {e}")))?;
                out.push((n as i64, file));
            }
            Err(e) => log::warn!("doc.render: page {n}: {e}"),
        }
        done(i + 1);
    }
    Ok(out)
}

#[async_trait::async_trait]
impl Step for Render {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let path = the_file(&ctx)?;
        let work = work_dir(&ctx)?;
        let dpi = u64_param(&ctx, "dpi", 144, 36, 600) as f32;
        let max = u64_param(&ctx, "max_pages", 500, 1, 10_000) as usize;
        let which_param = ctx.params.get("pages").cloned();
        let cancel = ctx.cancel.clone();
        let drawn = blocking(&ctx, move || {
            let pdf_path = as_pdf(&path, &work)?;
            let count = Pages::open(&pdf_path).map_err(step_error)?.count();
            let mut which = page_list(which_param.as_ref(), count);
            which.truncate(max);
            draw_pages(&pdf_path, &which, dpi, &work, &cancel, &|_| {})
        })
        .await?;
        (ctx.progress)(1.0);
        let mut out = StepOutputs::default();
        let mut refs = Vec::new();
        for (n, file) in drawn {
            let key = page_key(n);
            out.derivatives.push(NewDerivative {
                kind: "page_image".into(),
                key: key.clone(),
                page: Some(n),
                mime: Some("image/png".into()),
                file: Some(file),
                data: Some(json!({"dpi": dpi})),
                ..NewDerivative::default()
            });
            refs.push(derivative_ref("page_image", &key));
        }
        Ok(out.value("pages", json!(refs)))
    }
}

// ------------------------------------------------------------------------------------------------ doc.ocr

/// `doc.ocr`.
pub struct ReadPages {
    spec: StepSpec,
}

impl ReadPages {
    pub fn new() -> ReadPages {
        ReadPages {
            spec: StepSpec::new("doc.ocr", 1, Class::Cpu)
                .title("Read scanned pages (OCR)")
                .doc(
                    "Reads the text of a PDF's pages that have none of their own (a scan, a photographed page, a fax) \
                     on this computer, with the same reader as Read text (OCR). Pages that have text are left alone \
                     unless you ask for every page. Each line is kept with where it is on the page, and the text is \
                     searchable by page.",
                )
                .group(GROUP)
                .role(Role::Extract)
                .input(
                    Port::new("pages", PortType::Pages)
                        .optional()
                        .doc("from Document text: only the pages it found empty are read"),
                )
                .output(Port::new("text", PortType::Text).doc("every page read, one after another"))
                .output(Port::new("pages", PortType::Pages).doc("[{n, text, lines: [{text, box}]}] for each page read"))
                .accepts(Predicate::Kind { any: vec!["document".into()] })
                .params(json!({
                    "type": "object",
                    "properties": {
                        "every_page": {"type": "boolean", "default": false, "title": "Every page",
                                       "description": "Read pages that already have text too (a PDF whose text layer is wrong)."},
                        "dpi": {"type": "integer", "minimum": 72, "maximum": 600, "default": 200, "title": "Sharpness (dpi)",
                                "description": "Pages are drawn at this before reading; 200 suits most scans."},
                        "max_pages": {"type": "integer", "minimum": 1, "maximum": 20000, "default": 2000,
                                      "title": "At most", "description": "Pages read at most."},
                        "min_chars": {"type": "integer", "minimum": 1, "maximum": 20, "default": 2,
                                      "title": "Shortest line",
                                      "description": "Lines with fewer letters or digits than this are dropped (stray marks)."},
                        "engine": {"type": "string", "enum": ["ocrs", "apple"], "default": "ocrs", "title": "Reader",
                                   "x-names": {"ocrs": "Fusion's own", "apple": "Apple's"},
                                   "description": "Fusion's own (printed text), or Apple's (on a Mac: nothing to download, \
                                                   handwriting too; another computer reads with Fusion's own)."},
                        "scripts": {"type": "string", "default": "auto", "title": "Scripts",
                                    "description": "Besides Latin letters, the scripts lines are also read in: \
                                                    auto (Arabic script, such as Urdu, the script of the document's \
                                                    language, and Gurmukhi Punjabi where a few lines tried have \
                                                    it), latin (Latin only), all, or names separated by commas: \
                                                    arabic, gurmukhi, devanagari, cyrillic, greek, korean, thai, \
                                                    tamil, telugu, chinese. Each is a model of 8 to 22 MB, downloaded once."}
                    }
                })),
        }
    }
}

impl Default for ReadPages {
    fn default() -> ReadPages {
        ReadPages::new()
    }
}

fn models_dir(env: &StepEnv) -> Option<PathBuf> {
    app_of(env).map(|a| models::dir_in(&fusion_reads::api::home(&a.api)))
}

/// The pages to read: those `doc.text` marked, else those with no text, or every page.
fn pages_to_read(
    path: &Path,
    from_text: Option<&Value>,
    every: bool,
) -> Result<Vec<usize>, StepError> {
    if let Some(Value::Array(list)) = from_text
        && !every
    {
        return Ok(list
            .iter()
            .filter(|p| p.get("needs_ocr").and_then(Value::as_bool) == Some(true))
            .filter_map(|p| p.get("n").and_then(Value::as_u64))
            .map(|n| n as usize)
            .collect());
    }
    let doc = pdf::read(path).map_err(step_error)?;
    Ok(doc
        .parts
        .iter()
        .filter(|p| every || pdf::needs_ocr(&p.text))
        .map(|p| p.n as usize)
        .collect())
}

/// What OCR read on one page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageRead {
    pub n: i64,
    pub lines: Vec<fusion_vision::ocr::Line>,
}

/// `doc.ocr`'s outputs.
pub fn ocr_outputs(read: &[PageRead]) -> StepOutputs {
    let mut out = StepOutputs::default();
    let mut all = Vec::new();
    let mut pages = Vec::new();
    for p in read {
        let text = p
            .lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        pages.push(json!({"n": p.n, "text": text,
                          "lines": p.lines.iter().map(|l| json!({"text": l.text, "box": l.bbox})).collect::<Vec<_>>()}));
        if p.lines.is_empty() {
            continue;
        }
        let key = page_key(p.n);
        out.derivatives.push(NewDerivative {
            kind: "ocr".into(),
            key: key.clone(),
            page: Some(p.n),
            data: Some(json!({"items": fusion_steps::vision::items(&p.lines)})),
            ..NewDerivative::default()
        });
        out.texts.push(NewText {
            kind: "ocr".into(),
            text: text.clone(),
            page: Some(p.n),
            derivative: Some(format!("ocr:{key}")),
            ..NewText::default()
        });
        all.push(text);
    }
    out.value("text", json!(all.join("\n\n")))
        .value("pages", json!(pages))
}

#[async_trait::async_trait]
impl Step for ReadPages {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    /// Always: only a scan needs the OCR models, and `run` says so when it meets one. Waiting for them here held
    /// up every note and Word file too, and after a thousand of those the flow took in no more.
    fn ready(&self, _env: &StepEnv) -> Readiness {
        Readiness::Ready
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let path = the_file(&ctx)?;
        if read::format_of(&path).map_err(step_error)? != Format::Pdf {
            // other documents have their text: nothing to read
            (ctx.progress)(1.0);
            return Ok(ocr_outputs(&[]));
        }
        let every = ctx
            .params
            .get("every_page")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let dpi = u64_param(&ctx, "dpi", 200, 72, 600) as f32;
        let max = u64_param(&ctx, "max_pages", 2000, 1, 20_000) as usize;
        let min_chars = u64_param(&ctx, "min_chars", 2, 1, 20) as usize;
        let from_text = inputs.get("pages").cloned();
        let p = path.clone();
        let mut which =
            blocking(&ctx, move || pages_to_read(&p, from_text.as_ref(), every)).await?;
        which.truncate(max);
        if which.is_empty() {
            (ctx.progress)(1.0);
            return Ok(ocr_outputs(&[]));
        }
        let dir = models_dir(ctx.env).ok_or_else(|| StepError::crash("the step has no app"))?;
        let scripts_at = fusion_steps::vision::scripts_dir(ctx.env)
            .ok_or_else(|| StepError::crash("the step has no app"))?;
        let wanted = fusion_steps::vision::wanted_scripts(&ctx);
        let apple = fusion_vision::apple::here()
            && ctx.params.get("engine").and_then(Value::as_str) == Some("apple");
        let cancel = ctx.cancel.clone();
        let (tx, mut rx) = tokio::sync::watch::channel(0usize);
        let total = which.len();
        let work = tokio::task::spawn_blocking(move || -> Result<Vec<PageRead>, StepError> {
            // (Apple's reads by itself: no models)
            let ocrs = if apple {
                None
            } else {
                let on = fusion_steps::vision::download_allowed();
                let ocr =
                    Ocr::shared(&dir, on).map_err(|e| StepError::blocked("ocr models", e.0))?;
                Some((
                    ocr,
                    fusion_vision::scripts::shared(&scripts_at, &wanted, on),
                ))
            };
            let pages = Pages::open(&path).map_err(step_error)?;
            let mut out = Vec::new();
            for (i, n) in which.into_iter().enumerate() {
                if cancel.is_cancelled() {
                    return Err(StepError::cancelled());
                }
                let lines = match pages.draw(n, dpi, 6000) {
                    Ok(img) => {
                        let (w, h) = img.dimensions();
                        match &ocrs {
                            Some((ocr, recs)) => ocr.read_rgb_in(img.as_raw(), (w, h), recs),
                            None => fusion_vision::apple::read_rgb(img.as_raw(), (w, h)),
                        }
                        .unwrap_or_else(|e| {
                            log::warn!("doc.ocr: page {n}: {e}");
                            Vec::new()
                        })
                    }
                    Err(e) => {
                        log::warn!("doc.ocr: page {n}: {e}");
                        Vec::new()
                    }
                };
                out.push(PageRead {
                    n: n as i64,
                    lines: fusion_steps::vision::kept(lines, min_chars),
                });
                let _ = tx.send(i + 1);
            }
            Ok(out)
        });
        tokio::pin!(work);
        let read = loop {
            tokio::select! {
                () = ctx.cancel.cancelled() => return Err(StepError::cancelled()),
                done = &mut work => break done.map_err(|e| StepError::crash(format!("the step's work stopped: {e}")))??,
                changed = rx.changed() => {
                    if changed.is_err() {
                        break (&mut work).await.map_err(|e| StepError::crash(format!("the step's work stopped: {e}")))??;
                    }
                    (ctx.progress)(*rx.borrow() as f64 / total as f64);
                }
            }
        };
        (ctx.progress)(1.0);
        Ok(ocr_outputs(&read))
    }
}

// ------------------------------------------------------------------------------------------------ doc.split

/// `doc.split`.
pub struct Split {
    spec: StepSpec,
}

impl Split {
    pub fn new() -> Split {
        Split {
            spec: StepSpec::new("doc.split", 1, Class::Cpu)
                .title("Split into parts")
                .doc(
                    "Cuts a document into pieces for models, search by meaning and datasets: its pages (slides, \
                     sheets, chapters), its sections (by heading), or chunks of about a size cut at paragraph and \
                     sentence ends. Each piece knows the page and heading it came from. Pages read by OCR are used \
                     when they're given.",
                )
                .group(GROUP)
                .role(Role::Derive)
                .input(Port::new("ocr", PortType::Pages).optional().doc("from Read scanned pages: the text of pages that had none"))
                .output(Port::new("chunks", PortType::Json).doc("[{n, page, title, text, chars}]"))
                .accepts(documents())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "by": {"type": "string", "enum": ["auto", "page", "section", "size"], "default": "auto",
                               "title": "Split by",
                               "description": "auto: pages for PDFs, slides, sheets and books, sections for the rest; size: chunks of about Largest piece."},
                        "max_chars": {"type": "integer", "minimum": 200, "maximum": 100000, "default": 2000,
                                      "title": "Largest piece", "description": "Characters at most in a piece; longer pages or sections are cut."},
                        "overlap": {"type": "integer", "minimum": 0, "maximum": 5000, "default": 200,
                                    "title": "Overlap", "description": "With size: characters repeated from the end of one chunk at the start of the next."}
                    }
                })),
        }
    }
}

impl Default for Split {
    fn default() -> Split {
        Split::new()
    }
}

/// Puts OCR text (`[{n, text}]`) into the pages that had none.
pub fn fill_from_ocr(doc: &mut Doc, ocr: Option<&Value>) {
    let Some(Value::Array(pages)) = ocr else {
        return;
    };
    for p in pages {
        let (Some(n), Some(t)) = (
            p.get("n").and_then(Value::as_i64),
            p.get("text").and_then(Value::as_str),
        ) else {
            continue;
        };
        if let Some(part) = doc.parts.iter_mut().find(|x| x.n == n)
            && (pdf::needs_ocr(&part.text) || part.text.trim().is_empty())
            && !t.trim().is_empty()
        {
            part.text = t.to_string();
        }
    }
}

#[async_trait::async_trait]
impl Step for Split {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let by_name = ctx
            .params
            .get("by")
            .and_then(Value::as_str)
            .unwrap_or("auto")
            .to_string();
        let by = By::parse(&by_name).ok_or_else(|| {
            StepError::permanent(format!(
                "split by {by_name:?}: say auto, page, section or size"
            ))
        })?;
        let max = u64_param(&ctx, "max_chars", 2000, 200, 100_000) as usize;
        let overlap = u64_param(&ctx, "overlap", 200, 0, 5000) as usize;
        let (_, mut doc) = read_doc(&ctx).await?;
        fill_from_ocr(&mut doc, inputs.get("ocr"));
        let pieces = split::split(&doc, by, max, if by == By::Size { overlap } else { 0 });
        let items: Vec<Value> = pieces.iter().map(split::Piece::item).collect();
        (ctx.progress)(1.0);
        Ok(StepOutputs {
            derivatives: vec![NewDerivative {
                kind: "chunks".into(),
                key: format!("by={by_name}"),
                data: Some(json!({"by": by_name, "max_chars": max, "items": items})),
                ..NewDerivative::default()
            }],
            ..StepOutputs::default()
        }
        .value("chunks", json!(pieces)))
    }
}

// ------------------------------------------------------------------------------------------------ doc.to_pdf

/// `doc.to_pdf`.
pub struct ToPdf {
    spec: StepSpec,
}

impl ToPdf {
    pub fn new() -> ToPdf {
        ToPdf {
            spec: StepSpec::new("doc.to_pdf", 1, Class::Cpu)
                .title("Make a PDF")
                .doc(
                    "Makes a searchable PDF/A (the archival kind) of a document on this computer, with the owner's \
                     anytopdf: a Word, PowerPoint, Excel, EPUB, Markdown, HTML or text file becomes tagged text pages; \
                     a PDF (a scan most of all) becomes its pages as pictures with their text laid invisibly on top, \
                     where OCR read each line, so any PDF viewer can search and copy it.",
                )
                .group("make/document")
                .role(Role::Derive)
                .input(Port::new("ocr", PortType::Pages).optional().doc("from Read scanned pages: lines and where they are"))
                .output(Port::new("pdf", PortType::Document).doc("the PDF (derivative pdf)"))
                .accepts(documents())
                .params(json!({
                    "type": "object",
                    "properties": {
                        "dpi": {"type": "integer", "minimum": 72, "maximum": 400, "default": 150, "title": "Sharpness (dpi)",
                                "description": "For a PDF's pages drawn as pictures."},
                        "max_pages": {"type": "integer", "minimum": 1, "maximum": 5000, "default": 1000,
                                      "title": "At most", "description": "Pages at most (a PDF's)."},
                        "provenance": {"type": "boolean", "default": false, "title": "Where it came from",
                                       "description": "Add a last page saying where each page came from."}
                    }
                })),
        }
    }
}

impl Default for ToPdf {
    fn default() -> ToPdf {
        ToPdf::new()
    }
}

/// Lines `[{text, box}]` of page `n` in an OCR `pages` value.
fn ocr_lines(ocr: Option<&Value>, n: i64) -> Option<Vec<(String, Option<[f64; 4]>)>> {
    let page = ocr?
        .as_array()?
        .iter()
        .find(|p| p.get("n").and_then(Value::as_i64) == Some(n))?;
    let lines = page.get("lines")?.as_array()?;
    Some(
        lines
            .iter()
            .filter_map(|l| {
                let t = l.get("text")?.as_str()?.to_string();
                let b = l
                    .get("box")
                    .and_then(|b| serde_json::from_value::<[f64; 4]>(b.clone()).ok());
                Some((t, b))
            })
            .collect(),
    )
}

#[async_trait::async_trait]
impl Step for ToPdf {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let path = the_file(&ctx)?;
        let work = work_dir(&ctx)?;
        let dpi = u64_param(&ctx, "dpi", 150, 72, 400) as f32;
        let max = u64_param(&ctx, "max_pages", 1000, 1, 5000) as usize;
        let provenance = ctx
            .params
            .get("provenance")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let ocr = inputs.get("ocr").cloned();
        let cancel = ctx.cancel.clone();
        let out_file = work.join("document.pdf");
        let of = out_file.clone();
        let made = blocking(&ctx, move || {
            let doc = read::read(&path).map_err(step_error)?;
            let made = if doc.format == Format::Pdf {
                let mut which = page_list(None, doc.parts.len());
                which.truncate(max);
                let drawn = draw_pages(&path, &which, dpi, &work.join("pages"), &cancel, &|_| {})?;
                let pages: Vec<PageImage> = drawn
                    .into_iter()
                    .map(|(n, file)| {
                        let own = doc
                            .parts
                            .iter()
                            .find(|p| p.n == n)
                            .map(|p| p.text.clone())
                            .unwrap_or_default();
                        let lines = ocr_lines(ocr.as_ref(), n)
                            .filter(|l| !l.is_empty())
                            .unwrap_or_else(|| {
                                if own.trim().is_empty() {
                                    Vec::new()
                                } else {
                                    vec![(own, None)]
                                }
                            });
                        PageImage { n, file, lines }
                    })
                    .collect();
                topdf::make(
                    Content::Pages(pages),
                    &path,
                    provenance,
                    &work.join("pdf"),
                    &of,
                )
            } else {
                topdf::make(
                    Content::Text(&doc),
                    &path,
                    provenance,
                    &work.join("pdf"),
                    &of,
                )
            };
            made.map_err(|e| {
                StepError::permanent(format!("can't make the PDF: {e:#}")).with_kind("no pdf")
            })
        })
        .await?;
        (ctx.progress)(1.0);
        Ok(StepOutputs {
            derivatives: vec![NewDerivative {
                kind: "pdf".into(),
                key: "pdfa".into(),
                mime: Some("application/pdf".into()),
                file: Some(out_file),
                data: Some(
                    json!({"pages": made.pages, "profile": "PDF/A-3a", "warnings": made.warnings}),
                ),
                ..NewDerivative::default()
            }],
            ..StepOutputs::default()
        }
        .value("pdf", derivative_ref("pdf", "pdfa")))
    }
}
