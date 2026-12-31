//! Decisions (ADR-136): one of several choices, a yes or no, or a place on a scale, with how likely each answer is.
//! Nothing is written by a model, so an answer is always one of those offered, and the same input gives the same
//! numbers.
//!
//! - `decide.choice`, `decide.yes_no`, `decide.score` (extract).
//! - `POST /api/decide {text, questions: {name: {type: "choice" | "noul" | "score", ...}}}`: several questions about
//!   one text or picture. The shape is MediaPipe Decision Maker's (`state` works for `text`), and `schema` takes the
//!   properties of an OpenAI `json_schema` instead (enum, boolean, integer with a minimum and maximum).
//!
//! Four models answer. Laya (`fusion_ml::laya`) reads the question and the text together, and is the one for text.
//! EmbeddingGemma 2 compares meanings: it takes pictures and sounds too, and it learns from examples: with a few for
//! every answer, a small classifier is fitted on their vectors, there and then, and kept while Fusion runs. A request
//! with `"export": true` gets those classifiers as JSON (`taught`), and a question that brings one in its `taught`
//! needs no examples. GLiNER2.5-Decide (`fusion_ml::gliner`) reads English text, several questions in one look.
//! Gemma 4 (`fusion_ml::gemma4`) reads text, looks and listens, and knows most about the world; it is the slowest.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use fusion_config::PyError;
use fusion_flow::step::{
    Class, Inputs, NewDerivative, Step, StepCtx, StepEnv, StepOutputs, StepSpec, Values,
};
use fusion_flow::{Port, PortType, ResourceView, Role, StepError};
use fusion_images::image::DynamicImage;
use fusion_ml::textembed::GEMMA;
use fusion_ml::{MlError, gemma, gemma4, gliner, laya, textembed};
use fusion_reads::api::{Api, Reply, Request};
use fusion_resources::model::{json_text, py_of_json};
use pycompat::Py;
use serde_json::{Map, Value, json};

use crate::image::{first_frame, image_in, picture, picture_made};
use crate::meta::blocking;
use crate::words::the_text;
use crate::{app_of, llm};

type MlResult<T> = fusion_ml::Result<T>;

/// Which model answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// Laya for text; EmbeddingGemma 2 for pictures, sounds, and questions with examples.
    Auto,
    Laya,
    Gemma,
    Gliner,
    Gemma4,
}

impl By {
    pub(crate) fn of(s: &str) -> By {
        match s {
            "laya" => By::Laya,
            "embeddinggemma" => By::Gemma,
            "gliner" => By::Gliner,
            "gemma4" => By::Gemma4,
            _ => By::Auto,
        }
    }
}

/// An answer a question offers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Answer {
    pub key: String,
    /// What it means, in words.
    pub about: String,
    /// Texts whose answer it is.
    pub examples: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub kind: laya::Kind,
    /// What to decide; for yes or no, the statement to check.
    pub ask: String,
    /// Choices, or levels from the lowest; for yes or no: no, then yes.
    pub answers: Vec<Answer>,
    /// Take away how much each answer is liked before anything is read.
    pub even: bool,
    /// How sure of yes a yes is.
    pub threshold: f64,
    /// What it learnt from examples earlier, brought along instead of them.
    pub lesson: Option<Arc<Lesson>>,
}

/// What a decision is about.
pub enum About {
    Text(String),
    Picture(Box<DynamicImage>),
    /// 16 kHz mono.
    Sound(Vec<f32>),
}

/// What was decided: how likely each answer is, in the question's order, and which model said so.
#[derive(Debug, Clone, PartialEq)]
pub struct Decided {
    pub p: Vec<f64>,
    pub by: &'static str,
}

const TAUGHT: &str = "embeddinggemma-2, taught by the examples";

impl Decided {
    pub fn best(&self) -> usize {
        let mut best = 0;
        for (i, p) in self.p.iter().enumerate() {
            if *p > self.p[best] {
                best = i;
            }
        }
        best
    }

    /// The likeliest answers that together hold 90% of the probability.
    pub fn likely(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.p.len()).collect();
        order.sort_by(|a, b| self.p[*b].total_cmp(&self.p[*a]));
        let mut sum = 0.0;
        let mut out = Vec::new();
        for i in order {
            out.push(i);
            sum += self.p[i];
            if sum >= 0.9 {
                break;
            }
        }
        out
    }

    /// The place on the scale the probabilities point to, from 0 (the lowest level).
    pub fn score(&self) -> f64 {
        self.p.iter().enumerate().map(|(i, p)| i as f64 * p).sum()
    }
}

impl Question {
    fn taught(&self) -> bool {
        self.lesson.is_some() || self.answers.iter().any(|a| !a.examples.is_empty())
    }

    /// Why it can't be asked, in words.
    fn wrong(&self) -> Option<String> {
        let n = self.answers.len();
        if !(2..=laya::MOST_OPTIONS).contains(&n) {
            return Some(format!(
                "Give 2 to {} answers to pick from. This has {n}.",
                laya::MOST_OPTIONS
            ));
        }
        let mut keys: Vec<&str> = self.answers.iter().map(|a| a.key.as_str()).collect();
        keys.sort_unstable();
        if let Some(two) = keys.windows(2).find(|w| w[0] == w[1]) {
            return Some(format!("{} is there twice: keep one.", two[0]));
        }
        if self.kind == laya::Kind::YesNo && self.ask.is_empty() && !self.taught() {
            return Some("Say what has to be true, or give examples of yes and of no.".into());
        }
        if let Some(l) = &self.lesson {
            return (l.weights.len() != n).then(|| {
                format!(
                    "What it was taught has {} answers, and the question has {n}.",
                    l.weights.len()
                )
            });
        }
        if self.taught() {
            if self.kind == laya::Kind::Score {
                return Some("A scale can't learn from examples: describe its levels.".into());
            }
            if let Some(a) = self.answers.iter().find(|a| a.examples.is_empty()) {
                return Some(format!(
                    "{} has no example. Give every answer at least one, 4 to 8 for good results.",
                    a.key
                ));
            }
        }
        None
    }
}

/// What the picked model says about each question. `cache`: where EmbeddingGemma 2 is kept.
pub fn decide(cache: &Path, about: &About, asked: &[Question], by: By) -> MlResult<Vec<Decided>> {
    if let Some(w) = asked.iter().find_map(Question::wrong) {
        return Err(MlError(w));
    }
    let mut out: Vec<Option<Decided>> = vec![None; asked.len()];
    let text = match about {
        About::Text(t) => Some(t.as_str()),
        _ => None,
    };
    if text.is_none() && matches!(by, By::Laya | By::Gliner) {
        return Err(MlError(
            "Laya and GLiNER read text only: pick EmbeddingGemma 2 or Gemma 4 for a picture or a sound"
                .into(),
        ));
    }
    if by == By::Gemma4 {
        for (q, slot) in asked.iter().zip(&mut out) {
            if q.lesson.is_none() {
                *slot = Some(by_gemma4(cache, about, q)?);
            }
        }
    }
    // the questions one reading model answers go to it together, so the text is cut once
    let reader = if by == By::Gliner {
        Reader::Gliner
    } else {
        Reader::Laya
    };
    if let Some(text) = text.filter(|_| matches!(by, By::Auto | By::Laya | By::Gliner)) {
        let mine: Vec<usize> = (0..asked.len()).filter(|i| !asked[*i].taught()).collect();
        if !mine.is_empty() {
            let q: Vec<laya::Question> = mine.iter().map(|i| reader.write(&asked[*i])).collect();
            let p = reader.decide(text, &q)?;
            for ((i, mut p), q) in mine.into_iter().zip(p).zip(&q) {
                if asked[i].even {
                    level(&mut p, &blank(reader, q)?);
                }
                out[i] = Some(Decided {
                    p,
                    by: reader.name(),
                });
            }
        }
    }
    if out.iter().any(Option::is_none) {
        let parts = vectors(cache, about)?;
        for (q, slot) in asked.iter().zip(&mut out) {
            if slot.is_none() {
                *slot = Some(if q.taught() {
                    Decided {
                        p: lesson(cache, q)?.of(&parts),
                        by: TAUGHT,
                    }
                } else {
                    compare(cache, &parts, q)?
                });
            }
        }
    }
    Ok(out.into_iter().flatten().collect())
}

/// A model that reads the question and the text together.
#[derive(Debug, Clone, Copy)]
enum Reader {
    Laya,
    Gliner,
}

impl Reader {
    fn name(self) -> &'static str {
        match self {
            Reader::Laya => laya::MODEL_NAME,
            Reader::Gliner => gliner::MODEL_NAME,
        }
    }

    /// The question as the model was taught to read one.
    fn write(self, q: &Question) -> laya::Question {
        match self {
            Reader::Laya => for_laya(q),
            Reader::Gliner => {
                gliner::question(q.kind, &q.ask, q.answers.iter().map(described).collect())
            }
        }
    }

    fn decide(self, text: &str, q: &[laya::Question]) -> MlResult<Vec<Vec<f64>>> {
        match self {
            Reader::Laya => laya::decide(text, q),
            Reader::Gliner => gliner::decide(text, q),
        }
    }
}

/// The most letters of a text Gemma 4 reads: the beginning and the end of a longer one.
const GEMMA_READS: usize = 12_000;

fn by_gemma4(cache: &Path, about: &About, q: &Question) -> MlResult<Decided> {
    let (text, things) = match about {
        About::Text(t) => (ends(t, GEMMA_READS), Vec::new()),
        About::Picture(img) => (String::new(), vec![crate::gemma4::picture(img, 1)]),
        About::Sound(x) => (String::new(), vec![gemma4::Thing::Sound(x.clone())]),
    };
    let (ask, options) = for_gemma4(q);
    let mut p = gemma4::choose(cache, &text, &things, &ask, &options)?;
    if q.even {
        level(&mut p, &gemma4::choose(cache, "", &[], &ask, &options)?);
    }
    Ok(Decided {
        p,
        by: gemma4::MODEL,
    })
}

/// The first two thirds and the last third of what fits, when `text` is longer.
pub(crate) fn ends(text: &str, most: usize) -> String {
    let n = text.chars().count();
    if n <= most {
        return text.to_string();
    }
    let first: String = text.chars().take(most * 2 / 3).collect();
    let last: String = text.chars().skip(n - most / 3).collect();
    format!("{first}\n[...]\n{last}")
}

/// The question in words, its examples among them, and its options.
fn for_gemma4(q: &Question) -> (String, Vec<String>) {
    let mut ask = match (q.kind, q.ask.as_str()) {
        (laya::Kind::YesNo, "") => "Is it a yes, going by the examples?".to_string(),
        (laya::Kind::YesNo, a) => format!("Is this statement true? {a}"),
        (laya::Kind::Score, "") => "Which level fits best?".into(),
        (_, "") => "Which of these fits best?".into(),
        (_, a) => a.to_string(),
    };
    if q.taught() {
        ask.push_str("\n\nExamples:");
        for a in &q.answers {
            for e in a.examples.iter().take(8) {
                let e: String = e.chars().take(400).collect();
                ask.push_str(&format!("\n- \"{e}\" is {}", a.key));
            }
        }
    }
    (ask, q.answers.iter().map(described).collect())
}

fn for_laya(q: &Question) -> laya::Question {
    let options = match q.kind {
        laya::Kind::YesNo => vec![
            "false: no, the statement does not hold".into(),
            "true: yes, the statement holds".into(),
        ],
        laya::Kind::Score => q
            .answers
            .iter()
            .enumerate()
            .map(|(i, a)| format!("level {i}: {}", described(a)))
            .collect(),
        laya::Kind::Choice => q.answers.iter().map(described).collect(),
    };
    let ask = if q.ask.is_empty() {
        match q.kind {
            laya::Kind::Score => "Which level fits the text best?",
            _ => "Which of these fits the text best?",
        }
        .into()
    } else {
        q.ask.clone()
    };
    laya::Question {
        kind: q.kind,
        ask,
        options,
    }
}

fn described(a: &Answer) -> String {
    if a.about.is_empty() {
        a.key.clone()
    } else {
        format!("{}: {}", a.key, a.about)
    }
}

/// What a model says to a question about nothing (kept while Fusion runs).
fn blank(reader: Reader, q: &laya::Question) -> MlResult<Vec<f64>> {
    static B: OnceLock<Mutex<HashMap<String, Vec<f64>>>> = OnceLock::new();
    let kept = B.get_or_init(Mutex::default);
    let key = format!("{reader:?} {q:?}");
    let get = || {
        kept.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .cloned()
    };
    if let Some(p) = get() {
        return Ok(p);
    }
    let p = reader
        .decide("", std::slice::from_ref(q))?
        .into_iter()
        .next()
        .unwrap_or_default();
    let mut all = kept.lock().unwrap_or_else(PoisonError::into_inner);
    if all.len() > 200 {
        all.clear();
    }
    all.insert(key, p.clone());
    Ok(p)
}

/// `p` with what was already so in `before` taken away.
fn level(p: &mut [f64], before: &[f64]) {
    for (p, b) in p.iter_mut().zip(before) {
        *p /= b.max(1e-3);
    }
    let sum: f64 = p.iter().sum();
    p.iter_mut().for_each(|p| *p /= sum.max(1e-12));
}

// ------------------------------------------------------------------------------------------------ by meaning

/// The letters read together by EmbeddingGemma 2 (about 500 word pieces), and the most stretches of one text.
const STRETCH: usize = 1800;
const STRETCHES: usize = 8;
/// How sharply differences in closeness count. (Closeness to unlike answers differs by a few tenths at most.)
const SHARP: f64 = 0.045;

fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
    v.iter_mut().for_each(|x| *x /= n);
    v
}

pub(crate) fn dot(a: &[f32], b: &[f32]) -> f64 {
    a.iter().zip(b).map(|(x, y)| f64::from(x * y)).sum()
}

fn embed(cache: &Path, texts: &[String]) -> MlResult<Vec<Vec<f32>>> {
    embed_for("classification", cache, texts)
}

/// Texts as EmbeddingGemma 2 reads them for one of the tasks it was taught.
pub(crate) fn embed_for(task: &str, cache: &Path, texts: &[String]) -> MlResult<Vec<Vec<f32>>> {
    let asked: Vec<String> = texts
        .iter()
        .map(|t| format!("task: {task} | query: {t}"))
        .collect();
    let v = textembed::fastembed(GEMMA, cache, &asked)
        .ok_or_else(|| MlError("EmbeddingGemma 2 isn't in this build".into()))?
        .map_err(MlError)?;
    Ok(v.into_iter().map(unit).collect())
}

/// A text in stretches that share an eighth, cut at spaces; of a very long one, [`STRETCHES`] spread over it.
pub(crate) fn stretches(text: &str) -> Vec<String> {
    let c: Vec<char> = text.trim().chars().collect();
    if c.len() <= STRETCH {
        return vec![c.into_iter().collect()];
    }
    let last = c.len() - STRETCH;
    let n = (last.div_ceil(STRETCH * 7 / 8) + 1).min(STRETCHES);
    (0..n)
        .map(|i| {
            let mut from = last * i / (n - 1);
            while from > 0 && from < c.len() && !c[from - 1].is_whitespace() {
                from -= 1;
            }
            c[from..(from + STRETCH).min(c.len())].iter().collect()
        })
        .collect()
}

/// The vectors of what is decided about: one, or one for each stretch of a long text or sound.
pub(crate) fn vectors(cache: &Path, about: &About) -> MlResult<Vec<Vec<f32>>> {
    match about {
        About::Text(t) => embed(cache, &stretches(t)),
        About::Picture(img) => Ok(vec![unit(crate::gemma::picture(GEMMA, cache, img)?)]),
        About::Sound(x) => {
            let most = (gemma::LONGEST * f64::from(gemma::RATE)) as usize;
            let all: Vec<&[f32]> = x.chunks(most).collect();
            let n = all.len().min(STRETCHES);
            (0..n)
                .map(|i| all[i * all.len() / n])
                .filter(|w| w.len() >= gemma::RATE as usize / 2)
                .map(|w| gemma::sound(GEMMA, cache, w).map(unit))
                .collect::<MlResult<Vec<_>>>()
                .and_then(|v| {
                    if v.is_empty() {
                        Err(MlError("the sound is too short to hear".into()))
                    } else {
                        Ok(v)
                    }
                })
        }
    }
}

fn soft(z: &[f64]) -> Vec<f64> {
    let top = z.iter().copied().fold(f64::MIN, f64::max);
    let e: Vec<f64> = z.iter().map(|x| (x - top).exp()).collect();
    let sum: f64 = e.iter().sum();
    e.iter().map(|x| x / sum).collect()
}

/// The answers as directions: each one's meaning, less what they all share.
fn directions(cache: &Path, q: &Question) -> MlResult<Vec<Vec<f32>>> {
    let texts: Vec<String> = match q.kind {
        laya::Kind::YesNo => vec![format!("It is not true that: {}", q.ask), q.ask.clone()],
        _ => q
            .answers
            .iter()
            .map(|a| {
                let d = described(a);
                if q.ask.is_empty() {
                    d
                } else {
                    format!("{} {d}", q.ask)
                }
            })
            .collect(),
    };
    Ok(apart(embed(cache, &texts)?))
}

fn apart(mut v: Vec<Vec<f32>>) -> Vec<Vec<f32>> {
    let n = v.len().max(1) as f32;
    let mut mean = vec![0f32; v.first().map_or(0, Vec::len)];
    for x in &v {
        mean.iter_mut().zip(x).for_each(|(m, x)| *m += x / n);
    }
    for x in &mut v {
        x.iter_mut().zip(&mean).for_each(|(x, m)| *x -= m);
    }
    v.into_iter().map(unit).collect()
}

/// How close the stretches come to each answer: the closest ones count for most, and the first a little more.
fn closeness(parts: &[Vec<f32>], directions: &[Vec<f32>]) -> Vec<f64> {
    let rest = (parts.len().max(2) - 1) as f64;
    directions
        .iter()
        .map(|d| {
            let each: Vec<f64> = parts.iter().map(|p| dot(p, d) / SHARP).collect();
            let top = each.iter().copied().fold(f64::MIN, f64::max);
            let sum: f64 = each
                .iter()
                .enumerate()
                .map(|(i, z)| (if i == 0 { 0.35 } else { 0.65 / rest }) * (z - top).exp())
                .sum();
            if parts.len() == 1 {
                top
            } else {
                top + sum.ln()
            }
        })
        .collect()
}

fn compare(cache: &Path, parts: &[Vec<f32>], q: &Question) -> MlResult<Decided> {
    let to = directions(cache, q)?;
    let mut p = soft(&closeness(parts, &to));
    if q.even {
        let nothing = embed(cache, &[" ".to_string()])?;
        level(&mut p, &soft(&closeness(&nothing, &to)));
    }
    Ok(Decided {
        p,
        by: "embeddinggemma-2",
    })
}

// ------------------------------------------------------------------------------------------------ from examples

/// A linear classifier over vectors, less the examples' mean.
#[derive(Debug, Clone, PartialEq)]
pub struct Lesson {
    mean: Vec<f32>,
    /// One row an answer.
    weights: Vec<Vec<f32>>,
    bias: Vec<f32>,
}

/// Whose vectors a [`Lesson`] is about, and how long they are.
const LESSONS: &str = "embeddinggemma-2";
const LESSON_WIDTH: usize = 768;

/// How far training goes, and how much it is held back (so a handful of examples isn't learnt by heart).
const ROUNDS: usize = 300;
const HOLD: f32 = 2e-3;
const PACE: f32 = 4.0;

impl Lesson {
    /// As JSON, to keep or to give away: it holds no example, only what tells the answers apart.
    pub fn json(&self, answers: &[Answer]) -> Value {
        let keys: Vec<&str> = answers.iter().map(|a| a.key.as_str()).collect();
        json!({"model": LESSONS, "answers": keys, "mean": self.mean, "weights": self.weights, "bias": self.bias})
    }

    /// Read back, with its answers' names.
    pub fn from_json(v: &Value) -> Result<(Lesson, Vec<String>), String> {
        if v["model"] != LESSONS {
            return Err(format!("what was taught isn't {LESSONS}'s"));
        }
        let row = |v: &Value| -> Vec<f32> {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_f64)
                .map(|x| x as f32)
                .collect()
        };
        let l = Lesson {
            mean: row(&v["mean"]),
            weights: v["weights"]
                .as_array()
                .into_iter()
                .flatten()
                .map(row)
                .collect(),
            bias: row(&v["bias"]),
        };
        let answers = texts_of(&v["answers"]);
        let whole = l.mean.len() == LESSON_WIDTH
            && l.weights.len() >= 2
            && l.weights.iter().all(|w| w.len() == LESSON_WIDTH)
            && [l.bias.len(), answers.len()] == [l.weights.len(); 2];
        if whole {
            Ok((l, answers))
        } else {
            Err("what was taught is damaged: export it again".into())
        }
    }

    /// Fitted to `x`, whose answers are `y` (0 to `k` - 1). Every answer counts the same, however many examples.
    pub fn fit(x: &[Vec<f32>], y: &[usize], k: usize) -> Lesson {
        let width = x.first().map_or(0, Vec::len);
        let mut mean = vec![0f32; width];
        for v in x {
            mean.iter_mut()
                .zip(v)
                .for_each(|(m, v)| *m += v / x.len() as f32);
        }
        let rows: Vec<Vec<f32>> = x.iter().map(|v| away(v, &mean)).collect();
        let mut of = vec![0f32; k];
        y.iter().for_each(|y| of[*y] += 1.0);
        let (mut weights, mut bias) = (vec![vec![0f32; width]; k], vec![0f32; k]);
        for _ in 0..ROUNDS {
            let mut dw = vec![vec![0f32; width]; k];
            let mut db = vec![0f32; k];
            for (row, y) in rows.iter().zip(y) {
                let p = soft(&said(&weights, &bias, row));
                let count = 1.0 / (of[*y] * k as f32);
                for j in 0..k {
                    let e = (p[j] as f32 - f32::from(u8::from(j == *y))) * count;
                    dw[j].iter_mut().zip(row).for_each(|(d, x)| *d += e * x);
                    db[j] += e;
                }
            }
            for j in 0..k {
                weights[j]
                    .iter_mut()
                    .zip(&dw[j])
                    .for_each(|(w, d)| *w -= PACE * (d + HOLD * *w));
                bias[j] -= PACE * db[j];
            }
        }
        Lesson {
            mean,
            weights,
            bias,
        }
    }

    /// The answer the parts of one thing give: the surest part's.
    fn of(&self, parts: &[Vec<f32>]) -> Vec<f64> {
        parts
            .iter()
            .map(|v| soft(&said(&self.weights, &self.bias, &away(v, &self.mean))))
            .max_by(|a, b| laya::sureness(a).total_cmp(&laya::sureness(b)))
            .unwrap_or_default()
    }
}

fn away(v: &[f32], mean: &[f32]) -> Vec<f32> {
    unit(v.iter().zip(mean).map(|(v, m)| v - m).collect())
}

fn said(weights: &[Vec<f32>], bias: &[f32], row: &[f32]) -> Vec<f64> {
    weights
        .iter()
        .zip(bias)
        .map(|(w, b)| dot(w, row) + f64::from(*b))
        .collect()
}

/// Whether the model that reads meaning has been fetched.
pub fn here(cache: &Path) -> bool {
    cache
        .join(format!("models--{}", GEMMA.replace('/', "--")))
        .is_dir()
}

/// The meaning of some short texts, as vectors of length one.
pub fn embedded(cache: &Path, texts: &[String]) -> MlResult<Vec<Vec<f32>>> {
    embed(cache, texts)
}

/// How likely each answer of a [`Lesson`] is for each of some short texts, read together.
pub fn by_lesson(cache: &Path, lesson: &Lesson, texts: &[String]) -> MlResult<Vec<Vec<f64>>> {
    let v = embed(cache, texts)?;
    Ok(v.into_iter().map(|v| lesson.of(&[v])).collect())
}

/// The question's classifier, fitted the first time it's asked.
pub fn lesson(cache: &Path, q: &Question) -> MlResult<Arc<Lesson>> {
    if let Some(l) = &q.lesson {
        return Ok(l.clone());
    }
    static L: OnceLock<Mutex<HashMap<String, Arc<Lesson>>>> = OnceLock::new();
    let kept = L.get_or_init(Mutex::default);
    let all: Vec<&Vec<String>> = q.answers.iter().map(|a| &a.examples).collect();
    let key = fusion_flow::memo::value_digest(&json!(all));
    let have = kept
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&key)
        .cloned();
    if let Some(l) = have {
        return Ok(l);
    }
    let (mut texts, mut y) = (Vec::new(), Vec::new());
    for (i, examples) in all.iter().enumerate() {
        for e in *examples {
            texts.push(e.trim().chars().take(STRETCH).collect::<String>());
            y.push(i);
        }
    }
    let l = Arc::new(Lesson::fit(&embed(cache, &texts)?, &y, q.answers.len()));
    let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    if kept.len() > 50 {
        kept.clear();
    }
    kept.insert(key, l.clone());
    Ok(l)
}

// ------------------------------------------------------------------------------------------------ questions written down

/// Answers written one a line, as `key` or `key: what it means`.
fn answers(lines: &str) -> Vec<Answer> {
    lines
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| {
            let (key, about) = l.split_once(':').unwrap_or((l, ""));
            Answer {
                key: key.trim().into(),
                about: about.trim().into(),
                examples: Vec::new(),
            }
        })
        .collect()
}

/// Examples written one a line, as `key: a text`, given to their answers (an answer not there yet is added).
fn teach(answers: &mut Vec<Answer>, lines: &str) -> Result<(), String> {
    for l in lines.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (key, text) = l
            .split_once(':')
            .map(|(k, t)| (k.trim(), t.trim()))
            .filter(|(k, t)| !k.is_empty() && !t.is_empty())
            .ok_or_else(|| {
                format!("\"{l}\" isn't an example: write the answer, a colon, then the text")
            })?;
        match answers.iter_mut().find(|a| a.key == key) {
            Some(a) => a.examples.push(text.into()),
            None => answers.push(Answer {
                key: key.into(),
                about: String::new(),
                examples: vec![text.into()],
            }),
        }
    }
    Ok(())
}

fn no_and_yes() -> Vec<Answer> {
    ["no", "yes"]
        .map(|k| Answer {
            key: k.into(),
            ..Default::default()
        })
        .into()
}

pub(crate) fn text_of(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.trim().to_string(),
        v => v.to_string(),
    }
}

fn texts_of(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(text_of)
        .filter(|t| !t.is_empty())
        .collect()
}

/// A question as MediaPipe's Decision Maker writes it.
pub fn question_of(name: &str, v: &Value) -> Result<Question, String> {
    let ask = ["instructions", "condition", "description"]
        .iter()
        .map(|k| text_of(&v[*k]))
        .find(|t| !t.is_empty())
        .unwrap_or_default();
    let mut q = Question {
        kind: laya::Kind::Choice,
        ask,
        answers: Vec::new(),
        even: v["normalize_prior"].as_bool().unwrap_or(false),
        threshold: v["threshold"].as_f64().unwrap_or(0.5),
        lesson: None,
    };
    match v["type"].as_str().unwrap_or("choice") {
        "choice" | "string" => {
            q.answers = match (&v["criteria"], &v["enum"]) {
                (Value::Object(m), _) => m
                    .iter()
                    .map(|(k, d)| Answer {
                        key: k.clone(),
                        about: text_of(d),
                        examples: Vec::new(),
                    })
                    .collect(),
                (Value::Array(_), _) => answers(&texts_of(&v["criteria"]).join("\n")),
                (_, e) => texts_of(e)
                    .into_iter()
                    .map(|key| Answer {
                        key,
                        ..Default::default()
                    })
                    .collect(),
            };
            for (key, texts) in v["examples"].as_object().into_iter().flatten() {
                let texts = texts_of(texts);
                match q.answers.iter_mut().find(|a| a.key == *key) {
                    Some(a) => a.examples = texts,
                    None => q.answers.push(Answer {
                        key: key.clone(),
                        about: String::new(),
                        examples: texts,
                    }),
                }
            }
        }
        "noul" | "boolean" | "yes_no" => {
            q.kind = laya::Kind::YesNo;
            q.answers = no_and_yes();
            q.answers[0].examples = texts_of(&v["negative_examples"]);
            q.answers[1].examples = texts_of(&v["positive_examples"]);
        }
        "score" | "integer" => {
            q.kind = laya::Kind::Score;
            let levels = if v["criteria"].is_array() {
                texts_of(&v["criteria"])
            } else {
                let (from, to) = (
                    v["minimum"].as_i64().unwrap_or(1),
                    v["maximum"].as_i64().unwrap_or(5),
                );
                (from..=to.min(from.saturating_add(50)))
                    .map(|n| n.to_string())
                    .collect()
            };
            q.answers = levels
                .into_iter()
                .map(|key| Answer {
                    key,
                    ..Default::default()
                })
                .collect();
        }
        other => {
            return Err(format!(
                "{name}: there's no question of the type {other}. Use choice, noul (yes or no) or score."
            ));
        }
    }
    if v["taught"].is_object() {
        let (l, keys) = Lesson::from_json(&v["taught"]).map_err(|e| format!("{name}: {e}"))?;
        if q.answers.is_empty() {
            q.answers = keys
                .iter()
                .map(|key| Answer {
                    key: key.clone(),
                    ..Default::default()
                })
                .collect();
        }
        // its answers are in the order they were taught in
        q.answers
            .sort_by_key(|a| keys.iter().position(|k| *k == a.key));
        if q.answers.iter().map(|a| &a.key).ne(&keys) {
            return Err(format!(
                "{name}: it was taught other answers ({})",
                keys.join(", ")
            ));
        }
        q.lesson = Some(Arc::new(l));
    }
    match q.wrong() {
        Some(w) => Err(format!("{name}: {w}")),
        None => Ok(q),
    }
}

pub(crate) fn round(x: f64) -> f64 {
    (x * 10_000.0).round() / 10_000.0
}

/// A decision as the API and the nodes give it.
pub fn view(q: &Question, d: &Decided) -> Value {
    let key = |i: usize| q.answers.get(i).map_or("", |a| a.key.as_str());
    let probabilities: Map<String, Value> = (0..d.p.len())
        .map(|i| (key(i).to_string(), json!(round(d.p[i]))))
        .collect();
    let mut out = json!({"probabilities": probabilities, "model": d.by});
    match q.kind {
        laya::Kind::YesNo => {
            let yes = d.p.get(1).copied().unwrap_or(0.0);
            out["type"] = json!("noul");
            out["value"] = json!(yes >= q.threshold);
            out["noul"] = json!(round(yes));
            out["confidence"] = json!(round(yes.max(1.0 - yes)));
        }
        kind => {
            out["choice"] = json!(key(d.best()));
            out["likely"] = json!(d.likely().into_iter().map(key).collect::<Vec<_>>());
            out["confidence"] = json!(round(laya::sureness(&d.p)));
            out["type"] = json!("choice");
            if kind == laya::Kind::Score {
                out["type"] = json!("score");
                out["score"] = json!(round(d.score()));
            }
        }
    }
    out
}

// ------------------------------------------------------------------------------------------------ the route

pub const ROUTE: &str = "POST /api/decide";

/// The route of this, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    (route == ROUTE).then(|| answer(api, req))
}

/// Where EmbeddingGemma 2 is kept.
pub fn cache_of(api: &Api) -> PathBuf {
    fusion_reads::api::home(api)
        .join("models")
        .join("fastembed")
}

/// The most questions of one request.
const MOST_ASKED: usize = 50;

/// What a request is about: its `image` or `sound` (a data URL, or plain base64; sound as WAV), or its `text`.
pub(crate) fn about_of(v: &Value) -> Result<Option<About>, String> {
    let image = text_of(&v["image"]);
    if !image.is_empty() {
        let bytes = crate::scenes::image_bytes(&image)?;
        let img = fusion_images::image::load_from_memory(&bytes)
            .map_err(|e| format!("the picture can't be read: {e}"))?;
        return Ok(Some(About::Picture(Box::new(img))));
    }
    let sound = text_of(&v["sound"]);
    if !sound.is_empty() {
        let bytes = crate::scenes::image_bytes(&sound)
            .map_err(|_| "sound: not base64 (send a WAV file)".to_string())?;
        return crate::gemma4::wav(&bytes)
            .map(|x| Some(About::Sound(x)))
            .map_err(|e| format!("the sound can't be read: {e}"));
    }
    Ok([&v["text"], &v["state"]]
        .into_iter()
        .map(text_of)
        .find(|t| !t.is_empty())
        .map(About::Text))
}

fn answer(api: &Arc<Api>, req: &Request) -> fusion_config::Result<Reply> {
    let bad = |m: String| PyError::new("ValueError", m);
    let body: Value = serde_json::from_str(&json_text(&Py::Dict(req.json()?))?)
        .map_err(|e| bad(format!("the request: {e}")))?;
    let asked = [&body["questions"], &body["schema"]["properties"]]
        .into_iter()
        .find_map(Value::as_object)
        .filter(|m| !m.is_empty())
        .ok_or_else(|| {
            bad("questions: what to decide, as {name: {type: \"choice\", criteria: {...}}}".into())
        })?;
    if asked.len() > MOST_ASKED {
        return Err(bad(format!("ask at most {MOST_ASKED} questions at once")));
    }
    let questions = asked
        .iter()
        .map(|(name, v)| question_of(name, v))
        .collect::<Result<Vec<_>, _>>()
        .map_err(bad)?;
    let about = about_of(&body).map_err(bad)?.ok_or_else(|| {
        bad("text: what the decision is about (or image or sound, as a data URL)".into())
    })?;
    let by = By::of(body["model"].as_str().unwrap_or_default());
    let cache = cache_of(api);
    let failed = |e: MlError| PyError::new("RuntimeError", e.0);
    let decided = decide(&cache, &about, &questions, by).map_err(failed)?;
    let answers: Map<String, Value> = asked
        .keys()
        .zip(questions.iter().zip(&decided))
        .map(|(name, (q, d))| (name.clone(), view(q, d)))
        .collect();
    let mut out = json!({"answers": answers});
    if body["export"] == true {
        let mut taught = Map::new();
        for (name, q) in asked.keys().zip(&questions).filter(|(_, q)| q.taught()) {
            let l = lesson(&cache, q).map_err(failed)?;
            taught.insert(name.clone(), l.json(&q.answers));
        }
        out["taught"] = Value::Object(taught);
    }
    Ok(Reply::ok(py_of_json(&out)))
}

// ------------------------------------------------------------------------------------------------ the nodes

const GROUP: &str = "decide";

pub fn steps() -> Vec<Arc<dyn Step>> {
    [laya::Kind::Choice, laya::Kind::YesNo, laya::Kind::Score]
        .into_iter()
        .map(|kind| {
            Arc::new(Decide {
                spec: spec(kind),
                kind,
            }) as Arc<dyn Step>
        })
        .collect()
}

/// `decide.choice`, `decide.yes_no` and `decide.score`.
pub struct Decide {
    spec: StepSpec,
    kind: laya::Kind,
}

const HOW: &str = "It runs on this computer and writes nothing, so the answer is always one you offered. Text is read \
                   by Laya (many languages; 678 MB, downloaded once), a long one in parts. Pictures and sounds are \
                   read by EmbeddingGemma 2.";

fn spec(kind: laya::Kind) -> StepSpec {
    let lines = |title: &str, about: &str| json!({"type": "string", "format": "textarea", "default": "", "title": title, "description": about});
    let model = json!({"type": "string", "enum": ["auto", "laya", "embeddinggemma", "gliner", "gemma4"], "default": "auto", "title": "Model",
        "x-names": {"auto": "The best one for what comes in", "laya": "Laya (text, many languages)",
                    "embeddinggemma": "EmbeddingGemma 2 (quicker, by meaning)",
                    "gliner": "GLiNER2.5-Decide (English text; 981 MB)",
                    "gemma4": "Gemma 4 (text, pictures and sounds; slower, 3.4 GB)"}});
    let even = json!({"type": "boolean", "default": false, "title": "Don't favour broad answers",
        "description": "Turn on when one answer is much broader than the others, such as \"other\""});
    let (id, title, doc) = match kind {
        laya::Kind::Choice => (
            "decide.choice",
            "Choose one",
            format!(
                "Picks which of your answers fits best, and says how likely each is: what an email is about, who \
                 should see it, what a photo is for. {HOW} With a few examples for every answer it learns yours \
                 instead: 4 to 8 each do better than a description. Send the choice to Switch to do something \
                 different for each."
            ),
        ),
        laya::Kind::YesNo => (
            "decide.yes_no",
            "Yes or no",
            format!(
                "Checks whether a statement is true of what comes in, such as \"The sender asks for a refund\", and \
                 passes the value on `then` when it is, else on `else`, as If / else does. {HOW} Say one thing, \
                 and say it as true: \"The user wants the newsletter\", not \"The user does not want to leave\"."
            ),
        ),
        laya::Kind::Score => (
            "decide.score",
            "Score",
            format!(
                "Places what comes in on a scale you describe, from the lowest level to the highest, such as how \
                 urgent a message is. The score lies between levels when the model is between them. {HOW}"
            ),
        ),
    };
    let s = StepSpec::new(id, 1, Class::Cpu)
        .title(title)
        .doc(&doc)
        .group(GROUP)
        .role(Role::Extract)
        .input(
            Port::new("text", PortType::Text)
                .optional()
                .doc("the text (nothing connected: the text found in the file)"),
        )
        .input(image_in().optional())
        .input(
            Port::new("audio", PortType::Pcm)
                .optional()
                .doc("16 kHz mono audio (from Decode)"),
        );
    let probabilities =
        Port::new("probabilities", PortType::Json).doc("how likely each answer is, adding up to 1");
    let confidence =
        Port::new("confidence", PortType::Json).doc("0: all answers look the same; 1: certain");
    let likely = Port::new("likely", PortType::Json)
        .doc("the likeliest answers, which together are 90% likely");
    match kind {
        laya::Kind::Choice => s
            .output(Port::new("choice", PortType::Text).doc("the answer that fits best"))
            .output(Port::new("tags", PortType::Tags).doc("the answer as a tag: [{label, confidence}]"))
            .output(confidence)
            .output(probabilities)
            .output(likely)
            .output(Port::new("facts", PortType::Facts).doc("the answer, for Set metadata"))
            .params(json!({"type": "object", "properties": {
                "ask": {"type": "string", "default": "", "title": "What to decide",
                        "description": "Such as: Which team should answer this?"},
                "answers": lines("Answers", "One a line, each with what it means: billing: invoices, payments, refunds"),
                "examples": lines("Examples", "One a line, as the answer, a colon and a text: billing: I was charged twice. Leave empty to go by the descriptions."),
                "even": even, "model": model
            }})),
        laya::Kind::YesNo => s
            .input(Port::new("value", PortType::Any).optional().doc("what to pass on (nothing connected: the file)"))
            .output(Port::new("then", PortType::Any).doc("the value, when the statement is true"))
            .output(Port::new("else", PortType::Any).doc("the value, when it isn't"))
            .output(Port::new("yes", PortType::Json).doc("true or false"))
            .output(Port::new("probability", PortType::Json).doc("how likely yes is, 0 to 1"))
            .output(Port::new("facts", PortType::Facts).doc("the answer, for Set metadata"))
            .params(json!({"type": "object", "properties": {
                "ask": {"type": "string", "default": "", "title": "The statement to check",
                        "description": "Such as: The sender asks for a refund."},
                "threshold": {"type": "number", "minimum": 0, "maximum": 1, "default": 0.5, "title": "Yes from",
                              "description": "How likely it must be to count as yes"},
                "yes_examples": lines("Examples of yes", "One a line. Leave both lists empty to go by the statement."),
                "no_examples": lines("Examples of no", "One a line"),
                "model": model
            }})),
        laya::Kind::Score => s
            .output(Port::new("score", PortType::Json).doc("the place on the scale: 0 is the first level"))
            .output(Port::new("level", PortType::Text).doc("the likeliest level"))
            .output(confidence)
            .output(probabilities)
            .output(likely)
            .output(Port::new("facts", PortType::Facts).doc("the score, for Set metadata"))
            .params(json!({"type": "object", "properties": {
                "ask": {"type": "string", "default": "", "title": "What to score",
                        "description": "Such as: How urgent is this message?"},
                "levels": lines("Levels", "One a line, from the lowest: can wait: no date is given"),
                "even": even, "model": model
            }})),
    }
}

impl Decide {
    fn question(&self, p: &Value) -> Result<Question, String> {
        let text = |k: &str| p[k].as_str().unwrap_or_default().trim().to_string();
        let mut q = Question {
            kind: self.kind,
            ask: text("ask"),
            answers: Vec::new(),
            even: p["even"].as_bool().unwrap_or(false),
            threshold: p["threshold"].as_f64().unwrap_or(0.5),
            lesson: None,
        };
        match self.kind {
            laya::Kind::Choice => {
                q.answers = answers(&text("answers"));
                teach(&mut q.answers, &text("examples"))?;
            }
            laya::Kind::Score => q.answers = answers(&text("levels")),
            laya::Kind::YesNo => {
                q.answers = no_and_yes();
                let list = |k: &str| {
                    text(k)
                        .lines()
                        .map(|l| l.trim().to_string())
                        .filter(|l| !l.is_empty())
                        .collect()
                };
                q.answers[0].examples = list("no_examples");
                q.answers[1].examples = list("yes_examples");
            }
        }
        match q.wrong() {
            Some(w) => Err(w),
            None => Ok(q),
        }
    }
}

/// What is kept with the file: the question and its answer, as a result to read and to search.
fn kept(q: &Question, d: &Decided, v: &Value) -> Value {
    let (label, sure) = match q.kind {
        laya::Kind::YesNo => {
            let yes = v["value"].as_bool().unwrap_or(false);
            let p = d.p.get(usize::from(yes)).copied().unwrap_or(0.0);
            (format!("{}: {}", q.ask, if yes { "yes" } else { "no" }), p)
        }
        _ => {
            let label = v["choice"].as_str().unwrap_or_default().to_string();
            (label, d.p.get(d.best()).copied().unwrap_or(0.0))
        }
    };
    json!({"ask": q.ask, "probabilities": v["probabilities"],
           "items": [{"label": label, "confidence": round(sure)}]})
}

fn given(inputs: &Values, port: &str) -> bool {
    inputs.get(port).is_some_and(|v| !v.is_null())
}

/// Whether the node goes by the file itself (its picture, or the text found in it): nothing was connected.
fn by_the_file(inputs: &Values) -> bool {
    !picture_made(inputs) && !["text", "audio"].iter().any(|p| given(inputs, p))
}

/// What a node is about: the text, picture or sound connected to it, or else the file itself.
pub(crate) async fn about(ctx: &StepCtx<'_>, inputs: &Inputs) -> Result<About, StepError> {
    let itself = by_the_file(inputs) && ctx.resource.kind == "image";
    Ok(if picture_made(inputs) || itself {
        let path = picture(ctx, inputs)?;
        About::Picture(Box::new(first_frame(ctx, path).await?))
    } else if given(inputs, "audio") {
        let pcm = crate::audio::read_pcm(ctx, inputs)?;
        blocking(ctx, move || {
            let (x, sr) = fusion_pipeline::work::read_mono(&pcm.file)
                .map_err(|e| StepError::permanent(format!("the audio: {}", e.message)))?;
            fusion_audio::resample::resample(&x, sr.max(1), gemma::RATE)
                .map(About::Sound)
                .map_err(|e| StepError::permanent(format!("resampling: {}", e.message)))
        })
        .await?
    } else {
        let text = the_text(ctx, inputs)?;
        if text.trim().is_empty() {
            return Err(StepError::permanent(
                "There is no text to read. Connect a text, a picture or a sound.",
            )
            .with_kind("no text"));
        }
        About::Text(text)
    })
}

/// What an answer depends on when nothing is connected: the text found in the file.
pub(crate) fn text_read(r: &ResourceView, inputs: &Values, env: &StepEnv) -> Option<Value> {
    if !by_the_file(inputs) {
        return None;
    }
    let found = llm::resource_text(app_of(env)?, r).ok()?;
    Some(json!({"text": fusion_flow::memo::sha256_hex(found.text().as_bytes())}))
}

#[async_trait::async_trait]
impl Step for Decide {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    fn memo_extra(
        &self,
        _params: &Value,
        resource: &ResourceView,
        inputs: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        text_read(resource, inputs, env)
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(llm::no_app)?;
        let q = self
            .question(ctx.params)
            .map_err(|m| StepError::permanent(m).with_kind("params"))?;
        let cache = cache_of(&app.api);
        let by = By::of(ctx.params["model"].as_str().unwrap_or_default());
        let about = about(&ctx, &inputs).await?;
        let (q, d) = blocking(&ctx, move || {
            let d = decide(&cache, &about, std::slice::from_ref(&q), by)
                .map_err(|e| StepError::transient(e.0).with_kind("model"))?
                .pop()
                .ok_or_else(|| StepError::transient("the model gave no answer"))?;
            Ok((q, d))
        })
        .await?;
        let v = view(&q, &d);
        let mut out = StepOutputs::default();
        // kept under the node's name, so a workflow can ask several things about one file
        out.derivatives.push(NewDerivative {
            kind: "decision".into(),
            key: ctx.node.to_string(),
            data: Some(kept(&q, &d, &v)),
            ..NewDerivative::default()
        });
        Ok(match self.kind {
            laya::Kind::Choice => out
                .value("choice", v["choice"].clone())
                .value(
                    "tags",
                    json!([{"label": v["choice"], "confidence": round(d.p[d.best()])}]),
                )
                .value("confidence", v["confidence"].clone())
                .value("probabilities", v["probabilities"].clone())
                .value("likely", v["likely"].clone())
                .value(
                    "facts",
                    json!({"choice": v["choice"], "confidence": v["confidence"]}),
                ),
            laya::Kind::YesNo => {
                let yes = v["value"].as_bool().unwrap_or(false);
                let value = crate::control::passed(&inputs);
                let (then, other) = if yes {
                    (value, Value::Null)
                } else {
                    (Value::Null, value)
                };
                out.value("then", then)
                    .value("else", other)
                    .value("yes", json!(yes))
                    .value("probability", v["noul"].clone())
                    .value("facts", json!({"yes": yes, "probability": v["noul"]}))
            }
            laya::Kind::Score => out
                .value("score", v["score"].clone())
                .value("level", v["choice"].clone())
                .value("confidence", v["confidence"].clone())
                .value("probabilities", v["probabilities"].clone())
                .value("likely", v["likely"].clone())
                .value("facts", json!({"score": v["score"], "level": v["choice"]})),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(answers: &[(&str, &str)]) -> Question {
        Question {
            kind: laya::Kind::Choice,
            ask: String::new(),
            answers: answers
                .iter()
                .map(|(k, a)| Answer {
                    key: (*k).into(),
                    about: (*a).into(),
                    examples: Vec::new(),
                })
                .collect(),
            even: false,
            threshold: 0.5,
            lesson: None,
        }
    }

    #[test]
    fn what_was_taught_travels() {
        let mut one = vec![0f32; LESSON_WIDTH];
        one[0] = 1.0;
        let mut two = vec![0f32; LESSON_WIDTH];
        two[1] = 1.0;
        let l = Lesson::fit(&[one.clone(), two], &[0, 1], 2);
        let q = choice(&[("billing", ""), ("jobs", "")]);
        let v: Value = serde_json::from_str(&l.json(&q.answers).to_string()).unwrap();
        let back = question_of("team", &json!({"type": "choice", "taught": v})).unwrap();
        assert_eq!(back.answers[1].key, "jobs");
        let same = back.lesson.as_ref().unwrap().of(std::slice::from_ref(&one));
        assert!((same[0] - l.of(&[one])[0]).abs() < 1e-6, "{same:?}");
        // the answers written another way round are the same ones; other answers aren't
        let turned = json!({"criteria": {"jobs": null, "billing": null}, "taught": v});
        assert_eq!(question_of("t", &turned).unwrap().answers[0].key, "billing");
        assert!(question_of("t", &json!({"enum": ["a", "b"], "taught": v})).is_err());
        assert!(question_of("t", &json!({"taught": {"model": "other"}})).is_err());
    }

    #[test]
    fn a_question_for_gemma() {
        let mut q = choice(&[("billing", "invoices"), ("jobs", "")]);
        q.answers[0].examples = vec!["Charged twice".into()];
        let (ask, o) = for_gemma4(&q);
        assert!(ask.contains("\"Charged twice\" is billing"), "{ask}");
        assert_eq!(o, ["billing: invoices", "jobs"]);
        assert_eq!(ends("abcdefghi", 6), "abcd\n[...]\nhi");
        assert_eq!(ends("abc", 6), "abc");
    }

    #[test]
    fn a_port_nothing_feeds_holds_the_file_itself() {
        // the engine hands an unconnected picture port the file, a document too: that isn't a picture to decide about
        let file = json!({"id": 3, "kind": "document"});
        let of = |v: Value| -> Values { serde_json::from_value(v).unwrap() };
        assert!(by_the_file(&of(json!({"image": file}))));
        assert!(!by_the_file(&of(json!({"image": file, "text": "Hello"}))));
        assert!(!by_the_file(&of(
            json!({"image": {"derivative": {"kind": "image", "key": "v"}}})
        )));
    }

    #[test]
    fn answers_and_examples_as_people_write_them() {
        let mut a = answers("billing: invoices, refunds: all\n\n other \n");
        assert_eq!(a[0].about, "invoices, refunds: all");
        assert_eq!((a[1].key.as_str(), a.len()), ("other", 2));
        assert_eq!(
            teach(&mut a, "other: Hello\nshipping: Where is it?\n"),
            Ok(())
        );
        assert_eq!((a[1].examples.len(), a[2].key.as_str()), (1, "shipping"));
        assert!(teach(&mut a, "no colon here").is_err());
        let mut q = choice(&[("a", ""), ("a", "")]);
        assert!(q.wrong().is_some_and(|w| w.contains("twice")));
        q.answers = a;
        // billing has none
        assert!(q.wrong().is_some_and(|w| w.contains("billing")));
    }

    #[test]
    fn questions_in_the_shapes_others_use() {
        let q = question_of(
            "intent",
            &json!({"type": "choice", "instructions": "Which?", "normalize_prior": true,
            "criteria": {"b": "second", "a": null}}),
        )
        .unwrap();
        assert_eq!((q.answers[0].key.as_str(), q.even), ("b", true));
        let q = question_of(
            "x",
            &json!({"type": "string", "enum": ["x", "y"], "description": "Which?"}),
        )
        .unwrap();
        assert_eq!((q.answers.len(), q.ask.as_str()), (2, "Which?"));
        let q = question_of(
            "x",
            &json!({"type": "noul", "condition": "It rains.", "threshold": 0.7}),
        )
        .unwrap();
        assert_eq!((q.kind, q.threshold), (laya::Kind::YesNo, 0.7));
        let q = question_of("x", &json!({"type": "integer", "minimum": 1, "maximum": 5})).unwrap();
        assert_eq!((q.kind, q.answers.len()), (laya::Kind::Score, 5));
        assert!(question_of("x", &json!({"type": "date"})).is_err());
        assert!(question_of("x", &json!({"type": "boolean"})).is_err());
    }

    #[test]
    fn a_decision_in_numbers() {
        let d = Decided {
            p: vec![0.05, 0.6, 0.35],
            by: "x",
        };
        assert_eq!((d.best(), d.likely()), (1, vec![1, 2]));
        assert!((d.score() - 1.3).abs() < 1e-9);
        let mut p = vec![0.5, 0.5];
        level(&mut p, &[0.8, 0.2]);
        assert!((p[1] - 0.8).abs() < 1e-9, "{p:?}");
        let v = view(&choice(&[("a", ""), ("b", ""), ("c", "")]), &d);
        assert_eq!(
            (&v["choice"], &v["likely"]),
            (&json!("b"), &json!(["b", "c"]))
        );
        // a yes from a low threshold is as sure as the yes is, not as the no
        let mut q = question_of(
            "x",
            &json!({"type": "noul", "condition": "It rains", "threshold": 0.3}),
        )
        .unwrap();
        let d = Decided {
            p: vec![0.6, 0.4],
            by: "x",
        };
        let said = |q: &Question| kept(q, &d, &view(q, &d))["items"][0].clone();
        assert_eq!(
            said(&q),
            json!({"label": "It rains: yes", "confidence": 0.4})
        );
        q.threshold = 0.5;
        assert_eq!(
            said(&q),
            json!({"label": "It rains: no", "confidence": 0.6})
        );
    }

    #[test]
    fn a_classifier_learns_a_few_examples() {
        // two answers a little apart along one direction, much alike otherwise
        let at = |x: f32, y: f32| unit(vec![1.0, 1.0, x, y]);
        let x = [
            at(0.3, 0.1),
            at(0.25, -0.1),
            at(-0.3, 0.05),
            at(-0.2, -0.1),
            at(-0.25, 0.1),
        ];
        let l = Lesson::fit(&x, &[0, 0, 1, 1, 1], 2);
        assert!(l.of(&[at(0.2, 0.3)])[0] > 0.8);
        assert!(l.of(&[at(-0.2, 0.3)])[1] > 0.8);
        // the surest part of a long text answers
        assert!(l.of(&[at(0.01, 0.0), at(-0.4, 0.0)])[1] > 0.8);
    }

    #[test]
    fn a_long_text_in_stretches() {
        assert_eq!(stretches("short"), ["short"]);
        let long = "word ".repeat(10_000);
        let s = stretches(&long);
        assert_eq!(s.len(), STRETCHES);
        assert!(
            s.iter()
                .all(|s| s.starts_with("word") && s.chars().count() <= STRETCH)
        );
    }

    /// With `FUSION_MEDIAPIPE_DIR` and `EMBEDDINGGEMMA_CACHE`: the models on a few everyday questions, Gemma 4 too
    /// with `GEMMA4_CACHE`.
    #[test]
    fn the_models_decide() {
        let (Some(dir), Some(cache)) = (
            std::env::var_os("FUSION_MEDIAPIPE_DIR"),
            std::env::var_os("EMBEDDINGGEMMA_CACHE"),
        ) else {
            return;
        };
        let pic = Path::new(&dir).join("pics/cats_and_dogs.jpg");
        fusion_ml::vision::set_models_dir(dir.into());
        let cache = PathBuf::from(cache);
        let route = choice(&[
            (
                "billing",
                "Disputed charges, refund requests, invoice errors or payment failures",
            ),
            (
                "bug",
                "App crash, freeze, login failure, sync error or broken screen",
            ),
            ("idea", "Suggestions for new features or improvements"),
        ]);
        let refund = question_of(
            "x",
            &json!({"type": "noul", "condition": "The customer asks for their money back."}),
        )
        .unwrap();
        let urgent = question_of("x", &json!({"type": "score", "instructions": "How urgent is this message?",
            "criteria": ["can wait: nothing depends on it", "soon: needs an answer this week", "now: something is broken or on fire"]})).unwrap();
        let mut taught = choice(&[]);
        teach(&mut taught.answers, "shipping: My package never arrived\nshipping: Tracking is stuck\nbilling: I was charged twice\n\
            billing: Update my credit card\naccount: I can't log in\naccount: Reset my password").unwrap();
        let all = [route, refund, urgent, taught];
        let texts = [
            (
                "I was billed two times this month, please give me the second payment back.",
                0,
                1,
                "billing",
            ),
            (
                "The app closes itself every time I open the map. Our whole crew is stuck in the field right now!",
                1,
                0,
                "",
            ),
            ("It would be lovely to have a dark theme one day.", 2, 0, ""),
            (
                "Where is my parcel? It was due on Monday.",
                9,
                0,
                "shipping",
            ),
        ];
        let (mut wrong, mut yes) = (Vec::new(), Vec::new());
        let g4 = std::env::var_os("GEMMA4_CACHE").map(PathBuf::from);
        let all_of_them = [By::Auto, By::Gemma, By::Gliner, By::Gemma4];
        for by in all_of_them {
            let cache = match (by, &g4) {
                (By::Gemma4, None) => continue,
                (By::Gemma4, Some(c)) => c,
                _ => &cache,
            };
            for (t, r, m, l) in &texts {
                let started = std::time::Instant::now();
                let d = decide(cache, &About::Text((*t).into()), &all, by).unwrap();
                println!("{by:?} {:?} {t}", started.elapsed());
                for (q, d) in all.iter().zip(&d) {
                    println!("   {}", view(q, d));
                }
                if *r < 9 && d[0].best() != *r {
                    wrong.push(format!("{by:?} route {t}"));
                }
                match by {
                    // closeness tells which text is the likeliest yes, but not where a yes begins
                    By::Gemma => yes.push(d[1].p[1]),
                    _ if d[1].best() != *m => wrong.push(format!("{by:?} refund {t}")),
                    _ => {}
                }
                if !l.is_empty() && all[3].answers[d[3].best()].key != *l {
                    wrong.push(format!("{by:?} taught {t}"));
                }
            }
        }
        if let Some(c) = g4 {
            let img = fusion_images::image::open(pic).unwrap();
            let about = About::Picture(Box::new(img));
            let q = [
                choice(&[("animals", ""), ("food", ""), ("a building", "")]),
                question_of(
                    "x",
                    &json!({"type": "noul", "condition": "There is a dog in the picture."}),
                )
                .unwrap(),
                question_of(
                    "x",
                    &json!({"type": "noul", "condition": "There is a car in the picture."}),
                )
                .unwrap(),
            ];
            let d = decide(&c, &about, &q, By::Gemma4).unwrap();
            println!("{d:?}");
            if [d[0].best(), d[1].best(), d[2].best()] != [0, 1, 0] {
                wrong.push(format!("the picture: {d:?}"));
            }
        }
        if yes[1..].iter().any(|p| *p >= yes[0]) {
            wrong.push(format!("Gemma refund: {yes:?}"));
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }
}
