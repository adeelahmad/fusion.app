//! pytts/ai.py: AI over the catalogue, with any client from llm.rs.
//!
//!   workflows   summaries and custom prompt pipelines (YAML): steps that see the whole transcript,
//!               map over chunks, reduce (in rounds when the parts don't fit), and ask follow-ups in
//!               the same conversation. Built-ins are compiled in (pytts/prompts), yours are read
//!               from HOME/prompts.
//!   chat        questions about one recording; long transcripts are narrowed to what matters.
//!   agent       questions about the whole archive: the model searches, lists, counts and reads
//!               with tools, up to a cap on tool calls, and cites [#file @ hh:mm:ss].
//!   fix_lines   proposed corrections of what speech recognition got wrong.
//!
//! Everything here is synchronous: a job's thread runs it.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::Instant;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result, Settings};
use indexmap::IndexMap;
use pycompat::{Dict, Py, str_repr};

use crate::catalog as C;
use crate::db::{self, at};
use crate::graph as G;
use crate::graph_ops as GO;
use crate::llm::{Client, Reply};
use crate::py::{dict, get_or_none, int, s, str_or_empty};
use crate::pyfmt::{self, FmtError};
use crate::text::hms;

pub type Event = Arc<dyn Fn(Py) + Send + Sync>;

pub const CHARS_PER_TOKEN: f64 = 3.5;

/// `CITE`: [#12] or [#12 @ 00:03:21].
pub fn cite() -> &'static pycompat::re::Re {
    pycompat::re!(r"\[#(\d+)(?:\s*@\s*(\d{1,2}:\d{2}(?::\d{2})?))?\]")
}

pub const SYSTEM: &str = "You work with transcripts of recorded conversations, mostly Roman Urdu (Urdu written in Latin letters) \
and English, transcribed automatically: expect misheard words and names, and spelling that varies. \
Lines look like '[hh:mm:ss] Speaker: text'; refer to moments by their timestamp. Don't invent what \
isn't in the transcript. Write in {output_language}.";
const COMBINE: &str = "Below are results of the same task, each done on one consecutive part of a single recording \
(\"{title}\"). Merge them into one result for the whole recording, in the same format: keep every \
distinct point and its timestamps, drop repeats, keep the order of events.\n\n{parts}";

/// The built-in workflows (pytts/prompts), as files sorted by name.
const BUILTIN: [(&str, &str); 9] = [
    (
        "action_items.yml",
        include_str!("../../../pytts/prompts/action_items.yml"),
    ),
    (
        "chapters.yml",
        include_str!("../../../pytts/prompts/chapters.yml"),
    ),
    (
        "collection_summary.yml",
        include_str!("../../../pytts/prompts/collection_summary.yml"),
    ),
    (
        "english.yml",
        include_str!("../../../pytts/prompts/english.yml"),
    ),
    (
        "entities.yml",
        include_str!("../../../pytts/prompts/entities.yml"),
    ),
    (
        "minutes.yml",
        include_str!("../../../pytts/prompts/minutes.yml"),
    ),
    (
        "person_profile.yml",
        include_str!("../../../pytts/prompts/person_profile.yml"),
    ),
    ("qa.yml", include_str!("../../../pytts/prompts/qa.yml")),
    (
        "summary.yml",
        include_str!("../../../pytts/prompts/summary.yml"),
    ),
];

// --------------------------------------------------------------------------- small Python things

/// `type(v).__name__` as tracebacks give it.
fn tp_name(v: &Py) -> &'static str {
    match v {
        Py::Date(_) => "datetime.date",
        Py::DateTime(_) => "datetime.datetime",
        other => other.type_name(),
    }
}

fn type_error(m: impl Into<String>) -> PyError {
    PyError::new("TypeError", m)
}

fn no_attr(v: &Py, name: &str) -> PyError {
    PyError::new(
        "AttributeError",
        format!("'{}' object has no attribute '{name}'", tp_name(v)),
    )
}

/// `d.get(key)` on what should be a dict.
fn a_get<'a>(a: &'a Py, key: &str) -> Result<&'a Py> {
    match a {
        Py::Dict(d) => Ok(d.get_str(key).unwrap_or(&Py::None)),
        other => Err(no_attr(other, "get")),
    }
}

/// `d[key]` on what should be a dict.
fn a_item<'a>(a: &'a Py, key: &str) -> Result<&'a Py> {
    match a {
        Py::Dict(d) => d.get_str(key).ok_or_else(|| db::key_error(key)),
        Py::Str(_) => Err(type_error("string indices must be integers, not 'str'")),
        Py::List(_) | Py::Tuple(_) => Err(type_error(format!(
            "{} indices must be integers or slices, not str",
            a.type_name()
        ))),
        other => Err(type_error(format!(
            "'{}' object is not subscriptable",
            tp_name(other)
        ))),
    }
}

/// `str + str`.
fn concat(a: &Py, b: &str) -> Result<String> {
    match a {
        Py::Str(t) => Ok(format!("{t}{b}")),
        other => Err(type_error(format!(
            "unsupported operand type(s) for +: '{}' and 'str'",
            tp_name(other)
        ))),
    }
}

/// `int(v)`.
fn to_int(v: &Py) -> Result<i64> {
    crate::py::py_int(v).map_err(|e| PyError::parse(&e, "ValueError"))
}

/// `for x in v`.
fn iterate(v: &Py) -> Result<Vec<Py>> {
    match v {
        Py::List(x) | Py::Tuple(x) => Ok(x.clone()),
        Py::Dict(d) => Ok(d.iter().map(|(k, _)| k.clone()).collect()),
        Py::Str(t) => Ok(t.chars().map(|c| s(c.to_string())).collect()),
        Py::Bytes(b) => Ok(b.iter().map(|x| int(i64::from(*x))).collect()),
        other => Err(type_error(format!(
            "'{}' object is not iterable",
            tp_name(other)
        ))),
    }
}

/// Characters of text (`len(s)`).
fn n_chars(t: &str) -> i64 {
    t.chars().count() as i64
}

/// `s[:n]` (n may be negative).
fn head(t: &str, n: i64) -> String {
    let len = n_chars(t);
    let n = if n < 0 { (len + n).max(0) } else { n.min(len) };
    t.chars().take(usize::try_from(n).unwrap_or(0)).collect()
}

fn rstrip(t: &str) -> &str {
    t.trim_end_matches(pycompat::is_space)
}

fn strip(t: &str) -> String {
    pycompat::strip(t).to_string()
}

/// `datetime.fromtimestamp(t).strftime(...)` for "%Y-%m-%d" (and " %H:%M").
pub(crate) fn local_date(t: f64, minutes: bool) -> Result<String> {
    let m = pycompat::datetime::fromtimestamp(t).map_err(|e| PyError::parse(&e, "ValueError"))?;
    let day = format!("{}-{:02}-{:02}", m.year, m.month, m.day);
    Ok(if minutes {
        format!("{day} {:02}:{:02}", m.hour, m.minute)
    } else {
        day
    })
}

fn cfg_str(cfg: &Settings, k: &str) -> String {
    str_or_empty(cfg.get(k))
}

fn cfg_int(cfg: &Settings, k: &str) -> i64 {
    let v = cfg.get(k);
    db::i(v)
        .or_else(|| crate::py::number(v).map(|x| x as i64))
        .unwrap_or(0)
}

fn out_lang(cfg: &Settings) -> String {
    let l = cfg_str(cfg, "ai_output_language");
    if l.is_empty() { "English".into() } else { l }
}

fn message(role: &str, content: impl Into<String>) -> Py {
    dict([("role", s(role)), ("content", s(content.into()))])
}

/// `{**a, **b, k: v...}`.
fn merged(parts: &[&Dict], extra: Vec<(&str, Py)>) -> Dict {
    let mut d = Dict::new();
    for p in parts {
        for (k, v) in p.iter() {
            d.insert(k.clone(), v.clone());
        }
    }
    for (k, v) in extra {
        d.insert(s(k), v);
    }
    d
}

// --------------------------------------------------------------------------- fill

/// `fill(template, values)`: str.format with the values; an unknown {placeholder} stays as written,
/// and a template the formatter refuses (stray braces) gets what can be substituted.
pub fn fill(template: &str, values: &Dict) -> Result<String> {
    let get = |k: &str| {
        values
            .get_str(k)
            .cloned()
            .unwrap_or_else(|| s(format!("{{{k}}}")))
    };
    match pyfmt::vformat(template, &get) {
        Ok(t) => Ok(t),
        Err(FmtError::Hard(kind, m)) => Err(PyError::new(kind, m)),
        Err(FmtError::Soft(_)) => {
            let mut out = template.to_string();
            for (k, v) in values.iter() {
                let Py::Str(k) = k else {
                    return Err(type_error(format!(
                        "can only concatenate str (not \"{}\") to str",
                        tp_name(k)
                    )));
                };
                out = out.replace(&format!("{{{k}}}"), &v.to_str());
            }
            Ok(out)
        }
    }
}

fn fill1(template: &str, k: &str, v: Py) -> Result<String> {
    let mut d = Dict::new();
    d.insert(s(k), v);
    fill(template, &d)
}

// --------------------------------------------------------------------------- workflows

/// A workflow: steps (prompt / map / reduce / ask), each a dict as written plus kind and text.
#[derive(Debug, Clone)]
pub struct Workflow {
    pub name: String,
    pub title: Py,
    pub description: Py,
    pub system: Py,
    pub steps: Vec<Dict>,
    pub output: Py,
    pub source: String,
}

impl Workflow {
    pub fn from_doc(name: &str, doc: &Py, source: &str) -> Result<Workflow> {
        let given = a_get(doc, "steps")?;
        let steps = if given.truthy() {
            iterate(given)?
        } else if a_get(doc, "prompt")?.truthy() {
            vec![dict([("prompt", a_item(doc, "prompt")?.clone())])]
        } else {
            Vec::new()
        };
        if steps.is_empty() {
            return Err(db::value_error(format!("workflow {name}: no steps")));
        }
        let mut norm = Vec::new();
        for (i, st) in steps.iter().enumerate() {
            let mut st = match st {
                Py::Dict(d) => d.clone(),
                other => {
                    let mut d = Dict::new();
                    d.insert(s("prompt"), s(other.to_str()));
                    d
                }
            };
            let kinds: Vec<&str> = ["prompt", "map", "reduce", "ask"]
                .into_iter()
                .filter(|k| st.get_str(k).is_some())
                .collect();
            if kinds.len() != 1 {
                return Err(db::value_error(format!(
                    "workflow {name}, step {}: needs exactly one of prompt / map / reduce / ask",
                    i + 1
                )));
            }
            let text = st.get_str(kinds[0]).map(Py::to_str).unwrap_or_default();
            st.insert(s("kind"), s(kinds[0]));
            st.insert(s("text"), s(text));
            if st.get_str("id").is_none() {
                st.insert(s("id"), s(format!("step{}", i + 1)));
            }
            norm.push(st);
        }
        let title = a_get(doc, "title")?;
        let got = |k: &str| -> Result<Py> {
            Ok(match doc {
                Py::Dict(d) => d.get_str(k).cloned().unwrap_or_else(|| s("")),
                other => return Err(no_attr(other, "get")),
            })
        };
        Ok(Workflow {
            name: name.to_string(),
            title: if title.truthy() {
                title.clone()
            } else {
                s(pycompat::title(&name.replace('_', " ")))
            },
            description: got("description")?,
            system: got("system")?,
            steps: norm,
            output: got("output")?,
            source: source.to_string(),
        })
    }

    /// `Workflow.adhoc(prompt)`: one prompt given as text.
    pub fn adhoc(prompt: &str) -> Result<Workflow> {
        let prompt = if prompt.contains("{transcript}") {
            prompt.to_string()
        } else {
            format!("{}\n\nTranscript:\n{{transcript}}", rstrip(prompt))
        };
        Workflow::from_doc(
            "custom",
            &dict([("title", s("Custom prompt")), ("prompt", s(prompt))]),
            "prompt",
        )
    }

    fn broken(name: &str, e: &PyError, source: &str) -> Workflow {
        let text = if e.kind == "KeyError" {
            str_repr(&e.message)
        } else {
            e.message.clone()
        };
        Workflow {
            name: name.into(),
            title: s(name),
            description: s(format!("BROKEN: {text}")),
            system: s(""),
            steps: Vec::new(),
            output: s(""),
            source: source.into(),
        }
    }

    pub fn summary(&self) -> Py {
        dict([
            ("name", s(self.name.clone())),
            ("title", self.title.clone()),
            ("description", self.description.clone()),
            ("source", s(self.source.clone())),
            (
                "steps",
                Py::List(
                    self.steps
                        .iter()
                        .map(|st| st.get_str("kind").cloned().unwrap_or(Py::None))
                        .collect(),
                ),
            ),
        ])
    }
}

/// `Path.stem`.
fn stem(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 && i < name.len() - 1 => &name[..i],
        _ => name,
    }
}

fn load_workflow(stem: &str, text: Result<String>, source: &str) -> Workflow {
    let doc = text.and_then(|t| pycompat::safe_load(&t, "<unicode string>").map_err(PyError::from));
    match doc.and_then(|d| {
        let d = if d.truthy() { d } else { Py::Dict(Dict::new()) };
        Workflow::from_doc(stem, &d, source)
    }) {
        Ok(w) => w,
        Err(e) => Workflow::broken(stem, &e, source),
    }
}

/// `workflows()`: the built-in ones, then yours (one of yours with a built-in's name takes its place).
pub fn workflows(home: &Path) -> IndexMap<String, Workflow> {
    let mut out: IndexMap<String, Workflow> = IndexMap::new();
    for (file, text) in BUILTIN {
        let st = stem(file);
        out.insert(
            st.to_string(),
            load_workflow(st, Ok(text.to_string()), "built-in"),
        );
    }
    let folder = home.join("prompts");
    if folder.is_dir() {
        let mut names: Vec<String> = std::fs::read_dir(&folder)
            .map(|rd| {
                rd.filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
                    .filter(|n| pycompat::re!(r"(?s)\A.*\.y.*ml\Z").is_match(n))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        for n in names {
            let path = folder.join(&n);
            let text = fusion_config::path::read_text(&path.to_string_lossy());
            let st = stem(&n);
            out.insert(st.to_string(), load_workflow(st, text, "yours"));
        }
    }
    out
}

/// `get_workflow(name_or_prompt)`: a workflow by name, or the text as an ad-hoc prompt.
pub fn get_workflow(home: &Path, name_or_prompt: &str) -> Result<Workflow> {
    let wfs = workflows(home);
    if let Some(wf) = wfs.get(name_or_prompt) {
        if wf.steps.is_empty() {
            return Err(db::value_error(format!(
                "workflow {name_or_prompt}: {}",
                wf.description.to_str()
            )));
        }
        return Ok(wf.clone());
    }
    if pycompat::strip(name_or_prompt).contains(' ') || name_or_prompt.chars().count() > 40 {
        return Workflow::adhoc(name_or_prompt);
    }
    let mut names: Vec<&String> = wfs.keys().collect();
    names.sort();
    Err(db::value_error(format!(
        "no workflow {} (have: {}); or pass a prompt in quotes",
        str_repr(name_or_prompt),
        names
            .iter()
            .map(|n| n.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    )))
}

// --------------------------------------------------------------------------- recordings

/// One recording (or a collection, or one person's lines), ready for prompts.
#[derive(Debug, Clone, Default)]
pub struct Recording {
    pub media_id: i64,
    pub title: String,
    pub date: String,
    pub duration: String,
    pub language: String,
    pub speakers: String,
    pub lines: Vec<String>,
    /// Added to the system prompt (how to cite in a collection).
    pub note: String,
    pub extra: Dict,
}

fn minutes_0f(seconds: &Py) -> String {
    let x = if seconds.truthy() {
        crate::py::number(seconds).unwrap_or(0.0)
    } else {
        0.0
    };
    format!("{:.0}", x / 60.0)
}

impl Recording {
    pub fn load(st: &Arc<Store>, media_id: i64) -> Result<Recording> {
        let Some(doc) = C::file_doc(st, media_id)? else {
            return Err(db::lookup_error(format!(
                "no file #{media_id} in the catalogue"
            )));
        };
        let m = get_or_none(&doc, "media");
        let lines = C::transcript_lines(st, media_id, None, None, true)?;
        if lines.is_empty() {
            return Err(db::lookup_error(format!(
                "#{media_id} {} has no transcript",
                get_or_none(m, "name").to_str()
            )));
        }
        let dated = get_or_none(m, "dated");
        let date = if dated.truthy() {
            local_date(crate::py::number(dated).unwrap_or(0.0), true)?
        } else {
            "unknown".into()
        };
        let spk: Vec<String> = crate::py::iter_or_empty(Some(get_or_none(&doc, "speakers")))?
            .iter()
            .map(|sp| {
                let v = get_or_none(sp, "voice");
                let who = if v.truthy() {
                    v
                } else {
                    get_or_none(sp, "label")
                };
                format!(
                    "{} ({} min)",
                    who.to_str(),
                    minutes_0f(get_or_none(sp, "seconds"))
                )
            })
            .collect();
        let lang = get_or_none(m, "language");
        Ok(Recording {
            media_id,
            title: get_or_none(m, "name").to_str(),
            date,
            duration: hms(crate::py::number(get_or_none(m, "duration")), false),
            language: if lang.truthy() {
                lang.to_str()
            } else {
                String::new()
            },
            speakers: if spk.is_empty() {
                "unknown".into()
            } else {
                spk.join(", ")
            },
            lines,
            ..Recording::default()
        })
    }

    /// A collection as one long "recording": each member under a heading, its lines as
    /// [#id @ hh:mm:ss]; a member with an up-to-date summary is represented by that summary.
    pub fn collection(st: &Arc<Store>, cid: i64, use_summaries: bool) -> Result<Recording> {
        let c = crate::collect::get(st, cid)?;
        let ids = crate::collect::member_ids(st, cid)?;
        let files = crate::shelf::files(st, cid)?;
        if ids.is_empty() && files.is_empty() {
            return Err(db::lookup_error(format!(
                "the collection {} is empty",
                at(&c, "name").to_str()
            )));
        }
        let mut lines: Vec<String> = Vec::new();
        let mut names: IndexMap<String, f64> = IndexMap::new();
        let mut langs: IndexMap<String, i64> = IndexMap::new();
        let mut total = 0.0;
        let mut dates: Vec<String> = Vec::new();
        let mut used_summaries = 0;
        for mid in ids.iter().copied() {
            let m = db::one(
                st,
                "SELECT m.name, m.dated, m.duration, r.language, r.updated, r.edited FROM media m \
                 LEFT JOIN results r ON r.media_id = m.id WHERE m.id = ?",
                &[int(mid)],
            )?
            .ok_or_else(|| no_attr(&Py::None, "get"))?;
            let dated = at(&m, "dated");
            let when = if dated.truthy() {
                local_date(crate::py::number(dated).unwrap_or(0.0), false)?
            } else {
                "undated".into()
            };
            if dated.truthy() {
                dates.push(when.clone());
            }
            let duration = at(&m, "duration");
            if duration.truthy() {
                total += crate::py::number(duration).unwrap_or(0.0);
            }
            let lang = at(&m, "language");
            *langs
                .entry(if lang.truthy() {
                    lang.to_str()
                } else {
                    String::new()
                })
                .or_insert(0) += 1;
            for sp in db::all(
                st,
                "SELECT COALESCE(v.name, sp.label) AS name, sp.seconds FROM speakers sp LEFT JOIN \
                 voices v ON v.id = sp.voice_id WHERE sp.media_id = ?",
                &[int(mid)],
            )? {
                let secs = at(&sp, "seconds");
                let add = if secs.truthy() {
                    crate::py::number(secs).unwrap_or(0.0)
                } else {
                    0.0
                };
                *names.entry(at(&sp, "name").to_str()).or_insert(0.0) += add;
            }
            let head = format!(
                "=== [#{mid}] {when} {} ({}) ===",
                at(&m, "name").to_str(),
                hms(crate::py::number(duration), false)
            );
            let mut summary = None;
            if use_summaries {
                let num = |k: &str| {
                    let v = at(&m, k);
                    if v.truthy() {
                        crate::py::number(v).unwrap_or(0.0)
                    } else {
                        0.0
                    }
                };
                summary = db::one(
                    st,
                    "SELECT content FROM ai_docs WHERE media_id = ? AND workflow = 'summary' AND created >= ? \
                     ORDER BY created DESC LIMIT 1",
                    &[int(mid), Py::Float(num("updated").max(num("edited")) - 5.0)],
                )?;
            }
            if let Some(sm) = summary {
                used_summaries += 1;
                lines.push(format!("{head} (its summary)"));
                let content = str_or_empty(at(&sm, "content"));
                lines.extend(
                    pycompat::splitlines(&content)
                        .into_iter()
                        .filter(|ln| !pycompat::strip(ln).is_empty())
                        .map(str::to_string),
                );
                continue;
            }
            lines.push(head);
            for ln in C::transcript_lines(st, mid, None, None, true)? {
                lines.push(
                    pycompat::re!(r"^\[(\d{2}:\d{2}:\d{2})\]").sub_with(&ln, 1, |x| {
                        format!("[#{mid} @ {}]", x.group(1).unwrap_or(""))
                    }),
                );
            }
        }
        // the documents, emails, web pages and pictures in it (ADR-175), after the recordings: a collection without
        // any reads exactly as it always did
        for f in &files {
            let when = f.day()?;
            if when != "undated" {
                dates.push(when.clone());
            }
            lines.push(format!(
                "=== [x{}] {when} {} ({}) ===",
                f.id, f.name, f.kind
            ));
            let said = crate::shelf::file_lines(st, f.id)?;
            if said.is_empty() {
                lines.push("(no text in it)".into());
            }
            lines.extend(said);
        }
        let span = match (dates.iter().min(), dates.iter().max()) {
            (Some(a), Some(b)) => format!("{a} to {b}"),
            _ => "undated".into(),
        };
        let mut ranked: Vec<(&String, &f64)> = names.iter().collect();
        ranked.sort_by(|a, b| b.1.partial_cmp(a.1).unwrap_or(std::cmp::Ordering::Equal));
        let spk: Vec<String> = ranked
            .into_iter()
            .take(15)
            .map(|(n, secs)| format!("{n} ({:.0} min)", secs / 60.0))
            .collect();
        let mut language = String::new();
        let mut best = i64::MIN;
        for (l, n) in &langs {
            if *n > best {
                best = *n;
                language = l.clone();
            }
        }
        let desc = c
            .get_str("description")
            .filter(|d| d.truthy())
            .map(Py::to_str)
            .unwrap_or_default();
        let mut extra = Dict::new();
        // (the prompts say "{count} recordings")
        extra.insert(
            s("count"),
            if files.is_empty() {
                int(ids.len() as i64)
            } else {
                s(format!(
                    "{} file{}, {} of them",
                    ids.len() + files.len(),
                    if ids.len() + files.len() == 1 {
                        ""
                    } else {
                        "s"
                    },
                    if ids.is_empty() {
                        "none".to_string()
                    } else {
                        ids.len().to_string()
                    }
                ))
            },
        );
        extra.insert(s("collection"), at(&c, "name").clone());
        extra.insert(s("description"), s(desc));
        extra.insert(s("summaries_used"), int(used_summaries));
        Ok(Recording {
            media_id: 0,
            title: at(&c, "name").to_str(),
            date: span,
            duration: hms(Some(total), false),
            language,
            speakers: if spk.is_empty() {
                "unknown".into()
            } else {
                spk.join(", ")
            },
            lines,
            note: format!(
                "These are several recordings of one collection, each under a === [#id] date name === heading. Lines \
                 start with [#id @ hh:mm:ss]: cite moments exactly like that, and whole recordings as [#id]. Some \
                 recordings are given by their summary instead of their lines.{}",
                if files.is_empty() {
                    ""
                } else {
                    " The collection's other files (documents, emails, web pages, pictures) are under === [x<id>] date \
                     name (kind) === headings, and count as much as the recordings: cite them exactly as their lines \
                     start, like [x12 p.3], or [x12] for a whole file."
                }
            ),
            extra,
        })
    }

    /// Everything one person said, oldest first, as [#id @ hh:mm:ss] lines (for a profile of them).
    pub fn person(st: &Arc<Store>, name: &str) -> Result<Recording> {
        let prof = crate::people::profile(st, name)?;
        let lines = crate::people::lines_for_ai(st, name, 400_000)?;
        let who = get_or_none(get_or_none(&prof, "voice"), "name").to_str();
        if lines.is_empty() {
            return Err(db::lookup_error(format!(
                "{name} has no lines in the catalogue"
            )));
        }
        let stats = get_or_none(&prof, "stats");
        let mut days = Vec::new();
        for k in ["first", "last"] {
            let t = get_or_none(stats, k);
            if t.truthy() {
                days.push(local_date(crate::py::number(t).unwrap_or(0.0), false)?);
            }
        }
        let span = if days.is_empty() {
            "undated".into()
        } else {
            days.join(" to ")
        };
        let recordings = get_or_none(stats, "recordings").clone();
        let together: Vec<String> = crate::py::iter_or_empty(Some(get_or_none(&prof, "together")))?
            .iter()
            .take(8)
            .map(|t| get_or_none(t, "name").to_str())
            .collect();
        let mut extra = Dict::new();
        extra.insert(s("person"), s(who.clone()));
        extra.insert(s("count"), recordings.clone());
        extra.insert(s("together"), s(together.join(", ")));
        Ok(Recording {
            media_id: 0,
            title: who.clone(),
            date: span,
            duration: hms(crate::py::number(get_or_none(stats, "seconds")), false),
            language: String::new(),
            speakers: who.clone(),
            lines,
            note: format!(
                "These are only the lines {who} said, across {} recordings, each starting with [#id @ hh:mm:ss]: \
                 cite them exactly like that.",
                recordings.to_str()
            ),
            extra,
        })
    }

    pub fn values(&self) -> Dict {
        let mut d = Dict::new();
        for (k, v) in [
            ("title", s(self.title.clone())),
            ("file", s(self.title.clone())),
            ("date", s(self.date.clone())),
            ("duration", s(self.duration.clone())),
            ("language", s(self.language.clone())),
            ("speakers", s(self.speakers.clone())),
            ("file_id", int(self.media_id)),
        ] {
            d.insert(s(k), v);
        }
        for (k, v) in self.extra.iter() {
            d.insert(k.clone(), v.clone());
        }
        d
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }
}

/// `chunk_lines(lines, max_chars, overlap)`: consecutive chunks of whole lines, each under
/// max_chars, with a little overlap for context.
pub fn chunk_lines(lines: &[String], max_chars: i64, overlap: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    let mut size: i64 = 0;
    for line in lines {
        let n = n_chars(line);
        if !cur.is_empty() && size + n + 1 > max_chars {
            chunks.push(cur.join("\n"));
            cur = if overlap > 0 {
                cur[cur.len().saturating_sub(overlap)..].to_vec()
            } else {
                Vec::new()
            };
            size = cur.iter().map(|x| n_chars(x) + 1).sum();
        }
        cur.push(head(line, max_chars));
        size += n + 1;
    }
    if !cur.is_empty() {
        chunks.push(cur.join("\n"));
    }
    chunks
}

/// `progress(emit)`: an on_text for replies nobody reads as they arrive: about once a second, how far
/// along it is.
pub fn progress(emit: Event, every: f64) -> impl FnMut(&str) {
    let mut chars = 0usize;
    let mut at: Option<Instant> = None;
    move |piece: &str| {
        chars += piece.chars().count();
        let now = Instant::now();
        if at.is_none_or(|a| now.duration_since(a).as_secs_f64() >= every) {
            at = Some(now);
            emit(dict([
                ("type", s("writing")),
                ("words", int((chars / 6).max(1) as i64)),
            ]));
        }
    }
}

// --------------------------------------------------------------------------- the runner

/// Runs workflows.
pub struct Runner {
    pub client: Client,
    cfg: Arc<Settings>,
    on_event: Event,
    budget: Option<i64>,
    pub calls: i64,
}

impl Runner {
    pub fn new(client: Client, cfg: Arc<Settings>, on_event: Option<Event>) -> Runner {
        Runner {
            client,
            cfg,
            on_event: on_event.unwrap_or_else(|| Arc::new(|_| {})),
            budget: None,
            calls: 0,
        }
    }

    /// Characters of transcript that fit in one call: ai_context_tokens, or the server's smaller
    /// context (asked once: the first call of a run).
    pub fn budget(&mut self) -> i64 {
        if let Some(b) = self.budget {
            return b;
        }
        let ctx = self
            .client
            .context_tokens(cfg_int(&self.cfg, "ai_context_tokens"));
        let b = (ctx as f64 * CHARS_PER_TOKEN * 0.55) as i64;
        self.budget = Some(b);
        b
    }

    pub fn system(&self, wf: Option<&Workflow>) -> Result<String> {
        let base = fill1(SYSTEM, "output_language", s(out_lang(&self.cfg)))?;
        match wf {
            Some(wf) if wf.system.truthy() => match &wf.system {
                Py::Str(t) => Ok(format!("{base}\n\n{t}")),
                other => Err(type_error(format!(
                    "can only concatenate str (not \"{}\") to str",
                    tp_name(other)
                ))),
            },
            _ => Ok(base),
        }
    }

    /// One model call: label names it (in the job's events and on the System page).
    pub fn call(&mut self, messages: &[Py], label: &Py, stream: bool) -> Result<String> {
        self.calls += 1;
        (self.on_event)(dict([
            ("type", s("call")),
            ("label", label.clone()),
            ("n", int(self.calls)),
        ]));
        let ev = self.on_event.clone();
        let mut streaming = move |t: &str| ev(dict([("type", s("text")), ("text", s(t))]));
        let mut quiet = progress(self.on_event.clone(), 1.0);
        let on_text: &mut dyn FnMut(&str) = if stream { &mut streaming } else { &mut quiet };
        let what = if label.truthy() {
            label.to_str()
        } else {
            String::new()
        };
        let reply = self
            .client
            .chat(messages, None, Some(on_text), None, None, &what)?;
        Ok(strip(&reply.content))
    }

    pub fn run(&mut self, wf: &Workflow, rec: &Recording) -> Result<Py> {
        let mut values = rec.values();
        values.insert(s("output_language"), s(out_lang(&self.cfg)));
        let system = format!(
            "{}{}",
            self.system(Some(wf))?,
            if rec.note.is_empty() {
                String::new()
            } else {
                format!("\n\n{}", rec.note)
            }
        );
        let mut chunks: Option<Vec<String>> = None;
        let mut outputs = Dict::new();
        let mut conversation: Vec<Py> = Vec::new();
        let mut last = String::new();
        let total = wf.steps.len();
        let kind_of = |st: &Dict| st.get_str("kind").map(Py::to_str).unwrap_or_default();
        for (n, step) in wf.steps.iter().enumerate() {
            let kind = kind_of(step);
            let sid = step.get_str("id").cloned().unwrap_or(Py::None);
            let text = step.get_str("text").map(Py::to_str).unwrap_or_default();
            let last_step = n == total - 1;
            (self.on_event)(dict([
                ("type", s("step")),
                ("id", sid.clone()),
                ("kind", s(kind.clone())),
                ("of", int(total as i64)),
                ("n", int(n as i64 + 1)),
            ]));
            let sys = || message("system", system.clone());
            match kind.as_str() {
                "prompt" => {
                    let whole = rec.text();
                    if !text.contains("{transcript}") || n_chars(&whole) <= self.budget() {
                        let msg = fill(
                            &text,
                            &merged(
                                &[&values, &outputs],
                                vec![("transcript", s(whole)), ("previous", s(last.clone()))],
                            ),
                        )?;
                        conversation = vec![sys(), message("user", msg)];
                        last = self.call(&conversation, &sid, last_step)?;
                        conversation.push(message("assistant", last.clone()));
                    } else {
                        // too long for one call: the same prompt per part, then merged
                        if chunks.as_ref().is_none_or(Vec::is_empty) {
                            let b = self.budget();
                            chunks = Some(chunk_lines(&rec.lines, b, 2));
                        }
                        let ch = chunks.clone().unwrap_or_default();
                        let mut parts = Vec::new();
                        for (i, c) in ch.iter().enumerate() {
                            let msg = fill(
                                &text,
                                &merged(
                                    &[&values, &outputs],
                                    vec![
                                        ("previous", s(last.clone())),
                                        (
                                            "transcript",
                                            s(format!("(part {} of {})\n{c}", i + 1, ch.len())),
                                        ),
                                    ],
                                ),
                            )?;
                            let label = s(format!("{} part {}/{}", sid.to_str(), i + 1, ch.len()));
                            parts.push(s(self.call(
                                &[sys(), message("user", msg)],
                                &label,
                                false,
                            )?));
                        }
                        let tmpl =
                            fill(COMBINE, &merged(&[&values], vec![("parts", s("{parts}"))]))?;
                        (last, conversation) =
                            self.reduce(parts, &tmpl, &system, &sid, last_step)?;
                    }
                }
                "map" => {
                    if chunks.as_ref().is_none_or(Vec::is_empty) {
                        let b = self.budget();
                        chunks = Some(chunk_lines(&rec.lines, b, 2));
                    }
                    let ch = chunks.clone().unwrap_or_default();
                    let mut parts: Vec<String> = Vec::new();
                    let feeds_reduce = !last_step && kind_of(&wf.steps[n + 1]) == "reduce";
                    if ch.len() == 1
                        && step.get_str("skip_single").is_some_and(Py::truthy)
                        && feeds_reduce
                    {
                        // it fits in one call: the next step reads the transcript itself
                        parts.push(format!(
                            "(The whole recording fits in one part, so here is its transcript rather than notes.)\n{}",
                            ch[0]
                        ));
                    }
                    if parts.is_empty() {
                        for (i, c) in ch.iter().enumerate() {
                            let msg = fill(
                                &text,
                                &merged(
                                    &[&values, &outputs],
                                    vec![
                                        ("chunk", s(c.clone())),
                                        ("part", int(i as i64 + 1)),
                                        ("parts", int(ch.len() as i64)),
                                        ("previous", s(last.clone())),
                                    ],
                                ),
                            )?;
                            let label = s(format!("{} part {}/{}", sid.to_str(), i + 1, ch.len()));
                            parts.push(self.call(&[sys(), message("user", msg)], &label, false)?);
                        }
                    }
                    outputs.insert(s(concat(&sid, "_list")?), crate::py::strs(&parts));
                    last = if step.get_str("join").is_some_and(|j| *j == s("plain")) {
                        parts.join("\n\n")
                    } else {
                        parts
                            .iter()
                            .enumerate()
                            .map(|(i, p)| format!("Part {} of {}:\n{p}", i + 1, parts.len()))
                            .collect::<Vec<_>>()
                            .join("\n\n")
                    };
                }
                "reduce" => {
                    let given = step.get_str("input").cloned().unwrap_or(Py::None);
                    let source = if given.truthy() {
                        given
                    } else {
                        wf.steps[..n]
                            .iter()
                            .rev()
                            .find(|st| kind_of(st) == "map")
                            .and_then(|st| st.get_str("id").cloned())
                            .unwrap_or_else(|| s(""))
                    };
                    let listed = outputs
                        .get_str(&concat(&source, "_list")?)
                        .cloned()
                        .unwrap_or(Py::None);
                    let items = if listed.truthy() {
                        iterate(&listed)?
                    } else {
                        vec![
                            outputs
                                .get(&source)
                                .cloned()
                                .unwrap_or_else(|| s(last.clone())),
                        ]
                    };
                    let name = format!("{{{}}}", concat(&source, "")?);
                    let tmpl = if text.contains(&name) || text.contains("{previous}") {
                        text.clone()
                    } else {
                        format!("{}\n\n{name}", rstrip(&text))
                    };
                    let tmpl = tmpl
                        .replace(&name, "{parts}")
                        .replace("{previous}", "{parts}");
                    let filled = fill(&tmpl, &merged(&[&values, &outputs], Vec::new()))?;
                    (last, conversation) = self.reduce(items, &filled, &system, &sid, last_step)?;
                }
                "ask" => {
                    if conversation.is_empty() {
                        conversation = vec![
                            sys(),
                            message(
                                "user",
                                format!("Recording: {} ({}).\n\n{last}", rec.title, rec.date),
                            ),
                            message("assistant", "Understood."),
                        ];
                    }
                    let msg = fill(
                        &text,
                        &merged(&[&values, &outputs], vec![("previous", s(last.clone()))]),
                    )?;
                    conversation.push(message("user", msg));
                    last = self.call(&conversation, &sid, last_step)?;
                    conversation.push(message("assistant", last.clone()));
                }
                _ => {}
            }
            outputs.insert(sid, s(last.clone()));
        }
        let content = if wf.output == s("all") {
            let mut parts = Vec::new();
            for st in wf.steps.iter().filter(|st| kind_of(st) != "map") {
                let title = st.get_str("title").cloned().unwrap_or(Py::None);
                let id = st.get_str("id").cloned().unwrap_or(Py::None);
                let head = if title.truthy() { title } else { id.clone() };
                let body = outputs.get(&id).cloned().unwrap_or(Py::None);
                parts.push(format!("## {}\n\n{}", head.to_str(), body.to_str()));
            }
            s(parts.join("\n\n"))
        } else {
            match outputs.get(&wf.output) {
                Some(v) if v.truthy() => v.clone(),
                _ => s(last.clone()),
            }
        };
        let mut kept = Dict::new();
        for (k, v) in outputs.iter() {
            let Py::Str(name) = k else {
                return Err(no_attr(k, "endswith"));
            };
            if !name.ends_with("_list") {
                kept.insert(k.clone(), v.clone());
            }
        }
        Ok(dict([
            ("content", content),
            ("outputs", Py::Dict(kept)),
            ("calls", int(self.calls)),
            ("chunks", int(chunks.map_or(0, |c| c.len()).max(1) as i64)),
        ]))
    }

    /// Merges parts with the template (its {parts}); in rounds when they don't fit one call.
    pub fn reduce(
        &mut self,
        mut items: Vec<Py>,
        template: &str,
        system: &str,
        sid: &Py,
        last_step: bool,
    ) -> Result<(String, Vec<Py>)> {
        let len_of = |x: &Py| -> i64 {
            match x {
                Py::Str(t) => n_chars(t),
                Py::List(v) | Py::Tuple(v) => v.len() as i64,
                _ => 0,
            }
        };
        let with_parts = |g: &[Py]| -> Result<String> {
            match numbered(g) {
                Py::Str(t) => Ok(template.replace("{parts}", &t)),
                other => Err(type_error(format!(
                    "replace() argument 2 must be str, not {}",
                    tp_name(&other)
                ))),
            }
        };
        let mut rnd = 0;
        loop {
            let budget = self.budget();
            if !(items.len() > 1 && items.iter().map(|x| len_of(x) + 20).sum::<i64>() > budget) {
                break;
            }
            rnd += 1;
            let mut groups: Vec<Vec<Py>> = Vec::new();
            let mut cur: Vec<Py> = Vec::new();
            let mut size = 0;
            for it in &items {
                if !cur.is_empty() && size + len_of(it) > budget {
                    groups.push(std::mem::take(&mut cur));
                    size = 0;
                }
                cur.push(it.clone());
                size += len_of(it) + 20;
            }
            groups.push(cur);
            if groups.len() == items.len() {
                // each part alone is already too big: trim them
                let keep = budget.div_euclid((items.len() as i64).max(1));
                items = items
                    .iter()
                    .map(|it| match it {
                        Py::Str(t) => s(head(t, keep)),
                        Py::List(v) => Py::List(
                            v.iter()
                                .take(usize::try_from(keep.max(0)).unwrap_or(0))
                                .cloned()
                                .collect(),
                        ),
                        other => other.clone(),
                    })
                    .collect();
                break;
            }
            let mut merged_parts = Vec::new();
            for (j, g) in groups.iter().enumerate() {
                let msg = with_parts(g)?;
                let label = s(format!("{} merge {rnd}.{}", sid.to_str(), j + 1));
                merged_parts.push(s(self.call(
                    &[message("system", system), message("user", msg)],
                    &label,
                    false,
                )?));
            }
            items = merged_parts;
        }
        let mut conversation = vec![
            message("system", system),
            message("user", with_parts(&items)?),
        ];
        let out = self.call(&conversation, sid, last_step)?;
        conversation.push(message("assistant", out.clone()));
        Ok((out, conversation))
    }
}

/// `_numbered(items)`: one item as it is, several as "Part i of n:" sections.
fn numbered(items: &[Py]) -> Py {
    if items.len() == 1 {
        return items[0].clone();
    }
    s(items
        .iter()
        .enumerate()
        .map(|(i, x)| format!("Part {} of {}:\n{}", i + 1, items.len(), x.to_str()))
        .collect::<Vec<_>>()
        .join("\n\n"))
}

// --------------------------------------------------------------------------- chat with one recording

const STOP: [&str; 49] = [
    "the", "a", "an", "and", "or", "of", "to", "in", "on", "at", "for", "is", "are", "was", "were",
    "be", "it", "this", "that", "with", "what", "who", "when", "where", "how", "why", "did", "do",
    "does", "about", "from", "as", "by", "ka", "ki", "ke", "hai", "hain", "ko", "se", "ne", "mein",
    "main", "aur", "ye", "yeh", "woh", "wo", "kya",
];

fn terms(text: &str) -> Vec<String> {
    pycompat::re!(r"[\w']+")
        .find_iter(&pycompat::lower(text))
        .into_iter()
        .map(|m| m.as_str().to_string())
        .filter(|w| w.chars().count() > 2 && !STOP.contains(&w.as_str()))
        .collect()
}

/// `context_for(rec, question, budget, extra)`: the transcript, or (when it's too long) the parts
/// that best match the question, in time order.
pub fn context_for(rec: &Recording, question: &str, budget: i64, extra: &str) -> String {
    let text = rec.text();
    if n_chars(&text) <= budget {
        return text;
    }
    let size = 1500.max(budget.div_euclid(6));
    let chunks = chunk_lines(&rec.lines, size, 1);
    let q: std::collections::HashSet<String> =
        terms(&format!("{question} {extra}")).into_iter().collect();
    let long: Vec<String> = q
        .iter()
        .filter(|t| t.chars().count() >= 5)
        .map(|t| t.chars().take(5).collect())
        .collect();
    let mut scored: Vec<(f64, usize)> = Vec::new();
    for (i, ch) in chunks.iter().enumerate() {
        let words = terms(ch);
        let hits = words
            .iter()
            .filter(|w| q.contains(*w) || long.iter().any(|t| w.starts_with(t.as_str())))
            .count();
        scored.push((hits as f64 / (1.0 + (words.len() as f64).powf(0.5)), i));
    }
    scored.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(b.1.cmp(&a.1))
    });
    let mut keep = BTreeSet::new();
    let mut used = 0;
    for (_, i) in scored {
        let n = n_chars(&chunks[i]);
        if used + n > budget {
            continue;
        }
        keep.insert(i);
        used += n;
    }
    keep.into_iter()
        .map(|i| chunks[i].as_str())
        .collect::<Vec<_>>()
        .join("\n…\n")
}

/// `chat_answer(runner, rec, history, question, summary)`.
pub fn chat_answer(
    runner: &mut Runner,
    rec: &Recording,
    history: &[Py],
    question: &str,
    summary: &str,
    stream: bool,
) -> Result<String> {
    let recent: Vec<String> = history[history.len().saturating_sub(4)..]
        .iter()
        .filter(|m| *get_or_none(m, "role") == s("user"))
        .map(|m| get_or_none(m, "content").to_str())
        .collect();
    let budget = runner.budget() - n_chars(summary);
    let ctx = context_for(rec, question, budget, &recent.join(" "));
    let whole = n_chars(&ctx) >= n_chars(&rec.text());
    let system = format!(
        "{}\n\nRecording #{}: {} · {} · {} · speakers: {}\n{}{}{ctx}",
        runner.system(None)?,
        rec.media_id,
        rec.title,
        rec.date,
        rec.duration,
        rec.speakers,
        if summary.is_empty() {
            String::new()
        } else {
            format!("\nSummary:\n{summary}\n")
        },
        if whole {
            "\nTranscript:\n"
        } else {
            "\nThe parts of the transcript that match the question (it's longer):\n"
        }
    );
    let mut messages = vec![message("system", system)];
    for m in history {
        let role = get_or_none(m, "role");
        if *role == s("user") || *role == s("assistant") {
            messages.push(dict([
                ("role", role.clone()),
                ("content", get_or_none(m, "content").clone()),
            ]));
        }
    }
    messages.push(message("user", question));
    runner.call(&messages, &s("chat"), stream)
}

// --------------------------------------------------------------------------- the archive agent

fn function(name: &str, description: &str, props: Vec<(&str, Py)>, required: &[&str]) -> Py {
    let mut p = Dict::new();
    for (k, v) in props {
        p.insert(s(k), v);
    }
    dict([
        ("type", s("function")),
        (
            "function",
            dict([
                ("name", s(name)),
                ("description", s(description)),
                (
                    "parameters",
                    dict([
                        ("type", s("object")),
                        ("properties", Py::Dict(p)),
                        ("required", crate::py::strs(required)),
                    ]),
                ),
            ]),
        ),
    ])
}

fn typed(t: &str) -> Py {
    dict([("type", s(t))])
}

fn described(t: &str, d: &str) -> Py {
    dict([("type", s(t)), ("description", s(d))])
}

const FILTER_NAMES: [&str; 8] = [
    "speaker",
    "language",
    "year",
    "month",
    "after",
    "before",
    "folder",
    "collection",
];

fn filters_spec() -> Vec<(&'static str, Py)> {
    vec![
        (
            "speaker",
            described(
                "string",
                "only when the question names a person: a named voice",
            ),
        ),
        (
            "language",
            described(
                "string",
                "only when the question asks for a language: roman-urdu | english | mixed",
            ),
        ),
        ("year", described("string", "e.g. 2023")),
        ("month", described("string", "YYYY-MM")),
        ("after", described("string", "YYYY-MM-DD")),
        ("before", described("string", "YYYY-MM-DD")),
        ("folder", described("string", "part of the folder path")),
        (
            "collection",
            described("string", "only when the question names a collection"),
        ),
    ]
}

/// `TOOLS`: the agent's tools, as OpenAI function specs.
pub static TOOLS: LazyLock<Vec<Py>> = LazyLock::new(|| {
    let with =
        |head: Vec<(&'static str, Py)>, tail: Vec<(&'static str, Py)>| -> Vec<(&'static str, Py)> {
            let mut v = head;
            v.extend(filters_spec());
            v.extend(tail);
            v
        };
    vec![
        function(
            "search_transcripts",
            "Search the recordings: transcripts, translations, titles, notes, fields, AI notes. Words are \
             prefix-matched and all must appear somewhere in a recording; \"quoted phrase\", OR, NOT / -word and ( ) \
             work, e.g. 'budget (lahore OR karachi) -draft'. Use several searches with synonyms and Roman Urdu \
             spelling variants (e.g. 'theek OR thik'). Returns files with their best matching lines and timestamps.",
            with(
                vec![("query", typed("string"))],
                vec![("limit", described("integer", "files, max 20"))],
            ),
            &["query"],
        ),
        function(
            "list_files",
            "List recordings by metadata (no words needed): speaker, language, dates, folder, length.",
            with(
                Vec::new(),
                vec![
                    ("min_minutes", typed("number")),
                    ("max_minutes", typed("number")),
                    (
                        "sort",
                        dict([
                            ("type", s("string")),
                            (
                                "enum",
                                crate::py::strs(&["newest", "oldest", "longest", "shortest"]),
                            ),
                        ]),
                    ),
                    ("limit", described("integer", "max 50")),
                ],
            ),
            &[],
        ),
        function(
            "read_transcript",
            "Read a recording's transcript from a time on ('hh:mm:ss' or seconds); long ones come in pages - call \
             again with the start it gives you to continue.",
            vec![
                ("file_id", typed("integer")),
                ("start", typed("string")),
                ("max_chars", typed("integer")),
            ],
            &["file_id"],
        ),
        function(
            "file_info",
            "Facts about one recording: date, length, speakers and any AI notes (summaries) saved for it.",
            vec![("file_id", typed("integer"))],
            &["file_id"],
        ),
        function(
            "count",
            "Count recordings grouped by a field, within optional filters (for 'how many' / 'when' questions).",
            with(
                vec![(
                    "by",
                    dict([
                        ("type", s("string")),
                        (
                            "enum",
                            crate::py::strs(&[
                                "year", "month", "language", "speaker", "folder", "length", "kind",
                            ]),
                        ),
                    ]),
                )],
                vec![(
                    "query",
                    described("string", "only files containing these words"),
                )],
            ),
            &["by"],
        ),
        function(
            "list_speakers",
            "The named voices (people) in the archive, with how much each speaks.",
            Vec::new(),
            &[],
        ),
        function(
            "graph_search",
            "Find people, places, organisations, dates and other things in the knowledge graph built from the \
             recordings, by name (or part of one, or another name of it). Returns ids like e12 (a thing) or v3 (a \
             person who speaks) to pass to graph_node, graph_neighbours or graph_path.",
            vec![
                ("name", typed("string")),
                ("limit", described("integer", "max 20")),
            ],
            &["name"],
        ),
        function(
            "graph_node",
            "One person or thing of the graph in full: its type, other names, notes, how often and where it's said \
             (recordings with lines and timestamps, who said it), its connections, and the claims about it.",
            vec![(
                "id",
                described("string", "a graph id from graph_search, e.g. e12 or v3"),
            )],
            &["id"],
        ),
        function(
            "graph_neighbours",
            "Who and what is connected to a node of the graph (talked with, mentioned, typed relations like 'works \
             at'), the most connected first; up to 2 hops away.",
            vec![
                ("id", typed("string")),
                ("hops", described("integer", "1 or 2")),
                ("limit", described("integer", "max 40")),
            ],
            &["id"],
        ),
        function(
            "graph_path",
            "How two nodes of the graph are connected: the shortest chain of links between them, with each link's \
             kind.",
            vec![("from", typed("string")), ("to", typed("string"))],
            &["from", "to"],
        ),
    ]
});

const AGENT: &str = "You answer questions about a private archive of transcribed recordings by using the tools. Search before \
answering; read the relevant parts of transcripts to confirm. Search with the words people would have said \
(Roman Urdu or English, a few words, spelling variants); leave out filters unless the question asks for \
a speaker, language, date or folder. For who or what something is and how people and things connect, \
the graph tools help (graph_search, then graph_node, graph_neighbours or graph_path). \
Cite every fact as [#<file id> @ hh:mm:ss] \
(or [#<file id>] for a whole file). If the archive doesn't hold the answer, say so plainly. \
You have at most {max_calls} tool calls.";
const DEEP: &str = "This is a deep search: first plan what to look for; search broadly (several phrasings, names, Roman Urdu \
spelling variants, English and Urdu words), narrow by speaker or date when it helps, read the strongest \
matches, and cross-check. Keep going until you are confident or out of tool calls. Then give a thorough \
answer with the evidence (short quotes with citations).";
const FALLBACK: &str = "Tools (reply with ONE JSON object and nothing else):\n{tools}\n\nTo use a tool: {{\"tool\": \"<name>\", \
\"args\": {{...}}}}. When you have the answer: {{\"answer\": \"<your answer with citations>\"}}.";
const REPORT: &str = "Write a report in Markdown that answers the question below for the person who asked it, from the \
research notes (tool results) and draft answer. Structure: a title (# ...), **Summary** (3-6 sentences), \
**Findings** (bullets, each with citations like [#12 @ 00:03:21]), **Details by recording** (a short \
section per relevant recording: what was said, by whom, when, with brief quotes), **Gaps and open \
questions**, and **Sources** (list of recordings cited). Use only what the notes support. Write in \
{output_language}.\n\nQuestion: {question}\n\nDraft answer:\n{answer}\n\nResearch notes:\n{notes}";

/// `_time(v)`: 'hh:mm:ss', 'mm:ss' or seconds.
fn time_of(v: &Py) -> Option<f64> {
    match v {
        Py::None => None,
        Py::Str(t) if t.is_empty() => None,
        Py::Bool(b) => Some(f64::from(u8::from(*b))),
        Py::Int(_) | Py::Float(_) => crate::py::number(v),
        other => {
            let text = other.to_str();
            let mut total = 0.0;
            let parts: Vec<&str> = pycompat::strip(&text).split(':').collect();
            let mut nums = Vec::new();
            for p in &parts {
                nums.push(pycompat::float_from_str(p).ok()?);
            }
            for (i, p) in nums.iter().rev().enumerate() {
                total += p * 60f64.powi(i as i32);
            }
            Some(total)
        }
    }
}

/// `"error: {type(e).__name__}: {e}"`.
fn error_text(e: &PyError) -> String {
    let cls = e.kind.rsplit('.').next().unwrap_or(e.kind);
    let msg = if e.kind == "KeyError" {
        str_repr(&e.message)
    } else {
        e.message.clone()
    };
    format!("error: {cls}: {msg}")
}

/// `str(e)`.
fn py_str(e: &PyError) -> String {
    if e.kind == "KeyError" {
        str_repr(&e.message)
    } else {
        e.message.clone()
    }
}

fn is_lookup(e: &PyError) -> bool {
    matches!(e.kind, "LookupError" | "KeyError" | "IndexError")
}

/// `v not in (None, "")`.
fn given(v: &Py) -> bool {
    !matches!(v, Py::None) && *v != s("")
}

/// `_kv(d)`.
fn kv(d: &[(String, Py)]) -> String {
    d.iter()
        .map(|(k, v)| format!("{k}={}", v.to_str()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The insertion order CPython's set gives non-negative ints (its iteration order), for
/// `{int(m.group(1)) for m in CITE.finditer(answer)}`.
fn set_order(items: &[u64]) -> Vec<u64> {
    const PERTURB_SHIFT: u32 = 5;
    const LINEAR_PROBES: usize = 9;
    const MODULUS: u64 = (1 << 61) - 1;
    fn insert_clean(table: &mut [Option<u64>], mask: usize, key: u64) {
        let hash = key % MODULUS;
        let mut perturb = hash as usize;
        let mut i = (hash as usize) & mask;
        loop {
            if table[i].is_none() {
                table[i] = Some(key);
                return;
            }
            if i + LINEAR_PROBES <= mask {
                for j in 1..=LINEAR_PROBES {
                    if table[i + j].is_none() {
                        table[i + j] = Some(key);
                        return;
                    }
                }
            }
            perturb >>= PERTURB_SHIFT;
            i = (i.wrapping_mul(5).wrapping_add(1).wrapping_add(perturb)) & mask;
        }
    }
    let mut table: Vec<Option<u64>> = vec![None; 8];
    let mut used = 0usize;
    for &key in items {
        let mask = table.len() - 1;
        let hash = key % MODULUS;
        let mut perturb = hash as usize;
        let mut i = (hash as usize) & mask;
        let slot = 'probe: loop {
            let probes = if i + LINEAR_PROBES <= mask {
                LINEAR_PROBES
            } else {
                0
            };
            for j in 0..=probes {
                match table[i + j] {
                    None => break 'probe Some(i + j),
                    Some(k) if k == key => break 'probe None,
                    _ => {}
                }
            }
            perturb >>= PERTURB_SHIFT;
            i = (i.wrapping_mul(5).wrapping_add(1).wrapping_add(perturb)) & mask;
        };
        let Some(slot) = slot else { continue };
        table[slot] = Some(key);
        used += 1;
        if used * 5 >= mask * 3 {
            let minused = if used > 50000 { used * 2 } else { used * 4 };
            let mut size = 8;
            while size <= minused {
                size <<= 1;
            }
            let old = std::mem::replace(&mut table, vec![None; size]);
            for k in old.into_iter().flatten() {
                insert_clean(&mut table, size - 1, k);
            }
        }
    }
    table.into_iter().flatten().collect()
}

/// The archive agent: the model searches, lists, counts and reads with tools.
pub struct Agent {
    st: Arc<Store>,
    pub client: Client,
    cfg: Arc<Settings>,
    /// Only these recordings (a collection).
    scope: Option<BTreeSet<i64>>,
    scope_name: String,
    on_event: Event,
    max_calls: i64,
    deep: bool,
    pub notes: Vec<String>,
    pub cited: IndexMap<i64, String>,
    pub calls: i64,
    pub json_mode: bool,
}

struct ToolCall {
    id: Py,
    name: Py,
    arguments: Py,
}

impl Agent {
    #[expect(clippy::too_many_arguments, reason = "the original's constructor")]
    pub fn new(
        st: Arc<Store>,
        client: Client,
        cfg: Arc<Settings>,
        on_event: Option<Event>,
        max_calls: i64,
        deep: bool,
        scope: Option<&[i64]>,
        scope_name: &str,
    ) -> Agent {
        Agent {
            st,
            client,
            cfg,
            scope: scope.map(|x| x.iter().copied().collect()),
            scope_name: scope_name.into(),
            on_event: on_event.unwrap_or_else(|| Arc::new(|_| {})),
            max_calls: max_calls.max(1),
            deep,
            notes: Vec::new(),
            cited: IndexMap::new(),
            calls: 0,
            json_mode: false,
        }
    }

    fn emit(&self, ev: Py) {
        (self.on_event)(ev);
    }

    /// A collection's chat reads only its recordings: why another can't be read (None: it can).
    fn outside(&self, fid: i64) -> Option<String> {
        let scope = self.scope.as_ref()?;
        (!scope.contains(&fid)).then(|| {
            format!(
                "#{fid} isn't in the collection \"{}\": only its recordings can be read here",
                self.scope_name
            )
        })
    }

    fn filters(&self, a: &Py) -> Result<C::Query> {
        let mut f: Vec<(String, Vec<Py>)> = Vec::new();
        if a_get(a, "speaker")?.truthy() {
            f.push(("voice".into(), vec![s(a_item(a, "speaker")?.to_str())]));
        }
        for k in ["language", "year", "month"] {
            if a_get(a, k)?.truthy() {
                f.push((k.into(), vec![s(a_item(a, k)?.to_str())]));
            }
        }
        let num = |k: &str| -> Result<Option<f64>> {
            let v = a_get(a, k)?;
            Ok(if given(v) {
                crate::py::py_float(v).ok()
            } else {
                None
            })
        };
        let mut ids: Option<Vec<i64>> = None;
        if a_get(a, "folder")?.truthy() {
            let rows = db::all(
                &self.st,
                "SELECT id FROM media WHERE dir LIKE ? LIMIT 20000",
                &[s(format!("%{}%", a_item(a, "folder")?.to_str()))],
            )?;
            let got: Vec<i64> = rows.iter().filter_map(|r| db::i(at(r, "id"))).collect();
            ids = Some(if got.is_empty() { vec![-1] } else { got });
        }
        if a_get(a, "collection")?.truthy() {
            let members: BTreeSet<i64> =
                match crate::collect::resolve(&self.st, a_item(a, "collection")?)
                    .and_then(|cid| crate::collect::member_ids(&self.st, cid))
                {
                    Ok(m) => m.into_iter().collect(),
                    Err(e) if is_lookup(&e) => BTreeSet::new(),
                    Err(e) => return Err(e),
                };
            let got: Vec<i64> = match &ids {
                Some(x) => {
                    let x: BTreeSet<i64> = x.iter().copied().collect();
                    members.intersection(&x).copied().collect()
                }
                None => members.into_iter().collect(),
            };
            ids = Some(if got.is_empty() { vec![-1] } else { got });
        }
        if let Some(scope) = &self.scope {
            let got: Vec<i64> = match &ids {
                Some(x) => {
                    let x: BTreeSet<i64> = x.iter().copied().collect();
                    scope.intersection(&x).copied().collect()
                }
                None => scope.iter().copied().collect(),
            };
            ids = Some(if got.is_empty() { vec![-1] } else { got });
        }
        let text = |k: &str| -> Result<String> {
            let v = a_get(a, k)?;
            Ok(if v.truthy() {
                v.to_str()
            } else {
                String::new()
            })
        };
        Ok(C::Query::new(
            &text("query")?,
            C::Ask {
                filters: f,
                date_from: text("after")?,
                date_to: text("before")?,
                min_minutes: num("min_minutes")?,
                max_minutes: num("max_minutes")?,
                sort: text("sort")?,
                media_ids: ids,
                ..C::Ask::default()
            },
        ))
    }

    /// What the filters can be set to here (so a wrong guess can be put right).
    fn filter_values(&self) -> Result<String> {
        let mut q = C::Query::new("", C::Ask::default());
        let names = [
            "language".to_string(),
            "voice".to_string(),
            "year".to_string(),
        ];
        let facets = C::facet_counts(&self.st, &mut q, Some(&names))?;
        let mut parts = Vec::new();
        let cols: Vec<String> = db::all(
            &self.st,
            "SELECT name FROM collections ORDER BY name LIMIT 20",
            &[],
        )?
        .iter()
        .map(|r| at(r, "name").to_str())
        .collect();
        if !cols.is_empty() {
            parts.push(format!("collection: {}", cols.join(", ")));
        }
        for (key, label) in [
            ("language", "language"),
            ("voice", "speaker"),
            ("year", "year"),
        ] {
            let vals: Vec<String> =
                crate::py::iter_or_empty(crate::py::get(get_or_none(&facets, key), "values"))?
                    .iter()
                    .filter(|v| !get_or_none(v, "auto").truthy())
                    .take(12)
                    .map(|v| get_or_none(v, "value").to_str())
                    .collect();
            if !vals.is_empty() {
                parts.push(format!("{label}: {}", vals.join(", ")));
            }
        }
        Ok(if parts.is_empty() {
            "none yet".into()
        } else {
            parts.join("; ")
        })
    }

    /// One tool call: its result as text for the model.
    pub fn tool(&mut self, name: &Py, a: &Py) -> Result<String> {
        let st = self.st.clone();
        let name_s = match name {
            Py::Str(t) => t.clone(),
            _ => String::new(),
        };
        match name_s.as_str() {
            "search_transcripts" | "list_files" => {
                let search = name_s == "search_transcripts";
                let lim = a_get(a, "limit")?;
                let limit = match if lim.truthy() { to_int(lim) } else { Ok(0) } {
                    Ok(n) => n,
                    Err(e) if e.is(&["TypeError", "ValueError"]) => 0,
                    Err(e) => return Err(e),
                };
                let mut used: Vec<(String, Py)> = Vec::new();
                for k in FILTER_NAMES
                    .iter()
                    .chain(["min_minutes", "max_minutes"].iter())
                {
                    if given(a_get(a, k)?) {
                        used.push(((*k).to_string(), a_item(a, k)?.clone()));
                    }
                }
                let ad = match a {
                    Py::Dict(d) => d.clone(),
                    _ => Dict::new(),
                };
                let mut unfiltered = Dict::new();
                for (k, v) in ad.iter() {
                    if !used.iter().any(|(u, _)| s(u.clone()) == *k) {
                        unfiltered.insert(k.clone(), v.clone());
                    }
                }
                let q_given = a_get(a, "query")?;
                let text = if q_given.truthy() {
                    q_given.to_str()
                } else {
                    String::new()
                };
                let spaced = text.replace(['\'', '-'], " ");
                let words: Vec<&str> = pycompat::split_words(&spaced);
                let plain = words.len() > 1
                    && !["\"", " OR ", " AND ", " NOT ", "NEAR("]
                        .iter()
                        .any(|op| text.contains(op));
                let mut tries: Vec<(Py, String)> = vec![(a.clone(), String::new())];
                if !used.is_empty() && search {
                    tries.push((
                        Py::Dict(unfiltered.clone()),
                        format!("Nothing with {}; without that filter", kv(&used)),
                    ));
                }
                if plain {
                    let any_words = words
                        .iter()
                        .map(|w| format!("\"{w}\"*"))
                        .collect::<Vec<_>>()
                        .join(" OR ");
                    let mut with_any = ad.clone();
                    with_any.insert(s("query"), s(any_words.clone()));
                    tries.push((
                        Py::Dict(with_any),
                        "No line has all of those words; lines with any of them".into(),
                    ));
                    if !used.is_empty() {
                        let mut both = unfiltered.clone();
                        both.insert(s("query"), s(any_words));
                        tries.push((
                            Py::Dict(both),
                            format!(
                                "No line has all of those words, and nothing with {}; lines with any of the words, \
                                 without that filter",
                                kv(&used)
                            ),
                        ));
                    }
                }
                let mut res = dict([("results", Py::List(Vec::new()))]);
                let mut lead = String::new();
                let mut q_text = String::new();
                for (args, why) in &tries {
                    let mut q = self.filters(args)?;
                    let cap = if search { 20 } else { 50 };
                    let wanted = if limit != 0 {
                        limit
                    } else if search {
                        8
                    } else {
                        20
                    };
                    q.per_page = wanted.min(cap).max(1);
                    res = C::search(&st, &mut q, false, 4)?;
                    q_text = q.q.clone();
                    if get_or_none(&res, "results").truthy() {
                        lead = why.clone();
                        break;
                    }
                }
                let results = crate::py::iter_or_empty(crate::py::get(&res, "results"))?;
                if results.is_empty() {
                    if !used.is_empty() {
                        let values = self.filter_values()?;
                        if !search {
                            return Ok(format!(
                                "no recordings with {}. Values in the archive: {values}",
                                kv(&used)
                            ));
                        }
                        return Ok(format!(
                            "no matching recordings, with {} or without it. Try other words or spellings (Roman Urdu \
                             is spelled many ways). Values in the archive: {values}",
                            kv(&used)
                        ));
                    }
                    return Ok("no matching recordings. Try other words or spellings (Roman Urdu is spelled many ways), \
                               or fewer words"
                        .into());
                }
                if !lead.is_empty() && !used.is_empty() {
                    lead.push_str(&format!(
                        " (values in the archive: {})",
                        self.filter_values()?
                    ));
                }
                let lead = if lead.is_empty() {
                    lead
                } else {
                    format!("{lead}:\n")
                };
                let mut out = vec![format!(
                    "{lead}{} recording(s){}; showing {}:",
                    get_or_none(&res, "total").to_str(),
                    if q_text.is_empty() { "" } else { " match" },
                    results.len()
                )];
                for r in &results {
                    let dated = get_or_none(r, "dated");
                    let when = date_or_unknown(dated)?;
                    let voices: Vec<String> =
                        crate::py::iter_or_empty(crate::py::get(r, "voices"))?
                            .iter()
                            .map(Py::to_str)
                            .collect();
                    out.push(format!(
                        "#{} {} · {when} · {} · {}{}",
                        get_or_none(r, "id").to_str(),
                        get_or_none(r, "name").to_str(),
                        hms(crate::py::number(get_or_none(r, "duration")), false),
                        if voices.is_empty() {
                            "speakers unnamed".to_string()
                        } else {
                            voices.join(", ")
                        },
                        if q_text.is_empty() {
                            String::new()
                        } else {
                            format!(" · {} matching lines", get_or_none(r, "hits").to_str())
                        }
                    ));
                    for sn in crate::py::iter_or_empty(crate::py::get(r, "snippets"))? {
                        let txt = pycompat::re!(r"</?mark>").sub_with(
                            &get_or_none(&sn, "html").to_str(),
                            0,
                            |_| "**".into(),
                        );
                        let who = get_or_none(&sn, "speaker");
                        out.push(format!(
                            "   [{}] {}: {}",
                            hms(crate::py::number(get_or_none(&sn, "t0")), false),
                            if who.truthy() {
                                who.to_str()
                            } else {
                                String::new()
                            },
                            unescape(&txt)
                        ));
                    }
                }
                Ok(out.join("\n"))
            }
            "read_transcript" => {
                let fid = to_int(a_item(a, "file_id")?)?;
                if let Some(out) = self.outside(fid) {
                    return Ok(out);
                }
                let start = time_of(a_get(a, "start")?);
                let mc = a_get(a, "max_chars")?;
                let limit = (if mc.truthy() { to_int(mc)? } else { 6000 }).clamp(500, 12000);
                let lines = C::transcript_lines(&st, fid, start, None, true)?;
                if lines.is_empty() {
                    let after = start.is_some_and(|t| t != 0.0);
                    return Ok(format!(
                        "#{fid}: no transcript{}",
                        if after { " after that time" } else { "" }
                    ));
                }
                let mut out: Vec<String> = Vec::new();
                let mut used = 0;
                for ln in &lines {
                    if used + n_chars(ln) > limit && !out.is_empty() {
                        let nxt: String = ln.chars().skip(1).take(8).collect();
                        out.push(format!(
                            "… continues at [{nxt}] (read_transcript file_id={fid} start={nxt})"
                        ));
                        break;
                    }
                    out.push(ln.clone());
                    used += n_chars(ln) + 1;
                }
                let m = db::one(&st, "SELECT name FROM media WHERE id = ?", &[int(fid)])?;
                let mname = m.as_ref().map(|m| at(m, "name").to_str());
                self.cited
                    .entry(fid)
                    .or_insert_with(|| mname.clone().unwrap_or_else(|| fid.to_string()));
                Ok(format!(
                    "#{fid} {}\n{}",
                    mname.unwrap_or_default(),
                    out.join("\n")
                ))
            }
            "file_info" => {
                let fid = to_int(a_item(a, "file_id")?)?;
                if let Some(out) = self.outside(fid) {
                    return Ok(out);
                }
                let Some(doc) = C::file_doc(&st, fid)? else {
                    return Ok(format!("no file #{fid}"));
                };
                let m = get_or_none(&doc, "media");
                let spk: Vec<String> =
                    crate::py::iter_or_empty(Some(get_or_none(&doc, "speakers")))?
                        .iter()
                        .map(|sp| {
                            let v = get_or_none(sp, "voice");
                            let who = if v.truthy() {
                                v
                            } else {
                                get_or_none(sp, "label")
                            };
                            let secs = get_or_none(sp, "seconds");
                            let x = if secs.truthy() {
                                crate::py::number(secs).unwrap_or(0.0)
                            } else {
                                0.0
                            };
                            format!("{} {:.1} min", who.to_str(), x / 60.0)
                        })
                        .collect();
                let notes = db::all(
                    &st,
                    "SELECT title, content FROM ai_docs WHERE media_id = ? ORDER BY created DESC LIMIT 2",
                    &[int(fid)],
                )?;
                let lang = get_or_none(m, "language");
                let mut out = vec![
                    format!(
                        "#{fid} {} · {} · {} · {}",
                        get_or_none(m, "name").to_str(),
                        date_or_unknown(get_or_none(m, "dated"))?,
                        hms(crate::py::number(get_or_none(m, "duration")), false),
                        if lang.truthy() {
                            lang.to_str()
                        } else {
                            String::new()
                        }
                    ),
                    format!("folder: {}", get_or_none(m, "dir").to_str()),
                    format!(
                        "speakers: {}",
                        if spk.is_empty() {
                            "none indexed".to_string()
                        } else {
                            spk.join(", ")
                        }
                    ),
                    format!(
                        "lines: {}",
                        crate::py::iter_or_empty(Some(get_or_none(&doc, "segments")))?.len()
                    ),
                ];
                for n in &notes {
                    let content = at(n, "content");
                    let text = if content.truthy() {
                        content.to_str()
                    } else {
                        String::new()
                    };
                    out.push(format!(
                        "AI note '{}':\n{}",
                        at(n, "title").to_str(),
                        head(&text, 3000)
                    ));
                }
                Ok(out.join("\n"))
            }
            "count" => {
                let mut q = self.filters(a)?;
                let by_given = a_get(a, "by")?.clone();
                if matches!(by_given, Py::List(_) | Py::Dict(_)) {
                    return Err(type_error(format!(
                        "unhashable type: '{}'",
                        by_given.type_name()
                    )));
                }
                let by = if by_given == s("speaker") {
                    s("voice")
                } else {
                    by_given.clone()
                };
                let by = match &by {
                    Py::Str(t) if C::facet(t).is_some() => t.clone(),
                    _ => return Ok(format!("can't count by {}", by_given.to_str())),
                };
                let facets = C::facet_counts(&st, &mut q, Some(std::slice::from_ref(&by)))?;
                let vals =
                    crate::py::iter_or_empty(crate::py::get(get_or_none(&facets, &by), "values"))?;
                let total = get_or_none(&C::search(&st, &mut q, false, 0)?, "total").to_str();
                Ok(if vals.is_empty() {
                    format!("{total} recording(s); nothing to group")
                } else {
                    format!(
                        "{total} recording(s) in all; by {}:\n{}",
                        by_given.to_str(),
                        vals.iter()
                            .map(|v| format!(
                                "  {}: {}",
                                get_or_none(v, "value").to_str(),
                                get_or_none(v, "count").to_str()
                            ))
                            .collect::<Vec<_>>()
                            .join("\n")
                    )
                })
            }
            "list_speakers" => {
                if let Some(scope) = &self.scope {
                    // a collection's chat: the people who speak in its recordings, and how much there
                    let ids: Vec<i64> = scope.iter().copied().collect();
                    let named: Vec<String> = db::all(
                        &st,
                        "SELECT v.name, COUNT(DISTINCT sp.media_id) AS files, ROUND(SUM(sp.seconds) / 60.0, 1) AS minutes \
                         FROM speakers sp JOIN voices v ON v.id = sp.voice_id WHERE COALESCE(v.auto, 0) = 0 AND \
                         sp.media_id IN (SELECT value FROM json_each(?)) GROUP BY v.id ORDER BY minutes DESC",
                        &[s(db::ids_json(&ids))],
                    )?
                    .iter()
                    .map(|v| {
                        format!(
                            "{}: {} recordings, {} min",
                            at(v, "name").to_str(),
                            at(v, "files").to_str(),
                            at(v, "minutes").to_str()
                        )
                    })
                    .collect();
                    return Ok(if named.is_empty() {
                        "no named voices in this collection's recordings".into()
                    } else {
                        named.join("\n")
                    });
                }
                let named: Vec<String> = st
                    .voices()?
                    .iter()
                    .filter(|v| !at(v, "auto").truthy())
                    .map(|v| {
                        format!(
                            "{}: {} recordings, {} min",
                            at(v, "name").to_str(),
                            at(v, "files").to_str(),
                            at(v, "minutes").to_str()
                        )
                    })
                    .collect();
                Ok(if named.is_empty() {
                    "no named voices yet (speakers are 'Unknown N' until someone names them)".into()
                } else {
                    named.join("\n")
                })
            }
            n if n.starts_with("graph_") => self.graph_tool(n, a),
            _ => {
                if !matches!(name, Py::Str(_)) {
                    return Err(no_attr(name, "startswith"));
                }
                Ok(format!("unknown tool {name_s}"))
            }
        }
    }

    /// The knowledge graph, for questions about who and what (and how they connect).
    fn graph_tool(&mut self, name: &str, a: &Py) -> Result<String> {
        let st = self.st.clone();
        if let Some(scope) = &self.scope {
            // a collection's chat: only what its recordings say (the chat's upgrade; the original sees all)
            let ids: Vec<i64> = scope.iter().copied().collect();
            return crate::graph_walk::agent_tool(&st, name, a, &ids);
        }
        if name == "graph_search" {
            let n = a_get(a, "name")?;
            let lim = a_get(a, "limit")?;
            let limit = (if lim.truthy() { to_int(lim)? } else { 10 }).clamp(1, 20);
            let hits = G::search(
                &st,
                &if n.truthy() {
                    n.to_str()
                } else {
                    String::new()
                },
                limit,
            )?;
            let hits = crate::py::iter_or_empty(Some(&hits))?;
            if hits.is_empty() {
                return Ok(
                    "nothing in the graph by that name (try part of it, or another spelling)"
                        .into(),
                );
            }
            return Ok(hits
                .iter()
                .map(|h| {
                    let vid = get_or_none(h, "voice_id");
                    let id = if vid.truthy() {
                        format!("v{}", vid.to_str())
                    } else {
                        format!("e{}", get_or_none(h, "id").to_str())
                    };
                    let typ = get_or_none(h, "type");
                    let mentions = get_or_none(h, "mentions");
                    format!(
                        "{id} {} ({}), said {}x",
                        get_or_none(h, "name").to_str(),
                        if typ.truthy() {
                            typ.to_str()
                        } else {
                            "?".into()
                        },
                        if mentions.truthy() {
                            mentions.to_str()
                        } else {
                            "0".into()
                        }
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"));
        }
        let idv = a_get(a, "id")?;
        let raw = if idv.truthy() {
            idv.clone()
        } else {
            a_get(a, "from")?.clone()
        };
        let nid = strip(&if raw.truthy() {
            raw.to_str()
        } else {
            String::new()
        });
        match name {
            "graph_node" => {
                let info = match G::node(&st, &nid) {
                    Ok(i) => i,
                    Err(e) if is_lookup(&e) || e.kind == "ValueError" => {
                        return Ok(format!("no node {nid} (graph_search finds ids)"));
                    }
                    Err(e) => return Err(e),
                };
                let kind = get_or_none(&info, "kind").clone();
                let d = if kind == s("entity") {
                    info.clone()
                } else {
                    get_or_none(&info, "person").clone()
                };
                let mut out = Vec::new();
                if kind == s("voice") {
                    let v = get_or_none(&info, "voice");
                    out.push(format!(
                        "{nid} {}: a person who speaks in {} recording(s)",
                        get_or_none(v, "name").to_str(),
                        get_or_none(v, "recordings").to_str()
                    ));
                    for t in crate::py::iter_or_empty(crate::py::get(&info, "talks_with"))?
                        .iter()
                        .take(12)
                    {
                        out.push(format!(
                            "  talks with {} ({}x)",
                            get_or_none(t, "name").to_str(),
                            get_or_none(t, "n").to_str()
                        ));
                    }
                    for m in crate::py::iter_or_empty(crate::py::get(&info, "mentions"))?
                        .iter()
                        .take(15)
                    {
                        out.push(format!(
                            "  mentions {} ({}, {}x)",
                            get_or_none(m, "name").to_str(),
                            get_or_none(m, "type").to_str(),
                            get_or_none(m, "n").to_str()
                        ));
                    }
                }
                if d.truthy() {
                    let e = get_or_none(&d, "entity");
                    let aliases = crate::py::iter_or_empty(Some(get_or_none(&d, "aliases")))?;
                    let notes = get_or_none(e, "notes");
                    let description = get_or_none(e, "description");
                    out.push(format!(
                        "{} ({}): said {}x in {} recording(s){}{}{}",
                        get_or_none(e, "name").to_str(),
                        get_or_none(e, "type").to_str(),
                        get_or_none(&d, "mentions").to_str(),
                        get_or_none(&d, "recordings").to_str(),
                        if aliases.is_empty() {
                            String::new()
                        } else {
                            format!(
                                "; also called {}",
                                aliases
                                    .iter()
                                    .take(6)
                                    .map(|x| get_or_none(x, "alias").to_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            )
                        },
                        if notes.truthy() {
                            format!("; notes: {}", notes.to_str())
                        } else {
                            String::new()
                        },
                        if description.truthy() {
                            format!("; {}", description.to_str())
                        } else {
                            String::new()
                        }
                    ));
                    let eid = get_or_none(e, "id").clone();
                    let ename = get_or_none(e, "name").to_str();
                    for r in crate::py::iter_or_empty(Some(get_or_none(&d, "relations")))?
                        .iter()
                        .take(20)
                    {
                        if !get_or_none(r, "hidden").truthy() {
                            let (typ, other) = (
                                get_or_none(r, "type").to_str(),
                                get_or_none(r, "other_name").to_str(),
                            );
                            let arrow = if *get_or_none(r, "src") == eid {
                                format!("{ename} {typ} {other}")
                            } else {
                                format!("{other} {typ} {ename}")
                            };
                            out.push(format!(
                                "  {arrow} ({} line(s))",
                                get_or_none(r, "n").to_str()
                            ));
                        }
                    }
                    for f in crate::py::iter_or_empty(Some(get_or_none(&d, "files")))?
                        .iter()
                        .take(8)
                    {
                        if let Some(mid) = db::i(get_or_none(f, "media_id")) {
                            self.cited
                                .entry(mid)
                                .or_insert_with(|| get_or_none(f, "name").to_str());
                        }
                        for it in crate::py::iter_or_empty(Some(get_or_none(f, "items")))?
                            .iter()
                            .take(3)
                        {
                            if db::i(get_or_none(it, "idx")).is_some_and(|x| x >= 0) {
                                let t = get_or_none(it, "t");
                                let who = get_or_none(it, "said_by");
                                let line = get_or_none(it, "line");
                                out.push(format!(
                                    "  [#{} @ {}] {}: {}",
                                    get_or_none(f, "media_id").to_str(),
                                    hms(
                                        Some(if t.truthy() {
                                            crate::py::number(t).unwrap_or(0.0)
                                        } else {
                                            0.0
                                        }),
                                        false
                                    ),
                                    if who.truthy() {
                                        who.to_str()
                                    } else {
                                        String::new()
                                    },
                                    if line.truthy() {
                                        line.to_str()
                                    } else {
                                        get_or_none(it, "quote").to_str()
                                    }
                                ));
                            }
                        }
                    }
                    for c in db::all(
                        &st,
                        "SELECT claim, status, media_id, t FROM kg_claims WHERE subject_id = ? OR object_id = ? LIMIT 12",
                        &[eid.clone(), eid],
                    )? {
                        let t = at(&c, "t");
                        out.push(format!(
                            "  claim ({}): {} [#{} @ {}]",
                            at(&c, "status").to_str(),
                            at(&c, "claim").to_str(),
                            at(&c, "media_id").to_str(),
                            hms(
                                Some(if t.truthy() {
                                    crate::py::number(t).unwrap_or(0.0)
                                } else {
                                    0.0
                                }),
                                false
                            )
                        ));
                    }
                }
                Ok(if out.is_empty() {
                    format!("{nid}: nothing more is known")
                } else {
                    out.join("\n")
                })
            }
            "graph_neighbours" => {
                let h = a_get(a, "hops")?;
                let hops = if (if h.truthy() { to_int(h)? } else { 1 }) >= 2 {
                    2
                } else {
                    1
                };
                let lim = a_get(a, "limit")?;
                let limit = (if lim.truthy() { to_int(lim)? } else { 25 }).clamp(1, 40);
                let g = G::view(
                    &st,
                    &G::ViewOpts {
                        min_links: Some(1),
                        limit: 20000,
                        ..G::ViewOpts::default()
                    },
                )?;
                let names: std::collections::HashMap<&str, &G::Node> =
                    g.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
                if !names.contains_key(nid.as_str()) {
                    return Ok(format!(
                        "{nid} isn't on the graph's map (graph_search finds ids)"
                    ));
                }
                let near = GO::neighbourhood(&g.edges, &nid, hops, "any");
                let mut ranked: Vec<(&String, i64)> = Vec::new();
                for x in near.keys().filter(|x| **x != nid) {
                    let Some(n) = names.get(x.as_str()) else {
                        return Err(db::key_error(x.clone()));
                    };
                    ranked.push((x, -n.links));
                }
                ranked.sort_by_key(|(_, k)| *k);
                let mut ranked: Vec<&String> = ranked.into_iter().map(|(x, _)| x).collect();
                ranked.truncate(usize::try_from(limit).unwrap_or(0));
                let mut kinds: IndexMap<&str, Vec<&str>> = IndexMap::new();
                for e in &g.edges {
                    if nid == e.source || nid == e.target {
                        let other = if e.source == nid {
                            e.target.as_str()
                        } else {
                            e.source.as_str()
                        };
                        kinds.entry(other).or_default().push(e.label.as_str());
                    }
                }
                let mut out = Vec::new();
                for x in ranked {
                    let Some(n) = names.get(x.as_str()) else {
                        return Err(db::key_error(x.clone()));
                    };
                    let tail = match kinds.get(x.as_str()) {
                        Some(ls) => {
                            let set: BTreeSet<&str> = ls.iter().copied().collect();
                            format!(": {}", set.into_iter().collect::<Vec<_>>().join(", "))
                        }
                        None => " (2 hops)".into(),
                    };
                    out.push(format!(
                        "{x} {} ({}){tail}",
                        n.name.to_str(),
                        n.typ.to_str()
                    ));
                }
                Ok(if out.is_empty() {
                    "no connections".into()
                } else {
                    out.join("\n")
                })
            }
            "graph_path" => {
                let tv = a_get(a, "to")?;
                let to = strip(&if tv.truthy() {
                    tv.to_str()
                } else {
                    String::new()
                });
                let p = match GO::path_between(&st, &nid, &to, "all", &Py::None, "any") {
                    Ok(p) => p,
                    Err(e) if is_lookup(&e) || e.kind == "ValueError" => return Ok(py_str(&e)),
                    Err(e) => return Err(e),
                };
                if !get_or_none(&p, "found").truthy() {
                    return Ok(format!("no chain of links joins {nid} and {to}"));
                }
                let nodes = crate::py::iter_or_empty(crate::py::get(&p, "nodes"))?;
                let edges = crate::py::iter_or_empty(crate::py::get(&p, "edges"))?;
                let Some(first) = nodes.first() else {
                    return Err(PyError::new("IndexError", "list index out of range"));
                };
                let mut out = vec![get_or_none(first, "name").to_str()];
                for (n, e) in nodes.iter().skip(1).zip(edges.iter()) {
                    let ev = crate::py::iter_or_empty(crate::py::get(e, "evidence"))?;
                    let where_ = match ev.first() {
                        Some(x) if get_or_none(x, "media_id").truthy() => {
                            let t = get_or_none(x, "t");
                            format!(
                                " [#{} @ {}]",
                                get_or_none(x, "media_id").to_str(),
                                hms(
                                    Some(if t.truthy() {
                                        crate::py::number(t).unwrap_or(0.0)
                                    } else {
                                        0.0
                                    }),
                                    false
                                )
                            )
                        }
                        _ => String::new(),
                    };
                    let label = get_or_none(e, "label");
                    out.push(format!(
                        "--{}{where_}--> {}",
                        if label.truthy() {
                            label.to_str()
                        } else {
                            get_or_none(e, "kind").to_str()
                        },
                        get_or_none(n, "name").to_str()
                    ));
                }
                Ok(out.join(" "))
            }
            _ => Ok(format!("unknown tool {name}")),
        }
    }

    fn context_limit(&mut self, share: f64) -> i64 {
        (self
            .client
            .context_tokens(cfg_int(&self.cfg, "ai_context_tokens")) as f64
            * CHARS_PER_TOKEN
            * share) as i64
    }

    /// Keeps the conversation inside the model's context: the oldest tool results shrink first (the
    /// notes for the report keep them whole).
    fn fit(&mut self, messages: &mut [Py]) {
        let limit = self.context_limit(0.7);
        let len_of = |m: &Py| {
            let c = get_or_none(m, "content");
            if c.truthy() { n_chars(&c.to_str()) } else { 0 }
        };
        let mut total: i64 = messages.iter().map(len_of).sum();
        let n = messages.len();
        if n < 3 {
            return;
        }
        for m in &mut messages[1..n - 2] {
            if total <= limit {
                break;
            }
            let c = get_or_none(m, "content");
            let content = if c.truthy() {
                c.to_str()
            } else {
                String::new()
            };
            let role = get_or_none(m, "role").to_str();
            let result = role == "tool"
                || (self.json_mode && role == "user" && content.starts_with("Result of"));
            if result && n_chars(&content) > 700 {
                let short = format!(
                    "{}\n… (shortened to make room; you have seen this result)",
                    head(&content, 600)
                );
                total -= n_chars(&content) - n_chars(&short);
                crate::py::set(m, "content", s(short));
            }
        }
    }

    fn model(
        &mut self,
        messages: &mut [Py],
        tools: bool,
    ) -> std::result::Result<Reply, crate::llm::LlmError> {
        let mut writing = progress(self.on_event.clone(), 1.0);
        self.fit(messages);
        let tools = (tools && !self.json_mode).then(|| TOOLS.as_slice());
        self.client
            .chat(messages, tools, Some(&mut writing), None, None, "")
    }

    /// `run(question, history)`: the answer, the tool calls made and the recordings cited.
    pub fn run(&mut self, question: &str, history: &[Py]) -> Result<Py> {
        let lang = out_lang(&self.cfg);
        let mut sys_prompt = fill1(AGENT, "max_calls", int(self.max_calls))?;
        if self.deep {
            sys_prompt.push_str(&format!("\n\n{DEEP}"));
        }
        sys_prompt.push_str(&format!(
            "\n\n{}",
            fill1(SYSTEM, "output_language", s(lang))?
        ));
        if let Some(scope) = &self.scope {
            sys_prompt.push_str(&format!(
                "\n\nThis conversation is about the collection \"{}\" ({} recordings): every search and listing is \
                 already limited to it.",
                self.scope_name,
                scope.len()
            ));
        }
        let mut messages = vec![message("system", sys_prompt)];
        for m in history {
            let role = get_or_none(m, "role");
            if (*role == s("user") || *role == s("assistant")) && get_or_none(m, "content").truthy()
            {
                messages.push(m.clone());
            }
        }
        messages.push(message("user", question));
        let answer: Py;
        loop {
            if self.calls >= self.max_calls {
                messages.push(message(
                    "user",
                    format!(
                        "You have used all {} tool calls. Write your final answer now from what you found, with \
                         citations.",
                        self.max_calls
                    ),
                ));
                let reply = self.model(&mut messages, false)?;
                answer = if self.json_mode {
                    json_answer(&reply.content)
                } else {
                    s(strip(&reply.content))
                };
                break;
            }
            let reply = match self.model(&mut messages, true) {
                Ok(r) => r,
                Err(e) if e.tools_unsupported && !self.json_mode => {
                    self.json_mode = true;
                    self.emit(dict([
                        ("type", s("note")),
                        (
                            "text",
                            s("this model has no tool calling; using JSON replies"),
                        ),
                    ]));
                    let extra = fill1(FALLBACK, "tools", s(tool_list()))?;
                    let head = get_or_none(&messages[0], "content").to_str();
                    crate::py::set(&mut messages[0], "content", s(format!("{head}\n\n{extra}")));
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            let calls: Vec<ToolCall> = if self.json_mode {
                let act = json_action(&reply.content);
                match &act {
                    None => {
                        answer = s(strip(&reply.content));
                        break;
                    }
                    Some(v) if crate::py::has(v, "answer") => {
                        let a = get_or_none(v, "answer");
                        answer = if a.truthy() {
                            a.clone()
                        } else {
                            s(strip(&reply.content))
                        };
                        break;
                    }
                    Some(v) => {
                        let args = get_or_none(v, "args");
                        let call = ToolCall {
                            id: s(format!("j{}", self.calls)),
                            name: crate::py::get(v, "tool").cloned().unwrap_or_else(|| s("")),
                            arguments: if args.truthy() {
                                args.clone()
                            } else {
                                Py::Dict(Dict::new())
                            },
                        };
                        messages.push(message("assistant", reply.content.clone()));
                        vec![call]
                    }
                }
            } else {
                if reply.tool_calls.is_empty() {
                    answer = s(strip(&reply.content));
                    break;
                }
                messages.push(reply.message());
                let thought = strip(&reply.content);
                if !thought.is_empty() {
                    self.emit(dict([("type", s("thinking")), ("text", s(thought))]));
                }
                reply
                    .tool_calls
                    .iter()
                    .map(|c| ToolCall {
                        id: s(c.id.clone()),
                        name: s(c.name.clone()),
                        arguments: c.arguments.clone(),
                    })
                    .collect()
            };
            for call in calls {
                let result = if self.calls >= self.max_calls {
                    "not run: no tool calls left".to_string()
                } else {
                    self.calls += 1;
                    self.emit(dict([
                        ("type", s("tool")),
                        ("name", call.name.clone()),
                        ("args", call.arguments.clone()),
                        ("n", int(self.calls)),
                        ("of", int(self.max_calls)),
                    ]));
                    let result = match self.tool(&call.name, &call.arguments) {
                        Ok(r) => r,
                        Err(e) => error_text(&e),
                    };
                    self.notes.push(format!(
                        "### {} {}\n{result}",
                        call.name.to_str(),
                        db::dumps_u(&call.arguments)
                    ));
                    self.emit(dict([
                        ("type", s("result")),
                        ("name", call.name.clone()),
                        ("text", s(head(&result, 4000))),
                    ]));
                    result
                };
                if self.json_mode {
                    messages.push(message(
                        "user",
                        format!("Result of {}:\n{result}", call.name.to_str()),
                    ));
                } else {
                    messages.push(dict([
                        ("role", s("tool")),
                        ("tool_call_id", call.id),
                        ("content", s(result)),
                    ]));
                }
            }
        }
        let Py::Str(text) = &answer else {
            return Err(type_error(format!(
                "expected string or bytes-like object, got '{}'",
                tp_name(&answer)
            )));
        };
        let mut ids = Vec::new();
        for m in cite().find_iter(text) {
            let n = pycompat::int_from_str(m.group(1).unwrap_or("0"))
                .map_err(|e| PyError::parse(&e, "ValueError"))?;
            let n: u64 = n.to_string().parse().map_err(|_| {
                PyError::new(
                    "OverflowError",
                    "Python int too large to convert to SQLite INTEGER",
                )
            })?;
            ids.push(n);
        }
        for fid in set_order(&ids) {
            let fid = i64::try_from(fid).map_err(|_| {
                PyError::new(
                    "OverflowError",
                    "Python int too large to convert to SQLite INTEGER",
                )
            })?;
            if !self.cited.contains_key(&fid)
                && let Some(row) =
                    db::one(&self.st, "SELECT name FROM media WHERE id = ?", &[int(fid)])?
            {
                self.cited.insert(fid, at(&row, "name").to_str());
            }
        }
        self.emit(dict([("type", s("answer")), ("text", answer.clone())]));
        Ok(dict([
            ("answer", answer),
            ("tool_calls", int(self.calls)),
            (
                "sources",
                Py::List(
                    self.cited
                        .iter()
                        .map(|(k, v)| dict([("id", int(*k)), ("name", s(v.clone()))]))
                        .collect(),
                ),
            ),
            ("json_mode", Py::Bool(self.json_mode)),
        ]))
    }

    /// `report(question, result)`: a Markdown report from the notes and the answer.
    pub fn report(&mut self, question: &str, result: &Py) -> Result<String> {
        let budget = self.context_limit(0.6);
        let mut notes = self.notes.join("\n\n");
        if n_chars(&notes) > budget {
            notes = format!("{}\n… (notes cut)", head(&notes, budget));
        }
        let lang = out_lang(&self.cfg);
        let mut values = Dict::new();
        values.insert(s("question"), s(question));
        values.insert(
            s("answer"),
            crate::py::get(result, "answer")
                .cloned()
                .unwrap_or_else(|| s("")),
        );
        values.insert(s("notes"), s(notes));
        values.insert(s("output_language"), s(lang.clone()));
        let prompt = fill(REPORT, &values)?;
        self.emit(dict([("type", s("call")), ("label", s("report"))]));
        let system = fill1(SYSTEM, "output_language", s(lang))?;
        let mut writing = progress(self.on_event.clone(), 1.0);
        let max_tokens = cfg_int(&self.cfg, "ai_max_tokens").max(3000);
        let reply = self.client.chat(
            &[message("system", system), message("user", prompt)],
            None,
            Some(&mut writing),
            Some(max_tokens),
            None,
            "",
        )?;
        Ok(strip(&reply.content))
    }
}

fn date_or_unknown(ts: &Py) -> Result<String> {
    if ts.truthy() {
        local_date(crate::py::number(ts).unwrap_or(0.0), false)
    } else {
        Ok("date unknown".into())
    }
}

/// `html.unescape` of text `html.escape` made (the snippets).
fn unescape(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let mut rest = t;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let mut done = false;
        for (ent, ch) in [
            ("&amp;", "&"),
            ("&lt;", "<"),
            ("&gt;", ">"),
            ("&quot;", "\""),
            ("&#x27;", "'"),
        ] {
            if let Some(r) = rest.strip_prefix(ent) {
                out.push_str(ch);
                rest = r;
                done = true;
                break;
            }
        }
        if !done {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

/// `_tool_list()`: the tools as lines for a model without tool calling.
fn tool_list() -> String {
    let mut lines = Vec::new();
    for t in TOOLS.iter() {
        let f = get_or_none(t, "function");
        let params = get_or_none(f, "parameters");
        let required: Vec<String> = crate::py::iter_or_empty(crate::py::get(params, "required"))
            .unwrap_or_default()
            .iter()
            .map(Py::to_str)
            .collect();
        let args: Vec<String> = match get_or_none(params, "properties") {
            Py::Dict(d) => d
                .iter()
                .map(|(k, _)| {
                    let k = k.to_str();
                    let star = if required.contains(&k) { "*" } else { "" };
                    format!("{k}{star}")
                })
                .collect(),
            _ => Vec::new(),
        };
        lines.push(format!(
            "- {}({}): {}",
            get_or_none(f, "name").to_str(),
            args.join(", "),
            get_or_none(f, "description").to_str()
        ));
    }
    lines.join("\n")
}

/// `_json_action(text)`: the first JSON object in a reply with "tool" or "answer" (models wrap them in
/// prose or code fences).
fn json_action(text: &str) -> Option<Py> {
    let t: Vec<char> = pycompat::strip(text).chars().collect();
    for start in 0..t.len() {
        if t[start] != '{' {
            continue;
        }
        let mut depth = 0i64;
        for j in start..t.len() {
            depth += match t[j] {
                '{' => 1,
                '}' => -1,
                _ => 0,
            };
            if depth == 0 {
                let piece: String = t[start..=j].iter().collect();
                if let Ok(v @ Py::Dict(_)) = pycompat::json_loads(&piece)
                    && (crate::py::has(&v, "tool") || crate::py::has(&v, "answer"))
                {
                    return Some(v);
                }
                break;
            }
        }
    }
    None
}

fn json_answer(text: &str) -> Py {
    match json_action(text) {
        Some(v) if get_or_none(&v, "answer").truthy() => get_or_none(&v, "answer").clone(),
        _ => s(strip(text)),
    }
}

/// `linkify(md)`: [#12 @ 00:03:21] as a link into the web viewer (exported reports).
pub fn linkify(md: &str) -> String {
    cite().sub_with(md, 0, |m| {
        let id = m.group(1).unwrap_or("");
        match m.group(2) {
            Some(t) if !t.is_empty() => {
                let secs = time_of(&s(t)).map_or(0, |x| x as i64);
                format!("[#{id} @ {t}](/#/file/{id}?t={secs})")
            }
            _ => format!("[#{id}](/#/file/{id})"),
        }
    })
}

// --------------------------------------------------------------------------- fixing lines

const FIX: &str = "You correct mistakes that automatic speech recognition made in lines of a recorded conversation. Fix \
misheard words and names using the context and the people's names ({speakers}); fix obvious spelling and \
punctuation. Keep each line's meaning, wording and style: don't summarise, add or drop anything, keep fillers \
and repetitions that were said. {language_rule} {instructions}\n\n\
You get a JSON list of lines; those with \"context\": true are only there to help you understand. Reply with \
JSON only: {{\"lines\": [{{\"i\": <the line's i>, \"text\": \"<the corrected line>\"}}]}} for every other line, \
in order, changed or not.";

fn language_rule(language: &str) -> String {
    match pycompat::lower(if language.is_empty() { "same" } else { language }).as_str() {
        "same" => "Keep every line in the language and script it is in (Roman Urdu stays Roman Urdu in Latin letters, \
                   English stays English); don't translate. Use common Roman Urdu spellings."
            .into(),
        "roman-urdu" => "Write every line in Roman Urdu (Urdu in Latin letters), with common spellings.".into(),
        "urdu" => "Write every line in Urdu script.".into(),
        "english" => "Write every line in English: translate where needed, keeping what was meant.".into(),
        _ => format!("Write every line in {language}."),
    }
}

/// `_json_obj(text)`: the JSON object of a reply (in a code fence or not).
fn json_obj(text: &str) -> std::result::Result<Py, String> {
    let t = pycompat::re!(r"^```(?:json)?\s*|\s*```$", pycompat::re::DOTALL).sub_with(
        pycompat::strip(text),
        0,
        |_| String::new(),
    );
    let (start, end) = (t.find('{'), t.rfind('}'));
    match (start, end) {
        (Some(a), Some(b)) if b > a => pycompat::json_loads(&t[a..=b]).map_err(|e| {
            e.split_once(": ")
                .map_or(e.as_str(), |(_, m)| m)
                .to_string()
        }),
        _ => Err("the model didn't reply with JSON".into()),
    }
}

/// `fix_lines(client, cfg, rows, language, instructions, speakers)`: proposed corrections for
/// transcript lines ({idx, speaker, text, t0}): [{idx, old, new}] for the lines the model changed.
/// Nothing is applied here.
#[expect(clippy::too_many_arguments, reason = "the original's signature")]
pub fn fix_lines(
    client: &mut Client,
    cfg: &Settings,
    rows: &[Dict],
    language: &str,
    instructions: &str,
    speakers: &str,
    on_event: Option<Event>,
    chunk: usize,
    context: usize,
) -> Result<Vec<Py>> {
    let emit: Event = on_event.unwrap_or_else(|| Arc::new(|_| {}));
    let mut values = Dict::new();
    values.insert(
        s("speakers"),
        s(if speakers.is_empty() {
            "unknown"
        } else {
            speakers
        }),
    );
    values.insert(s("language_rule"), s(language_rule(language)));
    values.insert(s("instructions"), s(strip(instructions)));
    let system = fill(FIX, &values)?;
    let mut out = Vec::new();
    let mut calls = 0;
    let line = |r: &Dict, ctx: bool| -> Py {
        let who = at(r, "speaker");
        let mut d = Dict::new();
        d.insert(s("i"), at(r, "idx").clone());
        d.insert(s("who"), if who.truthy() { who.clone() } else { s("") });
        d.insert(s("text"), at(r, "text").clone());
        if ctx {
            d.insert(s("context"), Py::Bool(true));
        }
        Py::Dict(d)
    };
    let n = rows.len();
    let mut start = 0;
    while start < n {
        let part = &rows[start..(start + chunk).min(n)];
        let before = &rows[start.saturating_sub(context)..start];
        let after = &rows[(start + chunk).min(n)..(start + chunk + context).min(n)];
        let mut payload: Vec<Py> = before.iter().map(|r| line(r, true)).collect();
        payload.extend(part.iter().map(|r| line(r, false)));
        payload.extend(after.iter().map(|r| line(r, true)));
        let size: i64 = part.iter().map(|r| n_chars(&at(r, "text").to_str())).sum();
        calls += 1;
        let label = format!("lines {}-{} of {n}", start + 1, start + part.len());
        emit(dict([
            ("type", s("call")),
            ("label", s(label.clone())),
            ("n", int(calls)),
        ]));
        let mut writing = progress(emit.clone(), 1.0);
        let max_tokens =
            16000.min(cfg_int(cfg, "ai_max_tokens").max((size as f64 / 2.5) as i64 + 400));
        let reply = client.chat(
            &[
                message("system", system.clone()),
                message("user", db::dumps_u(&Py::List(payload))),
            ],
            None,
            Some(&mut writing),
            Some(max_tokens),
            None,
            &label,
        )?;
        let data = json_obj(&reply.content).map_err(|e| {
            PyError::new(
                "RuntimeError",
                format!("{e}: {}", str_repr(&head(&reply.content, 200))),
            )
        })?;
        let mut got: std::collections::HashMap<i64, String> = std::collections::HashMap::new();
        let listed = match &data {
            Py::Dict(d) => iterate(d.get_str("lines").unwrap_or(&Py::List(Vec::new())))?,
            _ => Vec::new(),
        };
        for x in listed {
            let Py::Dict(xd) = &x else { continue };
            let Some(i) = xd.get_str("i") else { continue };
            let Ok(i) = to_int(i) else { continue };
            let text = xd.get_str("text").map_or_else(String::new, Py::to_str);
            got.insert(i, pycompat::split_words(&text).join(" "));
        }
        for r in part {
            let Some(idx) = db::i(at(r, "idx")) else {
                continue;
            };
            if let Some(new) = got.get(&idx).filter(|t| !t.is_empty())
                && s(new.clone()) != *at(r, "text")
            {
                out.push(dict([
                    ("idx", at(r, "idx").clone()),
                    ("t0", at(r, "t0").clone()),
                    ("speaker", at(r, "speaker").clone()),
                    ("old", at(r, "text").clone()),
                    ("new", s(new.clone())),
                ]));
            }
        }
        emit(dict([
            ("type", s("progress")),
            ("done", int((start + part.len()) as i64)),
            ("total", int(n as i64)),
        ]));
        start += chunk;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_iterate_as_cpython_orders_them() {
        // (each checked against Python 3.13: list({...}) of the ints in this order)
        assert_eq!(set_order(&[12, 3, 12, 8]), vec![8, 3, 12]);
        assert_eq!(
            set_order(&[100, 7, 15, 2, 9, 33]),
            vec![33, 2, 100, 7, 9, 15]
        );
        assert_eq!(set_order(&[1, 2, 3]), vec![1, 2, 3]);
    }

    #[test]
    fn chunks_of_whole_lines_with_overlap() {
        let lines: Vec<String> = ["aaaa", "bbbb", "cccc", "dddd"]
            .iter()
            .map(|x| x.to_string())
            .collect();
        assert_eq!(
            chunk_lines(&lines, 10, 1),
            vec!["aaaa\nbbbb", "bbbb\ncccc", "cccc\ndddd"]
        );
        assert_eq!(chunk_lines(&lines, 3, 0), vec!["aaa", "bbb", "ccc", "ddd"]);
    }

    #[test]
    fn json_actions_in_prose() {
        let v = json_action(
            "Sure! ```json\n{\"tool\": \"count\", \"args\": {\"by\": \"year\"}}\n``` ok",
        )
        .unwrap();
        assert_eq!(get_or_none(&v, "tool").to_str(), "count");
        assert!(json_action("{\"x\": 1} {\"answer\": \"hi\"}").is_some());
        assert!(json_action("{not json}").is_none());
        assert_eq!(
            linkify("see [#12 @ 00:03:21] and [#4]"),
            "see [#12 @ 00:03:21](/#/file/12?t=201) and [#4](/#/file/4)"
        );
        assert_eq!(unescape("a &amp;lt; &quot;b&#x27; & c"), "a &lt; \"b' & c");
    }
}

#[cfg(test)]
mod against_python {
    use super::*;

    /// SET_CASES=<json from python>: [[ints in order, list(set) of them], ...].
    #[test]
    #[ignore]
    fn set_orders() {
        let Ok(path) = std::env::var("SET_CASES") else {
            return;
        };
        let Ok(Py::List(cases)) =
            pycompat::json_loads(&std::fs::read_to_string(path).unwrap_or_default())
        else {
            panic!("no cases")
        };
        let ints = |v: &Py| -> Vec<u64> {
            crate::py::iter_or_empty(Some(v))
                .unwrap_or_default()
                .iter()
                .filter_map(db::i)
                .map(|x| x as u64)
                .collect()
        };
        for c in &cases {
            let Py::List(pair) = c else { panic!() };
            assert_eq!(set_order(&ints(&pair[0])), ints(&pair[1]), "{}", c.repr());
        }
    }
}

#[cfg(test)]
mod scenarios {
    use super::*;

    /// AI_PARITY=<plan.json from rust/tools/ai_parity.py>: each scenario run against its fake model
    /// server; one JSON line each: its result and events (the "writing" ticks aside).
    #[test]
    #[ignore = "needs AI_PARITY"]
    fn the_plan() {
        let Ok(path) = std::env::var("AI_PARITY") else {
            return;
        };
        let plan = pycompat::json_loads(&std::fs::read_to_string(path).unwrap_or_default())
            .unwrap_or(Py::None);
        let g = |v: &Py, k: &str| get_or_none(v, k).clone();
        let home = std::path::PathBuf::from(g(&plan, "home").to_str());
        let st = Arc::new(
            Store::new(&g(&plan, "db").to_str())
                .and_then(Store::open)
                .unwrap_or_else(|e| panic!("{}", e.message)),
        );
        let paths = fusion_config::Paths::from_env(&fusion_config::Env::process());
        for sc in crate::py::iter_or_empty(crate::py::get(&plan, "scenarios")).unwrap_or_default() {
            let name = g(&sc, "name").to_str();
            let events = Arc::new(std::sync::Mutex::new(Vec::<Py>::new()));
            let ev = events.clone();
            let emit: Event = Arc::new(move |e: Py| {
                if get_or_none(&e, "type").to_str() != "writing" {
                    ev.lock().unwrap_or_else(|x| x.into_inner()).push(e);
                }
            });
            let out = (|| -> Result<Py> {
                let cfg = Arc::new(Settings::from_kwargs(&g(&sc, "settings"), &paths)?);
                let client = Client::from_settings(&cfg)?;
                let kind = g(&sc, "kind").to_str();
                match kind.as_str() {
                    "workflows" => Ok(Py::List(
                        workflows(&home).values().map(Workflow::summary).collect(),
                    )),
                    "fill" => {
                        let mut out = Vec::new();
                        for c in crate::py::iter_or_empty(crate::py::get(&sc, "cases"))? {
                            let vals = match g(&c, "values") {
                                Py::Dict(d) => d,
                                _ => Dict::new(),
                            };
                            out.push(match fill(&g(&c, "template").to_str(), &vals) {
                                Ok(t) => s(t),
                                Err(e) => s(format!("!{}: {}", e.kind, e.message)),
                            });
                        }
                        Ok(Py::List(out))
                    }
                    "run" => {
                        let rec = match g(&sc, "collection") {
                            Py::None => match g(&sc, "person") {
                                Py::None => {
                                    Recording::load(&st, db::i(&g(&sc, "file")).unwrap_or(1))?
                                }
                                p => Recording::person(&st, &p.to_str())?,
                            },
                            c => Recording::collection(&st, db::i(&c).unwrap_or(1), true)?,
                        };
                        let wf = get_workflow(&home, &g(&sc, "workflow").to_str())?;
                        let mut r = Runner::new(client, cfg.clone(), Some(emit.clone()));
                        r.run(&wf, &rec)
                    }
                    "chat" => {
                        let rec = Recording::load(&st, db::i(&g(&sc, "file")).unwrap_or(1))?;
                        let hist = crate::py::iter_or_empty(crate::py::get(&sc, "history"))?;
                        let mut r = Runner::new(client, cfg.clone(), Some(emit.clone()));
                        chat_answer(
                            &mut r,
                            &rec,
                            &hist,
                            &g(&sc, "question").to_str(),
                            &g(&sc, "summary").to_str(),
                            true,
                        )
                        .map(s)
                    }
                    "agent" => {
                        let scope: Option<Vec<i64>> = match g(&sc, "scope") {
                            Py::List(v) => Some(v.iter().filter_map(db::i).collect()),
                            _ => None,
                        };
                        let mut a = Agent::new(
                            st.clone(),
                            client,
                            cfg.clone(),
                            Some(emit.clone()),
                            db::i(&g(&sc, "max_calls")).unwrap_or(8),
                            g(&sc, "deep").truthy(),
                            scope.as_deref(),
                            &g(&sc, "scope_name").to_str(),
                        );
                        let hist = crate::py::iter_or_empty(crate::py::get(&sc, "history"))?;
                        let res = a.run(&g(&sc, "question").to_str(), &hist)?;
                        let report = if g(&sc, "report").truthy() {
                            s(a.report(&g(&sc, "question").to_str(), &res)?)
                        } else {
                            Py::None
                        };
                        Ok(dict([
                            ("result", res),
                            ("report", report),
                            ("notes", crate::py::strs(&a.notes)),
                        ]))
                    }
                    "tool" => {
                        let mut a = Agent::new(
                            st.clone(),
                            client,
                            cfg.clone(),
                            Some(emit.clone()),
                            8,
                            false,
                            None,
                            "",
                        );
                        let mut out = Vec::new();
                        for c in crate::py::iter_or_empty(crate::py::get(&sc, "calls"))? {
                            out.push(match a.tool(&g(&c, "name"), &g(&c, "args")) {
                                Ok(t) => s(t),
                                Err(e) => s(super::error_text(&e)),
                            });
                        }
                        out.push(Py::List(
                            a.cited
                                .iter()
                                .map(|(k, v)| Py::List(vec![int(*k), s(v.clone())]))
                                .collect(),
                        ));
                        Ok(Py::List(out))
                    }
                    "fix" => {
                        let rows = db::all(
                            &st,
                            "SELECT s.idx, s.t0, COALESCE(v.name, s.speaker) AS speaker, s.text FROM segments s LEFT \
                             JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker LEFT JOIN voices v \
                             ON v.id = sp.voice_id WHERE s.media_id = ? AND s.text != '' ORDER BY s.idx",
                            &[g(&sc, "file")],
                        )?;
                        let mut c = client;
                        fix_lines(
                            &mut c,
                            &cfg,
                            &rows,
                            &g(&sc, "language").to_str(),
                            &g(&sc, "instructions").to_str(),
                            &g(&sc, "speakers").to_str(),
                            Some(emit.clone()),
                            db::i(&g(&sc, "chunk")).unwrap_or(40) as usize,
                            3,
                        )
                        .map(Py::List)
                    }
                    "linkify" => Ok(s(linkify(&g(&sc, "text").to_str()))),
                    "graph_build" => {
                        crate::graph_build::catch_up(&st, None, 1000, None, true, None)
                    }
                    "groups_build" => {
                        crate::graph_groups::build(&st, &crate::graph_groups::Options::default())
                    }
                    "refine" | "claims" => {
                        let ids: Vec<i64> = crate::py::iter_or_empty(crate::py::get(&sc, "ids"))?
                            .iter()
                            .filter_map(db::i)
                            .collect();
                        let mut c = client;
                        let ev = emit.clone();
                        let progress = move |e: Py| ev(e);
                        if kind == "refine" {
                            crate::graph_ai::refine(&st, &cfg, &mut c, &ids, Some(&progress), None)
                        } else {
                            crate::graph_ai::extract(&st, &cfg, &mut c, &ids, Some(&progress))
                        }
                    }
                    "profile" => {
                        let row = db::one(
                            &st,
                            "SELECT id FROM kg_entities WHERE name = ? ORDER BY id LIMIT 1",
                            &[g(&sc, "entity")],
                        )?
                        .ok_or_else(|| PyError::new("LookupError", "no such entity"))?;
                        let mut c = client;
                        crate::graph_ai::profile(
                            &st,
                            &cfg,
                            &mut c,
                            db::i(at(&row, "id")).unwrap_or(0),
                        )
                    }
                    "summarize" => {
                        let mut c = client;
                        crate::graph_ai::summarize(
                            &st,
                            &mut c,
                            db::i(&g(&sc, "group")).unwrap_or(1),
                            g(&sc, "force").truthy(),
                        )
                        .map(s)
                    }
                    "graph_ask" => {
                        let mut c = client;
                        let ev = emit.clone();
                        let say = move |e: Py| ev(e);
                        crate::graph_ai::ask(
                            &st,
                            &mut c,
                            &g(&sc, "question").to_str(),
                            &g(&sc, "mode").to_str(),
                            &g(&sc, "scope").to_str(),
                            &g(&sc, "ref"),
                            8,
                            2,
                            Some(&say),
                        )
                    }
                    other => Err(PyError::new(
                        "ValueError",
                        format!("no scenario kind {other}"),
                    )),
                }
            })();
            let evs = Py::List(events.lock().unwrap_or_else(|x| x.into_inner()).clone());
            let line = match out {
                Ok(v) => dict([("name", s(name)), ("result", v), ("events", evs)]),
                Err(e) => dict([
                    ("name", s(name)),
                    ("error", s(format!("{}: {}", e.kind, e.message))),
                    ("events", evs),
                ]),
            };
            println!("{}", db::dumps(&line));
        }
    }
}
