//! Doing a task again, with the person in charge: they see each step, are asked before one that matters, type their
//! own passwords, and show Fusion what was meant when a thing isn't where it was.
//!
//! One place knows how it stands ([`Playing`]): the page and the menu bar read it, and answer through it.

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use fusion_pilot::run::{self, Broke, Event, Person};
use fusion_pilot::{Desk, Role, Screen, Step, Target};
use serde::Serialize;

use crate::lesson::{From, Lesson, follows, left};
use crate::routine::{Line, turned_now};

/// How long an answer is waited for.
pub const WAIT: Duration = Duration::from_secs(30 * 60);
/// Looks for a thing that isn't there yet, half a second apart.
pub const PATIENCE: usize = 20;
const HALF: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum State {
    #[default]
    Doing,
    /// Waiting for a yes or a no.
    Asking {
        question: String,
    },
    /// A thing isn't there: which of these was meant.
    Missing {
        app: String,
        window: String,
        /// What's there instead.
        there: Vec<Target>,
        /// The one it may be (a place in `there`).
        guess: Option<usize>,
    },
    /// The person types a password.
    Secret,
    /// A login comes from the person's password manager: they unlock it, or say yes, there.
    Login,
    Done,
    /// It says it's done, and its check at the end didn't find it so.
    Unsure {
        why: String,
    },
    Failed {
        why: String,
    },
    Stopped,
}

impl State {
    pub fn over(&self) -> bool {
        matches!(
            self,
            State::Done | State::Unsure { .. } | State::Failed { .. } | State::Stopped
        )
    }
}

/// What the person says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
    /// This one of `there` was meant.
    This(usize),
    /// Leave the step out this time.
    Skip,
    /// I've done it myself; go on with the next one.
    Mine,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Now {
    #[serde(flatten)]
    pub state: State,
    /// The step it's at (its place, from 0), and in words.
    pub at: usize,
    pub said: String,
    /// The steps done.
    pub done: usize,
    pub of: usize,
    #[serde(skip)]
    answer: Option<Answer>,
    #[serde(skip)]
    stop: bool,
}

#[derive(Default)]
pub struct Playing {
    now: Mutex<Now>,
    changed: Condvar,
}

impl Playing {
    pub fn new(of: usize) -> Arc<Playing> {
        let p = Playing::default();
        p.lock().of = of;
        Arc::new(p)
    }

    fn lock(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn now(&self) -> Now {
        self.lock().clone()
    }

    pub fn stop(&self) {
        self.lock().stop = true;
        self.changed.notify_all();
    }

    pub fn stopped(&self) -> bool {
        self.lock().stop
    }

    /// False: nothing was asked.
    pub fn answer(&self, a: Answer) -> bool {
        let mut n = self.lock();
        let fits = match (&n.state, &a) {
            (State::Asking { .. }, Answer::Yes | Answer::No) | (State::Secret, Answer::Mine) => {
                true
            }
            (State::Missing { there, .. }, Answer::This(i)) => *i < there.len(),
            (State::Missing { .. }, Answer::Skip | Answer::Mine) => true,
            _ => false,
        };
        if fits {
            n.answer = Some(a);
            self.changed.notify_all();
        }
        fits
    }

    /// It couldn't go on at all.
    pub fn fail(&self, why: &str) {
        self.set(|n| {
            n.state = State::Failed {
                why: why.to_string(),
            };
        });
    }

    fn set(&self, f: impl FnOnce(&mut Now)) {
        f(&mut self.lock());
        self.changed.notify_all();
    }

    /// Asks, and waits for the answer. None: it was stopped, or nobody answered.
    fn ask(&self, state: State) -> Option<Answer> {
        let mut n = self.lock();
        n.state = state;
        n.answer = None;
        self.changed.notify_all();
        let until = Instant::now() + WAIT;
        loop {
            if n.stop {
                return None;
            }
            if let Some(a) = n.answer.take() {
                n.state = State::Doing;
                self.changed.notify_all();
                return Some(a);
            }
            let left = until.checked_duration_since(Instant::now())?;
            n = self
                .changed
                .wait_timeout(n, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Waits until something changes from `was`, or for `most`.
    pub fn wait_change(&self, most: Duration, was: &dyn Fn(&Now) -> bool) -> Now {
        let n = self.lock();
        self.changed
            .wait_timeout_while(n, most, |n| was(n))
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .clone()
    }
}

/// What the app does for a task being done: tell the person elsewhere that they're needed (a notice, the phone).
pub trait Around {
    /// Fusion waits for the person. `question` is what it's about.
    fn needs(&mut self, state: &State, question: &str);
    /// Which of `there` was most likely meant, best guess of a model or a rule.
    fn guess(&mut self, _lesson: &Lesson, _there: &[Target]) -> Option<usize> {
        None
    }
    /// The words a password manager keeps, typed through `typing`.
    fn login(
        &mut self,
        _from: &str,
        _at: &mut dyn FnMut() -> fusion_pilot::desk::Place,
        _typing: &mut dyn FnMut(&str) -> Result<(), String>,
    ) -> Option<Result<(), String>> {
        None
    }
}

/// How it went, and what there is to learn from it.
#[derive(Debug, Clone, Default)]
pub struct Went {
    /// Every step with the thing it was really done to: the routine is put right with these.
    pub put_right: BTreeMap<usize, Target>,
    pub lessons: Vec<Lesson>,
    /// It went through to the end.
    pub whole: bool,
}

/// Whether this is Fusion itself: the person answered a question in it, and the task is elsewhere.
pub fn is_own(s: &Screen, own: &[&str]) -> bool {
    own.contains(&s.id.as_str()) || fusion_pilot::guard::is_fusion(s)
}

/// The desk with a memory: what was on the screen before each thing done, and the app that's worked in.
struct Watched<'a> {
    desk: &'a mut dyn Desk,
    own: &'a [&'a str],
    /// The app being worked in, by name.
    app: String,
    seen: Screen,
    before: Vec<(Screen, Step)>,
}

impl Watched<'_> {
    /// The screen, with the app being worked in back in front if Fusion is.
    fn screen(&mut self) -> Result<Screen, String> {
        let mut s = self.desk.look()?;
        if is_own(&s, self.own) && !self.app.is_empty() {
            self.desk.act(&Step::Open {
                app: self.app.clone(),
            })?;
            s = self.desk.look()?;
        }
        if !is_own(&s, self.own) {
            self.app.clone_from(&s.app);
        }
        self.seen.clone_from(&s);
        Ok(s)
    }
}

impl Desk for Watched<'_> {
    fn look(&mut self) -> Result<Screen, String> {
        self.screen()
    }
    fn act(&mut self, step: &Step) -> Result<(), String> {
        let before = self.screen()?;
        self.desk.act(step)?;
        self.before.push((before, step.clone()));
        Ok(())
    }
    fn type_secret(&mut self, on: &Target, text: &str) -> Result<(), String> {
        self.screen()?;
        self.desk.type_secret(on, text)
    }
    fn place(&mut self, on: &Target) -> fusion_pilot::desk::Place {
        // (the person said yes in Fusion: back to where it's going)
        let _ = self.screen();
        self.desk.place(on)
    }
    fn apps(&mut self) -> Vec<String> {
        self.desk.apps()
    }
}

struct Told<'a> {
    playing: &'a Playing,
    around: &'a mut dyn Around,
}

impl Person for Told<'_> {
    fn hear(&mut self, what: Event) {
        if let Event::Doing { said, .. } = what {
            self.playing.set(|n| n.said = said);
        }
    }
    fn allows(&mut self, question: &str) -> bool {
        let state = State::Asking {
            question: question.to_string(),
        };
        self.around.needs(&state, question);
        self.playing.ask(state) == Some(Answer::Yes)
    }
    fn stopped(&self) -> bool {
        self.playing.stopped()
    }
    fn login(
        &mut self,
        from: &str,
        at: &mut dyn FnMut() -> fusion_pilot::desk::Place,
        typing: &mut dyn FnMut(&str) -> Result<(), String>,
    ) -> Option<Result<(), String>> {
        self.playing.set(|n| n.state = State::Login);
        let went = self.around.login(from, at, typing);
        self.playing.set(|n| n.state = State::Doing);
        went
    }
}

/// A task to do: what it's for, its steps with their blanks filled, and where it's from.
pub struct Task<'a> {
    pub goal: &'a str,
    pub lines: &'a [Line],
    pub routine: &'a str,
    pub now: i64,
    /// Fusion's own apps.
    pub own: &'a [&'a str],
    /// Looks for a thing that isn't there yet, half a second apart ([`PATIENCE`]).
    pub patience: usize,
}

/// Whether the switch a step presses is how it was left when the task was shown. It's waited for if it isn't there yet.
fn already(
    line: &Line,
    step: &Step,
    patience: usize,
    desk: &mut Watched<'_>,
    stop: &Playing,
) -> bool {
    let (Some(want), Step::Press { on, .. }) = (line.turned, step) else {
        return false;
    };
    for i in 0..=patience {
        if stop.stopped() {
            return false;
        }
        let Ok(s) = desk.screen() else { return false };
        if s.find(on).is_some() {
            return turned_now(on, &s) == Some(want);
        }
        if i < patience {
            std::thread::sleep(HALF);
        }
    }
    false
}

/// Why a step that was done may not have worked: what it was done to shows nothing of it.
fn doubt(
    step: &Step,
    before: &Screen,
    last: bool,
    desk: &mut Watched<'_>,
    stop: &Playing,
) -> Option<String> {
    let on = match step {
        Step::Press { on, .. } if last && on.role == Role::Button => on,
        Step::Type {
            on: Some(on),
            text,
            secret: false,
            ..
        } if !text.trim().is_empty() => on,
        _ => return None,
    };
    // (an app may take a moment to show it)
    for _ in 0..4 {
        if stop.stopped() {
            return None;
        }
        let s = desk.screen().ok()?;
        let fine = match step {
            Step::Type { text, .. } => {
                let was = before.find(on).and_then(|i| before.elements.get(i));
                let is = s.find(on).and_then(|i| s.elements.get(i));
                // (a field that never says what's in it is no reason to doubt)
                match (was, is) {
                    (Some(w), Some(i)) => {
                        i.secret
                            || w.value != i.value
                            || i.value.trim() == text.trim()
                            || i.value.is_empty()
                    }
                    _ => true,
                }
            }
            _ => s.window != before.window || !s.changes(before).is_empty(),
        };
        if fine {
            return None;
        }
        std::thread::sleep(HALF);
    }
    Some(format!(
        "{}: nothing on the screen changed after it. Have a look at {}.",
        step.said(),
        before.app
    ))
}

/// Does it. The end is told in `playing` too.
pub fn play(
    task: &Task<'_>,
    desk: &mut dyn Desk,
    playing: &Playing,
    around: &mut dyn Around,
) -> Went {
    let mut steps: Vec<Step> = task.lines.iter().map(|l| l.step.clone()).collect();
    let mut went = Went::default();
    let mut desk = Watched {
        desk,
        own: task.own,
        app: String::new(),
        seen: Screen::default(),
        before: Vec::new(),
    };
    let mut from = 0;
    let mut doubts: Option<String> = None;
    let end = loop {
        // one at a time, so that the page says which it's at
        if from >= steps.len() {
            break match doubts {
                Some(why) => State::Unsure { why },
                None => State::Done,
            };
        }
        let said = steps[from].said();
        playing.set(|n| {
            (n.at, n.done, n.said) = (from, from, said);
            n.state = State::Doing;
        });
        if already(
            &task.lines[from],
            &steps[from],
            task.patience,
            &mut desk,
            playing,
        ) {
            from += 1;
            continue;
        }
        let did: Vec<Step> = desk.before.iter().map(|b| b.1.clone()).collect();
        let last = desk.before.last().map(|b| b.0.clone());
        let to_do = left(&steps[from..]);
        let lesson = |screen: &Screen, step: Step, why: From| {
            Lesson {
                task: task.goal.to_string(),
                did: did.clone(),
                changed: Vec::new(),
                effects: Vec::new(),
                screen: screen.clone(),
                step: Some(step),
                left: to_do.clone(),
                answer: String::new(),
                from: why,
                routine: task.routine.to_string(),
                at: task.now,
            }
            .after(last.as_ref())
        };
        let mut told = Told { playing, around };
        let one = std::slice::from_ref(&steps[from]);
        let before = desk.before.len();
        match run::play(one, 0, task.patience, &mut desk, &mut told) {
            Ok(()) => {
                // (what a password manager typed is no lesson)
                if let Some((s, step)) = desk.before.get(before..).and_then(<[_]>::last) {
                    went.lessons.push(lesson(s, step.clone(), From::Done));
                    let (s, step) = (s.clone(), step.clone());
                    let last = from + 1 == steps.len();
                    if doubts.is_none() {
                        doubts = doubt(&step, &s, last, &mut desk, playing);
                    }
                }
                from += 1;
            }
            Err(Broke::Missing {
                app, window, there, ..
            }) => {
                let guess =
                    around.guess(&lesson(&desk.seen, steps[from].clone(), From::Done), &there);
                let state = State::Missing {
                    app,
                    window,
                    there: there.clone(),
                    guess,
                };
                around.needs(
                    &state,
                    &format!("Fusion can't find this: {}.", steps[from].said()),
                );
                match playing.ask(state) {
                    Some(Answer::This(i)) => {
                        let Some(on) = there.get(i) else { continue };
                        if let Step::Press { on: o, .. }
                        | Step::Type { on: Some(o), .. }
                        | Step::Scroll { on: Some(o), .. } = &mut steps[from]
                        {
                            o.clone_from(on);
                        }
                        went.put_right.insert(task.lines[from].n, on.clone());
                        went.lessons
                            .push(lesson(&desk.seen, steps[from].clone(), From::Corrected));
                    }
                    Some(Answer::Skip | Answer::Mine) => from += 1,
                    _ => break State::Stopped,
                }
            }
            Err(Broke::Secret { .. }) => {
                around.needs(&State::Secret, "Type your password, then say so.");
                match playing.ask(State::Secret) {
                    Some(_) => from += 1,
                    None => break State::Stopped,
                }
            }
            Err(Broke::Failed { .. }) if playing.stopped() => break State::Stopped,
            Err(Broke::Failed { message, .. }) => break State::Failed { why: message },
            Err(Broke::Refused { .. } | Broke::Stopped { .. }) => break State::Stopped,
        }
    };
    went.whole = end == State::Done;
    if went.whole {
        if let Ok(s) = desk.screen() {
            let l = Lesson {
                task: task.goal.to_string(),
                did: desk.before.iter().map(|b| b.1.clone()).collect(),
                changed: Vec::new(),
                effects: Vec::new(),
                screen: s,
                step: None,
                left: String::new(),
                answer: String::new(),
                from: From::Done,
                routine: task.routine.to_string(),
                at: task.now,
            };
            went.lessons.push(l.after(desk.before.last().map(|b| &b.0)));
        }
    } else {
        // (what was put right is right all the same; the rest of a task that didn't go through may not be)
        went.lessons.retain(|l| l.from == From::Corrected);
    }
    playing.set(|n| {
        if end == State::Done {
            n.done = n.of;
        }
        n.state = end;
    });
    went
}

/// Lets a model find the way (`task` has no lines): the goal in, a step at a time, until it says it's done. What it did is in the lessons,
/// for the person to keep or not.
pub fn attempt(
    task: &Task<'_>,
    desk: &mut dyn Desk,
    mind: &mut dyn run::Mind,
    playing: &Playing,
    around: &mut dyn Around,
) -> (Vec<Lesson>, String) {
    let mut desk = Watched {
        desk,
        own: task.own,
        app: String::new(),
        seen: Screen::default(),
        before: Vec::new(),
    };
    let (end, _) = run::run(task.goal, &mut desk, mind, &mut Told { playing, around });
    let mut did: Vec<Step> = Vec::new();
    let mut lessons = Vec::new();
    let mut last: Option<Screen> = None;
    for (screen, step) in std::mem::take(&mut desk.before) {
        let l = Lesson {
            task: task.goal.to_string(),
            did: did.clone(),
            changed: Vec::new(),
            effects: Vec::new(),
            screen,
            step: Some(step.clone()),
            left: String::new(),
            answer: String::new(),
            from: From::Done,
            routine: task.routine.to_string(),
            at: task.now,
        }
        .after(last.as_ref());
        last = Some(l.screen.clone());
        lessons.push(l);
        did.push(step);
    }
    for (i, l) in lessons.iter_mut().enumerate() {
        l.left = left(&did[i..]);
    }
    follows(&mut lessons);
    let (state, answer) = match end {
        run::End::Done { answer } => (State::Done, answer),
        run::End::Unsure { answer, why } => (State::Unsure { why }, answer),
        run::End::Stuck { why } => (State::Failed { why }, String::new()),
        run::End::Refused { .. } | run::End::Stopped => (State::Stopped, String::new()),
    };
    playing.set(|n| {
        n.done = did.len();
        n.state = state;
    });
    (lessons, answer)
}
