//! A model taught by another part of the app in the learning loop (ADR-184): frozen examples, a training that stops
//! and carries on, judged on held-out examples, used only when it's surely better, rolled back.

use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;

use fusion_catalogue::Store;
use fusion_config::Result;

use super::fixture;
use crate::eval;
use crate::learn::teacher::{self, Job, Taught, Teacher};
use crate::learn::{self, Loop, TurnOptions, Why};

#[derive(Default)]
struct Fake {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    examples: i64,
    /// Trainings still stopped on the way before the next is done.
    pauses: usize,
    carried_on: Vec<Option<String>>,
    trained: usize,
    using: Option<String>,
    missing: bool,
    practises: bool,
    /// What the run said while it trained, once it told how far it was.
    seen: Option<String>,
    /// The held-out scores of what it trains.
    good: Vec<f64>,
}

impl Teacher for Fake {
    fn dataset(&self) -> &'static str {
        "ask-requests"
    }
    fn corrections(&self, _: &Store, _: &Path) -> Result<i64> {
        Ok(self.state.lock().unwrap().examples)
    }
    fn ready(&self, _: &Store, _: &Path) -> Option<String> {
        self.state
            .lock()
            .unwrap()
            .missing
            .then(|| "Ask's model isn't downloaded yet".to_string())
    }
    fn practises(&self) -> bool {
        self.state.lock().unwrap().practises
    }
    fn train(&self, st: &Store, _: &Path, job: &Job) -> Result<Taught> {
        let mut s = self.state.lock().unwrap();
        s.carried_on.push(job.going_on.clone());
        let name = job.going_on.clone().unwrap_or_else(|| {
            s.trained += 1;
            format!("ask-{}", s.trained)
        });
        (job.far)("40 of 100 steps, about 2 hours left");
        (job.far)("41 of 100 steps"); // (too soon after the last)
        s.seen = learn::runs(st, Loop::Ask, 1)?.pop().and_then(|r| r.note);
        if s.pauses > 0 {
            s.pauses -= 1;
            return Ok(Taught::Paused {
                name,
                note: "40 of 100 steps".into(),
            });
        }
        Ok(Taught::Done(name))
    }
    fn score(
        &self,
        _: &Store,
        _: &Path,
        name: Option<&str>,
        _: Option<i64>,
        _: &dyn Fn() -> bool,
    ) -> Result<Vec<f64>> {
        let s = self.state.lock().unwrap();
        Ok(match name {
            None => vec![0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0],
            Some(_) => s.good.clone(),
        })
    }
    fn in_use(&self, _: &Path) -> Option<String> {
        self.state.lock().unwrap().using.clone()
    }
    fn switch(&self, _: &Store, _: &Path, name: Option<&str>) -> Result<()> {
        self.state.lock().unwrap().using = name.map(str::to_string);
        Ok(())
    }
}

#[test]
fn a_taught_model_stops_carries_on_and_is_judged() {
    let _alone = super::loops_alone();
    let h = fixture("teacher").unwrap();
    let st = h.api.store().unwrap();
    let home = h.home();
    let fake = Arc::new(Fake::default());
    assert!(teacher::set(Loop::Meaning, Some(fake.clone())).is_err());
    teacher::set(Loop::Ask, Some(fake.clone())).unwrap();
    assert!(learn::loops().contains(&Loop::Ask));
    assert_eq!(Loop::parse("ask"), Some(Loop::Ask));
    let turn = |again| {
        let opts = TurnOptions {
            again,
            ..TurnOptions::default()
        };
        learn::turn(&st, &home, Loop::Ask, Why::Auto, &opts, None).unwrap()
    };

    assert_eq!(turn(false).state, "needs_corrections");
    // one that practises by itself can be taught before that, when it's asked for
    {
        let mut s = fake.state.lock().unwrap();
        s.practises = true;
        s.missing = true;
    }
    assert_eq!(turn(false).state, "needs_corrections");
    let asked = learn::turn(
        &st,
        &home,
        Loop::Ask,
        Why::Manual,
        &TurnOptions::default(),
        None,
    );
    assert_eq!(asked.unwrap().state, "needs_setup");
    fake.state.lock().unwrap().examples = 30;
    let r = turn(false);
    assert_eq!(r.state, "needs_setup", "{r:?}");
    assert_eq!(r.note.as_deref(), Some("Ask's model isn't downloaded yet"));

    // stopped on the way, twice, then done: one run all along
    {
        let mut s = fake.state.lock().unwrap();
        s.missing = false;
        s.pauses = 2;
        s.good = vec![1.0; 8];
    }
    let a = turn(false);
    assert_eq!(a.state, "training", "{a:?}");
    assert_eq!(a.candidate.as_deref(), Some("ask-1"));
    assert_eq!(a.note.as_deref(), Some("40 of 100 steps"));
    // while it trained, the run said how far it was
    let seen = fake.state.lock().unwrap().seen.clone();
    assert_eq!(seen.as_deref(), Some("40 of 100 steps, about 2 hours left"));
    let mut ask = serde_json::Map::new();
    ask.insert("switch".into(), "auto".into());
    ask.insert("runs_a_day".into(), 10.into());
    learn::set_settings(&st, Loop::Ask, &ask).unwrap();
    assert_eq!(turn(false).id, a.id);
    let done = turn(false);
    assert_eq!(done.id, a.id);
    assert_eq!(done.state, "switched", "{done:?}");
    assert_eq!(done.base_score, Some(0.5));
    assert_eq!(done.candidate_score, Some(1.0));
    assert_eq!(
        fake.state.lock().unwrap().carried_on,
        vec![None, Some("ask-1".into()), Some("ask-1".into())]
    );
    assert_eq!(learn::in_use(&home, Loop::Ask).as_deref(), Some("ask-1"));

    // back to the model as it comes
    let back = learn::rollback(&st, &home, Loop::Ask, None).unwrap();
    assert_eq!(back.state, "rolled_back");
    assert_eq!(learn::in_use(&home, Loop::Ask), None);

    // better by one example of eight: that could be luck, so it waits although it may switch by itself
    {
        let mut s = fake.state.lock().unwrap();
        s.examples = 60;
        s.good = vec![1.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0];
    }
    let luck = turn(false);
    assert_eq!(luck.state, "waiting", "{luck:?}");
    assert!(luck.note.unwrap().contains("luck"));

    // too few held-out examples
    {
        let mut s = fake.state.lock().unwrap();
        s.examples = 90;
        s.good = vec![1.0; 3];
    }
    assert_eq!(turn(false).state, "failed");
    teacher::set(Loop::Ask, None).unwrap();
    assert!(!learn::loops().contains(&Loop::Ask));
}

#[test]
fn two_taught_models_dont_mix() {
    let _alone = super::loops_alone();
    let h = fixture("teachers").unwrap();
    let (st, home) = (h.api.store().unwrap(), h.home());
    let of = |examples, good: &[f64]| {
        let f = Arc::new(Fake::default());
        {
            let mut s = f.state.lock().unwrap();
            (s.examples, s.good) = (examples, good.to_vec());
        }
        f
    };
    let (ask, agent) = (of(0, &[]), of(30, &[1.0; 8]));
    assert_eq!(Loop::parse("agent"), None, "not before it has a teacher");
    teacher::set(Loop::Ask, Some(ask.clone())).unwrap();
    teacher::set(Loop::Agent, Some(agent.clone())).unwrap();
    assert_eq!(Loop::parse("agent"), Some(Loop::Agent));
    let opts = TurnOptions::default();
    let r = learn::turn(&st, &home, Loop::Agent, Why::Auto, &opts, None).unwrap();
    // (a better one waits for the person, unless they chose otherwise)
    assert_eq!(r.state, "waiting", "{r:?}");
    assert_eq!(agent.state.lock().unwrap().using, None);
    assert_eq!(ask.state.lock().unwrap().trained, 0);
    let r = learn::turn(&st, &home, Loop::Ask, Why::Auto, &opts, None).unwrap();
    assert_eq!(r.state, "needs_corrections");
    teacher::set(Loop::Ask, None).unwrap();
    assert!(learn::loops().contains(&Loop::Agent) && !learn::loops().contains(&Loop::Ask));
    teacher::set(Loop::Agent, None).unwrap();
}

#[test]
fn how_sure_a_gain_is() {
    let old = vec![0.0; 40];
    assert!(eval::sure(&old, &vec![1.0; 40]) > 0.999);
    assert!((eval::sure(&old, &old) - 0.5).abs() < 1e-9);
    let mut mixed = vec![1.0; 20];
    mixed.extend(vec![-1.0; 20]);
    let p = eval::sure(&old, &mixed);
    assert!((0.4..0.6).contains(&p), "{p}");
    assert!(eval::sure(&old, &[1.0]) == 0.0);

    // pairs: an adapter that swaps the two axes' weight, on anchors where only the first axis tells
    let ex = |k: usize, similar: bool| crate::train::Example {
        a: vec![1.0, 0.0, 1.0],
        b: if similar {
            vec![1.0, 0.0, -0.2 * (k % 3) as f32]
        } else {
            vec![0.0, 1.0, 1.0]
        },
        similar,
        weight: 1.0,
        a_key: format!("a{k}"),
        b_key: format!("b{k}{similar}"),
    };
    let held: Vec<_> = (0..12).flat_map(|k| [ex(k, true), ex(k, false)]).collect();
    let better = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.01f32];
    let worse = [0.01, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0f32];
    assert!(eval::sure_pairs(Some(&worse), Some(&better), 3, &held) > 0.95);
    assert!(eval::sure_pairs(Some(&better), Some(&worse), 3, &held) < 0.05);
    assert!((eval::sure_pairs(Some(&better), Some(&better), 3, &held) - 0.5).abs() < 1e-9);
}
