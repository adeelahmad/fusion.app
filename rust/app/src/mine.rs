//! Your own AI models (`/api/mine…`, ADR-146): Fusion's own chat model taught what's in your files, on this computer.
//!
//! A model of yours is a folder, `<home>/tune/mine/<id>/`:
//! - `model.json`: its title, the files it learns from, where it is, and what came of it;
//! - `facts.json`: what it should know. Each fact is an answer and the ways someone might ask for it; one way is held
//!   aside and never trained on, so the score says what it learned rather than what it was shown;
//! - `adapter_model.safetensors` and `adapter_config.json`, once taught: the open PEFT layout, for other tools too.
//!
//! The AI chosen in Settings › AI writes the facts from the files, you check them, [`fusion_candle::teach`] teaches,
//! and [`crate::local_ai`] answers with it under the name `mine/<id>`. Each model is one endpoint in Ask.

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use fusion_candle::chat;
use fusion_candle::teach::{self, Example, Plan, STOPPED, Step};
use fusion_catalogue::Store;
use fusion_config::PyError;
use fusion_reads::api::{Api, Reply, Request, fail};
use fusion_reads::jobs::{Job, new_job};
use fusion_reads::llm::Client;
use fusion_reads::py::{dict, get_or_none, int, s};
use fusion_reads::{rag, rag_texts};
use pycompat::Py;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::dictionary::{answer, now};
use crate::local_ai;

pub const ROUTES: [&str; 11] = [
    "GET /api/mine",
    "POST /api/mine",
    "GET /api/mine/{id}",
    "PATCH /api/mine/{id}",
    "DELETE /api/mine/{id}",
    "POST /api/mine/{id}/facts",
    "PATCH /api/mine/{id}/facts/{n}",
    "POST /api/mine/{id}/teach",
    "POST /api/mine/{id}/stop",
    "POST /api/mine/{id}/ask",
    "GET /api/mine/{id}/file",
];

/// What a taught model's name starts with wherever a model is named.
pub const PREFIX: &str = "mine/";
/// The most files one model learns from, and passages read of them (evenly spread when there are more).
const MOST_FILES: usize = 200;
const MOST_PASSAGES: usize = 120;
/// About how long a passage is (characters), and one too short to say anything.
const PASSAGE: usize = 500;
const TOO_SHORT: usize = 60;
/// Other ways to ask each question, and how many ways a fact needs before one is held aside for the test, and one
/// more to tell which round was best.
const WAYS: usize = 5;
const TO_TEST: usize = 3;
const TO_CHECK: usize = 5;
/// The most held-aside questions asked before and after.
const MOST_TESTS: usize = 24;
/// The fewest facts worth teaching.
const FEWEST: usize = 3;
const REPLY: usize = 160;
const WAIT: Duration = Duration::from_secs(15 * 60);
/// What a training holds at its busiest, beyond the model's own file: one pass, and with more memory to spare the
/// learning layers' plain numbers too, which makes it a little faster.
const ROOM: u64 = 2 * 1024 * fusion_memory::MIB;
const PLENTY: u64 = 4 * 1024 * fusion_memory::MIB;
/// A computer with this much memory or more has plenty.
const LARGE: u64 = 15 * 1024 * fusion_memory::MIB;
/// How long teaching takes, in seconds, on a computer that does a billion multiplications a second (`teach::pace`):
/// one question gone over once, and one test question answered twice. Measured on four cores of a rented server.
const ONCE: f64 = 100.0;
const ANSWERED: f64 = 1000.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Made {
    id: String,
    title: String,
    at: i64,
    /// `writing`, `check`, `teaching`, `ready` or `failed`.
    state: String,
    /// What went wrong, or what was left out, in words.
    note: String,
    files: Vec<Source>,
    /// Who wrote the facts.
    writer: String,
    taught: Option<Taught>,
}

impl Default for Made {
    fn default() -> Self {
        Made {
            id: String::new(),
            title: String::new(),
            at: 0,
            state: "check".into(),
            note: String::new(),
            files: Vec::new(),
            writer: String::new(),
            taught: None,
        }
    }
}

/// A file it learns from: its ref (`m3`, `x8`) and title.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Source {
    r#ref: String,
    title: String,
}

/// What came of the training.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Taught {
    at: i64,
    /// How long it took, in seconds.
    seconds: u64,
    facts: usize,
    questions: usize,
    rounds: usize,
    base: String,
    /// The held-aside questions, answered before and after.
    tests: Vec<Tested>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Tested {
    question: String,
    wanted: String,
    before: String,
    after: String,
    knew: bool,
    knows: bool,
}

/// One thing it should know.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Fact {
    n: usize,
    answer: String,
    asks: Vec<String>,
    kept: bool,
    /// The file it's from (its ref; empty: you wrote it), and the words it was written from.
    from: String,
    passage: String,
}

impl Default for Fact {
    fn default() -> Self {
        Fact {
            n: 0,
            answer: String::new(),
            asks: Vec::new(),
            kept: true,
            from: String::new(),
            passage: String::new(),
        }
    }
}

impl Fact {
    /// Its questions to train on, the one that tells which round was best, and the one for the test.
    fn split(&self) -> (&[String], Option<&String>, Option<&String>) {
        let n = self.asks.len();
        let (check, test) = (usize::from(n >= TO_CHECK), usize::from(n >= TO_TEST));
        (
            &self.asks[..n - check - test],
            (check == 1).then(|| &self.asks[n - 2]),
            (test == 1).then(|| &self.asks[n - 1]),
        )
    }
}

// ---------------------------------------------------------------------------------------------- on disk

static HOME: OnceLock<PathBuf> = OnceLock::new();
static FILES: Mutex<()> = Mutex::new(());
/// The work going on now, by model.
static BUSY: LazyLock<Mutex<HashMap<String, Arc<Job>>>> = LazyLock::new(Mutex::default);

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn root(home: &Path) -> PathBuf {
    home.join("tune").join("mine")
}

/// A model's id is its folder's name, so it's only ever letters, digits and dashes.
fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn folder(home: &Path, id: &str) -> Result<PathBuf, String> {
    let dir = root(home).join(id);
    if id_ok(id) && dir.join("model.json").is_file() {
        Ok(dir)
    } else {
        Err("There's no such model. It may have been deleted.".into())
    }
}

fn read<T: serde::de::DeserializeOwned>(p: &Path) -> Result<T, String> {
    let b = fusion_crypt::door::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    serde_json::from_slice(&b).map_err(|e| format!("{}: {e}", p.display()))
}

fn write(p: &Path, v: &impl Serialize) -> Result<(), String> {
    let b = serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?;
    fusion_tune::adapter::write_atomic(p, &b).map_err(|e| e.message)
}

fn model(home: &Path, id: &str) -> Result<Made, String> {
    let mut m: Made = read(&folder(home, id)?.join("model.json"))?;
    // nothing is at work on it: Fusion closed part way
    if (m.state == "writing" || m.state == "teaching") && !busy(id) {
        let (state, note) = if m.taught.is_some() {
            (
                "ready",
                "Fusion closed before it was taught again. The model from before still works.",
            )
        } else {
            (
                "check",
                "Fusion closed before this was finished. What was written so far is here.",
            )
        };
        (m.state, m.note) = (state.into(), note.into());
    }
    Ok(m)
}

fn facts(home: &Path, id: &str) -> Result<Vec<Fact>, String> {
    let p = folder(home, id)?.join("facts.json");
    if p.is_file() {
        read(&p)
    } else {
        Ok(Vec::new())
    }
}

/// A change to a model's description, read and written while nothing else does.
fn change(home: &Path, id: &str, f: impl FnOnce(&mut Made)) -> Result<Made, String> {
    let _one = held(&FILES);
    let mut m = model(home, id)?;
    f(&mut m);
    write(&folder(home, id)?.join("model.json"), &m)?;
    Ok(m)
}

fn change_facts<T>(
    home: &Path,
    id: &str,
    f: impl FnOnce(&mut Vec<Fact>) -> Result<T, String>,
) -> Result<T, String> {
    let _one = held(&FILES);
    let mut all = facts(home, id)?;
    let out = f(&mut all)?;
    write(&folder(home, id)?.join("facts.json"), &all)?;
    Ok(out)
}

fn busy(id: &str) -> bool {
    held(&BUSY).contains_key(id)
}

fn all(home: &Path) -> Vec<Made> {
    let mut out: Vec<Made> = std::fs::read_dir(root(home))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| model(home, &e.file_name().to_string_lossy()).ok())
        .collect();
    out.sort_by_key(|m| std::cmp::Reverse(m.at));
    out
}

// ---------------------------------------------------------------------------------------------- for the rest of Fusion

/// Fusion's own models beside the small one that's always there: those you taught, and the larger one on a computer
/// with room for it. Each an endpoint's id, its title and the model's name.
pub fn own_models() -> Vec<(String, String, String)> {
    ready()
        .into_iter()
        .map(|(name, title)| (name.replace('/', "-"), title, name))
        .chain(crate::ask_model::larger())
        .collect()
}

pub fn start(home: PathBuf) {
    let _ = HOME.set(home);
    fusion_ask::service::set_own_models(own_models);
    fusion_reads::llm::set_own_named(|id| {
        own_models()
            .into_iter()
            .find(|(i, _, _)| i == id)
            .map(|(_, _, name)| name)
    });
    fusion_ask::service::set_own_notes(notes);
}

/// What a model learned from that a question is about, best first, for Ask: the file, its title, the passage.
fn notes(name: &str, question: &str) -> Vec<(String, String, String)> {
    let known = name
        .strip_prefix(PREFIX)
        .zip(HOME.get())
        .and_then(|(id, home)| Some((model(home, id).ok()?, facts(home, id).ok()?)));
    known.map_or_else(Vec::new, |(m, all)| closest(&m.files, &all, question))
}

fn closest(files: &[Source], all: &[Fact], question: &str) -> Vec<(String, String, String)> {
    const MOST: usize = 3;
    let asked = main_words(question);
    let kept: Vec<(&Fact, HashSet<String>)> = all
        .iter()
        .filter(|f| f.kept)
        .map(|f| {
            let t = format!("{} {} {}", f.asks.join(" "), f.answer, f.passage);
            (f, main_words(&t))
        })
        .collect();
    // a word few facts have says more about which one is meant
    let worth: HashMap<&String, f64> = asked
        .iter()
        .map(|w| {
            let n = kept.iter().filter(|(_, has)| has.contains(w)).count();
            (w, (1.0 + kept.len() as f64 / (1.0 + n as f64)).ln())
        })
        .collect();
    let mut scored: Vec<(f64, &Fact)> = kept
        .iter()
        .filter(|(_, has)| {
            let same = asked.intersection(has).count();
            same > 0 && same * 3 >= asked.len()
        })
        .map(|(f, has)| (asked.intersection(has).map(|w| worth[w]).sum(), *f))
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out: Vec<(String, String, String)> = Vec::new();
    for (_, f) in scored {
        let title = files
            .iter()
            .find(|s| s.r#ref == f.from)
            .map_or("", |s| s.title.as_str());
        let text = match (f.passage.is_empty(), f.asks.first()) {
            (false, _) => f.passage.clone(),
            (true, Some(q)) => format!("{q} {}", f.answer),
            (true, None) => f.answer.clone(),
        };
        if out.iter().all(|(_, _, t)| *t != text) {
            // (Ask says #3 for a recording)
            let file = match f.from.strip_prefix('m') {
                Some(n) => format!("#{n}"),
                None => f.from.clone(),
            };
            out.push((file, title.to_string(), text));
        }
        if out.len() == MOST {
            break;
        }
    }
    out
}

/// The models that can answer: `(mine/<id>, title)`.
pub fn ready() -> Vec<(String, String)> {
    let Some(home) = HOME.get() else {
        return Vec::new();
    };
    all(home)
        .into_iter()
        .filter(|m| m.taught.is_some())
        .map(|m| (format!("{PREFIX}{}", m.id), m.title))
        .collect()
}

/// Where a model's weights are, by the name it's asked for under. None: not a name of ours.
pub fn weights(name: &str) -> Option<Result<PathBuf, String>> {
    let id = name.strip_prefix(PREFIX)?;
    let home = HOME.get()?;
    Some(folder(home, id).and_then(|d| {
        if d.join("adapter_model.safetensors").is_file() {
            Ok(d)
        } else {
            Err(format!(
                "The model {name} hasn't been taught yet. Open Your models to teach it."
            ))
        }
    }))
}

// ---------------------------------------------------------------------------------------------- writing facts

const WRITER: &str = "You turn a person's own files into questions and answers, so a model can learn what they know. \
                      You only use what the text says.";

/// A few lines at a time: a small model reading more leaves things out, and mixes one story into another.
fn ask_for_facts(title: &str, passage: &str) -> String {
    format!(
        "This is from \"{title}\":\n\n{passage}\n\nWrite up to 4 questions about the facts in this text that matter \
         most, each with its answer. Each fact once.\n- Each question must make sense to someone who hasn't seen the text: name the \
         person, place or thing it is about, not \"she\", \"he\" or \"it\". Never say \"the text\" or \"the passage\".\n- Each answer is one or two \
         full sentences, and says only what the text says, with its names, numbers and dates. When a person said, did or \
         remembers something, say who.\nReply with a JSON list \
         only: [{{\"question\": \"...\", \"answer\": \"...\"}}]"
    )
}

fn ask_other_ways(question: &str, answer: &str, passage: &str) -> String {
    let about = if passage.is_empty() {
        String::new()
    } else {
        format!("What it is about:\n{passage}\n\n")
    };
    format!(
        "{about}A question and its answer:\nQuestion: {question}\nAnswer: {answer}\n\nWrite {WAYS} other ways a person might \
         ask for the same thing: some short, some casual, some with different words. Keep the names. That answer must fit every one of them. Write one \
         question a line and nothing else."
    )
}

fn plain(t: &str) -> String {
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The questions in a reply of one a line, without the numbers and bullets models put before them.
fn lines_of(reply: &str, not: &[String]) -> Vec<String> {
    let mut seen: HashSet<String> = not.iter().map(|q| key(q)).collect();
    reply
        .lines()
        .map(|l| {
            let l = l.trim().trim_start_matches(['-', '*', '•', ' ']);
            let digits = l.chars().take_while(char::is_ascii_digit).count();
            let l = match l[digits..].strip_prefix(['.', ')', ':']) {
                Some(rest) if digits > 0 => rest,
                _ => l,
            };
            let l = l.trim().trim_start_matches("Question:");
            plain(l.trim().trim_matches(['"', '“', '”']))
        })
        .filter(|l| l.chars().count() >= 8 && l.chars().count() <= 300 && !l.ends_with(':'))
        .filter(|l| seen.insert(key(l)))
        .take(WAYS)
        .collect()
}

/// A question's words alone, to tell two that are the same.
fn key(q: &str) -> String {
    fusion_steps::evals::words(q).join(" ")
}

fn numbers(t: &str) -> HashSet<String> {
    t.split(|c: char| !c.is_ascii_digit())
        .filter(|n| !n.is_empty())
        .map(|n| n.trim_start_matches('0').to_string())
        .collect()
}

/// Whether an answer keeps to its passage: every number in it is there, and most of its longer words are in one place
/// (two sentences side by side). An answer pieced together from all over is how a small model gets a story wrong.
fn grounded(answer: &str, title: &str, passage: &str) -> bool {
    let words = |t: &str| -> HashSet<String> {
        fusion_steps::evals::words(t)
            .into_iter()
            .filter(|w| w.chars().count() > 3)
            // (a word and its plural are one)
            .map(|w| w.chars().take(6).collect())
            .collect()
    };
    let told = numbers(&format!("{title} {passage}"));
    let a = words(answer);
    let named = words(title);
    let sentences: Vec<HashSet<String>> = passage
        .split_inclusive(['.', '!', '?', '\n', '۔', '。'])
        .map(words)
        .filter(|w| !w.is_empty())
        .collect();
    let most = (0..sentences.len())
        .map(|i| {
            let next = sentences.get(i + 1);
            a.iter()
                .filter(|w| {
                    named.contains(*w)
                        || sentences[i].contains(*w)
                        || next.is_some_and(|n| n.contains(*w))
                })
                .count()
        })
        .max()
        .unwrap_or(0);
    numbers(answer).is_subset(&told) && most * 3 >= a.len() * 2
}

/// Whether another way of asking still asks for the same fact. Small models drift into telling, lose who it's about, or
/// go on to the next thing in the passage.
fn still_asks(other: &str, question: &str, answer: &str) -> bool {
    let mark = ['?', '؟', '？'];
    let about = main_words(&format!("{question} {answer}"));
    (!question.ends_with(mark) || other.ends_with(mark))
        && !nameless(other)
        && (about.is_empty() || !main_words(other).is_disjoint(&about))
}

/// The words that say what a text is about, by their beginnings (a word and its plural are one).
fn main_words(t: &str) -> HashSet<String> {
    fusion_steps::evals::words(t)
        .into_iter()
        .filter(|w| w.chars().count() > 2 && !fusion_reads::words::STOPWORDS.contains(w.as_str()))
        .map(|w| w.chars().take(6).collect())
        .collect()
}

/// Whether a question is about a “she” or “they” it never names (names are the words with a capital, after the first).
fn nameless(q: &str) -> bool {
    let words: Vec<&str> = q
        .split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’')
        .filter(|w| !w.is_empty())
        .collect();
    let someone = |w: &&str| {
        matches!(
            w.to_lowercase().as_str(),
            "she" | "he" | "they" | "her" | "his" | "him" | "their" | "them"
        )
    };
    words.iter().any(someone)
        && !words
            .iter()
            .skip(1)
            .any(|w| !w.starts_with("I'") && *w != "I" && w.starts_with(char::is_uppercase))
}

/// Whether a question needs the text in hand to make sense.
fn leans_on_text(q: &str) -> bool {
    let q = q.to_lowercase();
    [
        "the text",
        "the passage",
        "this text",
        "this passage",
        "the document",
        "the speaker",
        "the author",
    ]
    .iter()
    .any(|w| q.contains(w))
}

/// Whether an answer says what was wanted: every number, every name the question didn't say, and at least half of the
/// words.
fn says(question: &str, answer: &str, wanted: &str) -> bool {
    let (asked, said) = (question.to_lowercase(), answer.to_lowercase());
    numbers(wanted).is_subset(&numbers(answer))
        && names(wanted)
            .iter()
            .all(|n| asked.contains(n) || said.contains(n))
        && fusion_steps::evals::f1(answer, wanted) >= 0.5
}

/// The words with a capital in an answer, in small letters: who and where. Its first word only when that's a name too
/// (it isn't one of the words sentences start with).
fn names(t: &str) -> Vec<String> {
    const STARTS: [&str; 24] = [
        "the", "a", "an", "she", "he", "they", "it", "her", "his", "their", "its", "in", "on",
        "at", "for", "to", "when", "after", "before", "every", "there", "this", "that", "i",
    ];
    t.split(['.', '!', '?'])
        .flat_map(|s| {
            s.split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
                .enumerate()
        })
        .filter(|(_, w)| w.starts_with(char::is_uppercase))
        .map(|(i, w)| (i, w.to_lowercase()))
        .filter(|(i, w)| *i > 0 || !STARTS.contains(&w.as_str()))
        .map(|(_, w)| w)
        .filter(|w| w.chars().count() > 1)
        .collect()
}

/// A file's title, and its text in passages: a recording's with who says each line.
fn passages(st: &Store, r: &str) -> Result<Vec<String>, String> {
    let t = fusion_facts::make::target(st, r).map_err(|e| e.message)?;
    let mut out: Vec<String> = Vec::new();
    if let Some(media) = t.media_id {
        let (mut cur, mut last) = (String::new(), String::new());
        for l in rag::lines(st, media).map_err(|e| e.message)? {
            let l = Py::Dict(l);
            let said = |k: &str| plain(get_or_none(&l, k).str_value().unwrap_or_default());
            let words = Some(said("translation"))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| said("text"));
            if words.is_empty() {
                continue;
            }
            let who = said("speaker");
            if cur.chars().count() >= PASSAGE {
                out.push(std::mem::take(&mut cur));
                last.clear();
            }
            if who != last || cur.is_empty() {
                if !cur.is_empty() {
                    cur.push('\n');
                }
                if !who.is_empty() {
                    cur.push_str(&format!("{who}: "));
                }
                last = who;
            } else {
                cur.push(' ');
            }
            cur.push_str(&words);
        }
        out.push(cur);
    }
    if out.iter().all(|p| p.is_empty()) {
        out = rag_texts::passages(
            &rag_texts::rows(st, t.resource_id).map_err(|e| e.message)?,
            PASSAGE,
        )
        .into_iter()
        .map(|p| p.text)
        .collect();
    }
    out.retain(|p| p.chars().count() >= TOO_SHORT);
    Ok(out)
}

/// `n` of `all`, evenly spread.
fn spread<T>(all: Vec<T>, n: usize) -> Vec<T> {
    let of = all.len();
    if of <= n {
        return all;
    }
    all.into_iter()
        .enumerate()
        .filter(|(i, _)| (i + 1) * n / of > i * n / of)
        .map(|(_, x)| x)
        .collect()
}

fn progress(job: &Job, done: usize, total: usize, text: &str) {
    job.add(dict([
        ("type", s("progress")),
        ("done", int(done as i64)),
        ("total", int(total as i64)),
        ("text", s(text)),
    ]));
}

struct Writer(Option<Client>);

impl Writer {
    /// Until an AI is set up there, Fusion's own model writes: nobody needs a key, or a setting, to start.
    fn new(api: &Arc<Api>) -> Result<Writer, String> {
        let cfg = api.cfg().map_err(|e| e.message)?;
        let c = Client::from_settings(&cfg).map_err(|e| e.message)?;
        Ok(Writer(c.problem().is_empty().then_some(c)))
    }

    fn name(&self) -> String {
        match &self.0 {
            Some(c) if c.model != chat::MODEL => c.model.clone(),
            _ => "Fusion's own model".into(),
        }
    }

    fn write(&mut self, prompt: String, most: i64) -> Result<String, String> {
        let Some(c) = &mut self.0 else {
            return local_ai::reply_as(
                "",
                &[
                    json!({"role": "system", "content": WRITER}),
                    json!({"role": "user", "content": prompt}),
                ],
                usize::try_from(most).unwrap_or(REPLY),
                WAIT,
            );
        };
        let m = |role: &str, text: String| dict([("role", s(role)), ("content", s(text))]);
        c.chat(
            &[m("system", WRITER.into()), m("user", prompt)],
            None,
            None,
            Some(most),
            Some(0.3),
            "your model",
        )
        .map(|r| r.content)
        .map_err(|e| e.message)
    }

    /// A fact's question, asked other ways too.
    fn other_ways(
        &mut self,
        question: &str,
        answer: &str,
        passage: &str,
    ) -> Result<Vec<String>, String> {
        let first = vec![question.to_string()];
        let mut more = lines_of(
            &self.write(ask_other_ways(question, answer, passage), 220)?,
            &first,
        );
        more.retain(|q| still_asks(q, question, answer));
        Ok(first.into_iter().chain(more).collect())
    }
}

/// Other ways to ask Fusion for the same thing, by the AI in Settings › AI when `may` (its provider and address) says
/// so, else by Fusion's own model.
pub fn ways_to_ask(
    api: &Arc<Api>,
    request: &str,
    may: fn(&str, &str) -> bool,
) -> Result<Vec<String>, String> {
    let mut w = Writer::new(api)?;
    w.0 = w.0.filter(|c| may(&c.provider, &c.base_url));
    let prompt = format!(
        "A person asked their computer: {request}\n\nWrite {WAYS} other ways to ask for exactly the same thing: some \
         short, some casual, some with different words. Keep every name, number, date and title just as it is, and \
         add nothing. Write one a line and nothing else."
    );
    Ok(lines_of(&w.write(prompt, 260)?, &[request.to_string()]))
}

/// Reads the files and writes what's to be known from them, each fact kept as it comes.
fn write_facts(api: &Arc<Api>, home: &Path, id: &str, job: &Job) -> Result<(), String> {
    let st = api.store().map_err(|e| e.message)?;
    let m = model(home, id)?;
    let mut reads: Vec<(Source, String)> = Vec::new();
    let mut silent = Vec::new();
    for f in &m.files {
        let got = passages(&st, &f.r#ref)?;
        if got.is_empty() {
            silent.push(f.title.clone());
        }
        reads.extend(got.into_iter().map(|p| (f.clone(), p)));
    }
    if reads.is_empty() {
        return Err("There are no words in these files yet. Recordings need a transcript, and pictures and scans need \
                    their text read first."
            .into());
    }
    let found = reads.len();
    let reads = spread(reads, MOST_PASSAGES);
    let mut w = Writer::new(api)?;
    let total = reads.len();
    let mut seen: HashSet<String> = HashSet::new();
    let mut problem = None;
    let mut misses = 0;
    for (i, (f, passage)) in reads.iter().enumerate() {
        progress(
            job,
            i,
            total,
            &format!("Writing questions: passage {} of {total}", i + 1),
        );
        if !job.go_on() {
            return Err(STOPPED.into());
        }
        let reply = match w.write(ask_for_facts(&f.title, passage), 700) {
            Ok(r) => r,
            Err(e) => {
                // one passage failing isn't the end; the AI being away is
                misses += 1;
                problem = Some(e);
                if misses >= 3 {
                    break;
                }
                continue;
            }
        };
        misses = 0;
        for (q, a) in fusion_tune::topicdata::parse_pairs(&reply)
            .into_iter()
            .take(4)
        {
            let (q, a) = (plain(&q), plain(&a));
            if leans_on_text(&q)
                || nameless(&q)
                || !grounded(&a, &f.title, passage)
                || !seen.insert(key(&q))
            {
                continue;
            }
            if !job.go_on() {
                return Err(STOPPED.into());
            }
            let asks = w.other_ways(&q, &a, passage).unwrap_or_else(|_| vec![q]);
            change_facts(home, id, |all| {
                all.push(Fact {
                    n: next(all),
                    answer: a,
                    asks,
                    from: f.r#ref.clone(),
                    passage: passage.clone(),
                    ..Fact::default()
                });
                Ok(())
            })?;
        }
    }
    let made = facts(home, id)?.len();
    if made == 0 {
        return Err(problem.unwrap_or_else(|| {
            format!("{} found no facts it could turn into questions here. Try files that say more, or a stronger AI in \
                     Settings › AI.", w.name())
        }));
    }
    let mut note = Vec::new();
    if let Some(p) = problem {
        note.push(format!("Some passages were skipped: {p}"));
    }
    if found > total {
        note.push(format!(
            "{total} of {found} passages were read, evenly spread."
        ));
    }
    if !silent.is_empty() {
        note.push(format!("No words found in {}.", silent.join(", ")));
    }
    change(home, id, |m| {
        (m.state, m.note, m.writer) = ("check".into(), note.join(" "), w.name());
    })?;
    Ok(())
}

fn next(all: &[Fact]) -> usize {
    all.iter().map(|f| f.n).max().unwrap_or(0) + 1
}

// ---------------------------------------------------------------------------------------------- teaching

fn example(question: &str, answer: &str) -> Option<Example> {
    Example::of(&[
        json!({"role": "user", "content": question}),
        json!({"role": "assistant", "content": answer}),
    ])
}

/// About how long teaching these takes here, in seconds: from the last time one was taught on this computer, or
/// before that from how fast it multiplies.
fn about(home: &Path, facts: &[Fact]) -> Option<u64> {
    static PACE: LazyLock<Option<f64>> = LazyLock::new(|| {
        teach::pace(&fusion_candle::pick_device("auto", true))
            .ok()
            .filter(|p| *p > 0.0)
    });
    // facts written by hand get their other ways to ask on the way
    let all: Vec<usize> = facts
        .iter()
        .filter(|f| f.kept)
        .map(|f| {
            if f.asks.len() < TO_TEST {
                WAYS + 1
            } else {
                f.asks.len()
            }
        })
        .collect();
    let questions: usize = all
        .iter()
        .map(|n| n - 1 - usize::from(*n >= TO_CHECK))
        .sum();
    let last = all_taught(home)
        .into_iter()
        .filter(|t| t.questions > 0 && t.seconds > 0)
        .max_by_key(|t| t.at);
    let work = |questions: usize, tests: usize| {
        (questions * Plan::of(questions).rounds) as f64 * ONCE
            + tests.min(MOST_TESTS) as f64 * ANSWERED
    };
    let here = work(questions, all.len());
    let seconds = match last {
        Some(t) => here * t.seconds as f64 / work(t.questions, t.tests.len()).max(1.0),
        None => here / (*PACE)?,
    };
    Some(seconds.ceil() as u64)
}

fn all_taught(home: &Path) -> Vec<Taught> {
    all(home).into_iter().filter_map(|m| m.taught).collect()
}

fn teach_it(api: &Arc<Api>, home: &Path, id: &str, job: &Job) -> Result<(), String> {
    let dir = folder(home, id)?;
    let began = std::time::Instant::now();
    let mut known: Vec<Fact> = facts(home, id)?.into_iter().filter(|f| f.kept).collect();
    // facts you wrote yourself have one question: the rest are written now
    let thin: Vec<usize> = (0..known.len())
        .filter(|i| known[*i].asks.len() < TO_TEST)
        .collect();
    if !thin.is_empty()
        && let Ok(mut w) = Writer::new(api)
    {
        for (k, i) in thin.iter().enumerate() {
            progress(
                job,
                k,
                thin.len(),
                "Writing other ways to ask your questions",
            );
            if !job.go_on() {
                return Err(STOPPED.into());
            }
            let f = &mut known[*i];
            let Some(q) = f.asks.first().cloned() else {
                continue;
            };
            let Ok(asks) = w.other_ways(&q, &f.answer, &f.passage) else {
                break;
            };
            f.asks = asks.clone();
            change_facts(home, id, |all| {
                if let Some(x) = all.iter_mut().find(|x| x.n == f.n) {
                    x.asks = asks;
                }
                Ok(())
            })?;
        }
    }
    let (mut examples, mut check, mut tests) = (Vec::new(), Vec::new(), Vec::new());
    for f in &known {
        let (train, best, test) = f.split();
        examples.extend(train.iter().filter_map(|q| example(q, &f.answer)));
        check.extend(best.and_then(|q| example(q, &f.answer)));
        tests.extend(test.map(|q| (q.clone(), f.answer.clone())));
    }
    let tests = spread(tests, MOST_TESTS);

    progress(job, 0, 1, "Getting the model ready");
    let (weights, tokenizer) = local_ai::files()?;
    let light = fusion_memory::total_memory() < LARGE;
    let room = fusion_memory::model_size(&weights, 0) + if light { ROOM } else { PLENTY };
    let plan = Plan {
        light,
        ..Plan::of(examples.len())
    };
    let of = tests.len() * 2;
    let mut step = |st: Step| {
        match st {
            Step::Reading(i, n) => progress(job, i, n, "Reading the questions"),
            Step::Learning { done, of, .. } => progress(job, done, of, "Learning"),
            Step::Checked { .. } => {}
        }
        !job.is_cancelled() && fusion_reads::rest::state().is_none()
    };
    let mut place = None;
    let mut run = |device: &fusion_candle::Device| {
        teach::teach_from(
            &mut place, &weights, &tokenizer, device, &examples, &check, &plan, &mut step,
        )
    };
    let mut on_cpu = false;
    let made = loop {
        if !job.go_on() {
            return Err(STOPPED.into());
        }
        local_ai::unload();
        let _room =
            fusion_memory::admit("Teaching your model", room, WAIT).map_err(|e| e.to_string())?;
        let device = if on_cpu {
            fusion_candle::Device::Cpu
        } else {
            fusion_candle::pick_device("auto", true)
        };
        match run(&device) {
            Ok(made) => break made,
            // paused: the model was let go, and it carries on from the same place after Resume
            Err(e) if e.0 == STOPPED && !job.is_cancelled() => {}
            // the graphics chip ran out of room, or can't do a step: the processor can
            Err(e) if e.0 != STOPPED && !device.is_cpu() => {
                eprintln!(
                    "fusion: teaching on the graphics chip failed ({}), so the processor takes over",
                    e.0
                );
                on_cpu = true;
            }
            Err(e) => return Err(e.0),
        }
    };

    // before and after, on questions it never saw
    let mut done = Vec::new();
    let ask = |name: &str, q: &str| {
        local_ai::reply_as(name, &[json!({"role": "user", "content": q})], REPLY, WAIT)
    };
    for (i, (q, wanted)) in tests.iter().enumerate() {
        progress(job, i, of, "Asking it questions it hasn't seen");
        if !job.go_on() {
            return Err(STOPPED.into());
        }
        let before = ask("", q)?;
        done.push(Tested {
            question: q.clone(),
            wanted: wanted.clone(),
            knew: says(q, &before, wanted),
            before,
            ..Tested::default()
        });
    }
    made.lora.save(&dir).map_err(|e| e.0)?;
    local_ai::changed(&format!("{PREFIX}{id}"));
    for (i, t) in done.iter_mut().enumerate() {
        progress(
            job,
            tests.len() + i,
            of,
            "Asking it questions it hasn't seen",
        );
        t.after = ask(&format!("{PREFIX}{id}"), &t.question)?;
        t.knows = says(&t.question, &t.after, &t.wanted);
    }
    change(home, id, |m| {
        m.taught = Some(Taught {
            at: now(),
            seconds: began.elapsed().as_secs(),
            facts: known.len(),
            questions: made.used,
            rounds: made.round,
            base: chat::MODEL.into(),
            tests: done,
        });
        (m.state, m.note) = ("ready".into(), String::new());
    })?;
    Ok(())
}

/// Work on a model, in the Jobs list, with what came of it written down when it ends.
fn work_on(
    api: &Arc<Api>,
    home: &Path,
    id: &str,
    title: String,
    state: &str,
    f: fn(&Arc<Api>, &Path, &str, &Job) -> Result<(), String>,
) -> Result<(), String> {
    let one_at_a_time = |at_work: &HashMap<String, Arc<Job>>| match at_work.values().next() {
        Some(other) => Err(format!(
            "Fusion is still at work on one of your models ({}). Wait for it, or stop it.",
            other.title
        )),
        None => Ok(()),
    };
    one_at_a_time(&held(&BUSY))?;
    change(home, id, |m| {
        (m.state, m.note) = (state.into(), String::new())
    })?;
    let mut at_work = held(&BUSY);
    one_at_a_time(&at_work)?;
    let (a, h, i) = (api.clone(), home.to_path_buf(), id.to_string());
    let job = new_job(
        api,
        "your_model",
        &title,
        Arc::new(move |job: &Arc<Job>| {
            let got = f(&a, &h, &i, job);
            let said = got.as_ref().err().cloned();
            let end = change(&h, &i, |m| {
                if let Some(e) = &said {
                    let stopped = e == STOPPED || job.is_cancelled();
                    let has = facts(&h, &i).is_ok_and(|f| !f.is_empty());
                    m.state = if m.taught.is_some() {
                        "ready"
                    } else if stopped || has {
                        "check"
                    } else {
                        "failed"
                    }
                    .into();
                    m.note = if stopped {
                        "Stopped.".into()
                    } else {
                        e.clone()
                    };
                }
            });
            held(&BUSY).remove(&i);
            a.publish(&dict([("type", s("mine")), ("id", s(i.clone()))]));
            match (got, end) {
                (Err(e), _) | (Ok(()), Err(e)) => Err(PyError::new("RuntimeError", e)),
                (Ok(()), Ok(_)) => Ok(dict([("model", s(i.clone()))])),
            }
        }),
    );
    at_work.insert(id.to_string(), job);
    Ok(())
}

// ---------------------------------------------------------------------------------------------- the API

fn summary(home: &Path, m: &Made) -> Value {
    let mut v = json!(m);
    if let Some(o) = v.as_object_mut() {
        let all = facts(home, &m.id).unwrap_or_default();
        o.insert("facts".into(), json!(all.iter().filter(|f| f.kept).count()));
        o.insert("name".into(), json!(format!("{PREFIX}{}", m.id)));
        o.insert(
            "endpoint".into(),
            json!(format!("{PREFIX}{}", m.id).replace('/', "-")),
        );
        let tests = m.taught.as_ref().map_or(&[][..], |t| &t.tests);
        o.insert(
            "score".into(),
            json!({"of": tests.len(), "before": tests.iter().filter(|t| t.knew).count(),
                   "after": tests.iter().filter(|t| t.knows).count()}),
        );
        if let Some(j) = held(&BUSY).get(&m.id) {
            let view = j.view(false);
            let p = get_or_none(&view, "progress");
            let n = |k: &str| fusion_reads::py::number(get_or_none(p, k)).unwrap_or(0.0);
            o.insert(
                "work".into(),
                json!({"job": j.id, "done": n("done"), "total": n("total"), "now": get_or_none(&view, "now").to_str(),
                       "since": j.created}),
            );
        }
    }
    v
}

fn whole(home: &Path, id: &str) -> Result<Reply, String> {
    let m = model(home, id)?;
    let mut v = summary(home, &m);
    let known = facts(home, id)?;
    let about = (!busy(id)).then(|| about(home, &known)).flatten();
    let all: Vec<Value> = known
        .iter()
        .map(|f| {
            let mut x = json!(f);
            x["test"] = json!(f.split().2);
            x
        })
        .collect();
    if let Some(o) = v.as_object_mut() {
        o.insert("list".into(), Value::Array(all));
        o.insert("fewest".into(), json!(FEWEST));
        o.insert("about".into(), json!(about));
    }
    Ok(answer(&v))
}

/// An id made from a title, and one no other model has.
fn new_id(home: &Path, title: &str) -> String {
    let words: Vec<String> = title
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    let base: String = words.join("-").chars().take(40).collect();
    let base = match base.trim_matches('-') {
        "" => "model".to_string(),
        b => b.to_string(),
    };
    (1..)
        .map(|n| {
            if n == 1 {
                base.clone()
            } else {
                format!("{base}-{n}")
            }
        })
        .find(|id| !root(home).join(id).exists())
        .unwrap_or(base)
}

fn text(v: &Value, k: &str, most: usize) -> Option<String> {
    v.get(k)
        .and_then(Value::as_str)
        .map(|t| plain(t).chars().take(most).collect::<String>())
        .filter(|t| !t.is_empty())
}

fn create(api: &Arc<Api>, home: &Path, b: &Value) -> Result<Reply, String> {
    let title = text(b, "title", 80).ok_or("Say what it should know about.")?;
    let refs: Vec<String> = b["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    if refs.len() > MOST_FILES {
        return Err(format!("Pick at most {MOST_FILES} files."));
    }
    let st = api.store().map_err(|e| e.message)?;
    let mut files = Vec::new();
    for r in refs {
        let t = fusion_facts::make::target(&st, &r).map_err(|e| e.message)?;
        files.push(Source {
            title: rag_texts::head_of(&st, t.resource_id).unwrap_or_else(|_| r.clone()),
            r#ref: r,
        });
    }
    if !files.is_empty() {
        Writer::new(api)?;
    }
    let id = {
        let _one = held(&FILES);
        let id = new_id(home, &title);
        let m = Made {
            id: id.clone(),
            title: title.clone(),
            at: now(),
            state: if files.is_empty() { "check" } else { "writing" }.into(),
            files: files.clone(),
            ..Made::default()
        };
        write(&root(home).join(&id).join("model.json"), &m)?;
        id
    };
    if !files.is_empty()
        && let Err(e) = work_on(
            api,
            home,
            &id,
            format!("Writing questions for {title}"),
            "writing",
            write_facts,
        )
    {
        // nothing was started, so nothing is left behind
        let _ = std::fs::remove_dir_all(root(home).join(&id));
        return Err(e);
    }
    whole(home, &id)
}

fn change_fact(home: &Path, id: &str, n: usize, b: &Value) -> Result<(), String> {
    change_facts(home, id, |all| {
        let f = all
            .iter_mut()
            .find(|f| f.n == n)
            .ok_or("That one isn't there any more.")?;
        if let Some(k) = b.get("kept").and_then(Value::as_bool) {
            f.kept = k;
        }
        if b.get("answer").is_some() {
            f.answer = text(b, "answer", 2000).ok_or("Write an answer.")?;
        }
        if let Some(asks) = b.get("asks").and_then(Value::as_array) {
            let asks: Vec<String> = asks
                .iter()
                .filter_map(Value::as_str)
                .map(plain)
                .filter(|q| !q.is_empty())
                .take(20)
                .collect();
            if asks.is_empty() {
                return Err("Keep at least one question.".into());
            }
            f.asks = asks;
        }
        Ok(())
    })
}

fn zip(home: &Path, m: &Made) -> Result<Vec<u8>, String> {
    let dir = folder(home, &m.id)?;
    if m.taught.is_none() {
        return Err("Teach it first.".into());
    }
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let how =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let mut put = |name: &str, bytes: &[u8]| -> Result<(), String> {
        z.start_file(name, how).map_err(|e| e.to_string())?;
        z.write_all(bytes).map_err(|e| e.to_string())
    };
    for name in ["adapter_model.safetensors", "adapter_config.json"] {
        let b = fusion_crypt::door::read(dir.join(name)).map_err(|e| format!("{name}: {e}"))?;
        put(name, &b)?;
    }
    let mut lines = String::new();
    for f in facts(home, &m.id)?.iter().filter(|f| f.kept) {
        for q in f.split().0 {
            let l = json!({"messages": [{"role": "user", "content": q}, {"role": "assistant", "content": f.answer}]});
            lines.push_str(&format!("{l}\n"));
        }
    }
    put("examples.jsonl", lines.as_bytes())?;
    let readme = format!(
        "# {}\n\nA model of yours, taught by Fusion on your computer. It's a LoRA adapter for {}, in the PEFT layout, \
         so anything that reads PEFT adapters can use it:\n\n```python\nfrom peft import AutoPeftModelForCausalLM\nmodel \
         = AutoPeftModelForCausalLM.from_pretrained(\"this folder\")\n```\n\nllama.cpp's `convert_lora_to_gguf.py` \
         turns it into a file for llama.cpp and Ollama.\n\n- `adapter_model.safetensors`, `adapter_config.json`: the \
         model\n- `examples.jsonl`: the questions and answers it learned from\n\nIt learned from your files, so it can \
         repeat the names and facts in them. Share it only with people who may know those.\n",
        m.title,
        fusion_candle::qwen::BASE_REPO,
    );
    put("README.md", readme.as_bytes())?;
    z.finish()
        .map(std::io::Cursor::into_inner)
        .map_err(|e| e.to_string())
}

pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let home = fusion_reads::api::home(api);
    let id = req.param("id");
    if !id.is_empty()
        && let Err(e) = folder(&home, id)
    {
        return Some(Ok(fail(&e, 404)));
    }
    Some(Ok(
        answered(api, &home, route, req).unwrap_or_else(|e| fail(&e, 400))
    ))
}

fn answered(api: &Arc<Api>, home: &Path, route: &str, req: &Request) -> Result<Reply, String> {
    let id = req.param("id");
    let body = || match serde_json::from_slice::<Value>(&req.body) {
        Ok(v @ Value::Object(_)) => Ok(v),
        _ => Err("Send a JSON object.".to_string()),
    };
    let free = || {
        if busy(id) {
            Err("Fusion is still at work on it. Wait for it, or stop it.".to_string())
        } else {
            Ok(())
        }
    };
    match route {
        "GET /api/mine" => {
            let list: Vec<Value> = all(home).iter().map(|m| summary(home, m)).collect();
            let writer = Writer::new(api);
            return Ok(answer(&json!({
                "models": list, "writer": writer.as_ref().map(Writer::name).unwrap_or_default(),
                "problem": writer.err(),
            })));
        }
        "POST /api/mine" => return create(api, home, &body()?),
        "GET /api/mine/{id}" => {}
        "PATCH /api/mine/{id}" => {
            let title = text(&body()?, "title", 80).ok_or("Give it a name.")?;
            change(home, id, |m| m.title = title)?;
        }
        "DELETE /api/mine/{id}" => {
            free()?;
            let dir = folder(home, id)?;
            let _one = held(&FILES);
            std::fs::remove_dir_all(&dir).map_err(|e| format!("It wasn't deleted: {e}"))?;
            local_ai::changed(&format!("{PREFIX}{id}"));
            return Ok(answer(&json!({"deleted": id})));
        }
        "POST /api/mine/{id}/facts" => {
            free()?;
            let b = body()?;
            let q = text(&b, "question", 300).ok_or("Write a question.")?;
            let a = text(&b, "answer", 2000).ok_or("Write an answer.")?;
            change_facts(home, id, |all| {
                let n = next(all);
                all.insert(
                    0,
                    Fact {
                        n,
                        answer: a,
                        asks: vec![q],
                        ..Fact::default()
                    },
                );
                Ok(())
            })?;
        }
        "PATCH /api/mine/{id}/facts/{n}" => {
            free()?;
            change_fact(home, id, req.param("n").parse().unwrap_or(0), &body()?)?;
        }
        "POST /api/mine/{id}/teach" => {
            free()?;
            let kept = facts(home, id)?.iter().filter(|f| f.kept).count();
            if kept < FEWEST {
                return Err(format!(
                    "Keep at least {FEWEST} facts, or write some yourself."
                ));
            }
            let title = model(home, id)?.title;
            work_on(
                api,
                home,
                id,
                format!("Teaching {title}"),
                "teaching",
                teach_it,
            )?;
        }
        "POST /api/mine/{id}/stop" => {
            let job = held(&BUSY).get(id).cloned();
            if let Some(j) = job {
                j.cancel(api);
            }
        }
        "POST /api/mine/{id}/ask" => {
            free()?;
            let q = text(&body()?, "question", 2000).ok_or("Write a question.")?;
            let m = [json!({"role": "user", "content": q})];
            let before = local_ai::reply_as("", &m, REPLY * 2, WAIT)?;
            let after = local_ai::reply_as(&format!("{PREFIX}{id}"), &m, REPLY * 2, WAIT)?;
            return Ok(answer(
                &json!({"question": q, "before": before, "after": after}),
            ));
        }
        _ => {
            let bytes = zip(home, &model(home, id)?)?;
            return Ok(Reply::Raw {
                status: 200,
                headers: vec![
                    ("Content-Type".into(), "application/zip".into()),
                    (
                        "Content-Disposition".into(),
                        format!("attachment; filename=\"{id}.zip\""),
                    ),
                ],
                body: bytes,
            });
        }
    }
    whole(home, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(n: usize) -> Fact {
        Fact {
            asks: (0..n).map(|i| format!("Way {i}?")).collect(),
            ..Fact::default()
        }
    }

    /// The question for the test, and the one that picks the round, are never trained on.
    #[test]
    fn held_aside() {
        for (n, train, check, test) in [
            (0, 0, false, false),
            (1, 1, false, false),
            (3, 2, false, true),
            (6, 4, true, true),
        ] {
            let f = asked(n);
            let (t, c, x) = f.split();
            assert_eq!(
                (t.len(), c.is_some(), x.is_some()),
                (train, check, test),
                "{n}"
            );
            assert!(
                c.is_none_or(|c| !t.contains(c))
                    && x.is_none_or(|x| !t.contains(x) && Some(x) != c)
            );
        }
    }

    #[test]
    fn other_ways_read() {
        let first = ["Who gave Amina the jar?".to_string()];
        let got = lines_of(
            "Here are five ways:\n1. Whose jar was it?\n- who gave amina the jar\n2) \"Where did the jar come from?\"\n\nWhy?\n1971 was when what happened?",
            &first,
        );
        assert_eq!(
            got,
            [
                "Whose jar was it?",
                "Where did the jar come from?",
                "1971 was when what happened?"
            ]
        );
    }

    /// An answer with a number or a subject its passage doesn't have is left out.
    #[test]
    fn kept_to_the_passage() {
        let p = "The jar is a blue ceramic one that her sister Zubaida gave her in 1971.";
        assert!(grounded(
            "Her sister Zubaida gave her the blue jar in 1971.",
            "",
            p
        ));
        assert!(!grounded(
            "Her sister Zubaida gave her the blue jar in 1972.",
            "",
            p
        ));
        assert!(!grounded(
            "Pickles were invented by ancient traders crossing deserts.",
            "",
            p
        ));
        // two stories in one answer
        let p = "The baker, Mr Fernandes, gave them bread for three months. Amina paid him back in 1970 by sewing school \
                 uniforms for his four daughters. Amina met Hamid at the tram stop outside. He had dropped a box of clock \
                 parts, and she helped him find the springs. Hamid repaired clocks until 2003.";
        let right = "Amina paid Mr Fernandes back in 1970 by sewing school uniforms for his four daughters.";
        assert!(grounded(right, "", p));
        assert!(!grounded(
            "Amina paid back Mr Fernandes for sewing school uniforms by helping him find the springs, which she did \
             until 1970.",
            "",
            p
        ));
        let (q, a) = (
            "Who left Rahimpur in 1968?",
            "Amina left Rahimpur in the winter of 1968.",
        );
        assert!(still_asks("When did Amina leave?", q, a));
        assert!(!still_asks("Amina left Rahimpur.", q, a));
        assert!(!still_asks("How long did Mr Fernandes give bread?", q, a));
        assert!(nameless("How long does she dry the pieces?"));
        assert!(!nameless("How long does Amina dry her mangoes?"));
        assert!(!nameless("Where did the family live?"));
        assert!(leans_on_text("What does the passage say about jars?"));
        assert!(!leans_on_text("What does Amina say about jars?"));
    }

    #[test]
    fn right_or_not() {
        let w = "Hamid repaired clocks until 2003.";
        let q = "What did he do?";
        assert!(says(
            q,
            "Hamid repaired clocks until 2003, when he retired.",
            w
        ));
        assert!(!says(q, "Hamid repaired clocks until 1998.", w));
        assert!(!says(
            q,
            "I don't know who that is, in 2003 or otherwise.",
            w
        ));
        // the wrong person is wrong, however much of the rest is there
        let (q, w) = (
            "Who carried the sewing machine?",
            "Yusuf carried the sewing machine on his back.",
        );
        assert!(!says(q, "Amina carried the sewing machine on her back.", w));
        assert!(says(q, "Yusuf carried the sewing machine.", w));
    }

    #[test]
    fn opened_at_the_right_page() {
        let fact = |from: &str, ask: &str, answer: &str, passage: &str| Fact {
            asks: vec![ask.into()],
            answer: answer.into(),
            from: from.into(),
            passage: passage.into(),
            ..Fact::default()
        };
        let all = [
            fact(
                "x1",
                "Where did the family live?",
                "Above a bakery.",
                "They rented two rooms above a bakery.",
            ),
            fact(
                "m12",
                "What does Amina roast?",
                "Only the fenugreek.",
                "She roasts only the fenugreek. The jar is a blue one Zubaida gave her.",
            ),
            fact("", "Who is Sana?", "Amina's grandchild.", ""),
        ];
        let files = [Source {
            r#ref: "x1".into(),
            title: "Leaving".into(),
        }];
        let found = closest(&files, &all, "Who gave Amina the blue pickle jar?");
        assert_eq!(found[0].0, "#12");
        let found = closest(&files, &all, "Tell me about the bakery");
        assert_eq!(
            (found[0].0.as_str(), found[0].1.as_str()),
            ("x1", "Leaving")
        );
        assert_eq!(
            closest(&files, &all, "Who is Sana?")[0].2,
            "Who is Sana? Amina's grandchild."
        );
        assert!(closest(&files, &all, "What does a new roof cost?").is_empty());
    }

    #[test]
    fn spread_evenly() {
        assert_eq!(spread((0..10).collect(), 5), [1, 3, 5, 7, 9]);
        assert_eq!(spread((0..3).collect(), 5), [0, 1, 2]);
        assert_eq!(spread((0..7).collect::<Vec<_>>(), 3).len(), 3);
    }

    /// Ids are safe folder names, one each; a model part way through when Fusion closed comes back to be checked.
    #[test]
    fn how_long_from_the_last_one() -> Result<(), String> {
        let home = std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join("target/mine-about");
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(root(&home).join("one")).map_err(|e| e.to_string())?;
        write(
            &root(&home).join("one/model.json"),
            &Made {
                id: "one".into(),
                title: "One".into(),
                state: "ready".into(),
                taught: Some(Taught {
                    at: 1,
                    seconds: 600,
                    questions: 40,
                    tests: vec![Tested::default(); 10],
                    ..Taught::default()
                }),
                ..Made::default()
            },
        )?;
        // ten facts asked six ways are forty questions to learn and ten to test: the same again
        let same: Vec<Fact> = (0..10).map(|_| asked(6)).collect();
        assert_eq!(about(&home, &same), Some(600));
        assert!(about(&home, &same[..5]).is_some_and(|s| s <= 301));
        // one written by hand counts as the ways it will be asked
        assert!(about(&home, &[asked(1)]) == about(&home, &[asked(6)]));
        Ok(())
    }

    #[test]
    fn kept_on_disk() -> Result<(), String> {
        let home = std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join("target/mine-test");
        let _ = std::fs::remove_dir_all(&home);
        let id = new_id(&home, "Amina’s stories: ../../etc");
        assert_eq!(id, "amina-s-stories-etc");
        assert_eq!(new_id(&home, "امی کی باتیں"), "model");
        assert!(id_ok(&id) && !id_ok("../x") && !id_ok(""));
        let m = Made {
            id: id.clone(),
            title: "Amina".into(),
            state: "writing".into(),
            ..Made::default()
        };
        write(&root(&home).join(&id).join("model.json"), &m)?;
        assert_eq!(
            new_id(&home, "Amina’s stories: etc"),
            "amina-s-stories-etc-2"
        );
        assert_eq!(model(&home, &id)?.state, "check");
        change_facts(&home, &id, |all| {
            all.push(Fact {
                n: next(all),
                answer: "A".into(),
                asks: vec!["Q?".into()],
                ..Fact::default()
            });
            Ok(())
        })?;
        change_fact(
            &home,
            &id,
            1,
            &json!({"kept": false, "asks": ["  Who   was it? ", ""]}),
        )?;
        let f = &facts(&home, &id)?[0];
        assert!(!f.kept && f.asks == ["Who was it?"]);
        assert!(change_fact(&home, &id, 1, &json!({"answer": " "})).is_err());
        assert!(change_fact(&home, &id, 9, &json!({})).is_err());
        assert!(zip(&home, &m).is_err());
        std::fs::remove_dir_all(&home).map_err(|e| e.to_string())
    }
}
