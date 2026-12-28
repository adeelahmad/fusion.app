//! `text.chunk` ("Split text into chunks", ADR-090): a document's text (or any text coming in) cut into chunks for
//! the dataset nodes, as `Passages`, by one of four ways:
//!
//! - `markdown`: at headings; each chunk keeps the headings it sits under (`Setup › Install`); a long section is cut
//!   further the recursive way, short ones are put together up to the size.
//! - `recursive`: at paragraphs, then lines, then sentences, then words, packed up to the size, with an overlap.
//! - `fixed`: every `size` characters with an overlap, moved back to a space when one is near.
//! - `code`: at top-level definitions (fn, def, class, impl...), packed up to the size; nothing cut inside a line.
//! - `auto` (the default): markdown when the text has headings, code for source files, else recursive.
//!
//! The cuts the owner made by hand on the Make data page (Chunks) are kept in `<home>/chunks/<resource>.json` with the
//! text's digest; the node uses them while the text is the same (`use_saved`).
//!
//! `/api/chunks…`: `POST /api/chunks/preview` (`{resource | text, strategy, size, overlap, min}`): the chunks as the
//! node would make them, and whether saved cuts are used; `GET|PUT|DELETE /api/chunks/{id}`: a resource's saved cuts
//! (`{cuts: [character offsets], strategy}`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_config::PyError;
use fusion_datasets::rows::{Passage, to_value};
use fusion_flow::step::{Class, Inputs, Role, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Port, PortType, ResourceView, StepError};
use fusion_reads::api::{Api, Reply, Request};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use pycompat::Py;

use crate::llm;
use crate::{App, app_of};

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Chunk::new())]
}

/// The ways of cutting.
pub const STRATEGIES: [&str; 5] = ["auto", "markdown", "recursive", "fixed", "code"];

/// How to cut.
#[derive(Debug, Clone, PartialEq)]
pub struct How {
    pub strategy: String,
    /// Characters a chunk holds at most (a line of code or a word longer than this is kept whole).
    pub size: usize,
    /// Characters of the chunk before repeated at the start of the next (recursive and fixed).
    pub overlap: usize,
    /// Chunks shorter than this are put with the one before (markdown, code), or dropped when alone.
    pub min: usize,
    /// The file's name, for `auto` (code by extension).
    pub name: String,
    /// The headings a document was read with, in order (their level, and the line as it stands in the text): the
    /// text kept of a Markdown, Word or web page has no `#` before them.
    pub headings: Vec<(usize, String)>,
}

impl Default for How {
    fn default() -> How {
        How {
            strategy: "auto".into(),
            size: 1500,
            overlap: 150,
            min: 80,
            name: String::new(),
            headings: Vec::new(),
        }
    }
}

/// A chunk: where it is in the text (characters, end excluded) and the headings it sits under.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    pub start: usize,
    pub end: usize,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub heading: String,
}

const CODE_EXT: [&str; 24] = [
    "rs", "py", "js", "ts", "tsx", "jsx", "go", "java", "kt", "c", "h", "cc", "cpp", "hpp", "cs",
    "rb", "php", "swift", "scala", "sh", "lua", "sql", "m", "r",
];

fn heading_of(line: &str) -> Option<(usize, String)> {
    let t = line.trim_start();
    if line.len() - t.len() > 3 {
        return None;
    }
    let hashes = t.chars().take_while(|c| *c == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &t[hashes..];
    if !rest.starts_with(' ') {
        return None;
    }
    let title = rest.trim().trim_end_matches('#').trim();
    (!title.is_empty()).then(|| (hashes, title.to_string()))
}

impl How {
    /// Which way `auto` takes for this text, with the headings known.
    fn auto(&self, text: &str) -> &'static str {
        match auto_strategy(text, &self.name) {
            "recursive" if self.headings.len() >= 2 => "markdown",
            s => s,
        }
    }
}

/// Which way `auto` takes for this text.
pub fn auto_strategy(text: &str, name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    if name.contains('.') && CODE_EXT.contains(&ext.as_str()) {
        return "code";
    }
    let headings = text.lines().filter(|l| heading_of(l).is_some()).count();
    if headings >= 2 {
        "markdown"
    } else {
        "recursive"
    }
}

/// The char index of each byte offset is needed to give offsets in characters; we work in chars throughout.
fn chars(text: &str) -> Vec<char> {
    text.chars().collect()
}

/// Lines with where each starts (chars), the newline kept in the line.
fn lines_of(cs: &[char]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, c) in cs.iter().enumerate() {
        if *c == '\n' {
            out.push((start, i + 1));
            start = i + 1;
        }
    }
    if start < cs.len() {
        out.push((start, cs.len()));
    }
    out
}

/// Pieces of `[a, b)` at a separator, each piece keeping the separator at its end.
fn split_at_sep(cs: &[char], a: usize, b: usize, sep: &[char]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = a;
    let mut i = a;
    while i + sep.len() <= b {
        if cs[i..i + sep.len()] == *sep {
            let end = i + sep.len();
            out.push((start, end));
            start = end;
            i = end;
        } else {
            i += 1;
        }
    }
    if start < b {
        out.push((start, b));
    }
    out
}

const SEPS: [&str; 5] = ["\n\n", "\n", ". ", "; ", " "];

/// `[a, b)` cut the recursive way into spans of at most `size` (a single word longer than that kept whole).
fn recursive_spans(
    cs: &[char],
    a: usize,
    b: usize,
    size: usize,
    level: usize,
) -> Vec<(usize, usize)> {
    if b - a <= size {
        return vec![(a, b)];
    }
    let Some(sep) = SEPS.get(level) else {
        // no separator left: hard cut
        let mut out = Vec::new();
        let mut s = a;
        while s < b {
            out.push((s, (s + size).min(b)));
            s += size;
        }
        return out;
    };
    let sep: Vec<char> = sep.chars().collect();
    let parts = split_at_sep(cs, a, b, &sep);
    if parts.len() <= 1 {
        return recursive_spans(cs, a, b, size, level + 1);
    }
    let mut out = Vec::new();
    for (pa, pb) in parts {
        if pb - pa > size {
            out.extend(recursive_spans(cs, pa, pb, size, level + 1));
        } else {
            out.push((pa, pb));
        }
    }
    out
}

/// Small spans packed into chunks of at most `size`, each starting `overlap` characters back into the one before
/// (moved forward to a word's start), as the recursive way does.
fn pack(cs: &[char], spans: &[(usize, usize)], size: usize, overlap: usize) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut cur: Option<(usize, usize)> = None;
    for &(a, b) in spans {
        match cur {
            None => cur = Some((a, b)),
            Some((ca, cb)) if b - ca <= size => cur = Some((ca, b.max(cb))),
            Some(done) => {
                out.push(done);
                let mut start = a;
                if overlap > 0 {
                    let mut back = a.saturating_sub(overlap).max(done.0);
                    while back < a && !cs[back.saturating_sub(1)].is_whitespace() && back > done.0 {
                        back += 1;
                    }
                    if b - back <= size {
                        start = back;
                    }
                }
                cur = Some((start, b));
            }
        }
    }
    if let Some(c) = cur {
        out.push(c);
    }
    out
}

fn trimmed(cs: &[char], a: usize, b: usize) -> Option<(usize, usize)> {
    let mut a2 = a;
    let mut b2 = b;
    while a2 < b2 && cs[a2].is_whitespace() {
        a2 += 1;
    }
    while b2 > a2 && cs[b2 - 1].is_whitespace() {
        b2 -= 1;
    }
    (a2 < b2).then_some((a2, b2))
}

fn recursive(cs: &[char], a: usize, b: usize, how: &How) -> Vec<(usize, usize)> {
    let spans = recursive_spans(cs, a, b, how.size.max(1), 0);
    pack(cs, &spans, how.size.max(1), how.overlap.min(how.size / 2))
}

fn fixed(cs: &[char], how: &How) -> Vec<(usize, usize)> {
    let size = how.size.max(1);
    let overlap = how.overlap.min(size / 2);
    let mut out = Vec::new();
    let mut s = 0;
    while s < cs.len() {
        let mut e = (s + size).min(cs.len());
        if e < cs.len() {
            // back to a space in the last tenth, when there is one
            let floor = e.saturating_sub(size / 10).max(s + 1);
            if let Some(k) = (floor..e).rev().find(|k| cs[*k].is_whitespace()) {
                e = k + 1;
            }
        }
        out.push((s, e));
        if e >= cs.len() {
            break;
        }
        s = if e > s + overlap { e - overlap } else { e };
    }
    out
}

fn is_code_start(line: &str) -> bool {
    const STARTS: [&str; 26] = [
        "fn ",
        "pub ",
        "async fn",
        "impl ",
        "impl<",
        "struct ",
        "enum ",
        "trait ",
        "mod ",
        "def ",
        "class ",
        "async def",
        "function ",
        "export ",
        "const ",
        "let ",
        "var ",
        "func ",
        "package ",
        "interface ",
        "type ",
        "public ",
        "private ",
        "protected ",
        "#[",
        "@",
    ];
    !line.starts_with(char::is_whitespace) && STARTS.iter().any(|s| line.starts_with(s))
}

fn code(cs: &[char], how: &How) -> Vec<(usize, usize)> {
    let lines = lines_of(cs);
    // blocks: a top-level start opens a block (comments and attributes just above go with it)
    let mut blocks: Vec<(usize, usize)> = Vec::new();
    let mut start = 0;
    for (i, &(a, _)) in lines.iter().enumerate() {
        let line: String = cs[a..lines[i].1].iter().collect();
        if i > 0 && is_code_start(&line) {
            // take back the comment and attribute lines just above
            let mut k = i;
            while k > 0 {
                let prev: String = cs[lines[k - 1].0..lines[k - 1].1].iter().collect();
                let p = prev.trim_start();
                if p.starts_with("//")
                    || p.starts_with('#')
                    || p.starts_with("/*")
                    || p.starts_with('*')
                    || p.starts_with("\"\"\"")
                {
                    k -= 1;
                } else {
                    break;
                }
            }
            let cut = lines[k].0;
            if cut > start {
                blocks.push((start, cut));
                start = cut;
            }
        }
    }
    if start < cs.len() {
        blocks.push((start, cs.len()));
    }
    // a block bigger than the size goes at its lines; then pack with no overlap
    let mut spans = Vec::new();
    for (a, b) in blocks {
        if b - a > how.size {
            spans.extend(split_at_sep(cs, a, b, &['\n']));
        } else {
            spans.push((a, b));
        }
    }
    pack(cs, &spans, how.size.max(1), 0)
}

fn markdown(cs: &[char], how: &How) -> Vec<Piece> {
    let lines = lines_of(cs);
    let mut path: Vec<(usize, String)> = Vec::new();
    let mut sections: Vec<(usize, usize, String)> = Vec::new();
    let mut start = 0;
    let mut cur_heading = String::new();
    let mut in_fence = false;
    let mut known = how.headings.iter().peekable();
    for &(a, b) in &lines {
        let line: String = cs[a..b].iter().collect();
        let kept = known.next_if(|(_, t)| t == line.trim()).cloned();
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        }
        if in_fence {
            continue;
        }
        if let Some((level, title)) = kept.or_else(|| heading_of(line.trim_end_matches('\n'))) {
            if a > start {
                sections.push((start, a, cur_heading.clone()));
            }
            start = a;
            path.retain(|(l, _)| *l < level);
            path.push((level, title));
            cur_heading = path
                .iter()
                .map(|(_, t)| t.as_str())
                .collect::<Vec<_>>()
                .join(" › ");
        }
    }
    if start < cs.len() {
        sections.push((start, cs.len(), cur_heading));
    }
    // long sections cut further; short ones put with the next under the same top heading
    let mut out: Vec<Piece> = Vec::new();
    for (a, b, h) in sections {
        let spans = if b - a > how.size {
            recursive(cs, a, b, how)
        } else {
            vec![(a, b)]
        };
        for (sa, sb) in spans {
            if let Some(last) = out.last_mut()
                && (last.end - last.start) < how.min.max(1)
                && sb - last.start <= how.size
            {
                // a heading with little under it goes with what follows, under the more specific heading
                last.end = sb;
                last.heading = h.clone();
                continue;
            }
            out.push(Piece {
                start: sa,
                end: sb,
                heading: h.clone(),
            });
        }
    }
    out
}

/// The chunks of a text, the way asked; empty and whitespace-only chunks left out, the last one put with the one
/// before when it's under `min` (and fits).
pub fn split(text: &str, how: &How) -> Vec<Piece> {
    let cs = chars(text);
    if cs.iter().all(|c| c.is_whitespace()) {
        return Vec::new();
    }
    let strategy = match how.strategy.as_str() {
        "" | "auto" => how.auto(text),
        s => s,
    };
    let raw: Vec<Piece> = match strategy {
        "markdown" => markdown(&cs, how),
        "fixed" => fixed(&cs, how)
            .into_iter()
            .map(|(start, end)| Piece {
                start,
                end,
                heading: String::new(),
            })
            .collect(),
        "code" => code(&cs, how)
            .into_iter()
            .map(|(start, end)| Piece {
                start,
                end,
                heading: String::new(),
            })
            .collect(),
        _ => recursive(&cs, 0, cs.len(), how)
            .into_iter()
            .map(|(start, end)| Piece {
                start,
                end,
                heading: String::new(),
            })
            .collect(),
    };
    let mut out: Vec<Piece> = Vec::new();
    for p in raw {
        let Some((a, b)) = trimmed(&cs, p.start, p.end) else {
            continue;
        };
        out.push(Piece {
            start: a,
            end: b,
            heading: p.heading,
        });
    }
    if out.len() > 1
        && let Some(last) = out.last()
        && last.end - last.start < how.min
        && out[out.len() - 2].heading == last.heading
        && last.end - out[out.len() - 2].start <= how.size
    {
        let end = last.end;
        out.pop();
        if let Some(prev) = out.last_mut() {
            prev.end = end;
        }
    }
    out
}

/// Chunks from cuts the owner made: the text between consecutive cuts (character offsets), trimmed.
pub fn from_cuts(text: &str, cuts: &[usize]) -> Vec<Piece> {
    let cs = chars(text);
    let mut at: Vec<usize> = cuts
        .iter()
        .copied()
        .filter(|c| *c > 0 && *c < cs.len())
        .collect();
    at.sort_unstable();
    at.dedup();
    let mut bounds = vec![0];
    bounds.extend(at);
    bounds.push(cs.len());
    bounds
        .windows(2)
        .filter_map(|w| trimmed(&cs, w[0], w[1]))
        .map(|(start, end)| Piece {
            start,
            end,
            heading: String::new(),
        })
        .collect()
}

/// The text of a piece.
pub fn text_of(text: &str, p: &Piece) -> String {
    text.chars().skip(p.start).take(p.end - p.start).collect()
}

// ------------------------------------------------------------------------------------------------ saved cuts

/// A resource's cuts made by hand.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    /// SHA-256 of the text they were made on.
    pub digest: String,
    pub cuts: Vec<usize>,
    #[serde(default)]
    pub strategy: String,
    #[serde(default)]
    pub updated: f64,
}

fn saved_path(home: &Path, resource: i64) -> PathBuf {
    home.join("chunks").join(format!("{resource}.json"))
}

pub fn load_saved(home: &Path, resource: i64) -> Option<Saved> {
    std::fs::read(saved_path(home, resource))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
}

fn save_saved(home: &Path, resource: i64, s: &Saved) -> Result<(), String> {
    let p = saved_path(home, resource);
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("can't make {}: {e}", dir.display()))?;
    }
    let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    let tmp = p.with_extension("json.new");
    std::fs::write(&tmp, text).map_err(|e| format!("can't write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &p).map_err(|e| format!("can't write {}: {e}", p.display()))
}

pub fn text_digest(text: &str) -> String {
    fusion_flow::memo::sha256_hex(text.as_bytes())
}

/// The chunks for a resource's text: its saved cuts while the text is the same (and `use_saved`), else as asked.
pub fn chunks_for(
    home: &Path,
    resource: i64,
    text: &str,
    how: &How,
    use_saved: bool,
) -> (Vec<Piece>, bool) {
    if use_saved
        && resource > 0
        && let Some(s) = load_saved(home, resource)
        && s.digest == text_digest(text)
    {
        return (from_cuts(text, &s.cuts), true);
    }
    (split(text, how), false)
}

// ------------------------------------------------------------------------------------------------ text.chunk

fn how_of(params: &Value, name: &str) -> How {
    let num = |k: &str, d: usize| {
        params
            .get(k)
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(d)
    };
    How {
        strategy: params
            .get("strategy")
            .and_then(Value::as_str)
            .unwrap_or("auto")
            .to_string(),
        size: num("size", 1500).clamp(100, 50_000),
        overlap: num("overlap", 150).min(5000),
        min: num("min", 80).min(5000),
        name: name.to_string(),
        headings: Vec::new(),
    }
}

/// The headings `doc.text` kept of a resource's sections (none for a document in pages, or one with no headings).
fn headings_of(api: &Api, resource: i64) -> Vec<(usize, String)> {
    let kept = api.store().and_then(|st| {
        fusion_reads::db::one(
            &st,
            "SELECT data FROM derivatives WHERE resource_id = ? AND kind = 'pages' AND key = 'text' ORDER BY id DESC \
             LIMIT 1",
            &[Py::Int(resource.into())],
        )
    });
    let Ok(Some(row)) = kept else {
        return Vec::new();
    };
    let data: Value =
        serde_json::from_str(&fusion_reads::db::at(&row, "data").to_str()).unwrap_or(Value::Null);
    let items = data["items"].as_array().cloned().unwrap_or_default();
    items
        .iter()
        .enumerate()
        .filter(|(_, i)| i["page"].is_null())
        .filter_map(|(n, i)| {
            let title = i["label"].as_str()?.trim();
            // (a section before the first heading is called by its number)
            let none = title.is_empty() || title == format!("Section {}", n + 1);
            let level = i["level"].as_u64().unwrap_or(1).clamp(1, 6);
            (!none).then(|| (level as usize, title.to_string()))
        })
        .collect()
}

/// `text.chunk`.
pub struct Chunk {
    spec: StepSpec,
}

impl Chunk {
    pub fn new() -> Chunk {
        Chunk {
            spec: StepSpec::new("text.chunk", 1, Class::Cpu)
                .title("Split text into chunks")
                .doc(
                    "Cuts a document's text (or the text coming in) into chunks for the dataset nodes: at headings \
                     (markdown, each chunk keeps the headings it is under), at paragraphs, lines, sentences and words \
                     packed to a size (recursive), every so many characters (fixed), or at functions and classes \
                     (code). Auto picks by the text. Cuts you made by hand on Make data › Chunks are used while the \
                     text is the same.",
                )
                .group("datasets/make")
                .role(Role::Derive)
                .input(
                    Port::new("text", PortType::Text)
                        .optional()
                        .doc("the text (none: the text found in the resource)"),
                )
                .output(Port::new("passages", PortType::Passages).doc("the chunks, in order"))
                .output(Port::new("chunks", PortType::Json).doc("[{n, start, end, chars, heading}], characters"))
                .params(json!({"type": "object", "properties": {
                    "strategy": {"type": "string", "enum": STRATEGIES, "default": "auto", "title": "How to cut",
                                 "description": "auto: markdown when there are headings, code for source files, else recursive."},
                    "size": {"type": "integer", "minimum": 100, "maximum": 50000, "default": 1500, "title": "Chunk size (characters)"},
                    "overlap": {"type": "integer", "minimum": 0, "maximum": 5000, "default": 150, "title": "Overlap (characters)",
                                "description": "Recursive and fixed: the end of a chunk repeated at the start of the next."},
                    "min": {"type": "integer", "minimum": 0, "maximum": 5000, "default": 80, "title": "Shortest chunk",
                            "description": "Shorter chunks are put with the one before."},
                    "use_saved": {"type": "boolean", "default": true, "title": "Use cuts made by hand",
                                  "description": "The cuts made on Make data › Chunks, while the text is the same."},
                    "max_chunks": {"type": "integer", "minimum": 1, "maximum": 100000, "default": 2000, "title": "At most"}
                }})),
        }
    }
}

impl Default for Chunk {
    fn default() -> Chunk {
        Chunk::new()
    }
}

/// Chunks as passages: numbered, with their heading and place in the text.
pub fn passages(text: &str, pieces: &[Piece], step: &str) -> Vec<Passage> {
    pieces
        .iter()
        .enumerate()
        .map(|(n, p)| Passage {
            n,
            text: text_of(text, p),
            heading: (!p.heading.is_empty()).then(|| p.heading.clone()),
            span: Some([p.start, p.end]),
            steps: vec![step.to_string()],
            ..Passage::default()
        })
        .collect()
}

fn chunks_json(pieces: &[Piece]) -> Value {
    json!(pieces
        .iter()
        .enumerate()
        .map(|(n, p)| json!({"n": n, "start": p.start, "end": p.end, "chars": p.end - p.start, "heading": p.heading}))
        .collect::<Vec<_>>())
}

#[async_trait::async_trait]
impl Step for Chunk {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(llm::no_app)?;
        let text = match inputs.get("text").filter(|v| !v.is_null()) {
            Some(v) => llm::as_text(v),
            None => llm::resource_text(app, ctx.resource)?.text(),
        };
        let mut how = how_of(ctx.params, ctx.resource.name.as_deref().unwrap_or(""));
        if inputs.get("text").is_none_or(Value::is_null) {
            how.headings = headings_of(&app.api, ctx.resource.id);
        }
        let use_saved = ctx
            .params
            .get("use_saved")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let home = fusion_reads::api::home(&app.api);
        let (mut pieces, saved) = chunks_for(&home, ctx.resource.id, &text, &how, use_saved);
        let max = ctx
            .params
            .get("max_chunks")
            .and_then(Value::as_u64)
            .unwrap_or(2000) as usize;
        pieces.truncate(max.max(1));
        if saved {
            ctx.log(
                "info",
                "used the cuts made by hand",
                json!({"chunks": pieces.len()}),
            );
        }
        if pieces.is_empty() {
            return Ok(StepOutputs::default().value("chunks", json!([])));
        }
        let step = format!("{}@{}", self.spec.kind, self.spec.version);
        let ps = passages(&text, &pieces, &step);
        Ok(StepOutputs::default()
            .value("passages", to_value(&ps))
            .value("chunks", chunks_json(&pieces)))
    }
}

// ------------------------------------------------------------------------------------------------ /api/chunks

pub const ROUTES: [&str; 4] = [
    "POST /api/chunks/preview",
    "GET /api/chunks/{id}",
    "PUT /api/chunks/{id}",
    "DELETE /api/chunks/{id}",
];

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

fn ok(v: Value) -> Reply {
    Reply::ok(fusion_resources::model::py_of_json(&v))
}

fn body_of(req: &Request) -> Result<Value, PyError> {
    if req.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    serde_json::from_slice(&req.body).map_err(|e| value_error(format!("the body isn't JSON: {e}")))
}

/// A resource as the engine sees it.
pub fn view(api: &Api, id: i64) -> Result<ResourceView, PyError> {
    use fusion_flow::Resources as _;
    let st = fusion_resources::engine::open(&api.db_path())?;
    fusion_resources::engine::CatalogueResources::new(st)
        .views(&[id])
        .map_err(value_error)?
        .into_iter()
        .next()
        .ok_or_else(|| PyError::new("LookupError", format!("there's no resource {id}")))
}

/// A resource's text, as the dataset nodes read it.
pub fn resource_text(api: &Arc<Api>, id: i64) -> Result<(ResourceView, String), PyError> {
    let r = view(api, id)?;
    let app = App::bare(api.clone());
    let text = llm::resource_text(&app, &r)
        .map_err(|e| value_error(e.message))?
        .text();
    Ok((r, text))
}

/// A route of these, answered; None for any other.
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply, PyError>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, route, req))
}

fn preview(text: &str, pieces: &[Piece], saved: bool, strategy: &str) -> Value {
    json!({
        "chars": text.chars().count(),
        "strategy": strategy,
        "saved": saved,
        "chunks": pieces.iter().enumerate().map(|(n, p)| json!({
            "n": n, "start": p.start, "end": p.end, "chars": p.end - p.start, "heading": p.heading,
            "text": text_of(text, p),
        })).collect::<Vec<_>>(),
    })
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply, PyError> {
    let home = fusion_reads::api::home(api);
    match route {
        "POST /api/chunks/preview" => {
            let b = body_of(req)?;
            let rid = b.get("resource").and_then(Value::as_i64).unwrap_or(0);
            let (name, text) = if rid > 0 {
                let (r, t) = resource_text(api, rid)?;
                (r.name.unwrap_or_default(), t)
            } else {
                (
                    String::new(),
                    b.get("text")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                )
            };
            let mut how = how_of(&b, &name);
            if rid > 0 {
                how.headings = headings_of(api, rid);
            }
            let use_saved = b.get("use_saved").and_then(Value::as_bool).unwrap_or(true);
            let (pieces, saved) = chunks_for(&home, rid, &text, &how, use_saved);
            let strategy = match how.strategy.as_str() {
                "" | "auto" => how.auto(&text).to_string(),
                s => s.to_string(),
            };
            let mut v = preview(&text, &pieces, saved, &strategy);
            v["resource"] = json!(rid);
            v["name"] = json!(name);
            v["has_saved"] = json!(rid > 0 && load_saved(&home, rid).is_some());
            Ok(ok(v))
        }
        "GET /api/chunks/{id}" => {
            let rid: i64 = req
                .param("id")
                .parse()
                .map_err(|_| value_error("a resource's number"))?;
            let s = load_saved(&home, rid);
            Ok(ok(json!({"resource": rid, "saved": s})))
        }
        "PUT /api/chunks/{id}" => {
            let rid: i64 = req
                .param("id")
                .parse()
                .map_err(|_| value_error("a resource's number"))?;
            let b = body_of(req)?;
            let cuts: Vec<usize> = b
                .get("cuts")
                .and_then(Value::as_array)
                .ok_or_else(|| value_error("cuts: a list of character offsets"))?
                .iter()
                .filter_map(Value::as_u64)
                .filter_map(|c| usize::try_from(c).ok())
                .collect();
            if cuts.len() > 100_000 {
                return Err(value_error("cuts: at most 100,000"));
            }
            let (_, text) = resource_text(api, rid)?;
            let s = Saved {
                digest: text_digest(&text),
                cuts,
                strategy: b
                    .get("strategy")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                updated: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs_f64())
                    .unwrap_or(0.0),
            };
            save_saved(&home, rid, &s).map_err(value_error)?;
            let pieces = from_cuts(&text, &s.cuts);
            Ok(ok(preview(&text, &pieces, true, "saved")))
        }
        "DELETE /api/chunks/{id}" => {
            let rid: i64 = req
                .param("id")
                .parse()
                .map_err(|_| value_error("a resource's number"))?;
            let _ = std::fs::remove_file(saved_path(&home, rid));
            Ok(ok(json!({"resource": rid, "saved": null})))
        }
        _ => Err(PyError::new("LookupError", route.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(t: &str, ps: &[Piece]) -> Vec<String> {
        ps.iter().map(|p| text_of(t, p)).collect()
    }

    #[test]
    fn markdown_keeps_headings() {
        let t = "# Guide\nIntro words here that are long enough to stand alone as a chunk of their own.\n\n## Install\n\
Run the installer and follow the steps on screen until it says done.\n\n## Use\nOpen the app. \
Pick a file and press go; it is ready when the light is green.\n";
        let how = How {
            min: 20,
            ..How::default()
        };
        let ps = split(t, &how);
        let hs: Vec<&str> = ps.iter().map(|p| p.heading.as_str()).collect();
        assert_eq!(hs, vec!["Guide", "Guide › Install", "Guide › Use"]);
        assert!(texts(t, &ps)[1].starts_with("## Install"));
        assert_eq!(auto_strategy(t, "guide.md"), "markdown");
    }

    /// A document's kept text has no `#`: its headings are the ones it was read with.
    #[test]
    fn headings_a_document_was_read_with() {
        let t = "Guide\nIntro words here that are long enough to stand alone.\nInstall\nRun the installer and Use it \
when it says done.\nUse\nOpen the app and pick a file.\n";
        let how = How {
            min: 20,
            headings: vec![
                (1, "Guide".into()),
                (2, "Install".into()),
                (2, "Use".into()),
            ],
            ..How::default()
        };
        let hs: Vec<String> = split(t, &how).into_iter().map(|p| p.heading).collect();
        assert_eq!(hs, vec!["Guide", "Guide › Install", "Guide › Use"]);
        assert_eq!(how.auto(t), "markdown");
        assert_eq!(How::default().auto(t), "recursive");
    }

    #[test]
    fn recursive_packs_to_size_with_overlap() {
        let para = "One sentence here. Another one there. ".repeat(20);
        let t = format!("{para}\n\n{para}\n\n{para}");
        let how = How {
            strategy: "recursive".into(),
            size: 300,
            overlap: 40,
            ..How::default()
        };
        let ps = split(&t, &how);
        assert!(ps.len() >= 8, "{}", ps.len());
        assert!(ps.iter().all(|p| p.end - p.start <= 300));
        // overlap: a chunk starts before the one before ends
        assert!(ps.windows(2).any(|w| w[1].start < w[0].end));
        // everything is covered
        assert_eq!(ps.first().map(|p| p.start), Some(0));
        assert_eq!(ps.last().map(|p| p.end), Some(t.trim_end().chars().count()));
    }

    #[test]
    fn fixed_and_code() {
        let t = "word ".repeat(100);
        let how = How {
            strategy: "fixed".into(),
            size: 100,
            overlap: 0,
            min: 0,
            ..How::default()
        };
        let ps = split(&t, &how);
        assert!(ps.iter().all(|p| p.end - p.start <= 100));
        assert!(
            texts(&t, &ps)
                .iter()
                .all(|x| !x.contains("wor ") && !x.starts_with("ord"))
        );
        let src = "use std::io;\n\n/// adds\nfn add(a: i32) -> i32 {\n    a + 1\n}\n\nfn sub(a: i32) -> i32 {\n    a - 1\n}\n";
        let how = How {
            strategy: "auto".into(),
            size: 60,
            min: 0,
            name: "lib.rs".into(),
            ..How::default()
        };
        let ps = split(src, &how);
        let got = texts(src, &ps);
        // the doc comment stays with its function (never ends a chunk)
        assert!(got.iter().all(|c| !c.ends_with("/// adds")), "{got:?}");
        assert!(
            got.iter().any(|c| c.contains("/// adds\nfn add")),
            "{got:?}"
        );
        assert!(got.iter().any(|c| c.starts_with("fn sub")), "{got:?}");
    }

    #[test]
    fn cuts_by_hand() {
        let t = "aaa bbb ccc ddd";
        let ps = from_cuts(t, &[4, 8, 8, 99]);
        assert_eq!(texts(t, &ps), vec!["aaa", "bbb", "ccc ddd"]);
        assert!(split("   \n ", &How::default()).is_empty());
        // non-ASCII: offsets are characters
        let t = "é é é\n\nü ü";
        let ps = from_cuts(t, &[5]);
        assert_eq!(texts(t, &ps), vec!["é é é", "ü ü"]);
    }
}
