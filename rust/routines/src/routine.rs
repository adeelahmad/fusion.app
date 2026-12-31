//! A task as it's kept, and the parts of it that change each time.
//!
//! A blank is written into a step's text as `{{to}}`. It's filled in before a step is done, so nothing that does
//! steps knows about them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use fusion_pilot::step::Side;
use fusion_pilot::{Role, Screen, Step, Target};

/// The most steps a task has.
pub const MOST_STEPS: usize = 200;

/// A step with its number, which stays when the others move.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub n: usize,
    pub step: Step,
    /// How a switch was left when the task was shown: one that's so already isn't pressed again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turned: Option<bool>,
}

/// How pressing `on` leaves it, by how it is on `screen` before. None: it's no switch.
pub fn turned(step: &Step, screen: &Screen) -> Option<bool> {
    let Step::Press {
        on,
        button: Side::Left,
        times: 1,
    } = step
    else {
        return None;
    };
    turned_now(on, screen).map(|is| !is)
}

/// Whether the switch `on` is on. None: it's no switch, or it isn't there.
pub fn turned_now(on: &Target, screen: &Screen) -> Option<bool> {
    let e = screen.elements.get(screen.find(on)?)?;
    match (e.role, e.value.as_str()) {
        (Role::Switch | Role::Checkbox, "on") => Some(true),
        (Role::Switch | Role::Checkbox, "off") => Some(false),
        _ => None,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Routine {
    pub id: String,
    pub title: String,
    /// What it's for, in the person's words: "Email the weekly report to {{to}}".
    pub goal: String,
    pub at: i64,
    pub steps: Vec<Line>,
    /// What each blank was filled with last, offered again.
    pub last: BTreeMap<String, String>,
    /// The agent learns from it: what was on the screen at each step was kept.
    pub learn: bool,
    /// How often it was done, and when and how it went last (`done`, `unsure`, `failed`, `stopped`).
    pub runs: u32,
    pub ran_at: i64,
    pub ran: String,
}

/// The names of the blanks in a text, in order.
pub fn blanks_in(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("{{") {
        rest = &rest[i + 2..];
        let Some(j) = rest.find("}}") else { break };
        let name = rest[..j].trim();
        if blank_ok(name) && !out.contains(&name) {
            out.push(name);
        }
        rest = &rest[j + 2..];
    }
    out
}

/// A blank's name: letters, digits, spaces, dashes and underscores.
pub fn blank_ok(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 40
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
}

/// Why a step can't be done again, in words for the person.
pub fn problem(s: &Step) -> Option<&'static str> {
    let nameless = match s {
        Step::Press { on, .. } | Step::Type { on: Some(on), .. } => on.name.trim().is_empty(),
        _ => false,
    };
    if nameless {
        return Some("Fusion couldn't tell what this is called. Give it a name, or remove it.");
    }
    s.wrong()
}

/// A text with its blanks filled. A blank nobody filled is the error.
pub fn fill(text: &str, with: &BTreeMap<String, String>) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("{{") {
        let after = &rest[i + 2..];
        let Some(j) = after.find("}}") else { break };
        let name = after[..j].trim();
        if blank_ok(name) {
            let v = with
                .get(name)
                .ok_or_else(|| format!("Say what goes in “{name}”."))?;
            out.push_str(&rest[..i]);
            out.push_str(v);
        } else {
            out.push_str(&rest[..i + 2 + j + 2]);
        }
        rest = &after[j + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

impl Routine {
    /// The blanks in it, in the order they come up.
    pub fn blanks(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let texts = self.steps.iter().filter_map(|l| match &l.step {
            Step::Type { text, .. } => Some(text.as_str()),
            _ => None,
        });
        for t in texts.chain([self.goal.as_str()]) {
            for b in blanks_in(t) {
                if !out.iter().any(|o| o == b) {
                    out.push(b.to_string());
                }
            }
        }
        out
    }

    /// Its steps with the blanks filled.
    pub fn filled(&self, with: &BTreeMap<String, String>) -> Result<Vec<Line>, String> {
        self.steps
            .iter()
            .map(|l| {
                let mut l = l.clone();
                if let Step::Type { text, .. } = &mut l.step {
                    *text = fill(text, with)?;
                }
                Ok(l)
            })
            .collect()
    }

    /// What it's for, with the blanks filled.
    pub fn goal(&self, with: &BTreeMap<String, String>) -> Result<String, String> {
        let said = if self.goal.trim().is_empty() {
            &self.title
        } else {
            &self.goal
        };
        fill(said, with)
    }

    /// What stops it from being done: the step, and why.
    pub fn problems(&self) -> Vec<(usize, &'static str)> {
        self.steps
            .iter()
            .filter_map(|l| Some((l.n, problem(&l.step)?)))
            .collect()
    }

    /// What a typed step writes becomes a blank called `name` (what it wrote is offered the next time).
    pub fn make_blank(&mut self, n: usize, name: &str) -> Result<(), String> {
        let name = name.trim();
        if !blank_ok(name) {
            return Err("Name it with letters and digits, up to 40.".into());
        }
        let Some(Step::Type {
            text,
            secret: false,
            ..
        }) = self
            .steps
            .iter_mut()
            .find(|l| l.n == n)
            .map(|l| &mut l.step)
        else {
            return Err("Only what a step types can change each time.".into());
        };
        let was = std::mem::replace(text, format!("{{{{{name}}}}}"));
        // (the goal says it too: "Email Dana" becomes "Email {{to}}")
        if was.chars().count() > 2 && blanks_in(&was).is_empty() {
            self.goal = self.goal.replace(&was, &format!("{{{{{name}}}}}"));
            self.last.insert(name.to_string(), was);
        }
        Ok(())
    }
}
