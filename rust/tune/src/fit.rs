//! Training an adapter from the answers, end to end (ADR-034): the answers split by anchor (test held out, val to pick
//! the step, train), the graph's free labels added to train only, the vectors the base model gave (embedded again only
//! for pairs picked under another model), distractors from the index, the training, the evaluation before and after,
//! and the adapter saved. Search by meaning doesn't change: the owner switches it with [`crate::adapter::switch`].

use std::collections::HashSet;
use std::path::Path;

use fusion_catalogue::Store;
use fusion_config::Result;
use serde::Serialize;
use serde_json::json;

use crate::eval::{self, Report};
use crate::sources::{self, Embed};
use crate::store::{self, value_error};
use crate::train::{self, Example, Options};

/// The fewest answers of the owner's to train on: similar and not similar each.
pub const MIN_EACH: usize = 8;
/// ... and similar pairs held out to judge it by.
pub const MIN_HELD: usize = 2;
/// How much a free label from the graph counts, against an answer of the owner's.
pub const GRAPH_WEIGHT: f32 = 0.3;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Answers {
    pub train: usize,
    pub val: usize,
    pub test: usize,
    pub graph: usize,
    pub distractors: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Fitted {
    pub name: String,
    pub base: String,
    pub dim: usize,
    pub answers: Answers,
    pub report: Report,
    pub steps: usize,
    pub best_step: usize,
    pub first_loss: f64,
    pub last_loss: f64,
    pub path: String,
    /// The adapter in use when it was trained, judged on the same held-out answers ([`fit_against`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current: Option<eval::Side>,
    /// How sure the new one is better than what is in use on those answers ([`eval::sure_pairs`]).
    pub sure: f64,
}

/// Trains adapter `name` for `base` (the model rag's settings choose, as `embed` gives its vectors).
pub fn fit(
    st: &Store,
    home: &Path,
    base: &str,
    embed: Embed,
    name: &str,
    opts: &Options,
) -> Result<Fitted> {
    fit_against(st, home, base, embed, name, opts, &[], None)
}

/// [`fit`], with the adapter in use now (`current`, its weights) judged on the same held-out answers as the new one,
/// so the learning loop (ADR-103) can say whether the new one is better than what is in use. `extra` is learned from as
/// well, and never judged by (questions Fusion wrote, ADR-184).
#[expect(
    clippy::too_many_arguments,
    reason = "a training, its data and what it is judged against"
)]
pub fn fit_against(
    st: &Store,
    home: &Path,
    base: &str,
    embed: Embed,
    name: &str,
    opts: &Options,
    extra: &[Example],
    current: Option<&[f32]>,
) -> Result<Fitted> {
    store::check_name(name)?;
    if store::adapter(st, name)?.is_some() || crate::adapter::folder(home, name).exists() {
        return Err(fusion_config::PyError::new(
            "FileExistsError",
            format!("there's already an adapter called {name}"),
        ));
    }
    let mut all = store::answered(st)?;
    // pairs picked under another model: their vectors from this one, from the text the owner saw
    let stale: Vec<usize> = (0..all.len())
        .filter(|&k| all[k].model != base || all[k].a_vec.is_empty() || all[k].b_vec.is_empty())
        .collect();
    if !stale.is_empty() {
        let mut texts = Vec::new();
        for &k in &stale {
            texts.push(all[k].a_text.clone());
            texts.push(all[k].b_text.clone());
        }
        let vecs = embed(&texts)?;
        for (n, &k) in stale.iter().enumerate() {
            all[k].a_vec = vecs.get(2 * n).cloned().unwrap_or_default();
            all[k].b_vec = vecs.get(2 * n + 1).cloned().unwrap_or_default();
        }
    }
    let dim = all
        .iter()
        .map(|a| a.a_vec.len())
        .find(|&d| d > 0)
        .ok_or_else(|| value_error(not_enough(0, 0, 0)))?;
    let example = |a: &store::Answered| Example {
        a: a.a_vec.clone(),
        b: a.b_vec.clone(),
        similar: a.similar,
        weight: if a.owner { 1.0 } else { GRAPH_WEIGHT },
        a_key: a.a_ref.clone(),
        b_key: a.b_ref.clone(),
    };
    let (mut tr, mut va, mut te) = (Vec::new(), Vec::new(), Vec::new());
    let mut graph = 0usize;
    for a in all
        .iter()
        .filter(|a| a.a_vec.len() == dim && a.b_vec.len() == dim)
    {
        match (store::split_of(&a.a_ref), a.owner) {
            ("test", true) => te.push(example(a)),
            ("val", true) => va.push(example(a)),
            ("train", owner) => {
                graph += usize::from(!owner);
                tr.push(example(a));
            }
            // a free label whose anchor is held out stays out of training
            _ => {}
        }
    }
    let owner_tr: Vec<&Example> = tr.iter().filter(|e| e.weight >= 1.0).collect();
    let yes = owner_tr.iter().filter(|e| e.similar).count();
    let no = owner_tr.len() - yes;
    let held = te.iter().filter(|e| e.similar).count();
    if yes < MIN_EACH || no < MIN_EACH || held < MIN_HELD {
        return Err(value_error(not_enough(yes, no, held)));
    }
    tr.extend(extra.iter().filter(|e| e.a.len() == dim).cloned());
    // distractors: passages of the index no answer names
    let named: HashSet<String> = all
        .iter()
        .flat_map(|a| [a.a_ref.clone(), a.b_ref.clone()])
        .collect();
    let distractors: Vec<Vec<f32>> = sources::passages(st, home, base, 500, 1, &named)?
        .into_iter()
        .map(|p| p.vec)
        .filter(|v| v.len() == dim)
        .collect();
    // room for the training under Fusion's memory limit (ADR-053): full batch on the CPU, so the pairs, the
    // in-batch scores and the weights with AdamW's two moments, and a margin
    let (n, d) = (tr.len() as u64, dim as u64);
    let need = (4 * n * d + 4 * n * n + 8 * d * d) * 4 + 64 * fusion_memory::MIB;
    let _room = fusion_memory::admit(
        "training the embedding adapter",
        need,
        std::time::Duration::from_secs(5 * 60),
    )
    .map_err(|e| value_error(e.to_string()))?;
    let trained = train::train(dim, &tr, &va, opts).map_err(value_error)?;
    let report = eval::report(&trained.weight, dim, &te, &distractors);
    let current = current.filter(|w| w.len() == dim * dim);
    let sure = eval::sure_pairs(current, Some(&trained.weight), dim, &te);
    let current = current.map(|w| eval::side(Some(w), dim, &te, &distractors));
    let answers = Answers {
        train: tr.len(),
        val: va.len(),
        test: te.len(),
        graph,
        distractors: distractors.len(),
    };
    let about = json!({
        "answers": answers,
        "report": report,
        "training": {"steps": trained.steps, "best_step": trained.best_step, "first_loss": trained.first_loss,
                     "last_loss": trained.last_loss, "lr": opts.lr, "pull": opts.pull,
                     "temperature": opts.temperature, "scale": opts.scale},
    });
    let path = crate::adapter::save(home, name, base, dim, &trained.weight, &about)?;
    store::put_adapter(
        st,
        name,
        base,
        dim,
        &path.to_string_lossy(),
        &json!(answers),
        &json!(report),
    )?;
    Ok(Fitted {
        name: name.to_string(),
        base: base.to_string(),
        dim,
        answers,
        report,
        steps: trained.steps,
        best_step: trained.best_step,
        first_loss: trained.first_loss,
        last_loss: trained.last_loss,
        path: path.to_string_lossy().into_owned(),
        current,
        sure,
    })
}

fn not_enough(yes: usize, no: usize, held: usize) -> String {
    format!(
        "not enough answers to train yet: {yes} similar and {no} not similar to learn from (at least {MIN_EACH} of \
         each), {held} similar held out to judge it by (at least {MIN_HELD}); answer a few more pairs"
    )
}
