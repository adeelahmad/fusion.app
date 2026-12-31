//! What a small model learns from a task: the words it's asked with ([`fusion_pilot::run::prompt`], the same ones as
//! when it works), and the line that is the right answer.
//!
//! A lesson keeps the screen as it was, so it can be asked again in newer words after an update. What a password
//! field held was never read, so it isn't in one.

use fusion_pilot::run::{self, Did, MOST_SHOWN, Now};
use fusion_pilot::screen::tidy;
use fusion_pilot::step::{self, Said};
use fusion_pilot::{Screen, Step};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Where a lesson came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum From {
    /// The person did it while recording.
    #[default]
    Shown,
    /// The person put it right when Fusion couldn't find the thing.
    Corrected,
    /// Fusion did it, and the task went through.
    Done,
    /// Made up, on an invented Mac.
    Practice,
}

/// One moment of a task: what was asked, what had been done, what was on the screen, and the right next step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lesson {
    pub task: String,
    pub did: Vec<Step>,
    /// What the last of them changed on the screen, as fusion-pilot says it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<String>,
    /// What each step before the last one changed ([`follows`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Vec<String>>,
    pub screen: Screen,
    /// None: it was finished.
    pub step: Option<Step>,
    /// What was still to do from here, in a few words ([`left`]).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub left: String,
    /// What was answered at the end, when the task was a question.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub answer: String,
    #[serde(default)]
    pub from: From,
    /// The task it's from, and when.
    #[serde(default)]
    pub routine: String,
    #[serde(default)]
    pub at: i64,
}

/// What `steps` do, in a few words: what's left of a task, as a model says it before its next step. What is typed isn't
/// in it, only where.
pub fn left(steps: &[Step]) -> String {
    const MOST: usize = 3;
    let mut said: Vec<String> = steps
        .iter()
        .filter_map(|s| match s {
            Step::Open { app } => Some(format!("open {app}")),
            Step::Press { on, .. } => Some(format!("press {}", tidy(&on.name, 40))),
            Step::Type { on: Some(on), .. } => Some(format!("fill in {}", tidy(&on.name, 40))),
            Step::Type { on: None, .. } => Some("type the text".into()),
            Step::Keys { keys } => Some(format!("press {keys}")),
            Step::Menu { path } => path.last().map(|p| format!("choose {}", tidy(p, 40))),
            Step::Scroll { .. } | Step::Wait { .. } => None,
        })
        .collect();
    let more = said.len() > MOST;
    said.truncate(MOST);
    if more {
        said.push("the rest".into());
    }
    said.join(", ")
}

/// What each step changed, in the lessons of one task in the order they were done: a model is shown it for every step.
pub fn follows(all: &mut [Lesson]) {
    for i in 1..all.len() {
        let mut effects = all[i - 1].effects.clone();
        if !all[i - 1].did.is_empty() {
            effects.push(all[i - 1].changed.clone());
        }
        // (one that was left out would shift the rest)
        if all[i].did.len() == all[i - 1].did.len() + 1 {
            all[i].effects = effects;
        }
    }
}

/// A step as the line a model writes for it, about a list that shows `shown`. None: what it's done to isn't in the
/// list, or it isn't for a model to do (a password).
pub fn line(s: &Step, screen: &Screen, shown: &[usize]) -> Option<String> {
    let called = |on| {
        let i = screen.find(on)?;
        let k = shown.iter().position(|s| *s == i)?;
        screen.labels(shown).get(k).map(|l| format!("\"{l}\""))
    };
    match s {
        Step::Open { app } => Some(format!("open {app}")),
        // (a model can only press once, with the main button)
        Step::Press { on, .. } if *s == Step::press(on.clone()) => {
            Some(format!("press {}", called(on)?))
        }
        Step::Type {
            on: Some(on),
            text,
            secret: false,
            ..
        } => Some(format!(
            "type \"{}\" in {}",
            text.replace('\n', "\\n"),
            called(on)?
        )),
        Step::Keys { keys } => Some(format!("keys {keys}")),
        Step::Menu { path } => Some(format!("menu {}", path.join(" > "))),
        Step::Scroll { way, .. } => Some(format!(
            "scroll {}",
            if *way == fusion_pilot::Way::Up {
                "up"
            } else {
                "down"
            }
        )),
        _ => None,
    }
}

/// The most things of a screen a lesson keeps, and the most characters of what a field holds.
const MOST_KEPT: usize = 120;
const MOST_HELD: usize = 200;

impl Lesson {
    /// With what's different from the screen `before` the last step.
    pub fn after(mut self, before: Option<&Screen>) -> Lesson {
        self.changed = before.map(|b| self.screen.changes(b)).unwrap_or_default();
        self
    }

    /// Only what a lesson needs of the screen: the things a model would be shown, and the one that was right.
    pub fn trimmed(mut self) -> Lesson {
        let right = match &self.step {
            Some(Step::Press { on, .. } | Step::Type { on: Some(on), .. }) => self.screen.find(on),
            _ => None,
        };
        let mut keep = self.screen.shown(&self.task, MOST_KEPT);
        keep.extend(right);
        keep.sort_unstable();
        keep.dedup();
        let mut s = Screen {
            elements: keep
                .iter()
                .map(|i| self.screen.elements[*i].clone())
                .collect(),
            ..self.screen
        };
        // (which of several with one name it is may be another number now)
        let now = right.and_then(|r| s.target_of(keep.iter().position(|k| *k == r)?));
        if let (Some(now), Some(Step::Press { on, .. } | Step::Type { on: Some(on), .. })) =
            (now, &mut self.step)
        {
            *on = now;
        }
        for e in &mut s.elements {
            if e.value.chars().count() > MOST_HELD {
                e.value = e.value.chars().take(MOST_HELD).collect();
            }
        }
        // (which login a step signs in with is nothing to learn)
        for step in self.did.iter_mut().chain(&mut self.step) {
            if let Step::Type { from, .. } = step {
                *from = None;
            }
        }
        self.screen = s;
        self
    }

    fn asked(&self, apps: &[String]) -> (Vec<Value>, Vec<usize>) {
        let shown = self.screen.shown(&self.task, MOST_SHOWN);
        let last = self.did.len().saturating_sub(1);
        let did: Vec<Did> = self
            .did
            .iter()
            .enumerate()
            .map(|(i, s)| Did {
                step: s.clone(),
                line: String::new(),
                changed: if i == last {
                    Some(self.changed.clone())
                } else {
                    self.effects.get(i).cloned()
                },
            })
            .collect();
        let now = Now {
            task: &self.task,
            whole: "",
            did: &did,
            screen: &self.screen,
            shown: &shown,
            hints: &run::hints(&self.task, &did, &self.screen, &shown, apps),
            wrong: "",
        };
        let messages = vec![
            json!({"role": "system", "content": run::system(apps)}),
            json!({"role": "user", "content": now.prompt()}),
        ];
        (messages, shown)
    }

    /// What the model is asked, as chat messages.
    pub fn question(&self, apps: &[String]) -> Vec<Value> {
        self.asked(apps).0
    }

    /// What's asked and the right answer, as chat messages to learn from. None: it can't be put to a model.
    pub fn messages(&self, apps: &[String]) -> Option<Vec<Value>> {
        let (mut m, shown) = self.asked(apps);
        let right = match &self.step {
            Some(s) => {
                let next = line(s, &self.screen, &shown)?;
                // (kept before this was: only the step)
                if self.left.is_empty() {
                    format!("Next: {next}")
                } else {
                    format!("Left: {}\nNext: {next}", self.left)
                }
            }
            None => format!(
                "Left: nothing\nNext: done {}",
                self.answer.replace('\n', " ")
            )
            .trim()
            .to_string(),
        };
        m.push(json!({"role": "assistant", "content": right}));
        Some(m)
    }

    /// Whether a model's reply is the right next step.
    pub fn right(&self, reply: &str) -> bool {
        let shown = self.screen.shown(&self.task, MOST_SHOWN);
        match (step::read(reply, &self.screen, &shown), &self.step) {
            (Ok(Said::Done(_)), None) => true,
            (Ok(Said::Step(got)), Some(want)) => self.alike(&got, want),
            _ => false,
        }
    }

    fn alike(&self, a: &Step, b: &Step) -> bool {
        let there = |t| self.screen.find(t);
        match (a, b) {
            (Step::Press { on: x, .. }, Step::Press { on: y, .. }) => {
                there(x).is_some() && there(x) == there(y)
            }
            (
                Step::Type {
                    on: Some(x),
                    text: s,
                    ..
                },
                Step::Type {
                    on: Some(y),
                    text: t,
                    ..
                },
            ) => {
                there(x).is_some()
                    && there(x) == there(y)
                    && fusion_pilot::screen::plain(s) == fusion_pilot::screen::plain(t)
            }
            (Step::Open { app: x }, Step::Open { app: y }) => {
                fusion_pilot::screen::plain(x) == fusion_pilot::screen::plain(y)
            }
            _ => a == b,
        }
    }
}
