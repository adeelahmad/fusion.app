//! Facts and questions found in a resource's text (ADR-118), with no LLM:
//!
//! 1. The text in passages: a recording's lines (their English translation where there is one), a file's text as
//!    search by meaning reads it. Only English passages are read (both models are English).
//! 2. In each passage, the sentences that look like they state something ([`crate::text::worth`]).
//! 3. The question writer picks the answers each sentence holds and asks the question each answers.
//! 4. The reader reads the passage for each question: the question is kept only when the reader finds the same
//!    answer there ([`CHECK`]); its sentence is then a fact.
//!
//! The models are the app's ([`set_models`]): this crate only says what it asks of them ([`Models`]), so tests run
//! on stand-ins and the crate stays free of the model code.

use std::path::Path;
use std::sync::Mutex;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_reads::db::{at, i as as_int};
use fusion_reads::{rag, rag_texts};
use pycompat::Py;
use sha2::{Digest, Sha256};

use crate::store::{self, Kind, Made, New, lookup_error, value_error};
use crate::text;

/// How alike the reader's answer and the writer's must be for a question to be kept (SQuAD F1).
pub const CHECK: f64 = 0.5;
/// The most passages read in one resource.
pub const MOST_PASSAGES: usize = 12;
/// The most sentences asked about in one passage.
pub const PER_PASSAGE: usize = 4;
/// The most questions kept for one resource.
pub const MOST_QUESTIONS: usize = 24;
/// About how long a passage is, in characters.
pub const PASSAGE_CHARS: usize = 700;

/// An answer the reader found: its bytes in the passage, its words, how sure it is (0 to 1).
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub score: f64,
}

/// What the facts are made with.
pub trait Models: Send {
    /// The models, as lineage records them.
    fn id(&self) -> String;
    /// The answers the sentence at `start..end` (bytes) of `passage` holds: each is words of the sentence.
    fn answers(&mut self, passage: &str, start: usize, end: usize) -> Result<Vec<String>>;
    /// The question `answer` (at byte `at` of `passage`) answers.
    fn question(&mut self, passage: &str, answer: &str, at: usize) -> Result<String>;
    /// The span of `passage` that answers `question`, if it does.
    fn read(&mut self, question: &str, passage: &str) -> Result<Option<Found>>;
}

/// The models loaded (downloaded first, when they aren't yet) for a Fusion home.
pub type Loader = fn(&Path) -> Result<Box<dyn Models>>;

static LOADER: Mutex<Option<Loader>> = Mutex::new(None);
static HELD: Mutex<Option<Box<dyn Models>>> = Mutex::new(None);

/// The app says how the models load (once, at start).
pub fn set_models(l: Loader) {
    if let Ok(mut g) = LOADER.lock() {
        *g = Some(l);
    }
    if let Ok(mut h) = HELD.lock() {
        *h = None;
    }
}

/// `f` with the models, loaded the first time (one at a time: they're held once).
pub fn with_models<T>(home: &Path, f: impl FnOnce(&mut dyn Models) -> Result<T>) -> Result<T> {
    let loader = LOADER
        .lock()
        .map_err(|_| value_error("the models' lock broke"))?
        .ok_or_else(|| {
            PyError::new(
                "RuntimeError",
                "this build has no question writer: facts and questions can't be found",
            )
        })?;
    let mut held = HELD
        .lock()
        .map_err(|_| value_error("the models' lock broke"))?;
    if held.is_none() {
        *held = Some(loader(home)?);
    }
    match held.as_mut() {
        Some(m) => f(m.as_mut()),
        None => Err(value_error("the models didn't load")),
    }
}

/// What a resource is: the resource, and the recording when it is one.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub resource_id: i64,
    pub media_id: Option<i64>,
}

/// `m<recording>`, `x<resource>` or a resource's number.
pub fn target(st: &Store, r: &str) -> Result<Target> {
    let r = r.trim();
    let num = |s: &str| {
        s.parse::<i64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| value_error(format!("{r}: m<recording>, x<file> or a number")))
    };
    if let Some(m) = r.strip_prefix('m') {
        let media = num(m)?;
        let resource_id = fusion_resources::model::for_media(st, media)
            .map_err(|_| lookup_error(format!("there's no recording m{media}")))?;
        return Ok(Target {
            resource_id,
            media_id: Some(media),
        });
    }
    let id = num(r.strip_prefix('x').unwrap_or(r))?;
    let row = st.with(|db| {
        db.first(
            "SELECT media_id FROM resources WHERE id = ?",
            &[Py::Int(id.into())],
        )
    });
    match row {
        Ok(Some(row)) => Ok(Target {
            resource_id: id,
            media_id: row
                .values
                .first()
                .and_then(fusion_catalogue::store::as_i64)
                .filter(|m| *m > 0),
        }),
        _ => Err(lookup_error(format!("there's no file x{id}"))),
    }
}

/// A passage of a resource's text: where it is (`m<rec>:<first>-<last>` or `x<file>:<n>`), its words, and where
/// each part of it starts (byte, seconds or page).
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub passage: String,
    pub text: String,
    pub marks: Vec<(usize, Option<f64>)>,
}

impl Piece {
    /// Where byte `k` of the passage is: seconds into the recording, or the page.
    pub fn at(&self, k: usize) -> Option<f64> {
        self.marks
            .iter()
            .take_while(|(b, _)| *b <= k)
            .last()
            .and_then(|(_, t)| *t)
    }
}

/// A resource's text in passages.
pub fn pieces(st: &Store, t: &Target) -> Result<Vec<Piece>> {
    if let Some(media) = t.media_id {
        let lines = rag::lines(st, media)?;
        if !lines.is_empty() {
            return Ok(recording_pieces(media, &lines));
        }
    }
    let rows = rag_texts::rows(st, t.resource_id)?;
    Ok(rag_texts::passages(&rows, PASSAGE_CHARS)
        .into_iter()
        .enumerate()
        .map(|(n, p)| Piece {
            passage: format!("x{}:{}", t.resource_id, n + 1),
            marks: vec![(0, p.page.map(|x| x as f64).or(p.t0))],
            text: p.text,
        })
        .collect())
}

fn recording_pieces(media: i64, lines: &[pycompat::Dict]) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut cur: Option<(i64, i64, Piece)> = None;
    for l in lines {
        let tr = at(l, "translation");
        let words = if tr.truthy() {
            tr.to_str()
        } else {
            at(l, "text").to_str()
        };
        let words = words.trim();
        if words.is_empty() {
            continue;
        }
        let idx = as_int(at(l, "idx")).unwrap_or(0);
        let t0 = fusion_reads::py::number(at(l, "t0"));
        let c = cur.get_or_insert_with(|| {
            (
                idx,
                idx,
                Piece {
                    passage: String::new(),
                    text: String::new(),
                    marks: Vec::new(),
                },
            )
        });
        if !c.2.text.is_empty() {
            c.2.text.push('\n');
        }
        c.2.marks.push((c.2.text.len(), t0));
        c.2.text.push_str(words);
        c.1 = idx;
        if c.2.text.len() >= PASSAGE_CHARS
            && let Some((first, last, mut p)) = cur.take()
        {
            p.passage = format!("m{media}:{first}-{last}");
            out.push(p);
        }
    }
    if let Some((first, last, mut p)) = cur {
        p.passage = format!("m{media}:{first}-{last}");
        out.push(p);
    }
    out
}

/// What the passages are (read again when they change, or when the models do).
pub fn digest(model: &str, pieces: &[Piece]) -> String {
    let mut h = Sha256::new();
    h.update(format!("v1|{model}\u{1}").as_bytes());
    for p in pieces {
        h.update(format!("{}|{}\u{1}", p.passage, p.text).as_bytes());
    }
    h.finalize()
        .iter()
        .take(10)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The facts and questions in passages, checked.
pub fn find(m: &mut dyn Models, pieces: &[Piece]) -> Result<Vec<New>> {
    let mut out: Vec<New> = Vec::new();
    let mut questions = 0usize;
    for p in pieces
        .iter()
        .filter(|p| text::has_english(&p.text))
        .take(MOST_PASSAGES)
    {
        let mut ranked: Vec<(u32, usize, usize)> = text::sentences(&p.text)
            .into_iter()
            .map(|(s, e)| (text::worth(&p.text[s..e]), s, e))
            .filter(|(w, _, _)| *w > 0)
            .collect();
        // the most telling first, in the passage's order among equals
        ranked.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        for (_, s, e) in ranked.into_iter().take(PER_PASSAGE) {
            if questions >= MOST_QUESTIONS {
                return Ok(out);
            }
            let sentence = &p.text[s..e];
            let mut fact: Option<usize> = None;
            for answer in m.answers(&p.text, s, e)?.into_iter().take(2) {
                let Some(k) = sentence.find(&answer).map(|k| k + s) else {
                    continue;
                };
                let q = m.question(&p.text, &answer, k)?;
                let q = q.trim();
                if q.len() < 8 || !q.ends_with('?') {
                    continue;
                }
                if out
                    .iter()
                    .any(|x| x.kind == Kind::Question && x.text.eq_ignore_ascii_case(q))
                {
                    continue;
                }
                let Some(read) = m.read(q, &p.text)? else {
                    continue;
                };
                if text::overlap(&read.text, &answer) < CHECK {
                    continue;
                }
                let f = match fact {
                    Some(f) => f,
                    None => {
                        out.push(New {
                            kind: Kind::Fact,
                            text: sentence.to_string(),
                            answer: None,
                            passage: p.passage.clone(),
                            context: p.text.clone(),
                            start: s,
                            end: e,
                            at: p.at(s),
                            fact: None,
                            score: None,
                        });
                        fact = Some(out.len() - 1);
                        out.len() - 1
                    }
                };
                out.push(New {
                    kind: Kind::Question,
                    text: q.to_string(),
                    answer: Some(answer.clone()),
                    passage: p.passage.clone(),
                    context: p.text.clone(),
                    start: k,
                    end: k + answer.len(),
                    at: p.at(k),
                    fact: Some(f),
                    score: Some((read.score * 1000.0).round() / 1000.0),
                });
                questions += 1;
            }
        }
    }
    Ok(out)
}

/// What one read of a resource found.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub facts: usize,
    pub questions: usize,
    pub passages: usize,
    /// Read before, and nothing changed since: nothing was done.
    pub same: bool,
    pub note: String,
}

/// A resource read (again, when `force` or its text changed), what it states and the questions it answers put in.
pub fn run(
    st: &Store,
    m: &mut dyn Models,
    t: &Target,
    force: bool,
    run: &str,
    by: &str,
    via: &str,
) -> Result<Outcome> {
    let pieces = pieces(st, t)?;
    let model = m.id();
    let digest = digest(&model, &pieces);
    if !force
        && let Some(last) = store::run(st, t.resource_id)?
        && last.get("digest").and_then(serde_json::Value::as_str) == Some(digest.as_str())
    {
        let n = |k: &str| last.get(k).and_then(serde_json::Value::as_u64).unwrap_or(0) as usize;
        return Ok(Outcome {
            facts: n("facts"),
            questions: n("questions"),
            passages: n("passages"),
            same: true,
            note: last
                .get("note")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string(),
        });
    }
    let english = pieces.iter().filter(|p| text::has_english(&p.text)).count();
    let found = find(m, &pieces)?;
    let note = if pieces.is_empty() {
        "It has no text yet."
    } else if english == 0 {
        "Its text isn't in English, and the models read English only."
    } else if found.is_empty() {
        "No sentence in it held an answer the reader could find again."
    } else {
        ""
    };
    let (facts, questions) = store::put_made(
        st,
        &Made {
            resource_id: t.resource_id,
            media_id: t.media_id,
            model: &model,
            run,
            digest: &digest,
            passages: pieces.len(),
            note,
            by,
            via,
        },
        &found,
    )?;
    Ok(Outcome {
        facts,
        questions,
        passages: pieces.len(),
        same: false,
        note: note.to_string(),
    })
}
