//! Between Record and Stop: the listening itself, and what it came to until it's saved or thrown away. All of it is in
//! memory: nothing is written before the person has seen the steps and saves them.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use fusion_routines::ears::{self, Ears, invented as someone};
use fusion_routines::heard;
use fusion_routines::lesson::{From, Lesson, follows, left};
use fusion_routines::listen::Listener;
use fusion_routines::routine::{self, Line, MOST_STEPS, Routine};
use fusion_routines::{Screen, Step};
use serde_json::{Value, json};

use super::{OWN, held};
use crate::dictionary::now;

/// A recording nobody stopped ends by itself after this long.
const LONGEST: Duration = Duration::from_secs(30 * 60);

/// What a recording, or a try, came to.
#[derive(Debug, Clone, Default)]
pub struct Draft {
    pub goal: String,
    pub lines: Vec<Line>,
    /// The screen before each step, by the step's number, and the one at the end.
    pub screens: BTreeMap<usize, Screen>,
    pub end: Option<Screen>,
    /// What was answered at the end of a try.
    pub answer: String,
    pub seconds: u64,
    /// Why it ended by itself, or what was left out, in words.
    pub note: String,
    /// Fusion found the way itself (a try), rather than being shown.
    pub tried: bool,
}

impl Draft {
    /// What an agent learns from it, with the steps as they were saved.
    pub fn lessons(&self, r: &Routine) -> Vec<Lesson> {
        let mut did: Vec<Step> = Vec::new();
        let mut out = Vec::new();
        let mut last: Option<&Screen> = None;
        let one = |did: &[Step], last: Option<&Screen>, screen: &Screen, to_do: &[Line]| {
            let step = to_do.first().map(|l| l.step.clone());
            let to_do: Vec<Step> = to_do.iter().map(|l| l.step.clone()).collect();
            Lesson {
                left: left(&to_do),
                task: r.goal.clone(),
                did: did.to_vec(),
                changed: Vec::new(),
                effects: Vec::new(),
                screen: screen.clone(),
                answer: if step.is_none() {
                    self.answer.clone()
                } else {
                    String::new()
                },
                step,
                from: if self.tried { From::Done } else { From::Shown },
                routine: r.id.clone(),
                at: now(),
            }
            .after(last)
            .trimmed()
        };
        for (i, l) in r.steps.iter().enumerate() {
            if let Some(s) = self.screens.get(&l.n) {
                out.push(one(&did, last, s, &r.steps[i..]));
                last = Some(s);
            }
            did.push(l.step.clone());
        }
        if let Some(s) = &self.end
            && !did.is_empty()
        {
            out.push(one(&did, last, s, &[]));
        }
        follows(&mut out);
        out
    }
}

struct On {
    stop: Arc<AtomicBool>,
    since: Instant,
    goal: String,
    /// The steps so far, for the person to see.
    so_far: Arc<Mutex<Vec<String>>>,
}

enum Rec {
    Off,
    On(On),
    Check(Box<Draft>),
}

static NOW: Mutex<Rec> = Mutex::new(Rec::Off);

pub fn on() -> bool {
    matches!(*held(&NOW), Rec::On(_))
}

pub fn draft() -> Option<Draft> {
    match &*held(&NOW) {
        Rec::Check(d) => Some((**d).clone()),
        _ => None,
    }
}

/// Something to look at before it's kept (a try that went through).
pub fn show(d: Draft) {
    let mut n = held(&NOW);
    if !matches!(*n, Rec::On(_)) {
        *n = Rec::Check(Box::new(d));
    }
}

pub fn state() -> Value {
    match &*held(&NOW) {
        Rec::Off => json!({"state": "off"}),
        Rec::On(o) => json!({
            "state": "on", "goal": o.goal, "seconds": o.since.elapsed().as_secs(),
            "said": *held(&o.so_far),
        }),
        Rec::Check(d) => json!({
            "state": "check", "goal": d.goal, "seconds": d.seconds, "note": d.note, "tried": d.tried,
            "lines": d.lines.iter().map(super::line_json).collect::<Vec<_>>(),
        }),
    }
}

/// Throws away what was recorded; a recording going on ends, and is thrown away too.
pub fn forget() {
    let mut n = held(&NOW);
    if let Rec::On(o) = &*n {
        o.stop.store(true, Ordering::Relaxed);
    }
    *n = Rec::Off;
}

pub fn start(goal: &str) -> Result<(), String> {
    let mut n = held(&NOW);
    if matches!(*n, Rec::On(_)) {
        return Err("It's recording already.".into());
    }
    let (to, from) = mpsc::channel();
    let ears: Box<dyn Ears> = match super::invented() {
        Some(file) => {
            let does: Vec<Step> = std::fs::read(&file)
                .map_err(|e| format!("{}: {e}", file.display()))
                .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))?;
            Box::new(someone::person(
                fusion_pilot::desk::fake::Shared,
                does,
                Duration::from_millis(60),
                to,
            ))
        }
        None => ears::listen(to)?,
    };
    let on = On {
        stop: Arc::new(AtomicBool::new(false)),
        since: Instant::now(),
        goal: goal.to_string(),
        so_far: Arc::default(),
    };
    let (stop, so_far, since, goal) = (
        on.stop.clone(),
        on.so_far.clone(),
        on.since,
        on.goal.clone(),
    );
    std::thread::Builder::new()
        .name("recording steps".into())
        .spawn(move || {
            let d = hear(ears, &from, &stop, &so_far, since, goal);
            let mut n = held(&NOW);
            // (thrown away meanwhile, or another one is on: this one is nobody's)
            if matches!(&*n, Rec::On(o) if Arc::ptr_eq(&o.stop, &stop)) {
                *n = Rec::Check(Box::new(d));
            }
        })
        .map_err(|e| format!("Recording couldn't start: {e}"))?;
    *n = Rec::On(on);
    Ok(())
}

fn hear(
    mut ears: Box<dyn Ears>,
    from: &mpsc::Receiver<fusion_routines::listen::Came>,
    stop: &AtomicBool,
    so_far: &Mutex<Vec<String>>,
    since: Instant,
    goal: String,
) -> Draft {
    let mut note = String::new();
    let mut desk = match crate::pilot::here() {
        Ok(d) => d,
        Err(why) => {
            return Draft {
                goal,
                note: why,
                ..Draft::default()
            };
        }
    };
    let mut l = Listener::new(&OWN);
    let mut told: Option<(usize, Instant)> = None;
    l.listen(desk.as_mut(), from, &mut |l| {
        let had = l.heard.len();
        if told.is_none_or(|(n, at)| n != had && at.elapsed() > Duration::from_millis(300)) {
            *held(so_far) = heard::steps(&l.heard, &OWN)
                .iter()
                .map(|s| s.step.said())
                .collect();
            told = Some((had, Instant::now()));
        }
        let long = since.elapsed() > LONGEST;
        if long || l.full {
            note = "It was stopped by itself: a recording is up to half an hour. Show a longer task in parts.".into();
        }
        if long || l.full || stop.load(Ordering::Relaxed) {
            ears.stop();
        }
    });
    let mut all = heard::steps(&l.heard, &OWN);
    if all.len() > MOST_STEPS {
        all.truncate(MOST_STEPS);
        note = format!("Only the first {MOST_STEPS} steps are here. Show a longer task in parts.");
    }
    let end = desk
        .look()
        .ok()
        .filter(|s| !fusion_routines::play::is_own(s, &OWN));
    let mut d = Draft {
        goal,
        seconds: since.elapsed().as_secs(),
        note,
        end,
        ..Draft::default()
    };
    for (i, s) in all.into_iter().enumerate() {
        let mut turned = None;
        if let Some(screen) = l.screens.range(..=s.from).next_back() {
            turned = routine::turned(&s.step, screen.1);
            d.screens.insert(i + 1, (**screen.1).clone());
        }
        d.lines.push(Line {
            n: i + 1,
            step: s.step,
            turned,
        });
    }
    d
}

/// Stops, and waits until the steps are there to look at.
pub fn stop() -> Result<(), String> {
    let stop = match &*held(&NOW) {
        Rec::On(o) => o.stop.clone(),
        Rec::Check(_) => return Ok(()),
        Rec::Off => return Err("Nothing is being recorded.".into()),
    };
    stop.store(true, Ordering::Relaxed);
    let began = Instant::now();
    while on() {
        if began.elapsed() > Duration::from_secs(20) {
            return Err("It's still reading the last screen. Try again in a moment.".into());
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    Ok(())
}
