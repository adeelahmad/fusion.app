//! The learning loops beyond Same or not? (ADR-126): search by meaning, reranking, the speech model and the cheap
//! model. Each keeps the loop's six steps (corrections, a frozen dataset version, training, a held-out score against
//! what is in use, a decision, roll back); what differs is here:
//!
//! | Loop | Corrections | Trains | Held-out score | Switching |
//! |---|---|---|---|---|
//! | `meaning` | passage answers (`tune_labels` by the owner, similarity sets' too) | an embedding adapter here, on the CPU ([`crate::fit`]) | pairs AUC | search by meaning's adapter ([`crate::adapter::switch`]) |
//! | `rerank` | Which passage answers? picks (`facts_ranks`) | the same kind of adapter, on the picks and the passage answers | the picked passage scored first | the same |
//! | `speech` | corrected and picked lines | a whisper LoRA in Fusion's VM, a node's or a compute plugin's ([`crate::speech::job`]) | word accuracy, 1 - WER, on recordings it never saw | the model transcription uses ([`crate::speech::models::switch`]) |
//! | `cheap` | Better answer? picks (`prefer_picks`) | a fine-tune on a fine-tuning plugin ([`crate::chat`]) | token F1 against the owner's chosen answers it never saw | the cheap model's `model` (Settings › AI › Cheap model) |
//!
//! The speech model and the cheap model train away from this process: a turn starts the training (the run is
//! `training`), and [`look`] finishes it once the training is done.

use std::path::Path;
use std::sync::{PoisonError, RwLock};

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use pycompat::Py;
use serde_json::{Value, json};

use super::{Loop, Run, Settings, TurnOptions, at, int_of, made};
use crate::eval;
use crate::same;
use crate::store::{self as tune_store, value_error};
use crate::train::{self, Example};

/// What a turn found, to be written on its run.
#[derive(Debug, Clone, Default)]
pub struct Judged {
    pub dataset: Option<String>,
    pub version: Option<i64>,
    /// What was trained (an adapter, a speech run, a chat run).
    pub candidate: String,
    pub base: Option<f64>,
    pub current: Option<f64>,
    pub cand: Option<f64>,
    pub report: Value,
    pub note: Option<String>,
}

impl Judged {
    pub(super) fn into_run(self, mut r: Run) -> Run {
        if self.dataset.is_some() {
            r.dataset = self.dataset;
        }
        if self.version.is_some() {
            r.version = self.version;
        }
        r.candidate = Some(self.candidate);
        r.base_score = self.base.or(r.base_score);
        r.current_score = self.current.or(r.current_score);
        r.candidate_score = self.cand.or(r.candidate_score);
        if !self.report.is_null() {
            r.report = self.report;
        }
        if self.note.is_some() {
            r.note = self.note;
        }
        r
    }
}

/// How a turn of these loops went.
pub enum Outcome {
    /// Trained and judged here.
    Judged(Judged),
    /// A training started away from here (the run is `training`).
    Started(Judged),
    /// Nothing trained: the run's state (`needs_corrections`, `needs_setup`) and why.
    Needs(&'static str, String),
}

/// A training away from here, looked at.
pub enum Look {
    /// Still going: what it is doing.
    Going(String),
    Judged(Judged),
    Failed(String),
}

// ------------------------------------------------------------------------------------------------ hooks

/// Texts to vectors with search by meaning's base model (the adapter left out).
pub type EmbedFn = fn(&[String]) -> Result<Vec<Vec<f32>>>;
/// A prompt answered by a model of the cheap model's server: (home, model, prompt) -> the answer.
pub type AskFn = fn(&Path, &str, &str) -> Result<String>;

static EMBED: RwLock<Option<(&'static str, EmbedFn)>> = RwLock::new(None);
static ASK: RwLock<Option<AskFn>> = RwLock::new(None);

/// The embedding model these loops use in place of the one Settings › AI names (tests, the demo): its id and how it
/// embeds. None: the app's own again.
pub fn set_embedder(e: Option<(&'static str, EmbedFn)>) {
    *EMBED.write().unwrap_or_else(PoisonError::into_inner) = e;
}

/// How the cheap model's judge asks a model, in place of the cheap model's own server (tests).
pub fn set_ask(f: Option<AskFn>) {
    *ASK.write().unwrap_or_else(PoisonError::into_inner) = f;
}

type EmbedBox = Box<dyn Fn(&[String]) -> Result<Vec<Vec<f32>>>>;

/// Search by meaning's base model, the adapter left out.
struct Embedder {
    id: String,
    /// Passages to vectors.
    texts: EmbedBox,
    /// What is looked for to vectors (some models are told it's a question).
    queries: EmbedBox,
}

fn embedder(api: Option<&std::sync::Arc<fusion_reads::api::Api>>) -> Result<Embedder> {
    if let Some((id, f)) = *EMBED.read().unwrap_or_else(PoisonError::into_inner) {
        return Ok(Embedder {
            id: id.to_string(),
            texts: Box::new(f),
            queries: Box::new(f),
        });
    }
    let api = api
        .ok_or_else(|| value_error("search by meaning's model is the app's: run this in Fusion"))?;
    let e = std::rc::Rc::new(fusion_reads::rag::Embedder::base(
        &*api.cfg()?,
        &fusion_reads::api::home(api),
    )?);
    let q = std::rc::Rc::clone(&e);
    Ok(Embedder {
        id: e.id.clone(),
        texts: Box::new(move |t: &[String]| e.embed(t)),
        queries: Box::new(move |t: &[String]| q.embed_query(t)),
    })
}

fn needs_app(what: &str) -> PyError {
    value_error(format!("{what} is the app's to do: run this in Fusion"))
}

// ------------------------------------------------------------------------------------------------ corrections

fn count(st: &Store, table: &str, sql: &str) -> Result<i64> {
    if !same::has_table(st, table)? {
        return Ok(0);
    }
    Ok(st
        .with(|db| db.first(sql, &[]))?
        .and_then(|r| int_of(at(&r, "n")))
        .unwrap_or(0))
}

/// The corrections a loop has so far.
pub fn corrections(st: &Store, home: &Path, lp: Loop) -> Result<i64> {
    match lp {
        Loop::Same(k) => Ok(super::corrections(st, k, None)?.0),
        Loop::Meaning => count(
            st,
            "tune_labels",
            "SELECT COUNT(*) AS n FROM tune_labels WHERE by = 'owner' AND label IN (0, 1)",
        ),
        Loop::Rerank => count(
            st,
            "facts_ranks",
            "SELECT COUNT(*) AS n FROM facts_ranks WHERE state = 'answered' AND picked >= 0",
        ),
        Loop::Speech => Ok(crate::speech::data::all_lines(st, home, 0.0)?
            .iter()
            .filter(|l| l.kind.checked())
            .count() as i64),
        Loop::Cheap => count(st, "prefer_picks", "SELECT COUNT(*) AS n FROM prefer_picks"),
        Loop::Ask | Loop::Agent => super::teacher::needed(lp)?.corrections(st, home),
    }
}

// ------------------------------------------------------------------------------------------------ in use, switch

/// What a loop uses now (None: the model as it is).
pub fn in_use(home: &Path, lp: Loop) -> Option<String> {
    match lp {
        Loop::Same(k) => same::view::active(home, k).map(|(_, n)| n),
        Loop::Meaning | Loop::Rerank => crate::adapter::active(home).map(|(_, n)| n),
        Loop::Speech => crate::speech::models::active(home).map(|a| a.name),
        Loop::Cheap => {
            let c = fusion_reads::cheap::load(home);
            c.on.then(|| c.model_name()).filter(|m| !m.is_empty())
        }
        Loop::Ask | Loop::Agent => super::teacher::of(lp).and_then(|t| t.in_use(home)),
    }
}

/// A loop switched to `name` (None: the model as it is).
pub fn switch(
    st: &Store,
    home: &Path,
    lp: Loop,
    name: Option<&str>,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
) -> Result<()> {
    match lp {
        Loop::Same(k) => same::view::switch(st, home, k, name).map(|_| ()),
        Loop::Meaning | Loop::Rerank => {
            let base = embedder(api)?.id;
            crate::adapter::switch(st, home, &base, name).map(|_| ())
        }
        Loop::Speech => {
            let api = api.ok_or_else(|| needs_app("switching the speech model"))?;
            crate::speech::models::switch(api, home, name).map(|_| ())
        }
        Loop::Cheap => {
            let model = name
                .filter(|m| !m.trim().is_empty())
                .ok_or_else(|| value_error("the cheap model needs a model's name to use"))?;
            let mut c = fusion_reads::cheap::load(home);
            c.model = model.to_string();
            fusion_reads::cheap::save(home, &c).map_err(value_error)
        }
        Loop::Ask | Loop::Agent => super::teacher::needed(lp)?.switch(st, home, name),
    }
}

// ------------------------------------------------------------------------------------------------ a turn

/// A turn of one of these loops: trained and judged here, or started away from here, or why not.
pub fn train(
    st: &Store,
    home: &Path,
    lp: Loop,
    s: &Settings,
    opts: &TurnOptions,
    current: Option<&str>,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
) -> Result<Outcome> {
    match lp {
        Loop::Same(_) => Err(value_error("the Same or not? loops turn in learn::turn")),
        Loop::Meaning => meaning(st, home, opts, current, api),
        Loop::Rerank => rerank(st, home, opts, current, api),
        Loop::Speech => speech(st, home, s, opts.by_night, api),
        Loop::Cheap => cheap(st, home, s),
        Loop::Ask | Loop::Agent => Err(value_error(format!(
            "{} is taught by its own teacher",
            lp.title()
        ))),
    }
}

/// A training away from here, looked at.
pub fn look(
    st: &Store,
    home: &Path,
    lp: Loop,
    r: &Run,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
) -> Result<Look> {
    let name = r.candidate.clone().unwrap_or_default();
    match lp {
        Loop::Speech => speech_look(home, &name, r, api),
        Loop::Cheap => cheap_look(st, home, &name, r, api),
        _ => Ok(Look::Failed(format!(
            "the {} loop doesn't train away from here",
            lp.name()
        ))),
    }
}

/// The adapter in use's weights, when it was trained for `base`.
fn current_weights(home: &Path, base: &str, current: Option<&str>) -> Option<Vec<f32>> {
    let name = current?;
    let (b, n) = crate::adapter::active(home)?;
    (b == base && n == name)
        .then(|| crate::adapter::load(home, name).ok().map(|a| a.weight))
        .flatten()
}

fn auc_of(side: &eval::Side) -> f64 {
    side.pairs.auc
}

fn meaning(
    st: &Store,
    home: &Path,
    opts: &TurnOptions,
    current: Option<&str>,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
) -> Result<Outcome> {
    let Embedder {
        id: base,
        texts: embed,
        queries,
    } = embedder(api)?;
    // every passage answer in `similar-passages` (ADR-117), its draft frozen: the version the adapter learnt from
    crate::sets::to_dataset(st)?;
    let version = super::freeze(st, crate::sets::DATASET)?;
    let weights = current_weights(home, &base, current);
    let name = tune_store::next_name(st)?;
    let embed_ref = |t: &[String]| embed(t);
    // at night, the questions Fusion wrote about the files teach too, for less than an answer of the person's
    let made = if opts.by_night {
        made::made(&made::questions(st)?, &queries, &embed)?
    } else {
        made::Made::default()
    };
    let extra: Vec<Example> = made
        .train
        .iter()
        .cloned()
        .map(|e| Example {
            weight: crate::fit::GRAPH_WEIGHT,
            ..e
        })
        .collect();
    let fitted = match crate::fit::fit_against(
        st,
        home,
        &base,
        &embed_ref,
        &name,
        &opts.train,
        &extra,
        weights.as_deref(),
    ) {
        Ok(f) => f,
        Err(e) if e.message.starts_with("not enough answers") && made.enough() => {
            return by_questions(
                st,
                home,
                &base,
                &name,
                &made,
                opts,
                weights.as_deref(),
                &embed,
            );
        }
        Err(e) if e.message.starts_with("not enough answers") => {
            return Ok(Outcome::Needs("needs_corrections", e.message));
        }
        Err(e) => return Err(value_error(format!("training: {}", e.message))),
    };
    let harms = harms(
        st,
        home,
        &base,
        weights.as_deref(),
        &fitted.name,
        &made,
        Loop::Meaning,
        &embed,
    )?;
    let before = auc_of(&fitted.report.before);
    let current_score = fitted.current.as_ref().map_or(before, auc_of);
    Ok(Outcome::Judged(Judged {
        dataset: Some(crate::sets::DATASET.into()),
        version,
        candidate: fitted.name.clone(),
        base: Some(before),
        current: Some(current_score),
        cand: Some(auc_of(&fitted.report.after)),
        report: json!({"report": fitted.report, "current": fitted.current, "answers": fitted.answers, "sure": fitted.sure,
                       "steps": fitted.steps, "best_step": fitted.best_step, "base_model": base,
                       "harms": harms}),
        note: None,
    }))
}

/// Search by meaning taught and judged by the questions Fusion wrote alone, when the person hasn't answered enough:
/// how well a question it never saw finds the passage it was written about.
#[expect(
    clippy::too_many_arguments,
    reason = "a training, its data and what it is judged against"
)]
fn by_questions(
    st: &Store,
    home: &Path,
    base: &str,
    name: &str,
    made: &made::Made,
    opts: &TurnOptions,
    current: Option<&[f32]>,
    embed: &EmbedBox,
) -> Result<Outcome> {
    let dim = made.train.first().map_or(0, |e| e.a.len());
    let mut tr = made.train.clone();
    let mut answers = 0usize;
    for a in tune_store::answered(st)? {
        if a.owner && a.model == base && a.a_vec.len() == dim && a.b_vec.len() == dim {
            answers += 1;
            tr.push(Example {
                a: a.a_vec,
                b: a.b_vec,
                similar: a.similar,
                weight: 1.0,
                a_key: a.a_ref,
                b_key: a.b_ref,
            });
        }
    }
    let (n, d) = (tr.len() as u64, dim as u64);
    let need = (4 * n * d + 4 * n * n + 8 * d * d) * 4 + 64 * fusion_memory::MIB;
    let _room = fusion_memory::admit(
        "training the embedding adapter",
        need,
        std::time::Duration::from_secs(5 * 60),
    )
    .map_err(|e| value_error(e.to_string()))?;
    let trained = train::train(dim, &tr, &made.val, &opts.train).map_err(value_error)?;
    let current = current.filter(|w| w.len() == dim * dim);
    let as_is = made.found(None, dim);
    let using = current.map_or_else(|| as_is.clone(), |w| made.found(Some(w), dim));
    let new = made.found(Some(&trained.weight), dim);
    let (before, now_score, after) = (mean(&as_is), mean(&using), mean(&new));
    let counts = json!({"questions": made.train.iter().filter(|e| e.similar).count(),
                        "validation": made.val.len(), "held_out": made.held.len(), "pairs": answers});
    let report = json!({"metric": "own passage found", "before": before, "current": now_score, "after": after,
                        "held_out": made.held.len()});
    let about = json!({"answers": counts, "report": report, "from": "questions",
                       "training": {"steps": trained.steps, "best_step": trained.best_step}});
    let path = crate::adapter::save(home, name, base, dim, &trained.weight, &about)?;
    tune_store::put_adapter(
        st,
        name,
        base,
        dim,
        &path.to_string_lossy(),
        &counts,
        &report,
    )?;
    let harms = harms(
        st,
        home,
        base,
        current,
        name,
        &made::Made::default(),
        Loop::Meaning,
        embed,
    )?;
    Ok(Outcome::Judged(Judged {
        dataset: None,
        version: None,
        candidate: name.to_string(),
        base: Some(before),
        current: Some(now_score),
        cand: Some(after),
        report: json!({"report": report, "answers": counts, "sure": eval::sure(&using, &new),
                       "steps": trained.steps, "best_step": trained.best_step, "base_model": base,
                       "from": "questions", "harms": harms}),
        note: None,
    }))
}

/// How much worse another score may get before a better adapter isn't used by itself.
const HARM: f64 = 0.01;

/// Search by meaning and reranking share one adapter: what the new one makes worse than the one in use, on the other
/// held-out examples there are, in words (None: nothing).
#[expect(
    clippy::too_many_arguments,
    reason = "two adapters and all they are judged by"
)]
fn harms(
    st: &Store,
    home: &Path,
    base: &str,
    current: Option<&[f32]>,
    name: &str,
    made: &made::Made,
    lp: Loop,
    embed: &EmbedBox,
) -> Result<Option<String>> {
    let new = crate::adapter::load(home, name)?.weight;
    let dim = new.len().isqrt();
    let current = current.filter(|w| w.len() == dim * dim);
    let mut worse = Vec::new();
    let mut look = |what: &str, old: f64, new: f64| {
        if new < old - HARM {
            worse.push(format!(
                "it is worse at {what} ({:.1} of 100, now {:.1})",
                new * 100.0,
                old * 100.0
            ));
        }
    };
    if made.held.len() >= made::HELD {
        look(
            "finding the passage a question is about",
            mean(&made.found(current, dim)),
            mean(&made.found(Some(&new), dim)),
        );
    }
    if lp != Loop::Rerank {
        let held: Vec<Pick> = picks(st)?
            .into_iter()
            .filter(|p| split_pick(p) == "test")
            .collect();
        if held.len() >= RERANK_HELD {
            let vecs = embed_picks(&held, embed)?;
            if vecs.iter().all(|h| h.0.len() == dim) {
                look(
                    "putting the passage you picked first",
                    mean(&firsts(current, dim, &vecs)),
                    mean(&firsts(Some(&new), dim, &vecs)),
                );
            }
        }
    }
    if lp != Loop::Meaning {
        let held: Vec<Example> = tune_store::answered(st)?
            .into_iter()
            .filter(|a| {
                a.owner
                    && a.model == base
                    && a.a_vec.len() == dim
                    && a.b_vec.len() == dim
                    && tune_store::split_of(&a.a_ref) == "test"
            })
            .map(|a| Example {
                a: a.a_vec,
                b: a.b_vec,
                similar: a.similar,
                weight: 1.0,
                a_key: a.a_ref,
                b_key: a.b_ref,
            })
            .collect();
        let yes = held.iter().filter(|e| e.similar).count();
        if yes >= crate::fit::MIN_HELD && held.len() - yes >= crate::fit::MIN_HELD {
            look(
                "telling passages about the same thing apart from others",
                eval::pairs(current, dim, &held).auc,
                eval::pairs(Some(&new), dim, &held).auc,
            );
        }
    }
    Ok((!worse.is_empty()).then(|| worse.join(" and ")))
}

// ------------------------------------------------------------------------------------------------ reranking

/// The fewest picks to learn from, and to judge by.
pub const RERANK_TRAIN: usize = 8;
pub const RERANK_HELD: usize = 3;

/// An answered pick: the question, the passages shown, the one picked.
struct Pick {
    query: String,
    passages: Vec<(String, String)>,
    picked: usize,
}

fn picks(st: &Store) -> Result<Vec<Pick>> {
    if !same::has_table(st, "facts_ranks")? {
        return Ok(Vec::new());
    }
    let rows = st.with(|db| {
        db.all(
            "SELECT query, candidates, picked FROM facts_ranks WHERE state = 'answered' AND picked >= 0 ORDER BY id",
            &[],
        )
    })?;
    Ok(rows
        .iter()
        .filter_map(|r| {
            let query = match at(r, "query") {
                Py::Str(s) => s.clone(),
                _ => return None,
            };
            let cands: Value = match at(r, "candidates") {
                Py::Str(s) => serde_json::from_str(s).ok()?,
                _ => return None,
            };
            let passages: Vec<(String, String)> = cands
                .as_array()?
                .iter()
                .map(|c| {
                    (
                        c["ref"].as_str().unwrap_or("").to_string(),
                        c["text"].as_str().unwrap_or("").to_string(),
                    )
                })
                .collect();
            let picked = usize::try_from(int_of(at(r, "picked"))?).ok()?;
            (picked < passages.len() && passages.len() >= 2).then_some(Pick {
                query,
                passages,
                picked,
            })
        })
        .collect())
}

/// A held-out pick: the question's vector, the passages' vectors, the one picked.
type Held = (Vec<f32>, Vec<Vec<f32>>, usize);

fn split_pick(p: &Pick) -> &'static str {
    tune_store::split_of(&format!("q:{}", p.query.trim().to_lowercase()))
}

/// Picks as vectors.
fn embed_picks(all: &[Pick], embed: &EmbedBox) -> Result<Vec<Held>> {
    // every text once
    let mut texts: Vec<String> = Vec::new();
    for p in all {
        texts.push(p.query.clone());
        texts.extend(p.passages.iter().map(|(_, t)| t.clone()));
    }
    let vecs = embed(&texts)?;
    if vecs.len() != texts.len() || vecs.iter().any(Vec::is_empty) {
        return Err(value_error(
            "the embedding model gave no vectors for the picks",
        ));
    }
    let mut vecs = vecs.into_iter();
    Ok(all
        .iter()
        .map(|p| {
            let q = vecs.next().unwrap_or_default();
            (q, vecs.by_ref().take(p.passages.len()).collect(), p.picked)
        })
        .collect())
}

/// Whether the picked passage scores first among those shown (1 or 0 for each pick), through `w` (None: the model
/// as it is).
fn firsts(w: Option<&[f32]>, dim: usize, held: &[Held]) -> Vec<f64> {
    held.iter()
        .map(|(q, ps, picked)| {
            let scores: Vec<f32> = ps.iter().map(|p| eval::score(w, dim, q, p)).collect();
            let best = scores
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .map(|(i, _)| i);
            f64::from(u8::from(best == Some(*picked)))
        })
        .collect()
}

fn mean(v: &[f64]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.iter().sum::<f64>() / v.len() as f64
}

fn rerank(
    st: &Store,
    home: &Path,
    opts: &TurnOptions,
    current: Option<&str>,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
) -> Result<Outcome> {
    let all = picks(st)?;
    let n_train = all.iter().filter(|p| split_pick(p) == "train").count();
    let n_held = all.iter().filter(|p| split_pick(p) == "test").count();
    if n_train < RERANK_TRAIN || n_held < RERANK_HELD {
        return Ok(Outcome::Needs(
            "needs_corrections",
            format!(
                "not enough picks to train yet: {n_train} to learn from (at least {RERANK_TRAIN}) and {n_held} held \
                 out to judge by (at least {RERANK_HELD}); pick more on Which passage answers? (/rank)"
            ),
        ));
    }
    let Embedder {
        id: base,
        texts: embed,
        queries,
    } = embedder(api)?;
    let version = super::freeze(st, "reranking")?;
    let vecs = embed_picks(&all, &embed)?;
    let dim = vecs.first().map_or(0, |h| h.0.len());
    let (mut tr, mut va) = (Vec::new(), Vec::new());
    let mut held = Vec::new();
    for (p, (q, ps, _)) in all.iter().zip(vecs) {
        let key = format!("q:{}", p.query.trim().to_lowercase());
        match split_pick(p) {
            "test" => held.push((q, ps, p.picked)),
            which => {
                let into = if which == "val" { &mut va } else { &mut tr };
                for (i, v) in ps.iter().enumerate() {
                    into.push(Example {
                        a: q.clone(),
                        b: v.clone(),
                        similar: i == p.picked,
                        weight: 1.0,
                        a_key: key.clone(),
                        b_key: p.passages[i].0.clone(),
                    });
                }
            }
        }
    }
    // the owner's passage answers too (under this model, in training's part), so search by meaning keeps what they
    // taught it
    let mut pairs = 0usize;
    for a in tune_store::answered(st)? {
        if a.owner
            && a.model == base
            && a.a_vec.len() == dim
            && a.b_vec.len() == dim
            && tune_store::split_of(&a.a_ref) == "train"
        {
            pairs += 1;
            tr.push(Example {
                a: a.a_vec,
                b: a.b_vec,
                similar: a.similar,
                weight: 1.0,
                a_key: a.a_ref,
                b_key: a.b_ref,
            });
        }
    }
    let trained = train::train(dim, &tr, &va, &opts.train).map_err(value_error)?;
    let weights = current_weights(home, &base, current);
    let as_is = firsts(None, dim, &held);
    let using = weights
        .as_deref()
        .filter(|w| w.len() == dim * dim)
        .map_or_else(|| as_is.clone(), |w| firsts(Some(w), dim, &held));
    let new = firsts(Some(&trained.weight), dim, &held);
    let (before, now_score, after) = (mean(&as_is), mean(&using), mean(&new));
    let sure = eval::sure(&using, &new);
    let name = tune_store::next_name(st)?;
    let answers =
        json!({"picks": n_train, "held_out": held.len(), "validation": va.len(), "pairs": pairs});
    let report = json!({"metric": "right passage first", "before": before, "current": now_score,
                        "after": after, "held_out": held.len()});
    let about = json!({"answers": answers, "report": report, "from": "rerank",
                       "training": {"steps": trained.steps, "best_step": trained.best_step}});
    let path = crate::adapter::save(home, &name, &base, dim, &trained.weight, &about)?;
    tune_store::put_adapter(
        st,
        &name,
        &base,
        dim,
        &path.to_string_lossy(),
        &answers,
        &report,
    )?;
    let harms = if opts.by_night {
        let made = made::made(&made::questions(st)?, &queries, &embed)?;
        harms(
            st,
            home,
            &base,
            weights.as_deref(),
            &name,
            &made,
            Loop::Rerank,
            &embed,
        )?
    } else {
        None
    };
    Ok(Outcome::Judged(Judged {
        dataset: Some("reranking".into()),
        version,
        candidate: name,
        base: Some(before),
        current: Some(now_score),
        cand: Some(after),
        report: json!({"report": report, "answers": answers, "sure": sure, "steps": trained.steps,
                       "best_step": trained.best_step, "base_model": base, "harms": harms}),
        note: None,
    }))
}

// ------------------------------------------------------------------------------------------------ speech

fn speech(
    st: &Store,
    home: &Path,
    s: &Settings,
    by_night: bool,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
) -> Result<Outcome> {
    use crate::speech::{job, remote};
    let api = api.ok_or_else(|| needs_app("training the speech model"))?;
    // at night, with no place set, one of the person's own computers stands in for this one
    let own = (by_night && s.place.is_empty())
        .then(super::night::own_place)
        .flatten();
    let place = match &own {
        Some(p) => p.as_str(),
        None if s.place.is_empty() => "sandbox",
        None => s.place.as_str(),
    };
    let mut opts = job::Options {
        place: place.to_string(),
        ..job::Options::default()
    };
    opts.check()?;
    if by_night
        && opts.place == "sandbox"
        && here_place(&opts.run_on)
        && super::night::cut_short(st)? >= 2
    {
        return Ok(Outcome::Needs(
            "needs_setup",
            "two nights weren't long enough to teach the speech model on this computer: set where to one of your \
             own computers (node:<id>) in the loop's settings, or train it now on Datasets › Fine-tune"
                .into(),
        ));
    }
    if opts.place == "sandbox"
        && let Err(e) = fusion_sandbox::exec_for(&fusion_sandbox::Place::parse(&opts.run_on))
    {
        return Ok(Outcome::Needs(
            "needs_setup",
            format!(
                "the speech model can't train in a VM here ({e}): set where to a node (node:<id>) or a compute \
                 plugin (plugin:<id>) in the loop's settings, or train it on Datasets › Fine-tune"
            ),
        ));
    }
    let remote_place = if opts.place.starts_with("plugin:") {
        Some(remote::place(&opts.place)?)
    } else {
        None
    };
    let cfg = api.cfg()?;
    let made = match job::prepare(st, &cfg, home, &opts) {
        Ok(m) => m,
        Err(e) if e.message.contains("at least") => {
            return Ok(Outcome::Needs("needs_corrections", e.message));
        }
        Err(e) => return Err(e),
    };
    let started = if let Some((plugin, node)) = remote_place {
        remote::start(home, &made.name, cfg, &plugin, &node)?
    } else {
        job::start(home, &made.name, cfg, opts.memory_gb, &opts.run_on)?
    };
    if started.state == "failed" {
        return Err(value_error(format!(
            "the speech model's training didn't start: {}",
            started.message
        )));
    }
    Ok(Outcome::Started(Judged {
        candidate: made.name.clone(),
        report: json!({"counts": made.export, "where": opts.place, "run_on": opts.run_on,
                       "here": opts.place == "sandbox" && here_place(&opts.run_on)}),
        note: Some(format!(
            "training {} ({}); the loop judges it when it's done",
            made.name,
            if opts.place == "sandbox" {
                "in Fusion's VM".to_string()
            } else {
                format!("on {}", opts.place)
            }
        )),
        ..Judged::default()
    }))
}

fn here_place(run_on: &str) -> bool {
    fusion_sandbox::Place::parse(run_on) == fusion_sandbox::Place::Here
}

/// 1 - the word error rate a speech report gives a side (`before` or `after`).
fn accuracy(report: &Value, side: &str) -> Option<f64> {
    report[side]["wer"].as_f64().map(|w| (1.0 - w).max(0.0))
}

fn speech_look(
    home: &Path,
    name: &str,
    r: &Run,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
) -> Result<Look> {
    use crate::speech::{job, models, remote};
    if let Some(api) = api
        && let Ok(cfg) = api.cfg()
    {
        // a plugin's run followed again after Fusion restarted
        remote::resume(home, &cfg);
    }
    let Some(state) = job::state(home, name) else {
        return Ok(Look::Failed(format!("the speech run {name} is gone")));
    };
    match state.state.as_str() {
        "imported" => {
            let report = models::report(home, name)
                .ok_or_else(|| value_error(format!("{name} trained, but has no report")))?;
            let before = accuracy(&report, "before");
            let after = accuracy(&report, "after");
            // what the run was trained on (and judged against) is what transcription used when it started
            let base = r
                .current
                .as_deref()
                .filter(|c| !c.is_empty())
                .map_or(before, |_| None);
            Ok(Look::Judged(Judged {
                candidate: name.to_string(),
                base,
                current: before,
                cand: after,
                report: json!({"report": {"metric": "word accuracy (1 - WER)", "before": report["before"],
                                          "after": report["after"]}, "examples": report["examples"]}),
                ..Judged::default()
            }))
        }
        "failed" | "stopped" => Ok(Look::Failed(format!(
            "the speech run {name} {}: {}",
            state.state, state.message
        ))),
        _ => Ok(Look::Going(format!(
            "training {name}: {}",
            if state.message.is_empty() {
                state.state
            } else {
                state.message
            }
        ))),
    }
}

// ------------------------------------------------------------------------------------------------ the cheap model

/// At most this many held-out rows judge a fine-tuned cheap model (each costs a call to both models).
pub const CHEAP_JUDGE_ROWS: usize = 30;
/// ... and at least this many.
pub const CHEAP_JUDGE_LEAST: usize = 3;

fn cheap(st: &Store, home: &Path, s: &Settings) -> Result<Outcome> {
    let c = fusion_reads::cheap::load(home);
    if !c.on {
        return Ok(Outcome::Needs(
            "needs_setup",
            "the cheap model is off: turn it on in Settings › AI › Cheap model".into(),
        ));
    }
    if c.provider == "deepseek" || c.provider == "ollama" {
        return Ok(Outcome::Needs(
            "needs_setup",
            format!(
                "the cheap model is on {}, which can't fine-tune: point it at an OpenAI-compatible server that can \
                 (custom, the same server as your fine-tuning plugin), or fine-tune on Datasets › Fine-tune",
                c.provider
            ),
        ));
    }
    let place = if s.place.is_empty() {
        match crate::chat::places()
            .first()
            .and_then(|p| p["where"].as_str().map(str::to_string))
        {
            Some(p) => p,
            None => {
                return Ok(Outcome::Needs(
                    "needs_setup",
                    "there's no fine-tuning plugin: add one (such as the OpenAI-compatible one) in Settings › Plugins"
                        .into(),
                ));
            }
        }
    } else {
        s.place.clone()
    };
    let Some(version) = super::freeze(st, crate::prefer::SFT)? else {
        return Ok(Outcome::Needs(
            "needs_corrections",
            "no picks in Better answer? yet: pick some on /prefer".into(),
        ));
    };
    let ask = crate::chat::Ask {
        dataset: crate::prefer::SFT.into(),
        version,
        place: place.clone(),
        model: c.model_name(),
        epochs: None,
        suffix: "fusion-cheap".into(),
        system: crate::chat::SYSTEM.into(),
        name: format!("cheap-v{version}-{}", super::now() as u64),
    };
    let run = match crate::chat::start(st, home, &ask, false) {
        Ok(r) => r,
        Err(e) if e.message.contains("at least 10") => {
            return Ok(Outcome::Needs("needs_corrections", e.message));
        }
        Err(e) => return Err(e),
    };
    Ok(Outcome::Started(Judged {
        dataset: Some(crate::prefer::SFT.into()),
        version: Some(version),
        candidate: ask.name.clone(),
        report: json!({"where": place, "base_model": ask.model, "quote": run["quote"]}),
        note: Some(format!(
            "fine-tuning {} on {place} as {}; the loop judges it when it's done",
            ask.model, ask.name
        )),
        ..Judged::default()
    }))
}

/// The version's test rows: (input, output) each.
fn test_rows(
    st: &Store,
    home: &Path,
    dataset: &str,
    version: i64,
) -> Result<Vec<(String, String)>> {
    use fusion_datasets::{export, store as ds};
    let d = ds::find(st, dataset)?
        .ok_or_else(|| value_error(format!("there's no dataset '{dataset}'")))?;
    let v = ds::version(st, d.id, version)?
        .ok_or_else(|| value_error(format!("'{dataset}' has no version {version}")))?;
    let e = export::export(st, home, &d, &v, "jsonl")?;
    let jsonl = export::exporter("jsonl").ok_or_else(|| value_error("no JSON Lines exporter"))?;
    let Some(f) = e.files.iter().find(|f| f.split == "test") else {
        return Ok(Vec::new());
    };
    Ok(jsonl
        .read(&e.dir.join(&f.name))
        .map_err(value_error)?
        .into_iter()
        .filter_map(|r| {
            let i = r["input"].as_str().filter(|s| !s.trim().is_empty())?;
            let o = r["output"].as_str().filter(|s| !s.trim().is_empty())?;
            Some((i.to_string(), o.to_string()))
        })
        .collect())
}

/// Token F1 of an answer against the reference (SQuAD's, on lowercased words).
pub fn f1(answer: &str, reference: &str) -> f64 {
    let words = |s: &str| -> Vec<String> {
        s.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    };
    let (a, r) = (words(answer), words(reference));
    if a.is_empty() || r.is_empty() {
        return f64::from(u8::from(a.is_empty() && r.is_empty()));
    }
    let mut left: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for w in &r {
        *left.entry(w.as_str()).or_default() += 1;
    }
    let mut same = 0usize;
    for w in &a {
        if let Some(n) = left.get_mut(w.as_str())
            && *n > 0
        {
            *n -= 1;
            same += 1;
        }
    }
    if same == 0 {
        return 0.0;
    }
    let p = same as f64 / a.len() as f64;
    let rc = same as f64 / r.len() as f64;
    2.0 * p * rc / (p + rc)
}

/// The cheap model's server asked, with `model` in place of its own.
fn ask_model(
    home: &Path,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
    model: &str,
    prompt: &str,
) -> Result<String> {
    if let Some(f) = *ASK.read().unwrap_or_else(PoisonError::into_inner) {
        return f(home, model, prompt);
    }
    let api = api.ok_or_else(|| needs_app("judging the cheap model"))?;
    let cfg = api.cfg()?;
    let mut c = fusion_reads::cheap::client_in(home, &cfg).map_err(|e| e.py())?;
    c.model = model.to_string();
    c.spend = Some(fusion_spend::Scope::default().with_source("learning"));
    let msg = Py::Dict(pycompat::Dict(vec![
        (Py::Str("role".into()), Py::Str("user".into())),
        (Py::Str("content".into()), Py::Str(prompt.into())),
    ]));
    c.chat(
        &[msg],
        None,
        None,
        None,
        Some(0.0),
        "learning: the cheap model judged",
    )
    .map(|r| r.content)
    .map_err(|e| e.py())
}

fn cheap_look(
    st: &Store,
    home: &Path,
    name: &str,
    r: &Run,
    api: Option<&std::sync::Arc<fusion_reads::api::Api>>,
) -> Result<Look> {
    crate::chat::resume(home);
    let Some(run) = crate::chat::read(home, name) else {
        return Ok(Look::Failed(format!("the fine-tuning run {name} is gone")));
    };
    let state = run["state"].as_str().unwrap_or("");
    let message = run["message"].as_str().unwrap_or("").to_string();
    match state {
        "done" => {}
        "failed" | "stopped" => {
            return Ok(Look::Failed(format!(
                "the fine-tuning run {name} {state}: {message}"
            )));
        }
        _ => return Ok(Look::Going(format!("fine-tuning {name}: {message}"))),
    }
    let tuned = run["model"].as_str().unwrap_or("").to_string();
    if tuned.is_empty() {
        return Ok(Look::Failed(format!("{name} finished without a model")));
    }
    let base_model = run["base"].as_str().unwrap_or("").to_string();
    let current_model = r
        .current
        .clone()
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| base_model.clone());
    let version = r.version.or_else(|| run["version"].as_i64()).unwrap_or(0);
    let rows: Vec<(String, String)> = test_rows(st, home, crate::prefer::SFT, version)?
        .into_iter()
        .take(CHEAP_JUDGE_ROWS)
        .collect();
    if rows.len() < CHEAP_JUDGE_LEAST {
        return Ok(Look::Failed(format!(
            "{tuned} is ready, but version {version} of {} has {} held-out rows to judge it by (at least \
             {CHEAP_JUDGE_LEAST}): pick more on Better answer?, or try it on Datasets › Fine-tune › Evals",
            crate::prefer::SFT,
            rows.len()
        )));
    }
    let mut sides = [0.0f64; 2];
    let mut examples = Vec::new();
    for (input, output) in &rows {
        let mut got = [String::new(), String::new()];
        for (k, model) in [&current_model, &tuned].into_iter().enumerate() {
            let a = ask_model(home, api, model, input)?;
            sides[k] += f1(&a, output);
            got[k] = a;
        }
        if examples.len() < 5 {
            examples.push(
                json!({"input": input, "reference": output, "current": got[0], "tuned": got[1]}),
            );
        }
    }
    let n = rows.len() as f64;
    let (cur, cand) = (sides[0] / n, sides[1] / n);
    Ok(Look::Judged(Judged {
        candidate: tuned.clone(),
        current: Some(cur),
        cand: Some(cand),
        base: (current_model == base_model).then_some(cur),
        report: json!({"report": {"metric": "answer overlap (F1)", "current": cur, "after": cand,
                                  "held_out": rows.len(), "current_model": current_model, "tuned_model": tuned},
                       "examples": examples, "run": name}),
        ..Judged::default()
    }))
}
