//! What a person did between Record and Stop, made into steps.
//!
//! A click arrives with the thing that was clicked, a key with the field it went into. Typing is put together into
//! one step, a click into a field and the typing after it are one, and so are a menu and what was chosen from it.
//! When a field is left, what's in it is asked for once ([`Heard::Holds`]): that's what the step types, whatever was
//! corrected, pasted or completed on the way. A key pressed in a password field is only known to have been pressed:
//! [`Key::Secret`] has nothing else in it.

use fusion_pilot::step::Side;
use fusion_pilot::{Role, Step, Target, Way};

/// The most characters a step types.
const MOST_TYPED: usize = 4000;

/// One thing noticed.
#[derive(Debug, Clone, PartialEq)]
pub enum Heard {
    /// Another app came to the front.
    Front {
        id: String,
        name: String,
    },
    Press {
        on: Target,
        button: Side,
        times: u8,
        /// A password field.
        secret: bool,
    },
    Key {
        key: Key,
        /// The field it went into, when one has the focus.
        into: Option<Target>,
    },
    /// What a field holds as the person leaves it. Never asked of a password field.
    Holds {
        on: Target,
        value: String,
    },
    Scroll {
        way: Way,
    },
}

/// A key press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    /// It wrote this.
    Wrote(String),
    /// It did something: `return`, `delete`, `cmd+s`.
    Pressed(String),
    /// It went into a password field: which key isn't here to be kept.
    Secret,
}

/// A step, and which of the things heard it began with (the screen as it was then is what an agent learns from).
#[derive(Debug, Clone, PartialEq)]
pub struct Noted {
    pub step: Step,
    pub from: usize,
}

/// The steps in what was heard. `own` are the ids of Fusion's own apps: pressing Stop isn't part of the task.
pub fn steps(heard: &[Heard], own: &[&str]) -> Vec<Noted> {
    let mut out: Vec<Noted> = Vec::new();
    // the app in front, and the one the last step was in
    let mut front = (String::new(), String::new());
    let mut last = String::new();
    for (i, h) in heard.iter().enumerate() {
        if let Heard::Front { id, name } = h {
            front = (id.clone(), name.clone());
            continue;
        }
        if own.contains(&front.0.as_str()) {
            continue;
        }
        if !front.0.is_empty() && front.0 != last && !matches!(h, Heard::Holds { .. }) {
            out.push(Noted {
                step: Step::Open {
                    app: front.1.clone(),
                },
                from: i,
            });
            last.clone_from(&front.0);
        }
        take(&mut out, h, i);
    }
    tidy(out)
}

/// The same field, whatever its window is called now (a new email's window takes the subject's name).
fn same(a: Option<&Target>, b: Option<&Target>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => {
            a.app == b.app
                && a.role == b.role
                && a.name == b.name
                && a.inside == b.inside
                && a.nth == b.nth
        }
        (None, None) => true,
        _ => false,
    }
}

/// Keys that only change what's in the field they're pressed in.
fn edits(keys: &str) -> bool {
    matches!(
        keys,
        "delete" | "forwarddelete" | "left" | "right" | "home" | "end"
    ) || matches!(keys, "cmd+v" | "cmd+x" | "cmd+a" | "cmd+z")
        || keys.strip_prefix("alt+").is_some_and(edits)
        || keys.strip_prefix("shift+").is_some_and(edits)
}

/// The typing going on in `on`, when that's what the last step is.
fn typing<'a>(out: &'a mut [Noted], on: Option<&Target>) -> Option<&'a mut String> {
    match &mut out.last_mut()?.step {
        Step::Type {
            on: t,
            text,
            secret: false,
            ..
        } if same(t.as_ref(), on) => Some(text),
        _ => None,
    }
}

fn take(out: &mut Vec<Noted>, h: &Heard, from: usize) {
    let note = |step| Noted { step, from };
    match h {
        Heard::Front { .. } => {}
        Heard::Press {
            on, secret: true, ..
        } => {
            if !still_secret(out, Some(on)) {
                out.push(note(password(Some(on))));
            }
        }
        Heard::Press {
            on, button, times, ..
        } => {
            if on.role == Role::MenuItem && !on.inside.is_empty() {
                let mut path = on.inside.clone();
                path.push(on.name.clone());
                out.push(note(Step::Menu { path }));
                return;
            }
            // the second click of a double click is the same press
            if *times > 1
                && let Some(Step::Press {
                    on: before,
                    button: b,
                    times: t,
                }) = out.last_mut().map(|n| &mut n.step)
                && same(Some(before), Some(on))
                && b == button
                && *t < *times
            {
                *t = (*times).min(3);
                return;
            }
            out.push(note(Step::Press {
                on: on.clone(),
                button: *button,
                times: (*times).clamp(1, 3),
            }));
        }
        Heard::Key {
            key: Key::Secret,
            into,
        } => {
            if !still_secret(out, into.as_ref()) {
                out.push(note(password(into.as_ref())));
            }
        }
        Heard::Key {
            key: Key::Wrote(w),
            into,
        } => match typing(out, into.as_ref()) {
            Some(text) => text.push_str(w),
            None => out.push(note(typed(into.as_ref(), w.clone()))),
        },
        Heard::Key {
            key: Key::Pressed(k),
            into,
        } => {
            if edits(k)
                && let Some(text) = typing(out, into.as_ref())
            {
                if k == "delete" {
                    text.pop();
                }
                return;
            }
            out.push(note(Step::Keys { keys: k.clone() }));
        }
        Heard::Holds { on, value } => holds(out, on, value),
        Heard::Scroll { way } => {
            let again = matches!(out.last(), Some(Noted { step: Step::Scroll { way: w, .. }, .. }) if w == way);
            if !again {
                out.push(note(Step::Scroll {
                    on: None,
                    way: *way,
                }));
            }
        }
    }
}

/// A field left with this in it: the step before says so. Lines broken with Return in it are part of the text; a
/// Return that sent it (the field is empty again, or holds one line) stays a key.
fn holds(out: &mut Vec<Noted>, on: &Target, value: &str) {
    if value.trim().is_empty() || value.chars().count() > MOST_TYPED {
        return;
    }
    if value.contains('\n') {
        let mut at = out.len();
        while at > 0
            && match &out[at - 1].step {
                Step::Type {
                    on: t,
                    secret: false,
                    ..
                } => same(t.as_ref(), Some(on)),
                Step::Keys { keys } => keys == "return",
                _ => false,
            }
        {
            at -= 1;
        }
        // (a Return before the first of the typing isn't part of it)
        while out
            .get(at)
            .is_some_and(|n| matches!(n.step, Step::Keys { .. }))
        {
            at += 1;
        }
        out.truncate((at + 1).min(out.len()));
    }
    // (the key that left the field, like Tab, may have come first)
    let typed = out
        .iter_mut()
        .rev()
        .find(|n| !matches!(n.step, Step::Keys { .. }));
    if let Some(Noted {
        step:
            Step::Type {
                on: t,
                text,
                secret: false,
                ..
            },
        ..
    }) = typed
        && same(t.as_ref(), Some(on))
    {
        *text = value.to_string();
    }
}

fn still_secret(out: &[Noted], on: Option<&Target>) -> bool {
    matches!(out.last(), Some(Noted { step: Step::Type { on: t, secret: true, .. }, .. })
        if on.is_none() || same(t.as_ref(), on))
}

fn password(on: Option<&Target>) -> Step {
    Step::Type {
        on: on.cloned(),
        text: String::new(),
        secret: true,
        from: None,
    }
}

fn typed(on: Option<&Target>, text: String) -> Step {
    Step::Type {
        on: on.cloned(),
        text,
        secret: false,
        from: None,
    }
}

/// Leaves out what the steps around it already do.
fn tidy(all: Vec<Noted>) -> Vec<Noted> {
    let mut out: Vec<Noted> = Vec::new();
    let mut rest = all.into_iter().peekable();
    while let Some(n) = rest.next() {
        let next = rest.peek().map(|n| &n.step);
        let left_out = match &n.step {
            // typed, and taken back whole
            Step::Type {
                text,
                secret: false,
                ..
            } => text.is_empty(),
            // a click into a field that is then typed into
            Step::Press {
                on,
                button: Side::Left,
                times: 1,
            } if on.role == Role::Field => {
                matches!(next, Some(Step::Type { on: t, .. }) if same(t.as_ref(), Some(on)))
            }
            // a menu opened, and something chosen from it
            Step::Press { on, .. } if on.role == Role::MenuItem => {
                matches!(next, Some(Step::Menu { path }) if path.first() == Some(&on.name))
            }
            // to the next field, which is named
            Step::Keys { keys } if keys == "tab" => {
                matches!(next, Some(Step::Type { on: Some(_), .. }))
            }
            // an app passed through
            Step::Open { .. } => matches!(next, None | Some(Step::Open { .. })),
            _ => false,
        };
        if left_out {
            // (what comes next began here: the screen before the click is the one that shows the choice)
            if let Some(next) = rest.peek_mut()
                && !matches!(n.step, Step::Open { .. })
            {
                next.from = next.from.min(n.from);
            }
            continue;
        }
        out.push(n);
    }
    // passing through one app may leave the same one opened twice
    let mut front = None;
    out.retain(|n| match &n.step {
        Step::Open { app } => front.replace(app.clone()).as_ref() != Some(app),
        _ => true,
    });
    out
}
