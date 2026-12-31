//! One thing done on the computer, as it's kept in a routine and as a small model writes it.

use serde::{Deserialize, Serialize};

use crate::screen::{Role, Screen, Target, plain, tidy};

/// A step. This is also how a routine keeps it, so the names stay (ADR-218).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "lowercase")]
pub enum Step {
    /// Open an app, or bring it to the front.
    Open { app: String },
    /// Press a thing, or pick a row.
    Press {
        on: Target,
        #[serde(default, skip_serializing_if = "Side::is_left")]
        button: Side,
        /// 2: a double-click.
        #[serde(default = "once", skip_serializing_if = "is_once")]
        times: u8,
    },
    /// Put words in a field, in place of what's there. With no field: where the keys go now.
    Type {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<Target>,
        text: String,
        /// A password or the like: `text` is empty, and the person types it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        secret: bool,
        /// Where a password manager keeps what's typed (`login:<manager>/<id>#password`): a pointer, never the words.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
    },
    /// Press keys together (`cmd+s`, `return`).
    Keys { keys: String },
    /// Choose from the app's menus.
    Menu { path: Vec<String> },
    /// Show more of a list or a page.
    Scroll {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<Target>,
        way: Way,
    },
    /// Give the computer a moment.
    Wait { seconds: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Way {
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    #[default]
    Left,
    Right,
}

impl Side {
    fn is_left(&self) -> bool {
        *self == Side::Left
    }
}

fn once() -> u8 {
    1
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde hands a reference")]
fn is_once(n: &u8) -> bool {
    *n == 1
}

impl Step {
    /// An ordinary press.
    pub fn press(on: Target) -> Step {
        Step::Press {
            on,
            button: Side::Left,
            times: 1,
        }
    }

    /// Why a kept step can't be done as it's written, if it can't.
    pub fn wrong(&self) -> Option<&'static str> {
        match self {
            Step::Type {
                secret: true, text, ..
            } if !text.is_empty() => Some("A step that types a password can't hold the password."),
            Step::Type {
                from: Some(_),
                secret: false,
                ..
            } => Some("What comes from a password manager must be marked secret."),
            Step::Press { times, .. } if !(1..=3).contains(times) => {
                Some("A press is once, twice or three times.")
            }
            Step::Menu { path } if path.len() < 2 => {
                Some("A menu step needs the menu and the item.")
            }
            _ => None,
        }
    }

    /// The step in plain words, for the person watching.
    pub fn said(&self) -> String {
        match self {
            Step::Open { app } => format!("Open {}", tidy(app, 60)),
            Step::Press { on, button, times } => format!(
                "{} {}",
                match (button, times) {
                    (Side::Right, _) => "Right-click",
                    (Side::Left, 1) => "Press",
                    (Side::Left, _) => "Double-click",
                },
                name(on)
            ),
            Step::Type { from: Some(_), .. } => "Sign in from your password manager".into(),
            Step::Type { secret: true, .. } => "Let you type a password".into(),
            Step::Type {
                on: Some(on), text, ..
            } => {
                format!("Type “{}” in {}", tidy(text, 80), name(on))
            }
            Step::Type { on: None, text, .. } => format!("Type “{}”", tidy(text, 80)),
            Step::Keys { keys } => format!("Press the keys {}", tidy(keys, 40)),
            Step::Menu { path } => format!("Choose {}", tidy(&path.join(" › "), 80)),
            Step::Scroll { way: Way::Up, .. } => "Scroll up".into(),
            Step::Scroll { way: Way::Down, .. } => "Scroll down".into(),
            Step::Wait { .. } => "Wait a moment".into(),
        }
    }
}

impl Step {
    /// The line a model writes for it: what was done is shown to it in its own form.
    pub fn line(&self) -> String {
        let q = |t: &Target| {
            if t.name.is_empty() {
                format!("\"unnamed {}\"", t.role.word())
            } else {
                format!("\"{}\"", tidy(&t.name, 60))
            }
        };
        match self {
            Step::Open { app } => format!("open {}", tidy(app, 60)),
            Step::Press { on, .. } => format!("press {}", q(on)),
            Step::Type { on, text, .. } => {
                let mut l = format!("type \"{}\"", tidy(text, 80));
                if let Some(on) = on {
                    l.push_str(&format!(" in {}", q(on)));
                }
                l
            }
            Step::Keys { keys } => format!("keys {keys}"),
            Step::Menu { path } => format!("menu {}", tidy(&path.join(" > "), 80)),
            Step::Scroll { way: Way::Up, .. } => "scroll up".into(),
            Step::Scroll { way: Way::Down, .. } => "scroll down".into(),
            Step::Wait { .. } => "wait".into(),
        }
    }
}

fn name(t: &Target) -> String {
    if t.name.is_empty() {
        format!("a {} with no name", t.role.word())
    } else {
        format!("“{}”", tidy(&t.name, 60))
    }
}

/// What a model wrote: a step, or that it's finished.
#[derive(Debug, Clone, PartialEq)]
pub enum Said {
    Step(Step),
    /// Words to put after what a field holds already.
    Add(Target, String),
    /// It's done. For a question, the words are the answer.
    Done(String),
    /// It can't go on, and why.
    Stuck(String),
}

/// The lines a model may write, by example (a small one copies words like NAME as they are).
pub const WAYS: &str = "\
open Notes
press \"New Note\"
type \"Hello there\" in \"Title\"
keys cmd+s
menu File > Save
scroll down
done
stuck";

/// What `n`, a model's word for a thing, means in the list: its name there, its name with a word like "button"
/// around it, the start of a long one, or (from a routine's own lines) its number.
fn meant(n: &str, screen: &Screen, shown: &[usize], labels: &[String]) -> Option<usize> {
    let acts = |k: &usize| screen.elements[shown[*k]].role.acts();
    let only = |is: &dyn Fn(&str) -> bool| {
        let mut all = (0..shown.len())
            .filter(acts)
            .filter(|k| is(&plain(&labels[*k])));
        all.next().filter(|_| all.next().is_none())
    };
    let first = |is: &dyn Fn(&str) -> bool| {
        (0..shown.len())
            .filter(acts)
            .find(|k| is(&plain(&labels[*k])))
    };
    let mut want = plain(unquoted(n));
    if let Some(k) = first(&|l| l == want) {
        return Some(shown[k]);
    }
    for w in [
        "the ",
        "button ",
        "field ",
        "row ",
        "link ",
        "tab ",
        "switch ",
        "checkbox ",
        "choice ",
        "radio ",
    ] {
        want = want.strip_prefix(w).unwrap_or(&want).to_string();
    }
    for w in [
        " button",
        " field",
        " row",
        " link",
        " tab",
        " switch",
        " checkbox",
    ] {
        want = want.strip_suffix(w).unwrap_or(&want).to_string();
    }
    let want = plain(unquoted(&want));
    if want.is_empty() {
        return None;
    }
    if let Some(k) = first(&|l| l == want) {
        return Some(shown[k]);
    }
    if let Ok(k) = want.trim_start_matches('#').parse::<usize>() {
        return k.checked_sub(1).and_then(|k| shown.get(k)).copied();
    }
    if want.chars().count() < 3 {
        return None;
    }
    only(&|l| l.starts_with(&want) || want.starts_with(l) && l.chars().count() > 3)
        .or_else(|| only(&|l| l.contains(&want)))
        .map(|k| shown[k])
}

/// Another thing by the same name, when that's the one that's meant: the remark after the name says what it is, or the
/// one found is open already (the row of a page, which has a switch called the same).
fn twin(on: &Target, said: &str, screen: &Screen) -> Option<Target> {
    let at = screen.find(on)?;
    let others: Vec<usize> = (0..screen.elements.len())
        .filter(|i| *i != at)
        .filter(|i| {
            let e = &screen.elements[*i];
            e.role.acts() && e.enabled && e.role != on.role && plain(&e.name) == plain(&on.name)
        })
        .collect();
    let remark = said
        .rsplit_once(['"', '”'])
        .map_or("", |r| r.1)
        .to_lowercase();
    let named = others
        .iter()
        .find(|i| remark.contains(screen.elements[**i].role.word()));
    match (named, &others[..]) {
        (Some(i), _) => screen.target_of(*i),
        (None, [one]) if screen.elements[at].picked && !remark.contains(on.role.word()) => {
            screen.target_of(*one)
        }
        _ => None,
    }
}

/// What stands after `Next:` (or `Next step:`), when a line begins so.
fn after<'a>(line: &'a str, word: &str) -> Option<&'a str> {
    let (head, rest) = line.split_once(':')?;
    let head = head.trim_matches('*').to_lowercase();
    (head == word || head == format!("{word} step")).then(|| rest.trim_start_matches('*').trim())
}

/// Whether a reply that is still being written has its step already: nothing after it counts. `system` is what the
/// model was told: when it lists the parts of a task, each line counts.
pub fn enough(system: &str, said: &str) -> bool {
    if system == crate::look::SPLIT {
        return false;
    }
    let whole = said.rfind('\n').map_or("", |i| &said[..i]);
    whole
        .lines()
        .map(str::trim)
        .any(|l| !l.is_empty() && after(l, "left").is_none())
}

/// Whether a reply's step is to save, by a button, a menu or keys.
pub fn saves(reply: &str) -> bool {
    let next = reply.lines().find_map(|l| after(l.trim(), "next"));
    let l = plain(next.unwrap_or(reply)).replace(['"', '“', '”'], "");
    l == "press save" || l == "keys cmd+s" || l.starts_with("menu ") && l.ends_with("> save")
}

/// How the answer to a button that's pressed already begins.
pub const ON: &str = "It's on already:";

/// Whether a reply's step is a button that ends a form, by what such buttons are called.
pub fn finishes(reply: &str) -> bool {
    let next = reply.lines().find_map(|l| after(l.trim(), "next"));
    let l = plain(next.unwrap_or(reply)).replace(['"', '“', '”'], "");
    l.strip_prefix("press ").is_some_and(|b| {
        [
            "add", "save", "done", "ok", "create", "send", "enter", "submit", "start",
        ]
        .contains(&b)
    })
}

/// What a button is called once it was pressed: the other of the two is on the screen then.
fn other(name: &str) -> &'static str {
    match name {
        "play" => "pause",
        "start" => "stop",
        "connect" => "disconnect",
        "mute" => "unmute",
        "follow" => "following",
        "subscribe" => "subscribed",
        _ => "",
    }
}

/// Reads a model's reply about `screen`, whose list showed `shown`. The error is told back to the model.
pub fn read(reply: &str, screen: &Screen, shown: &[usize]) -> Result<Said, String> {
    let lines = || {
        reply
            .lines()
            .map(|l| l.trim().trim_matches(['`', '*']).trim())
            .filter(|l| !l.is_empty())
    };
    let next = lines().find_map(|l| after(l, "next"));
    let nothing_left = lines()
        .find_map(|l| after(l, "left"))
        .is_some_and(|l| crate::screen::plain(l) == "nothing");
    let line = match next {
        Some(l) => l,
        None if nothing_left => "done",
        None => lines()
            .find(|l| after(l, "left").is_none())
            .ok_or("Write what's left, then the next step.")?,
    };
    let line = line.strip_prefix("- ").unwrap_or(line).trim();
    // (or a number in front, as in a list: "3 press 3")
    let line = line
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .trim_start_matches(['.', ')'])
        .trim();
    let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    // (the thing's own line of the list, copied: it's what to press)
    let word = match word {
        "button" | "row" | "tab" | "link" | "switch" | "checkbox" | "choice" | "radio"
            if rest.starts_with(['"', '“']) =>
        {
            "press"
        }
        w => w,
    };
    let rest = rest.trim();
    let labels = screen.labels(shown);
    let on = |n: &str| -> Result<Target, String> {
        let at = meant(n, screen, shown, &labels)
            .ok_or_else(|| format!("There is no “{}” in the list.", tidy(unquoted(n), 60)))?;
        if !screen.elements[at].enabled {
            return Err(format!(
                "“{}” can't be pressed for now.",
                tidy(&screen.elements[at].name, 60)
            ));
        }
        screen
            .target_of(at)
            .ok_or_else(|| "It's gone from the screen.".into())
    };
    let need = |what: &str| {
        if rest.is_empty() {
            Err(format!("Say {what}."))
        } else {
            Ok(())
        }
    };
    Ok(match word.to_lowercase().trim_end_matches(':') {
        "open" => {
            need("which app")?;
            let rest = rest
                .strip_prefix("APP:")
                .or_else(|| rest.strip_prefix("app "))
                .unwrap_or(rest);
            // (what comes after it in brackets is a remark)
            let rest = rest.split(" (").next().unwrap_or(rest).trim();
            Said::Step(Step::Open {
                app: unquoted(rest).to_string(),
            })
        }
        "press" | "click" | "select" => {
            need("the name of what to press")?;
            // (what comes after a name in quotes is a remark)
            let first = rest
                .strip_prefix(['"', '“'])
                .and_then(|r| r.split(['"', '”']).next())
                .unwrap_or(rest);
            match on(first).or_else(|_| on(rest)) {
                Ok(t) => Said::Step(Step::press(twin(&t, rest, screen).unwrap_or(t))),
                // (a key, which is "pressed" too)
                Err(no) => match keys(unquoted(first)) {
                    Some(keys) if ["return", "tab", "escape"].contains(&keys.as_str()) => {
                        Said::Step(Step::Keys { keys })
                    }
                    _ if meant(other(&plain(unquoted(first))), screen, shown, &labels)
                        .is_some() =>
                    {
                        let (was, is) = (tidy(unquoted(first), 40), other(&plain(unquoted(first))));
                        return Err(format!(
                            "{ON} the button says “{is}” now, not “{was}”. If that's what the task asks, write done. \
If it's the wrong one, press “{is}”, then the right one."
                        ));
                    }
                    _ if meant(first, screen, shown, &labels).is_none() => {
                        return Err(format!(
                            "{no} If it's in one of the app's menus, write it so: menu File > {}",
                            tidy(unquoted(first), 40)
                        ));
                    }
                    _ => return Err(no),
                },
            }
        }
        "add" | "append" => {
            need("the text and the field")?;
            let (text, field) = rest
                .rsplit_once("\" to \"")
                .or_else(|| rest.rsplit_once("” to “"))
                .ok_or("Write it like this: add \"One more line\" to \"Text\"")?;
            let i = meant(field.trim_end_matches(['"', '”']), screen, shown, &labels)
                .filter(|i| screen.elements[*i].role == Role::Field && screen.elements[*i].enabled)
                .ok_or_else(|| {
                    format!(
                        "There is no field “{}” in the list.",
                        tidy(field.trim_end_matches('"'), 60)
                    )
                })?;
            let text = text.trim_start_matches(['"', '“']).replace("\\n", "\n");
            let on = screen.target_of(i).ok_or("It's gone from the screen.")?;
            if screen.elements[i].value.trim().is_empty() {
                Said::Step(Step::Type {
                    on: Some(on),
                    text,
                    secret: false,
                    from: None,
                })
            } else {
                Said::Add(on, text)
            }
        }
        "type" => {
            need("the text and the field")?;
            let fields = || {
                shown.iter().copied().filter(|i| {
                    let e = &screen.elements[*i];
                    e.role == Role::Field && e.enabled
                })
            };
            let into = |n: &str| {
                meant(n, screen, shown, &labels).filter(|i| screen.elements[*i].role == Role::Field)
            };
            // "text" in "field", or the field's number and the text (a routine's own lines)
            let mut found = None;
            for between in ["\" in \"", "” in “", " in "] {
                if found.is_none()
                    && let Some((text, field)) = rest.rsplit_once(between)
                {
                    let text = text.trim_start_matches(['"', '“']);
                    let text = if between == " in " {
                        unquoted(text)
                    } else {
                        text
                    };
                    found = into(field.trim_end_matches(['"', '”'])).map(|i| (i, text));
                    if found.is_none() && between != " in " {
                        return Err(format!(
                            "There is no field “{}” in the list.",
                            tidy(field.trim_end_matches('"'), 60)
                        ));
                    }
                }
            }
            if found.is_none()
                && let Some((n, text)) = rest.split_once(char::is_whitespace)
                && n.chars().all(|c| c.is_ascii_digit())
            {
                found = into(n).map(|i| (i, unquoted(text)));
            }
            if found.is_none() {
                // no field named: where the keys go now, or the only one there is
                let i = fields()
                    .find(|i| screen.elements[*i].focused)
                    .or_else(|| fields().next().filter(|_| fields().count() == 1))
                    .ok_or("Say which field, like: type \"Hello there\" in \"Title\"")?;
                found = Some((i, unquoted(rest)));
            }
            let (i, text) = found.ok_or("Say which field.")?;
            Said::Step(Step::Type {
                on: screen.target_of(i),
                text: text.replace("\\n", "\n"),
                secret: false,
                from: None,
            })
        }
        "keys" | "key" => {
            need("which keys")?;
            let keys = keys(unquoted(rest))
                .ok_or_else(|| format!("{rest} isn't a key. Write keys like cmd+s or return."))?;
            Said::Step(Step::Keys { keys })
        }
        "menu" => {
            need("the menu and the item")?;
            let path: Vec<String> = unquoted(rest)
                .split(['>', '›'])
                .map(|p| unquoted(p.trim()).to_string())
                .filter(|p| !p.is_empty())
                .collect();
            if path.len() < 2 {
                return Err("Write the menu, then >, then the item.".into());
            }
            // (a page of settings taken for a menu: it's in the list, by that very name)
            let last = crate::screen::plain(path.last().map_or("", String::as_str));
            let here = shown.iter().find(|i| {
                let e = &screen.elements[**i];
                e.role.acts() && e.enabled && crate::screen::plain(&e.name) == last
            });
            match here.and_then(|i| screen.target_of(*i)) {
                Some(t) => Said::Step(Step::press(t)),
                None => Said::Step(Step::Menu { path }),
            }
        }
        "scroll" => Said::Step(Step::Scroll {
            on: None,
            way: if rest.to_lowercase().contains("up") {
                Way::Up
            } else {
                Way::Down
            },
        }),
        "wait" => Said::Step(Step::Wait { seconds: 1.0 }),
        "done" => Said::Done(unquoted(rest).to_string()),
        "stuck" => Said::Stuck(unquoted(rest).to_string()),
        _ => return Err(format!("Write one line like one of these:\n{WAYS}")),
    })
}

fn unquoted(s: &str) -> &str {
    let s = s.trim();
    for (a, b) in [('"', '"'), ('“', '”'), ('\'', '\'')] {
        if let Some(inner) = s.strip_prefix(a).and_then(|s| s.strip_suffix(b)) {
            return inner;
        }
    }
    s
}

/// The names of keys a step can press, besides letters and digits.
pub const NAMED: [&str; 14] = [
    "return",
    "tab",
    "space",
    "delete",
    "escape",
    "left",
    "right",
    "up",
    "down",
    "home",
    "end",
    "pageup",
    "pagedown",
    "forwarddelete",
];

/// Keys written one way: `cmd`, `ctrl`, `alt`, `shift` in that order, then one key. None: that isn't a key.
pub fn keys(s: &str) -> Option<String> {
    let mut held = [false; 4];
    let mut key = None;
    for part in s.split(['+', '-', ' ']).filter(|p| !p.is_empty()) {
        let p = part.to_lowercase();
        match p.as_str() {
            "cmd" | "command" | "⌘" => held[0] = true,
            "ctrl" | "control" | "⌃" => held[1] = true,
            "alt" | "option" | "opt" | "⌥" => held[2] = true,
            "shift" | "⇧" => held[3] = true,
            _ if key.is_some() => return None,
            "enter" => key = Some("return".to_string()),
            "esc" => key = Some("escape".to_string()),
            "backspace" => key = Some("delete".to_string()),
            "comma" => key = Some(",".to_string()),
            p if NAMED.contains(&p) || p.chars().count() == 1 => key = Some(p.to_string()),
            _ => return None,
        }
    }
    let mut out: Vec<String> = ["cmd", "ctrl", "alt", "shift"]
        .iter()
        .zip(held)
        .filter(|(_, h)| *h)
        .map(|(n, _)| n.to_string())
        .collect();
    out.push(key?);
    Some(out.join("+"))
}
