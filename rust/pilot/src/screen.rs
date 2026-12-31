//! What's on the screen, as words: the app in front, its window, and the things in it that can be pressed, filled in
//! or read. A Mac tells this through Accessibility; where an app tells nothing, text recognition fills in the names.
//!
//! [`Target`] is how a thing is named so that it's found again later, by a routine or on another day: by its app, what
//! it is and what it's called, never by where it was.

use serde::{Deserialize, Serialize};

/// What a thing is, in a word. Anything else Accessibility names is [`Role::Other`] and isn't shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Button,
    Field,
    Checkbox,
    Switch,
    Radio,
    Choice,
    #[serde(rename = "menu item")]
    MenuItem,
    Row,
    Link,
    Tab,
    Slider,
    Text,
    Picture,
    Other,
}

impl Role {
    pub fn word(self) -> &'static str {
        match self {
            Role::Button => "button",
            Role::Field => "field",
            Role::Checkbox => "checkbox",
            Role::Switch => "switch",
            Role::Radio => "radio",
            Role::Choice => "choice",
            Role::MenuItem => "menu item",
            Role::Row => "row",
            Role::Link => "link",
            Role::Tab => "tab",
            Role::Slider => "slider",
            Role::Text => "text",
            Role::Picture => "picture",
            Role::Other => "other",
        }
    }

    /// Whether pressing or filling it in does something.
    pub fn acts(self) -> bool {
        !matches!(self, Role::Text | Role::Other)
    }
}

/// Where it is on the screen, in points from the top left: x, y, width, height.
pub type Frame = [f64; 4];

/// One thing on the screen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Element {
    pub role: Role,
    /// What it's called: its title, label or help.
    pub name: String,
    /// What's in it: a field's words, `on` or `off`, a choice's pick.
    #[serde(default)]
    pub value: String,
    /// The named groups around it, the outermost first.
    #[serde(default)]
    pub inside: Vec<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// The keys go to it.
    #[serde(default)]
    pub focused: bool,
    /// The one picked in a list, or the tab that's open.
    #[serde(default)]
    pub picked: bool,
    /// A password field: never read, never filled in.
    #[serde(default)]
    pub secret: bool,
    /// The name came from text recognition, not from the app.
    #[serde(default)]
    pub read: bool,
    #[serde(default)]
    pub frame: Frame,
}

fn yes() -> bool {
    true
}

impl Element {
    pub fn new(role: Role, name: &str) -> Element {
        Element {
            role,
            name: name.to_string(),
            value: String::new(),
            inside: Vec::new(),
            enabled: true,
            focused: false,
            picked: false,
            secret: false,
            read: false,
            frame: [0.0; 4],
        }
    }

    pub fn holding(mut self, value: &str) -> Element {
        self.value = value.to_string();
        self
    }

    pub fn within(mut self, group: &str) -> Element {
        self.inside.push(group.to_string());
        self
    }

    pub fn picked(mut self, yes: bool) -> Element {
        self.picked = yes;
        self
    }
}

/// The screen at one moment.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Screen {
    /// The app in front, by the name people know.
    pub app: String,
    /// Its bundle identifier (`com.apple.Notes`).
    pub id: String,
    pub window: String,
    /// The page open in a browser, when it says.
    pub address: String,
    /// Where the window is.
    pub frame: Frame,
    pub elements: Vec<Element>,
}

/// A thing on the screen, named so that it's found again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Target {
    /// Its app's bundle identifier.
    pub app: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub window: String,
    pub role: Role,
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inside: Vec<String>,
    /// Which one, when several are called the same.
    #[serde(default)]
    pub nth: usize,
}

/// Names compared as people read them: no matter the case, the spaces or the dots at the end.
pub fn plain(s: &str) -> String {
    s.trim()
        .trim_end_matches(['…', '.', ':'])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Whether a field by this name holds what only the person should see and type, whatever the app says it is: a
/// password shown in plain letters, a card's security code, a code sent to their phone.
pub fn private(name: &str) -> bool {
    const NAMES: [&str; 16] = [
        "password",
        "passcode",
        "passphrase",
        "pin",
        "cvv",
        "cvc",
        "csc",
        "otp",
        "one time code",
        "one time password",
        "security code",
        "verification code",
        "authentication code",
        "confirmation code",
        "secret key",
        "recovery key",
    ];
    let said: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    let said = format!(
        " {} ",
        said.split_whitespace().collect::<Vec<_>>().join(" ")
    );
    NAMES.iter().any(|n| said.contains(&format!(" {n} ")))
}

/// On one line, short, and with no quotes of its own: what an app shows can't end the list it's in.
pub fn tidy(s: &str, most: usize) -> String {
    let one: String = s
        .chars()
        .map(|c| match c {
            '"' | '“' | '”' => '\'',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let one = one.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= most {
        return one;
    }
    let mut cut: String = one.chars().take(most).collect();
    cut.push('…');
    cut
}

impl Screen {
    /// How the thing at `i` is named for later.
    pub fn target_of(&self, i: usize) -> Option<Target> {
        let e = self.elements.get(i)?;
        let nth = self.elements[..i].iter().filter(|o| same(o, e)).count();
        Some(Target {
            app: self.id.clone(),
            window: self.window.clone(),
            role: e.role,
            name: e.name.clone(),
            inside: e.inside.clone(),
            nth,
        })
    }

    /// Where the thing is now. The groups around it and the window may have changed: then the name alone decides, if
    /// only one thing has it.
    pub fn find(&self, t: &Target) -> Option<usize> {
        if t.app != self.id {
            return None;
        }
        let called: Vec<usize> = (0..self.elements.len())
            .filter(|i| {
                let e = &self.elements[*i];
                e.role == t.role && plain(&e.name) == plain(&t.name)
            })
            .collect();
        let exact: Vec<usize> = called
            .iter()
            .copied()
            .filter(|i| self.elements[*i].inside == t.inside)
            .collect();
        match (exact.get(t.nth), &called[..]) {
            (Some(i), _) => Some(*i),
            (None, [one]) => Some(*one),
            _ => None,
        }
    }

    /// The things to show for `task`, at most `most`, in the order they're on the screen. When there are more, those
    /// that share words with the task stay, then what can be pressed or filled in, then the rest.
    pub fn shown(&self, task: &str, most: usize) -> Vec<usize> {
        let words: Vec<String> = plain(task)
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.chars().count() > 2)
            .map(String::from)
            .collect();
        let mut ranked: Vec<(u8, usize)> = self
            .elements
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                e.role != Role::Other
                    && (e.role.acts() || !e.name.is_empty() || !e.value.is_empty())
            })
            .map(|(i, e)| {
                let said = format!("{} {}", plain(&e.name), plain(&e.value));
                let rank = if e.focused || words.iter().any(|w| said.contains(w.as_str())) {
                    0
                } else if e.role.acts() && e.role != Role::Row && !e.name.is_empty() {
                    1
                } else {
                    2
                };
                (rank, i)
            })
            .collect();
        ranked.sort();
        ranked.truncate(most);
        let mut out: Vec<usize> = ranked.into_iter().map(|(_, i)| i).collect();
        out.sort_unstable();
        out
    }

    /// What each of `shown` is called in the list a model reads. A small model is far better at saying a name again
    /// than at picking a number, so things go by name; those called the same get what they are, or a number, after it.
    pub fn labels(&self, shown: &[usize]) -> Vec<String> {
        let mut out: Vec<String> = Vec::with_capacity(shown.len());
        for i in shown {
            let e = &self.elements[*i];
            let name = if e.name.is_empty() {
                format!("unnamed {}", e.role.word())
            } else {
                tidy(&e.name, if e.role.acts() { 60 } else { 200 })
            };
            let taken = |label: &str| {
                e.role.acts()
                    && (0..out.len()).any(|k| {
                        self.elements[shown[k]].role.acts() && plain(&out[k]) == plain(label)
                    })
            };
            let mut label = name.clone();
            // (a page's row and its switch are often called the same)
            let twin = |o: &Element| o.role.acts() && o.role != e.role && o.name == e.name;
            if taken(&label) && self.elements.iter().any(twin) {
                label = format!("{name} {}", e.role.word());
            }
            let mut n = 1;
            while taken(&label) {
                n += 1;
                label = format!("{name} ({n})");
            }
            out.push(label);
        }
        out
    }

    /// One thing as a model reads it, called `label`.
    fn line(e: &Element, label: &str) -> String {
        let mut out = format!("{} \"{label}\"", e.role.word());
        if e.secret {
            out.push_str(" (password)");
        } else if !e.value.is_empty() {
            let is = if e.role == Role::Field { "has" } else { "is" };
            out.push_str(&format!(" {is} \"{}\"", tidy(&e.value, 200)));
        } else if e.role == Role::Field {
            out.push_str(" (empty)");
        }
        if e.picked {
            out.push_str(" (selected)");
        }
        if e.focused {
            out.push_str(" (typing goes here)");
        }
        if !e.enabled {
            out.push_str(" (off for now)");
        }
        out
    }

    /// The list a model reads: a line for each of `shown`.
    pub fn listed(&self, shown: &[usize]) -> String {
        let mut out = String::new();
        let mut group = "";
        for (i, label) in shown.iter().zip(self.labels(shown)) {
            let e = &self.elements[*i];
            let g = e.inside.last().map_or("", String::as_str);
            if g != group {
                group = g;
                if !g.is_empty() {
                    out.push_str(&format!("({})\n", tidy(g, 40)));
                }
            }
            out.push_str(&Self::line(e, &label));
            out.push('\n');
        }
        out
    }

    /// What's different from how it was `before`, a few lines at most: a small model doesn't see it by itself.
    pub fn changes(&self, before: &Screen) -> Vec<String> {
        if before.app != self.app {
            return vec![format!("{} is in front now", tidy(&self.app, 60))];
        }
        let was = |e: &Element| {
            before
                .elements
                .iter()
                .find(|o| o.role == e.role && o.name == e.name && o.inside == e.inside)
        };
        let new: Vec<&Element> = self
            .elements
            .iter()
            .filter(|e| {
                was(e).is_none_or(|o| {
                    (&o.value, o.picked, o.enabled) != (&e.value, e.picked, e.enabled)
                })
            })
            .collect();
        let mut out: Vec<String> = Vec::new();
        if before.window != self.window && !self.window.is_empty() {
            out.push(format!("the window is \"{}\" now", tidy(&self.window, 80)));
        }
        // (a whole new page is in the list anyway)
        let many = new.len() > 6;
        // (what only isn't picked any more says nothing)
        let dropped = |e: &&&Element| {
            !e.picked
                && was(e)
                    .is_some_and(|o| o.picked && (&o.value, o.enabled) == (&e.value, e.enabled))
        };
        out.extend(
            new.iter()
                .filter(|e| !dropped(e) && (!many || was(e).is_some()))
                .take(5)
                .map(|e| Self::line(e, &tidy(&e.name, 60))),
        );
        let gone: Vec<&Element> = before
            .elements
            .iter()
            .filter(|o| {
                !self
                    .elements
                    .iter()
                    .any(|e| o.role == e.role && o.name == e.name && o.inside == e.inside)
            })
            .collect();
        if gone.len() < 4 {
            out.extend(
                gone.iter()
                    .filter(|o| !o.name.is_empty())
                    .map(|o| format!("{} \"{}\" is gone", o.role.word(), tidy(&o.name, 60))),
            );
        }
        if out.is_empty() && (many || !gone.is_empty()) {
            out.push("the list on the screen is different".into());
        }
        out
    }
}

fn same(a: &Element, b: &Element) -> bool {
    a.role == b.role && plain(&a.name) == plain(&b.name) && a.inside == b.inside
}
