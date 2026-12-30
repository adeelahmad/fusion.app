//! What a kind of question is. A new one is a file of its own with a [`Kind`], and its line in [`ALL`].

use std::sync::{PoisonError, RwLock};

use fusion_catalogue::Store;
use fusion_config::Result;
use serde_json::{Map, Value};

use crate::store::value_error;

/// Which questions are wanted.
#[derive(Debug, Clone, Default)]
pub struct Want {
    /// At most this many.
    pub n: usize,
    /// Only about these (things, sounds...); empty: anything.
    pub topics: Vec<String>,
    /// Topics switched off.
    pub not: Vec<&'static str>,
    /// Only where the clip is one of these (picture, video, sound, text); empty: any.
    pub clips: Vec<String>,
    /// Only what this file has.
    pub resource: Option<i64>,
    /// Up to this many clips of what one answer covers, for picking out those that aren't (`members`); 0: none.
    pub members: usize,
}

/// The questions of a kind, the most common first, and how much waits in all.
#[derive(Debug, Default)]
pub struct Asked {
    /// (how many finds it's about, the question)
    pub questions: Vec<(i64, Value)>,
    pub total: i64,
    pub finds: i64,
}

/// What the person said.
#[derive(Debug, Clone, Default)]
pub struct Said {
    pub answer: String,
    pub value: Option<String>,
    /// The find that was shown.
    pub find: Option<i64>,
    /// Finds among those covered that aren't.
    pub leave_out: Vec<i64>,
    pub via: String,
    pub all: Map<String, Value>,
}

/// What an answer settled, and what undoes it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Settled {
    pub settled: i64,
    pub files: i64,
    /// The answer's number (0: nothing to undo).
    pub undo: i64,
}

/// A kind of question.
pub trait Kind: Sync {
    /// `is`, `who`...: the start of its questions' ids.
    fn ask(&self) -> &'static str;
    /// What its questions are about (`topic=` of `/api/questions`).
    fn topics(&self) -> &'static [&'static str];
    fn questions(&self, st: &Store, want: &Want) -> Result<Asked>;
    /// `id`: the question's, without the kind.
    fn answer(&self, st: &Store, id: i64, said: &Said) -> Result<Settled>;
    /// Puts back what an answer changed.
    fn undo(&self, st: &Store, before: &Value) -> Result<()>;
    /// The people this kind asks about, each as `{id, name, known, waiting, question, face}`.
    fn people(&self, _st: &Store) -> Result<Vec<Value>> {
        Ok(Vec::new())
    }
}

/// Every kind this crate has.
static ALL: &[&dyn Kind] = &[
    &crate::is::Is,
    &crate::names::Name,
    &crate::links::Link,
    &crate::words::Word,
];
/// Those other crates add ([`add`]).
static MORE: RwLock<Vec<&'static dyn Kind>> = RwLock::new(Vec::new());

/// A kind from another crate, known from now on (once, as the app starts).
pub fn add(k: &'static dyn Kind) {
    let mut more = MORE.write().unwrap_or_else(PoisonError::into_inner);
    if !more.iter().any(|x| x.ask() == k.ask()) {
        more.push(k);
    }
}

/// Every kind there is.
pub fn all() -> Vec<&'static dyn Kind> {
    let more = MORE.read().unwrap_or_else(PoisonError::into_inner);
    ALL.iter().chain(more.iter()).copied().collect()
}

/// The kind of an id (`is-12`), and the number.
pub fn of_id(id: &str) -> Result<(&'static dyn Kind, i64)> {
    let wrong = || value_error(format!("there's no question {id}"));
    let (ask, n) = id.rsplit_once('-').ok_or_else(wrong)?;
    let n = n.parse().map_err(|_| wrong())?;
    named(ask).map(|k| (k, n)).ok_or_else(wrong)
}

pub fn named(ask: &str) -> Option<&'static dyn Kind> {
    all().into_iter().find(|k| k.ask() == ask)
}
