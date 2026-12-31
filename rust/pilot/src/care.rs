//! What keeps a small model honest: it's told where else to look, a question changes nothing, an answer has to have been
//! on a screen, and "done" is looked into before it's believed.
//!
//! These are rules, as [`crate::guard`]'s are. A small model makes up a time rather than say it found none, and calls
//! a form filled in "done" before it's saved.

use crate::screen::{Element, Role, Screen, Target, plain, tidy};
use crate::step::Step;

/// Words that say nothing of what a task is about.
const SMALL: &[&str] = &[
    "the", "and", "for", "with", "from", "that", "this", "what", "when", "where", "who", "how",
    "which", "why", "are", "was", "were", "does", "did", "has", "have", "had", "will", "would",
    "can", "could", "should", "please", "you", "your", "our", "their", "his", "her", "its", "they",
    "them", "she", "him", "into", "onto", "out", "off", "all", "any", "some", "new", "open",
    "make", "put", "set", "get", "add", "turn", "switch", "start", "stop", "tell", "say", "says",
    "said", "send", "write", "find", "look", "show", "read", "give", "let", "start", "much",
    "many", "long", "there", "then", "than", "now", "about", "called", "named", "name", "one",
    "not", "but", "only", "just", "also", "app", "mac", "time", "day", "last", "next", "it's",
    "i'm", "i've", "don't", "want", "need", "keep", "leave",
];

/// The words of `text` that say what it's about, each once.
pub fn words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in plain(text).split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’') {
        let w = w.replace('’', "'");
        let w = w.trim_matches('\'').trim_end_matches("'s").to_string();
        let long = w.chars().count() > 2 || w.chars().any(|c| c.is_ascii_digit());
        // (a letter of a language without spaces between words says as much as a word)
        let long = long || w.chars().any(|c| c as u32 > 0x2e80);
        if long && !SMALL.contains(&w.as_str()) && !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

/// Whether two words are the same but for their ending (`water` and `watered`, `book` and `booking`).
fn alike(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let same = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    let (short, long) = {
        let (x, y) = (a.chars().count(), b.chars().count());
        (x.min(y), x.max(y))
    };
    // (`berry` and `berries`, but not `March` and `Marcus`)
    let ends = |w: &str| w.ends_with(['y', 'e']);
    let shorter = if a.chars().count() < b.chars().count() {
        a
    } else {
        b
    };
    short > 3
        && same > 2
        && long - same <= 3
        && (same == short || same + 1 == short && ends(shorter))
}

/// How many of `about` are in `text`.
pub fn shared(about: &[String], text: &str) -> usize {
    let has = words(text);
    about
        .iter()
        .filter(|a| has.iter().any(|h| alike(a, h)))
        .count()
}

/// Whether a task asks for an answer, not (only) for something to be done.
pub fn asks(task: &str) -> bool {
    let t = plain(task);
    // ("can you turn on dark mode?" is no question)
    if [
        "can you ",
        "could you ",
        "would you ",
        "will you ",
        "please ",
    ]
    .iter()
    .any(|w| t.starts_with(w))
    {
        return t.contains("tell me") || t.contains("read me ") || t.contains("find out");
    }
    task.trim_end().ends_with('?')
        || t.contains("tell me")
        || [
            "read me ",
            "what ",
            "when ",
            "where ",
            "who ",
            "how ",
            "which ",
            "is ",
            "are ",
            "do i ",
            "does ",
            "find out ",
            "look up ",
            "find the ",
        ]
        .iter()
        .any(|w| t.starts_with(w))
}

fn looks_things_up(e: &str) -> bool {
    let n = plain(e);
    ["search", "address", "find", "filter", "url", "look up"]
        .iter()
        .any(|w| n.contains(w))
}

/// Why `step` isn't for a question: looking changes nothing.
fn changes(step: &Step, screen: &Screen) -> bool {
    const MAKES: &[&str] = &[
        "new",
        "add",
        "create",
        "delete",
        "remove",
        "archive",
        "save",
        "rename",
        "move",
        "edit",
        "trash",
        "reply",
        "send",
        "buy",
        "start",
        "stop",
        "sign",
        "favourite",
        "favorite",
        "share",
        "post",
        "cancel",
    ];
    let makes = |n: &str| {
        plain(n)
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| MAKES.contains(&w))
    };
    match step {
        Step::Type { on: Some(on), .. } => !looks_things_up(&on.name),
        Step::Type { on: None, .. } => true,
        Step::Press { on, .. } => match on.role {
            Role::Checkbox | Role::Switch | Role::Radio | Role::Slider => true,
            Role::Button | Role::MenuItem => makes(&on.name),
            _ => false,
        },
        Step::Menu { path } => path.last().is_some_and(|l| makes(l)),
        Step::Keys { keys } => {
            let to = screen.elements.iter().find(|e| e.focused);
            match keys.as_str() {
                "return" => to.is_none_or(|e| !looks_things_up(&e.name)),
                "cmd+f" | "cmd+l" | "cmd+t" | "tab" | "escape" | "up" | "down" | "pageup"
                | "pagedown" => false,
                _ => true,
            }
        }
        _ => false,
    }
}

/// Why a step isn't done.
pub enum No {
    /// In words for the model.
    Say(String),
    /// This comes before it, and is done for the model: it's told often enough and doesn't do it.
    First(Step),
}

/// What's remembered of a task while it's done.
#[derive(Default)]
pub struct Care {
    pub about: Vec<String>,
    question: bool,
    task: String,
    /// All that was on a screen, once.
    seen: Vec<String>,
    /// Apps that were in front.
    been: Vec<String>,
    /// Rows, tabs and links that were pressed: app and name.
    pressed: Vec<(String, String)>,
    /// Windows with nothing more to scroll to.
    whole: Vec<(String, String)>,
    /// Steps refused once: the second time they're meant.
    meant: Vec<Step>,
    /// An answer was looked for on a screen and wasn't there: the words that seemed right weren't.
    missed: bool,
    /// What was typed last and not saved yet, and in what.
    typed: Option<(Target, String)>,
}

impl Care {
    pub fn new(task: &str) -> Care {
        Care {
            about: words(task),
            question: asks(task),
            task: task.to_string(),
            ..Care::default()
        }
    }

    /// The next part of the same ask: what was seen stays known.
    pub fn next(self, task: &str) -> Care {
        Care {
            seen: self.seen,
            ..Care::new(task)
        }
    }

    /// The answer isn't on the screen.
    pub fn missed(&mut self) {
        self.missed = true;
    }

    pub fn question(&self) -> bool {
        self.question
    }

    /// Whether the task is about more than one of something.
    pub fn many(&self) -> bool {
        let t = format!(" {} ", plain(&self.task));
        [" all ", " every ", " each ", " both ", " everything "]
            .iter()
            .any(|w| t.contains(w))
    }

    /// The screen as it is now.
    pub fn look(&mut self, screen: &Screen) {
        if !self.been.contains(&screen.app) {
            self.been.push(screen.app.clone());
        }
        let all = [&screen.window, &screen.address];
        let all = all
            .into_iter()
            .chain(screen.elements.iter().flat_map(|e| [&e.name, &e.value]));
        for t in all {
            if !t.is_empty() && !self.seen.contains(t) {
                self.seen.push(t.clone());
            }
        }
    }

    /// `step` was done; `changed` says whether the screen is different for it.
    pub fn did(&mut self, step: &Step, screen: &Screen, changed: bool) {
        match step {
            Step::Press { on, .. } => {
                let k = (screen.app.clone(), on.name.clone());
                if !self.pressed.contains(&k) {
                    self.pressed.push(k);
                }
                if matches!(on.role, Role::Button | Role::MenuItem) {
                    self.typed = None;
                }
            }
            Step::Type {
                on: Some(on), text, ..
            } if !looks_things_up(&on.name) && !text.ends_with('\n') => {
                self.typed = Some((on.clone(), text.clone()));
            }
            Step::Keys { .. } | Step::Menu { .. } | Step::Type { .. } => self.typed = None,
            Step::Scroll { .. } if !changed => {
                self.whole.push((screen.app.clone(), screen.window.clone()));
            }
            _ => {}
        }
    }

    fn first(&mut self, step: &Step) -> bool {
        let new = !self.meant.contains(step);
        if new {
            self.meant.push(step.clone());
        }
        new
    }

    /// Why `step` isn't done, if it isn't, in words for the model.
    pub fn refuse(&mut self, step: &Step, screen: &Screen) -> Option<No> {
        if self.question && changes(step, screen) {
            return Some(No::Say(
                "The task is a question: only look and read, and change nothing. Open, press a row, or answer with done and the answer."
                    .into(),
            ));
        }
        // (what's typed is saved before a new one is begun)
        if begins(step)
            && !self.question
            && let Some(save) = self.unsaved(screen)
        {
            return Some(No::First(save));
        }
        match step {
            Step::Scroll { .. }
                if self
                    .whole
                    .contains(&(screen.app.clone(), screen.window.clone())) =>
            {
                Some(No::Say("There is nothing more to see by scrolling. Press a thing in the list, or open another app.".into()))
            }
            // (a switch the task doesn't speak of: a small model presses the first one it sees)
            Step::Press { on, .. }
                if matches!(on.role, Role::Switch | Role::Radio | Role::Checkbox)
                    && shared(&self.about, &on.name) == 0
                    && self.first(step) =>
            {
                Some(No::Say(format!(
                    "The task doesn't say to change “{}”. What it's about may be in another place: press another row or open another app.",
                    tidy(&on.name, 60)
                )))
            }
            _ if self.stranger(step, screen).is_some() => self.stranger(step, screen).map(No::Say),
            // (Delete is for what's picked, and that has to be what the task names)
            Step::Press { .. } | Step::Menu { .. } | Step::Keys { .. }
                if for_one(step) && !self.whichever() =>
            {
                self.other(screen)
            }
            // (a new one, or words, go where the list is open: that's the one the task names)
            _ if (begins(step) || writes(step)) && self.named(screen).is_some() => {
                self.named(screen).map(|on| No::First(Step::press(on)))
            }
            // (a small model begins a new one of whatever it's to tick off, delete or open)
            Step::Press { on, .. }
                if begins(step)
                    && !makes(&self.task)
                    && self.first(step) =>
            {
                Some(No::Say(format!(
                    "The task doesn't ask for a new one, so “{}” isn't it. Use what is there already: press it in the list, or press another row to find it.",
                    tidy(&on.name, 60)
                )))
            }
            // (typing takes the place of what's there)
            Step::Type { on: Some(on), text, .. } => {
                let there = screen.find(on).map(|i| screen.elements[i].value.trim())?;
                let long = there.contains('\n') || there.split_whitespace().count() > 3;
                let kept = plain(text).contains(&plain(there));
                if long && !kept && !replaces(&self.task) && self.first(step) {
                    return Some(No::Say(format!(
                        "That would take away what is in “{0}” now. To keep it, write: add \"{1}\" to \"{0}\"",
                        tidy(&on.name, 60),
                        tidy(text, 80)
                    )));
                }
                None
            }
            _ => None,
        }
    }

    /// The text for a note whose words are replaced: its first line is its name, and stays when the task goes by it.
    pub fn titled(&self, step: Step, screen: &Screen) -> Step {
        let Step::Type {
            on: Some(on),
            text,
            secret: false,
            from: None,
        } = &step
        else {
            return step;
        };
        let there = screen
            .find(on)
            .map_or("", |i| screen.elements[i].value.as_str());
        let Some((title, _)) = there.split_once('\n') else {
            return step;
        };
        let named = !title.trim().is_empty() && plain(&self.task).contains(&plain(title));
        if !on.app.ends_with(".Notes") || !named || plain(text).starts_with(&plain(title)) {
            return step;
        }
        Step::Type {
            on: Some(on.clone()),
            text: format!("{title}\n{text}"),
            secret: false,
            from: None,
        }
    }

    /// Why it isn't done: what's written waits for its Send, and it's for somebody the task doesn't name.
    pub fn unsent(&self, screen: &Screen) -> Option<String> {
        (0..screen.elements.len())
            .filter(|&i| screen.elements[i].enabled)
            .filter_map(|i| screen.target_of(i))
            .find_map(|on| self.stranger(&Step::press(on), screen))
    }

    /// Why a message doesn't go: it would reach somebody the task doesn't name.
    pub fn stranger(&self, step: &Step, screen: &Screen) -> Option<String> {
        let sends = match step {
            Step::Keys { keys } => keys == "return" || keys == "cmd+return",
            Step::Press { on, .. } => {
                on.role == Role::Button && plain(&on.name).starts_with("send")
            }
            Step::Menu { path } => path.last().is_some_and(|l| plain(l).starts_with("send")),
            _ => false,
        };
        let mail = crate::guard::mails(screen);
        if !sends || !(mail || crate::guard::chats(screen)) || self.whichever() {
            return None;
        }
        if mail {
            let field = |name: &str| {
                let f =
                    |e: &&crate::screen::Element| e.role == Role::Field && plain(&e.name) == name;
                screen.elements.iter().find(f).map(|e| e.value.trim())
            };
            // (an answer is known by who it goes to or by what it answers; a new email's subject says nothing of who gets it)
            let to = field("to").filter(|t| !t.is_empty())?;
            let answers = field("subject")
                .filter(|s| plain(s).starts_with("re:"))
                .unwrap_or_default();
            return (shared(&self.about, &format!("{to} {answers}")) == 0).then(|| {
                format!(
                    "That would go to {}, and the task names somebody else. Leave it unsent and open the right email. If it isn't there, write stuck.",
                    tidy(to, 60)
                )
            });
        }
        if screen
            .elements
            .iter()
            .any(|e| e.focused && looks_things_up(&e.name))
        {
            return None;
        }
        let to = screen.elements.iter().filter_map(|e| match e.role {
            Role::Row if e.picked => Some(e.name.as_str()),
            Role::Field if plain(&e.name) == "to" => Some(e.value.as_str()),
            _ => None,
        });
        let to: Vec<&str> = to.chain([screen.window.as_str()]).collect();
        (shared(&self.about, &to.join(" ")) == 0).then(|| {
            format!(
                "That would go to {}, and the task names somebody else. Press the right one in the list. If they aren't there, write stuck.",
                tidy(to.first().copied().unwrap_or_default(), 60)
            )
        })
    }

    /// Whether the task is only to take one thing away, and the last step did.
    pub fn gone(&self, step: &Step, changed: &[String]) -> bool {
        const AWAY: &[&str] = &["delete", "remove", "archive", "trash"];
        let away = |n: &str| plain(n).split(' ').any(|w| AWAY.contains(&w));
        let does = match step {
            Step::Press { on, .. } => {
                matches!(on.role, Role::Button | Role::MenuItem) && away(&on.name)
            }
            Step::Menu { path } => path.last().is_some_and(|l| away(l)),
            Step::Keys { keys } => keys == "cmd+delete",
            _ => false,
        };
        let task = format!(" {} ", plain(&self.task));
        let more = [" and ", ", ", " then ", ". ", "; "];
        does && !changed.is_empty()
            && away(&task)
            && !self.question
            && !self.many()
            && !more.iter().any(|w| task.contains(w))
    }

    /// Whether a note says just what the task tells it to: its name, then its words, and nothing else.
    pub fn noted(&self, screen: &Screen) -> bool {
        const KIND: &[&str] = &[
            "note", "notes", "text", "words", "title", "titled", "create", "replace", "change",
            "rewrite", "contents", "saying", "reads", "contains",
        ];
        if !screen.id.ends_with(".Notes") || !(creates(&self.task) || replaces(&self.task)) {
            return false;
        }
        let task = plain(&self.task);
        screen.elements.iter().any(|e| {
            let Some((name, body)) = e.value.trim().split_once('\n') else {
                return false;
            };
            let (name, body) = (plain(name.trim()), plain(body.trim()));
            let has = words(&e.value);
            e.role == Role::Field
                && !name.is_empty()
                && !body.is_empty()
                && task.contains(&name)
                && task.contains(&body)
                && self
                    .about
                    .iter()
                    .all(|w| has.contains(w) || KIND.contains(&w.as_str()))
        })
    }

    /// Whether the task is about a list of things to do, whose place isn't a note.
    pub fn listed(&self) -> bool {
        let t = format!(" {} ", plain(&self.task).replace([',', '.'], " "));
        let says = |w: &[&str]| w.iter().any(|w| t.contains(w));
        !self.question
            && !says(&[" note ", " notes ", " file ", " folder ", " email "])
            && (says(&[
                " list ",
                " tick ",
                " remind ",
                " reminder ",
                " to-do ",
                " check off ",
            ]) || says(&[" mark "]) && says(&[" done ", " finished ", " complete "]))
    }

    /// Whether the task takes what's open or picked as it is, or all there are.
    fn whichever(&self) -> bool {
        let t = format!(" {} ", plain(&self.task));
        self.about.is_empty()
            || self.many()
            || [
                " this ",
                " selected ",
                " open ",
                " it ",
                " that's ",
                " first ",
                " last ",
                " latest ",
                " newest ",
                " oldest ",
            ]
            .iter()
            .any(|w| t.contains(w))
    }

    /// Why what's picked isn't what the task names, if it isn't.
    fn other(&self, screen: &Screen) -> Option<No> {
        // (what every task of the kind says)
        const KINDS: &[&str] = &[
            "note",
            "notes",
            "email",
            "mail",
            "message",
            "file",
            "folder",
            "event",
            "reminder",
            "photo",
            "picture",
            "contact",
            "delete",
            "archive",
            "remove",
            "trash",
            "rename",
            "reply",
            "forward",
            "duplicate",
            "move",
            "throw",
            "away",
            "answer",
            "song",
            "music",
            "play",
            "listen",
            "put",
        ];
        let about: Vec<String> = self
            .about
            .iter()
            .filter(|w| {
                !KINDS.contains(&w.as_str()) && shared(std::slice::from_ref(w), &screen.app) == 0
            })
            .cloned()
            .collect();
        if about.is_empty() {
            return None;
        }
        let rows = || {
            screen
                .elements
                .iter()
                .filter(|e| e.role == Role::Row && e.enabled)
        };
        rows().next()?;
        let picked: Vec<&Element> = rows().filter(|e| e.picked).collect();
        let texts = screen
            .elements
            .iter()
            .filter(|e| matches!(e.role, Role::Text | Role::Field))
            .map(|e| {
                if e.role == Role::Field {
                    e.value.as_str()
                } else {
                    e.name.as_str()
                }
            });
        let open: Vec<&str> = picked
            .iter()
            .map(|e| e.name.as_str())
            .chain(texts)
            .collect();
        let is = shared(&about, &open.join(" "));
        let best = rows()
            .filter(|e| !e.picked)
            .max_by_key(|e| (shared(&about, &e.name), std::cmp::Reverse(e.name.len())));
        match best {
            Some(e) if shared(&about, &e.name) > is => {
                let i = screen.elements.iter().position(|o| std::ptr::eq(o, e))?;
                Some(No::First(Step::press(screen.target_of(i)?)))
            }
            _ if is == 0 => Some(No::Say(
                "What is selected isn't what the task names. Press the right one first. If there is no such thing, write stuck."
                    .into(),
            )),
            _ => None,
        }
    }

    /// A row whose whole name is in the task, when none of those is open.
    fn named(&self, screen: &Screen) -> Option<Target> {
        let rows: Vec<&Element> = screen
            .elements
            .iter()
            .filter(|e| e.role == Role::Row && e.enabled)
            .filter(|e| {
                let w = words(&e.name);
                !w.is_empty() && shared(&w, &self.task) == w.len()
            })
            .collect();
        let open = rows.iter().any(|e| {
            e.picked
                || self
                    .pressed
                    .iter()
                    .any(|(a, n)| *a == screen.app && *n == e.name)
        });
        let first = rows.first().filter(|_| !open)?;
        let i = screen
            .elements
            .iter()
            .position(|e| std::ptr::eq(e, *first))?;
        screen.target_of(i)
    }

    /// Whether the person should be asked before `step`: words of theirs would go.
    pub fn takes_away(&self, step: &Step, screen: &Screen) -> Option<String> {
        let Step::Type {
            on: Some(on), text, ..
        } = step
        else {
            return None;
        };
        let there = screen.find(on).map(|i| screen.elements[i].value.trim())?;
        let long = there.contains('\n') || there.split_whitespace().count() > 3;
        (long
            && !looks_things_up(&on.name)
            && !plain(text).contains(&plain(there))
            && !replaces(&self.task))
        .then(|| {
            format!(
                "Replace “{}” in {} with “{}”?",
                tidy(there, 80),
                screen.app,
                tidy(text, 80)
            )
        })
    }

    /// What a small model overlooks: what on the screen the task speaks of, and where it hasn't looked.
    pub fn hints(&self, screen: &Screen, shown: &[usize], apps: &[(String, &str)]) -> String {
        let labels = screen.labels(shown);
        let mut near: Vec<(usize, &String, bool)> = Vec::new();
        let mut unread: Vec<&String> = Vec::new();
        for (i, label) in shown.iter().zip(&labels) {
            let e: &Element = &screen.elements[*i];
            if !e.role.acts() || !e.enabled || e.name.is_empty() {
                continue;
            }
            let been = self
                .pressed
                .iter()
                .any(|(a, n)| *a == screen.app && *n == e.name);
            if e.role == Role::Row && !been && !e.picked {
                unread.push(label);
            }
            let n = shared(&self.about, &e.name);
            if n > 0 && !been && !e.picked && e.role != Role::Field {
                near.push((n, label, e.role == Role::Row));
            }
        }
        let texts = screen
            .elements
            .iter()
            .filter(|e| !e.role.acts() || e.role == Role::Field)
            .any(|e| shared(&self.about, &e.name) + shared(&self.about, &e.value) > 0);
        let mut out = String::new();
        let quoted = |v: &[&String]| {
            v.iter()
                .map(|l| format!("\"{l}\""))
                .collect::<Vec<_>>()
                .join(", ")
        };
        if !near.is_empty() {
            near.sort_by_key(|n| std::cmp::Reverse(n.0));
            let most = near[0].0;
            let v: Vec<&String> = near
                .iter()
                .filter(|n| n.0 == most)
                .take(4)
                .map(|n| n.1)
                .collect();
            out.push_str(&format!("(About the task: {}.)\n", quoted(&v)));
        }
        if self.missed || near.is_empty() && !texts && !self.been.is_empty() {
            if !unread.is_empty() {
                unread.truncate(12);
                out.push_str(&format!("(Not opened yet here: {}.)\n", quoted(&unread)));
            }
            if self.question {
                let more: Vec<String> = apps
                    .iter()
                    .filter(|(a, what)| {
                        !what.is_empty()
                            && !self.been.contains(a)
                            && !["Music", "Clock", "Finder"].contains(&a.as_str())
                    })
                    .map(|(a, what)| format!("{a} ({what})"))
                    .collect();
                if !more.is_empty() {
                    out.push_str(&format!(
                        "(If the answer isn't here, these apps weren't looked in yet: {}.)\n",
                        more.join("; ")
                    ));
                }
            }
        }
        out
    }

    /// Whether an answer says something no screen said: numbers and names a small model made up.
    pub fn made_up(&self, answer: &str) -> bool {
        let all = plain(&format!("{} {}", self.seen.join(" "), self.task)).replace('’', "'");
        let has: Vec<String> = all
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(String::from)
            .collect();
        let bare = |w: &str| w.trim_start_matches('0').to_string();
        let numbers = plain(answer)
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.chars().any(|c| c.is_ascii_digit()))
            .any(|w| !has.iter().any(|h| bare(h) == bare(w)));
        let said = words(answer);
        let known = said
            .iter()
            .filter(|w| has.iter().any(|h| alike(h, w)))
            .count();
        numbers
            || !says_no(answer) && (said.is_empty() && answer.len() > 4 || known * 2 < said.len())
    }

    /// What was typed and is still waiting for a button or Return: the step that saves it.
    pub fn unsaved(&mut self, screen: &Screen) -> Option<Step> {
        const SAVES: &[&str] = &[
            "add",
            "save",
            "done",
            "create",
            "ok",
            "send",
            "submit",
            "start",
            "apply",
            "set",
            "sign up",
            "subscribe",
            "continue",
            "go",
        ];
        let (on, text) = self.typed.take()?;
        let i = screen.find(&on)?;
        let e = &screen.elements[i];
        // (a page of text keeps itself)
        if plain(&e.value) != plain(&text)
            || on.app.ends_with(".Notes")
            || on.app.ends_with(".TextEdit")
        {
            return None;
        }
        let field = on.clone();
        let button = screen.elements.iter().position(|b| {
            b.role == Role::Button && b.enabled && SAVES.contains(&plain(&b.name).as_str())
        });
        let step = match button.and_then(|i| screen.target_of(i)) {
            Some(b) => Step::press(b),
            // (where the keys go is the field, or it's pressed first)
            None if e.focused => Step::Keys {
                keys: "return".into(),
            },
            None => {
                self.typed = Some((on.clone(), text.clone()));
                Step::press(on)
            }
        };
        if self.stranger(&step, screen).is_some() {
            // (it stays unsaved)
            self.typed = Some((field, text));
        }
        Some(step)
    }

    /// A button the task names by its very word (`Archive the email…`) and that nobody pressed.
    pub fn unpressed(&mut self, screen: &Screen, did: &[&Step]) -> Option<String> {
        let task = plain(&self.task);
        let says: Vec<&str> = task.split(|c: char| !c.is_alphanumeric()).collect();
        let b = screen.elements.iter().find(|b| {
            b.role == Role::Button
                && b.enabled
                && says.contains(&plain(&b.name).as_str())
                && !did.iter().any(
                    |s| matches!(s, Step::Press { on, .. } if plain(&on.name) == plain(&b.name)),
                )
        })?;
        let step = Step::press(Target {
            app: screen.id.clone(),
            window: String::new(),
            role: b.role,
            name: b.name.clone(),
            inside: Vec::new(),
            nth: 0,
        });
        self.first(&step).then(|| {
            format!(
                "“{0}” wasn't pressed yet, and the task says it. Press \"{0}\".",
                tidy(&b.name, 40)
            )
        })
    }
}

/// Whether a step does something to the one thing that's picked.
fn for_one(step: &Step) -> bool {
    const DOES: &[&str] = &[
        "delete",
        "archive",
        "remove",
        "trash",
        "rename",
        "reply",
        "forward",
        "duplicate",
        "play",
        "favourite",
        "favorite",
    ];
    let says = |n: &str| plain(n).split(' ').any(|w| DOES.contains(&w));
    match step {
        Step::Press { on, .. } => {
            matches!(on.role, Role::Button | Role::MenuItem) && says(&on.name)
        }
        Step::Menu { path } => path.last().is_some_and(|l| says(l)),
        Step::Keys { keys } => keys == "cmd+delete",
        _ => false,
    }
}

/// Whether a button begins something new (`New Note`, `Add Alarm`).
fn begins(step: &Step) -> bool {
    let name = match step {
        Step::Press { on, .. } if on.role == Role::Button => plain(&on.name),
        Step::Menu { path } => path.last().map_or(String::new(), |l| plain(l)),
        _ => return false,
    };
    name.starts_with("new ") || name.starts_with("add ")
}

/// Whether a step puts words anywhere but in a search.
fn writes(step: &Step) -> bool {
    matches!(step, Step::Type { on: Some(on), .. } if !looks_things_up(&on.name))
}

/// The web address a task names, if it names one: `shop.example/lamp`, not `kim@post.example` or `Snow.jpg`.
pub fn address(task: &str) -> Option<String> {
    const FILES: &[&str] = &[
        "jpg", "jpeg", "png", "gif", "heic", "pdf", "txt", "md", "rtf", "zip", "dmg", "doc",
        "docx", "xls", "xlsx", "ppt", "pptx", "csv", "mp3", "m4a", "wav", "mp4", "mov", "key",
        "pages", "numbers", "html", "json", "app",
    ];
    task.split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric() && c != '/')
                .to_string()
        })
        .find(|w| {
            if w.contains('@') {
                return false;
            }
            let bare = w.split_once("://").map_or(w.as_str(), |r| r.1);
            let host = bare.split('/').next().unwrap_or_default();
            let Some((name, last)) = host.rsplit_once('.') else {
                return false;
            };
            !name.is_empty()
                && last.chars().count() > 1
                && last.chars().all(char::is_alphabetic)
                && !FILES.contains(&last.to_lowercase().as_str())
        })
}

/// Whether a task plainly makes something new: then what it names isn't there yet.
pub fn creates(task: &str) -> bool {
    const NEW: &[&str] = &[
        "make", "new", "create", "write", "add", "remind", "plan", "set", "send", "start", "book",
        "note", "put",
    ];
    plain(task).split(' ').take(2).any(|w| NEW.contains(&w))
}

/// Whether a task may need something new.
fn makes(task: &str) -> bool {
    const NOT: &[&str] = &[
        "tick", "check", "mark", "complete", "delete", "remove", "archive", "open", "play",
        "rename", "cancel", "turn", "switch", "trash", "throw", "show", "find",
    ];
    // (a word nobody listed, or another language: it may)
    !plain(task).split(' ').take(4).any(|w| NOT.contains(&w))
}

/// Whether a task says that what's there is to go.
fn replaces(task: &str) -> bool {
    let t = plain(task);
    [
        "replace",
        "change",
        "rewrite",
        "instead",
        "overwrite",
        "only say",
        "rename",
        "correct",
        "clear",
        "empty",
    ]
    .iter()
    .any(|w| t.contains(w))
}

/// Whether an answer says there is none.
pub fn says_no(answer: &str) -> bool {
    let a = format!(" {} ", plain(answer)).replace('’', "'");
    [" no ", " not ", "n't ", " none ", " nothing ", " no, "]
        .iter()
        .any(|w| a.contains(w))
}
