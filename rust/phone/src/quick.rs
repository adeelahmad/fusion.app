//! What Siri, Shortcuts, the Apple Watch and other apps' links may ask in one go (ADR-149): a question, a search, a
//! note, what waits, who to catch up with, the last thing copied. Each is one [`Quick`] in and one [`Said`] out, both
//! JSON, so the Swift that Apple asks for (App Intents, the Watch's screens) only passes them along.

use std::path::Path;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::client::{Account, Client, Problem};
use crate::outbox;
use crate::store::Folder;
use crate::text::encode;
use crate::when::{count, length, spelled};

/// How many results a question or a search brings when nobody says.
const MOST: usize = 5;
/// The longest text Siri says aloud, in characters.
const ALOUD: usize = 400;
/// The longest note, in bytes: longer texts are files.
const LONGEST: usize = 500_000;
/// The longest to-do, in characters.
const TODO: usize = 2000;

/// The most of a picture one message to a Watch has room for, in base 64.
pub const PICTURE: usize = 44_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Quick {
    /// Answer from the archive; what was found when there's no answer.
    Ask {
        words: String,
    },
    Search {
        words: String,
        #[serde(default)]
        most: usize,
    },
    /// Keep a text in the archive.
    Note {
        text: String,
    },
    /// Add something to do, in a project or an area if one is named (ADR-163).
    Todo {
        text: String,
        #[serde(default)]
        home: String,
    },
    /// Add a project or an area: `kind` is one of the two.
    Home {
        kind: String,
        name: String,
    },
    /// What there is to do.
    Todos,
    /// Tick a to-do off, or not after all.
    Tick {
        id: i64,
        yes: bool,
    },
    /// What waits for a yes or no.
    Waiting,
    Decide {
        id: i64,
        yes: bool,
    },
    /// A game's question for a glance (ADR-224): something found, right or not?
    Play,
    /// The answer to one, `name` its [`Thing::id`]; `kind`: `yes`, `no` or `unsure`.
    Answer {
        name: String,
        kind: String,
    },
    /// The last answer from the Watch, taken back.
    Unsay,
    CatchUp,
    /// The last text copied on the computer.
    Copied,
}

/// Something found, waiting, or to do.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Thing {
    /// What it is to Fusion: a file (`m12`, `x7`), an approval's number, or a person's name.
    pub id: String,
    pub title: String,
    pub detail: String,
    pub text: String,
    /// A link that opens it in the app; "": there's none.
    pub link: String,
    /// It waits for a yes or no, and this device may give it.
    pub decide: bool,
    /// What it looks like, as a JPEG in base 64; "": it has no picture.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub picture: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Said {
    /// It was done. Not: `say` is why.
    pub ok: bool,
    /// What to say aloud, or show in a line or two.
    pub say: String,
    /// All of it, to use in a shortcut.
    pub text: String,
    pub things: Vec<Thing>,
    /// Kept on this device until the computer answers.
    pub kept: bool,
}

impl Said {
    fn yes(say: impl Into<String>, text: impl Into<String>, things: Vec<Thing>) -> Said {
        Said {
            ok: true,
            say: say.into(),
            text: text.into(),
            things,
            kept: false,
        }
    }

    /// Small enough for one message to a Watch (iOS takes about 64 KB), and to read on one.
    #[must_use]
    pub fn for_watch(mut self) -> Said {
        self.text = short(&self.text, 6000);
        self.things.truncate(12);
        for t in &mut self.things {
            t.title = short(&t.title, 120);
            t.text = short(&t.text, 400);
            // (the app makes it smaller first: ios/src/watch.rs)
            if t.picture.len() > PICTURE {
                t.picture.clear();
            }
        }
        self
    }

    pub fn no(why: impl std::fmt::Display) -> Said {
        Said {
            say: why.to_string(),
            ..Said::default()
        }
    }
}

/// What a quick ask needs besides the call itself.
pub struct With<'a> {
    pub folder: &'a Folder,
    /// None: not paired (or the token can't be read now).
    pub fusion: Option<(&'a Client<'a>, &'a Account)>,
    /// A new file's id: letters and digits.
    pub id: String,
}

pub const PAIR_FIRST: &str =
    "Pair this device with your Fusion first: open the Fusion app, then More › Set up.";

fn s<'v>(v: &'v Value, k: &str) -> &'v str {
    v[k].as_str().unwrap_or_default()
}

fn list<'v>(v: &'v Value, k: &str) -> &'v [Value] {
    v[k].as_array().map(Vec::as_slice).unwrap_or_default()
}

/// Do it. Never fails: what went wrong is what's said.
pub fn run(q: &Quick, with: &With<'_>) -> Said {
    // what's added is kept whether or not Fusion can be reached
    match q {
        Quick::Note { text } => return note(text, with),
        Quick::Todo { text, home } => return add("todo", text, home, with),
        Quick::Home { kind, name } => {
            let kind = if kind == "area" { "area" } else { "project" };
            return add(kind, name, "", with);
        }
        _ => {}
    }
    let Some((c, a)) = with.fusion else {
        return Said::no(PAIR_FIRST);
    };
    let done = match q {
        Quick::Ask { words } => match ask(c, words) {
            Err(Problem::Unreachable) => apart(c, words, MOST, true).ok_or(Problem::Unreachable),
            r => r,
        },
        Quick::Search { words, most } => {
            let most = if *most == 0 { MOST } else { *most };
            match search(c, words, most) {
                Err(Problem::Unreachable) => {
                    apart(c, words, most, false).ok_or(Problem::Unreachable)
                }
                r => r,
            }
        }
        Quick::Waiting => waiting(c, a),
        Quick::Decide { id, yes } => decide(with.folder, c, *id, *yes),
        Quick::Play => play(c, a),
        Quick::Answer { name, kind } => match crate::games::from_watch(name, kind) {
            Some(t) => change(with.folder, c, &t, "Kept."),
            None => Ok(Said::no("Answer yes, no or not sure.")),
        },
        Quick::Unsay => change(with.folder, c, &crate::games::unsay("watch"), "Undone."),
        Quick::CatchUp => catch_up(c),
        Quick::Copied => copied(c),
        Quick::Todos => todos(c, a),
        Quick::Tick { id, yes } => tick(with.folder, c, *id, *yes),
        Quick::Note { .. } | Quick::Todo { .. } | Quick::Home { .. } => return Said::default(),
    };
    let mut said = done.unwrap_or_else(Said::no);
    if said.ok && c.old().is_some() {
        said.say = format!(
            "Your computer isn't connected, so this is from earlier. {}",
            said.say
        );
    }
    said
}

/// The start of a text in at most `most` characters, ended at a sentence or a word.
fn short(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.into();
    }
    let cut: String = text.chars().take(most).collect();
    if let Some(at) = cut.rfind(['.', '!', '?', '۔', '।'])
        && at >= cut.len() / 2
    {
        let end = at + cut[at..].chars().next().map_or(1, char::len_utf8);
        return cut[..end].into();
    }
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(a, _)| a);
    format!("{cut}…")
}

/// An answer without the numbers of its sources (`[2]`), which mean nothing aloud.
fn unsourced(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('[') {
        let (before, after) = rest.split_at(at);
        let number = after[1..].split_once(']').filter(|(n, _)| {
            !n.is_empty() && n.chars().all(|c| c.is_ascii_digit() || ", ".contains(c))
        });
        if let Some((_, then)) = number {
            out.push_str(before.trim_end());
            rest = then;
        } else {
            out.push_str(before);
            out.push('[');
            rest = &after[1..];
        }
    }
    out.push_str(rest);
    out.trim().into()
}

/// What a search brought back.
struct Near {
    things: Vec<Thing>,
    /// None of them has the words: they're only the closest in meaning, however far that is (a search by meaning
    /// always has a closest file, for a word nobody ever wrote too).
    only_close: bool,
}

/// A search's results as things: people first, as on the results page.
fn found(c: &Client<'_>, words: &str, most: usize) -> Result<Near, Problem> {
    let v = c.json(
        "GET",
        &format!("search?q={}&tab=all&page=1&per={most}", encode(words)),
        None,
    )?;
    // (an older Fusion doesn't say how a file was found)
    let by_meaning = |r: &Value| {
        let by = list(r, "by");
        !by.is_empty() && by.iter().all(|b| b == "meaning")
    };
    let only_close = list(&v, "people").is_empty() && list(&v, "results").iter().all(by_meaning);
    let people = list(&v, "people").iter().map(|p| {
        let name = s(p, "name").to_string();
        Thing {
            link: crate::links::to_person(&name),
            id: name.clone(),
            title: name,
            detail: "Person".into(),
            ..Thing::default()
        }
    });
    let files = list(&v, "results").iter().map(|r| {
        let first = list(r, "snippets").first();
        let text: String = first.map_or_else(
            || s(r, "description").to_string(),
            |f| list(f, "parts").iter().map(|p| s(p, "t")).collect(),
        );
        let when = first
            .and_then(|f| f["t0"].as_f64())
            .map(length)
            .unwrap_or_default();
        Thing {
            id: s(r, "ref").into(),
            title: s(r, "title").into(),
            detail: [
                crate::screens::kind_name(s(r, "type")),
                first.map(|f| s(f, "speaker")).unwrap_or_default(),
                &when,
            ]
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(", "),
            text: text.split_whitespace().collect::<Vec<_>>().join(" "),
            link: crate::links::to_file(s(r, "ref"), s(r, "title")),
            decide: false,
            ..Thing::default()
        }
    });
    Ok(Near {
        things: people.chain(files).take(most).collect(),
        only_close,
    })
}

/// Things as lines of text, for a shortcut.
fn lines(things: &[Thing]) -> String {
    things
        .iter()
        .map(|t| match (t.title.as_str(), t.text.as_str()) {
            (a, "") if t.detail.is_empty() => a.to_string(),
            (a, "") => format!("{a} ({})", t.detail),
            // (a note's name is its first words)
            (a, b) if b.starts_with(a) => b.to_string(),
            (a, b) => format!("{a}: {b}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn told(things: Vec<Thing>) -> Said {
    let say = match things.as_slice() {
        [] => "Nothing found in your Fusion. Try other words, or fewer of them.".to_string(),
        [one] => format!("Found: {}", short(&lines(std::slice::from_ref(one)), ALOUD)),
        [first, ..] => format!(
            "Found {}. The first is {}",
            count(things.len() as u64, "thing"),
            short(&lines(std::slice::from_ref(first)), ALOUD)
        ),
    };
    Said::yes(say, lines(&things), things)
}

/// [`told`], and said plainly when nothing has the words.
fn told_near(near: Near) -> Said {
    let closest = near
        .things
        .first()
        .filter(|_| near.only_close)
        .map(|t| short(&lines(std::slice::from_ref(t)), ALOUD));
    let t = told(near.things);
    match closest {
        Some(closest) => Said {
            say: format!("Nothing in your Fusion has those words. The closest is {closest}"),
            ..t
        },
        None => t,
    }
}

fn search(c: &Client<'_>, words: &str, most: usize) -> Result<Said, Problem> {
    if words.trim().is_empty() {
        return Ok(Said::no("Say what to look for."));
    }
    Ok(told_near(found(c, words, most.min(50))?))
}

fn ask(c: &Client<'_>, words: &str) -> Result<Said, Problem> {
    if words.trim().is_empty() {
        return Ok(Said::no("Say what you want to know."));
    }
    // (the search first: it's quick, and stands when the answer takes too long for Siri)
    let near = found(c, words, MOST)?;
    let v = match c.json("GET", &format!("answer?q={}&ask=1", encode(words)), None) {
        Ok(v) => v,
        Err(Problem::Unpaired) => return Err(Problem::Unpaired),
        Err(Problem::Unreachable) => {
            // (the computer found something just now: it's only slow to write the answer)
            if c.old().is_none() {
                return Ok(told_near(near));
            }
            return Ok(apart(c, words, MOST, true).unwrap_or_else(|| told_near(near)));
        }
        Err(_) => return Ok(told_near(near)),
    };
    let text = unsourced(s(&v, "answer"));
    if text.is_empty() {
        return Ok(told_near(near));
    }
    let sources = list(&v, "sources")
        .iter()
        .map(|r| Thing {
            id: s(r, "ref").into(),
            title: s(r, "title").into(),
            detail: crate::screens::kind_name(s(r, "type")).into(),
            text: String::new(),
            link: crate::links::to_file(s(r, "ref"), s(r, "title")),
            decide: false,
            ..Thing::default()
        })
        .collect();
    Ok(Said::yes(short(&text, ALOUD), text, sources))
}

/// The computer is away: what this device kept, and an answer from it by the device's own AI if it has one.
fn apart(c: &Client<'_>, words: &str, most: usize, ask: bool) -> Option<Said> {
    let found = crate::apart::find(c.kept()?, words, most.min(50));
    if found.is_empty() {
        return None;
    }
    let answer = if ask {
        crate::apart::answer(words, &found)
    } else {
        None
    };
    let things: Vec<Thing> = found
        .into_iter()
        .map(|p| Thing {
            link: crate::links::to_file(&p.id, &p.title),
            id: p.id,
            title: p.title,
            text: p.text,
            ..Thing::default()
        })
        .collect();
    // (`run` says it when an earlier answer was used too)
    let away = if c.old().is_some() { "" } else { AWAY };
    const AWAY: &str =
        "Your computer isn't connected, so this is from what's kept on this device. ";
    Some(match answer {
        Some(a) => Said::yes(format!("{away}{}", short(&a, ALOUD)), a, things),
        None => {
            let t = told(things);
            Said {
                say: format!("{away}{}", t.say),
                ..t
            }
        }
    })
}

/// A question that only reads, for [`crate::outside`].
pub(crate) fn read(q: &Quick, c: &Client<'_>, a: &Account) -> Result<Said, Problem> {
    match q {
        Quick::Waiting => waiting(c, a),
        _ => todos(c, a),
    }
}

/// A note's file name: its first words.
pub fn name_of(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("Note");
    let safe: String = line
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|~".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let mut name = String::new();
    for w in safe.split_whitespace() {
        if !name.is_empty() && name.chars().count() + w.chars().count() > 59 {
            break;
        }
        if !name.is_empty() {
            name.push(' ');
        }
        name.extend(w.chars().take(60));
    }
    let name = name.trim_matches(['.', ' ']);
    format!("{}.txt", if name.is_empty() { "Note" } else { name })
}

fn note(text: &str, with: &With<'_>) -> Said {
    let text = text.trim();
    if text.is_empty() {
        return Said::no("Say what to add.");
    }
    if text.len() > LONGEST {
        return Said::no("This text is too long for a note. Add it as a file.");
    }
    let kept = outbox::place(with.folder, &with.id, &name_of(text)).and_then(|at| {
        std::fs::write(&at, text).map_err(|e| format!("This wasn't kept on the device: {e}"))?;
        outbox::keep(&at)
    });
    match kept {
        Ok(()) => sent(with, "Added to your Fusion."),
        Err(why) => Said::no(why),
    }
}

/// What was just kept under [`With::id`] goes to Fusion now, or waits here.
pub fn sent(with: &With<'_>, done: &str) -> Said {
    let why = match with.fusion {
        None => PAIR_FIRST.to_string(),
        Some((c, _)) => match outbox::send_one(with.folder, c, &with.id) {
            Ok(true) => return Said::yes(done, done, Vec::new()),
            Ok(false) | Err(Problem::Unreachable) => String::new(),
            Err(p) => p.to_string(),
        },
    };
    kept(&why)
}

/// It waits on this device; `why` when it isn't only that the computer is away.
fn kept(why: &str) -> Said {
    let say = if why.is_empty() {
        "Kept for now. Fusion gets it the next time you open the app and your computer is awake."
            .to_string()
    } else {
        format!("Kept for now, not in Fusion yet. {why}")
    };
    Said {
        kept: true,
        ..Said::yes(say.clone(), say, Vec::new())
    }
}

/// A to-do, a project or an area: kept here first, then told to Fusion.
fn add(what: &str, text: &str, home: &str, with: &With<'_>) -> Said {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let most = if what == "todo" { TODO } else { 200 };
    if text.is_empty() {
        return Said::no(match what {
            "todo" => "Say what there is to do.",
            _ => "Say its name.",
        });
    }
    if text.chars().count() > most {
        return Said::no("This is too long. Add it as a note.");
    }
    let new = outbox::New {
        what: what.into(),
        text,
        home: home.split_whitespace().collect::<Vec<_>>().join(" "),
    };
    let name = name_of(&new.text);
    let name = format!("{}{}", name.trim_end_matches(".txt"), outbox::NEW);
    let written = outbox::place(with.folder, &with.id, &name).and_then(|at| {
        std::fs::write(&at, serde_json::to_vec(&new).unwrap_or_default())
            .map_err(|e| format!("This wasn't kept on the device: {e}"))?;
        outbox::keep(&at)
    });
    if let Err(why) = written {
        return Said::no(why);
    }
    let Some((c, _)) = with.fusion else {
        return kept(PAIR_FIRST);
    };
    let v = match new.tell(c, &with.id) {
        Ok(v) => v,
        Err(Problem::Unreachable) => return kept(""),
        Err(p) => return kept(&p.to_string()),
    };
    // (one that can't be taken away is sent again, and Fusion knows it by its id)
    let _ = outbox::forget(with.folder, &outbox::uid(&with.id));
    let (place, missing) = (s(&v, "home"), s(&v, "home_missing"));
    let say = match what {
        "todo" if !place.is_empty() => format!("Added to {place}."),
        "todo" if !missing.is_empty() => {
            format!("Added to your to-dos. You have no project or area called {missing}.")
        }
        "todo" => "Added to your to-dos.".to_string(),
        _ => format!("Your {what} {} is in Fusion.", new.text),
    };
    Said::yes(say.clone(), say, Vec::new())
}

fn todos(c: &Client<'_>, a: &Account) -> Result<Said, Problem> {
    let v = c.json("GET", "todos", None)?;
    let things: Vec<Thing> = list(&v, "todos")
        .iter()
        .map(|t| {
            let due = s(t, "due");
            Thing {
                id: t["id"].as_i64().unwrap_or_default().to_string(),
                title: s(t, "text").into(),
                detail: [
                    s(t, "home").to_string(),
                    if due.is_empty() {
                        String::new()
                    } else {
                        format!("due {}", spelled(due))
                    },
                ]
                .into_iter()
                .filter(|p| !p.is_empty())
                .collect::<Vec<_>>()
                .join(", "),
                decide: a.change,
                ..Thing::default()
            }
        })
        .collect();
    let say = match things.as_slice() {
        [] => "You have nothing to do.".to_string(),
        [one] => format!("1 to-do: {}", one.title),
        all => format!(
            "{}. The first ones: {}",
            count(all.len() as u64, "to-do"),
            all.iter()
                .take(3)
                .map(|t| t.title.as_str())
                .collect::<Vec<_>>()
                .join("; ")
        ),
    };
    let text = if things.is_empty() {
        say.clone()
    } else {
        lines(&things)
    };
    Ok(Said::yes(short(&say, ALOUD), text, things))
}

fn tick(folder: &Folder, c: &Client<'_>, id: i64, yes: bool) -> Result<Said, Problem> {
    let body = serde_json::json!({ "done": yes });
    let t = crate::page::Tell::call("PATCH", format!("todo?id={id}"), body);
    let done = if yes { "Done." } else { "It's open again." };
    change(folder, c, &t, done)
}

/// Tell Fusion a change, or keep it for when the computer is back, and say which.
fn change(
    folder: &Folder,
    c: &Client<'_>,
    t: &crate::page::Tell,
    done: &str,
) -> Result<Said, Problem> {
    if crate::changes::tell(folder, c, t)? == crate::changes::Told::Waits {
        let kept = "Kept on this device. Your computer isn't connected: it's told once it is.";
        return Ok(Said {
            kept: true,
            ..Said::yes(kept, kept, Vec::new())
        });
    }
    Ok(Said::yes(done, done, Vec::new()))
}

/// A file on this device to add, and the name to keep it by.
#[derive(Clone, Debug, Deserialize)]
pub struct File {
    pub at: String,
    pub name: String,
}

/// Copy files that are on this device, before any is sent: none is lost to a slow network. All or none, so a shortcut
/// that failed may be run again. Their ids.
pub fn keep_files(
    folder: &Folder,
    files: &[File],
    new_id: &dyn Fn() -> String,
) -> Result<Vec<String>, String> {
    let mut kept: Vec<String> = Vec::new();
    for f in files {
        let id = new_id();
        if let Err(why) = outbox::copy(folder, &id, &f.name, Path::new(&f.at)) {
            for id in &kept {
                let _ = outbox::forget(folder, id);
            }
            return Err(format!("{} wasn't added. {why}", f.name));
        }
        kept.push(id);
    }
    if kept.is_empty() {
        return Err("There are no files to add.".into());
    }
    Ok(kept)
}

/// What [`keep_files`] kept goes to Fusion now, or waits here.
pub fn send_files(kept: Vec<String>, with: &With<'_>) -> Said {
    let done = match kept.len() {
        1 => "Added to your Fusion.".to_string(),
        n => format!("Added {n} files to your Fusion."),
    };
    let mut last = Said::default();
    for id in kept {
        let one = With {
            folder: with.folder,
            fusion: with.fusion,
            id,
        };
        last = sent(&one, &done);
        if last.kept {
            break;
        }
    }
    last
}

/// Add a web page that was fetched from `address`.
pub fn page(address: &str, html: &str, with: &With<'_>) -> Said {
    let (name, html) = outbox::web_page(address, html);
    let kept = outbox::place(with.folder, &with.id, &name).and_then(|at| {
        std::fs::write(&at, &html)
            .map_err(|e| format!("There's no room for it on this device: {e}"))?;
        outbox::keep(&at)
    });
    match kept {
        Ok(()) => sent(with, "Added to your Fusion."),
        Err(why) => Said::no(why),
    }
}

fn waiting(c: &Client<'_>, a: &Account) -> Result<Said, Problem> {
    let v = c.json("GET", "waiting?state=pending&limit=20", None)?;
    let faces = list(&c.json("GET", "faces", None)?, "groups").len() as u64;
    let things: Vec<Thing> = list(&v, "approvals")
        .iter()
        .map(|x| Thing {
            id: x["id"].as_i64().unwrap_or_default().to_string(),
            title: s(x, "title").into(),
            detail: s(x, "resource_name").into(),
            text: s(x, "message").into(),
            link: String::new(),
            decide: a.change,
            ..Thing::default()
        })
        .collect();
    let n = v["pending"].as_u64().unwrap_or(things.len() as u64);
    let mut say = match things.first() {
        None => String::new(),
        Some(t) if n == 1 => format!("1 approval waits: {}", t.title),
        Some(t) => format!("{} wait. The first: {}", count(n, "approval"), t.title),
    };
    if faces > 0 {
        if !say.is_empty() {
            say.push_str(if say.ends_with(['.', '?', '!']) {
                " "
            } else {
                ". "
            });
        }
        say.push_str(&format!("{} to name in the app.", count(faces, "face")));
    }
    if say.is_empty() {
        say = "Nothing waits for you.".into();
    }
    let text = if things.is_empty() {
        say.clone()
    } else {
        lines(&things)
    };
    Ok(Said::yes(say, text, things))
}

fn decide(folder: &Folder, c: &Client<'_>, id: i64, yes: bool) -> Result<Said, Problem> {
    let t = crate::page::Tell::Approve { id, yes };
    change(folder, c, &t, if yes { "Approved." } else { "Rejected." })
}

/// Something Fusion found, to say yes or no to, as the person's own AI asks it.
fn play(c: &Client<'_>, a: &Account) -> Result<Said, Problem> {
    if !a.change {
        return Ok(Said::no(crate::screens::LOOK_ONLY));
    }
    let Some((q, picture)) = crate::games::for_watch(c)? else {
        return Ok(Said::yes(
            "Nothing to ask about now.",
            "Nothing to ask about now.",
            Vec::new(),
        ));
    };
    let title = s(&q, "question").to_string();
    // (a question is still one without its picture's bytes, where it has words)
    let picture = picture
        .and_then(|p| c.bytes(&p).ok())
        .map(|b| base64::engine::general_purpose::STANDARD.encode(b))
        .unwrap_or_default();
    let t = Thing {
        id: format!(
            "{}/{}",
            s(&q, "id"),
            q["clip"]["find"].as_i64().unwrap_or(0)
        ),
        title: title.clone(),
        detail: s(&q["clip"], "name").into(),
        text: s(&q["clip"], "text").into(),
        decide: true,
        picture,
        ..Thing::default()
    };
    Ok(Said::yes(title.clone(), title, vec![t]))
}

/// `3 weeks` of days.
fn stretch(days: u64) -> String {
    match days {
        0..=13 => count(days, "day"),
        14..=59 => count(days / 7, "week"),
        60..=729 => count(days / 30, "month"),
        _ => count(days / 365, "year"),
    }
}

fn lower(text: &str) -> String {
    let mut c = text.chars();
    c.next()
        .map(|f| f.to_lowercase().chain(c).collect())
        .unwrap_or_default()
}

fn catch_up(c: &Client<'_>) -> Result<Said, Problem> {
    let v = c.json("GET", "catchup", None).map_err(|e| match e {
        // (a Fusion from before catching up says only this)
        Problem::Said(s) if s == "not found" => Problem::Said(
            "Your Fusion doesn't know how to catch up yet. Update it on your computer.".into(),
        ),
        e => e,
    })?;
    if !v["me_known"].as_bool().unwrap_or(false) {
        return Ok(Said::no(
            "Fusion doesn't know which voice is yours yet. On your computer, open People › Catch up and pick yourself.",
        ));
    }
    let things: Vec<Thing> = list(&v, "people")
        .iter()
        .filter_map(|p| {
            let what = s(&p["first"], "text");
            let text = match s(p, "why") {
                "keep" => format!("You said you would {}", lower(what)),
                "ask" => what.to_string(),
                "while" => p["since"]
                    .as_u64()
                    .map(|d| format!("{} since you talked", stretch(d)))?,
                "owed" => format!("They said they would {}", lower(what)),
                _ => return None,
            };
            let name = s(p, "name").to_string();
            Some(Thing {
                link: crate::links::to_person(&name),
                id: name.clone(),
                title: name,
                detail: spelled(s(&p["first"], "due")),
                text,
                decide: false,
                ..Thing::default()
            })
        })
        .take(12)
        .collect();
    if things.is_empty() {
        let none = "You're up to date with everyone.";
        return Ok(Said::yes(none, none, Vec::new()));
    }
    let say = things
        .iter()
        .take(3)
        .map(|t| {
            let end = if t.text.ends_with(['.', '?', '!']) {
                ""
            } else {
                "."
            };
            format!("{}: {}{end}", t.title, t.text)
        })
        .collect::<Vec<_>>()
        .join(" ");
    Ok(Said::yes(say, lines(&things), things))
}

fn copied(c: &Client<'_>) -> Result<Said, Problem> {
    let Some(clip) = c.clips("", 10)?.into_iter().find(|k| !k.text.is_empty()) else {
        return Ok(Said::no("Nothing copied on your computer is kept yet."));
    };
    let text = if clip.cut {
        c.clip_text(&clip.id)?
    } else {
        clip.text
    };
    Ok(Said::yes(short(&text, ALOUD), text, Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{account, fake, say};
    use crate::client::{Answer, Call, Http};
    use serde_json::json;

    fn with<T>(h: &dyn Http, paired: bool, f: impl FnOnce(&With<'_>, &Folder) -> T) -> T {
        let d = tempfile::tempdir().unwrap();
        let folder = Folder::new(d.path());
        let a = account();
        let c = Client::new(h, &a, "t");
        let w = With {
            folder: &folder,
            fusion: paired.then_some((&c, &a)),
            id: "N1".into(),
        };
        f(&w, &folder)
    }

    fn library(call: &Call) -> Result<Answer, String> {
        let at = call.url.split_once("/phone/v1/").unwrap().1;
        if at.starts_with("search?") {
            say(
                200,
                &json!({"people": [{"name": "Sana Malik"}], "results": [
                    {"ref": "m12", "type": "recording", "title": "Call with Sana", "snippets": [
                        {"speaker": "Sana", "t0": 65.0, "parts": [{"t": "the "}, {"t": "rent", "hit": true}, {"t": "\n is due"}]}]}]}),
            )
        } else {
            say(
                200,
                &json!({"status": "done", "answer": "It's 900 pounds [1]. Paid on the first [1, 2].",
                        "sources": [{"ref": "x7", "type": "document", "title": "Lease"}]}),
            )
        }
    }

    #[test]
    fn an_older_fusion_is_to_be_updated() {
        let h = fake(|_| say(404, &json!({"error": "not found"})));
        let r = with(&h, true, |w, _| run(&Quick::CatchUp, w));
        assert!(!r.ok && r.say.contains("Update it"), "{r:?}");
    }

    #[test]
    fn files_are_kept_all_or_none() {
        let h = fake(|_| Err("away".into()));
        with(&h, true, |w, folder| {
            let from = tempfile::tempdir().unwrap();
            let at = from.path().join("a.txt");
            std::fs::write(&at, "tea").unwrap();
            let file = |at: &Path, name: &str| File {
                at: at.display().to_string(),
                name: name.into(),
            };
            let n = std::cell::Cell::new(0);
            let id = || {
                n.set(n.get() + 1);
                format!("F{}", n.get())
            };
            let gone = file(&from.path().join("gone"), "gone.txt");
            let why = keep_files(folder, &[file(&at, "a.txt"), gone], &id).unwrap_err();
            assert!(why.starts_with("gone.txt wasn't added."), "{why}");
            assert!(outbox::waiting(folder).is_empty());
            assert!(keep_files(folder, &[], &id).is_err());
            let kept = keep_files(folder, &[file(&at, "a.txt"), file(&at, "b.txt")], &id).unwrap();
            let r = send_files(kept, w);
            assert!(r.ok && r.kept, "{r:?}");
            assert_eq!(outbox::waiting(folder).len(), 2);
        });
    }

    #[test]
    fn answers_a_question_without_the_numbers() {
        let h = fake(library);
        let q = Quick::Ask {
            words: "how much is the rent?".into(),
        };
        let r = with(&h, true, |w, _| run(&q, w));
        assert!(r.ok);
        assert_eq!(r.say, "It's 900 pounds. Paid on the first.");
        assert_eq!(r.things[0].id, "x7");
        assert_eq!(
            r.things[0].link,
            "fusion://x-callback-url/open?ref=x7&name=Lease"
        );
    }

    #[test]
    fn says_when_nothing_has_the_words() {
        let one = |by: Value, people: Value| {
            let h = fake(move |_| {
                let file = json!({"ref": "x1", "type": "document", "title": "Passport", "snippets": [], "by": by});
                say(200, &json!({"people": people, "results": [file]}))
            });
            let q = Quick::Search {
                words: "zzqqxx".into(),
                most: 5,
            };
            with(&h, true, |w, _| run(&q, w))
        };
        let r = one(json!(["meaning"]), json!([]));
        assert!(r.ok && r.things.len() == 1);
        assert_eq!(
            r.say,
            "Nothing in your Fusion has those words. The closest is Passport (Document)"
        );
        for by in [json!(["words", "meaning"]), json!(["words"]), Value::Null] {
            assert_eq!(one(by, json!([])).say, "Found: Passport (Document)");
        }
        let r = one(json!(["meaning"]), json!([{"name": "John"}]));
        assert!(r.say.starts_with("Found 2 things."), "{}", r.say);
    }

    #[test]
    fn says_what_it_found_when_there_is_no_answer() {
        // the answer takes too long: every address stops answering after the search
        let h = fake(|c| {
            if c.url.contains("/answer?") {
                Err("time".into())
            } else {
                library(c)
            }
        });
        let q = Quick::Ask {
            words: "rent".into(),
        };
        let r = with(&h, true, |w, _| run(&q, w));
        assert!(r.ok);
        assert_eq!(r.say, "Found 2 things. The first is Sana Malik (Person)");
        assert_eq!(r.things[1].text, "the rent is due");
        assert_eq!(r.things[1].detail, "Recording, Sana, 01:05");
        assert!(r.text.ends_with("Call with Sana: the rent is due"));
    }

    #[test]
    fn a_to_do_is_kept_away_and_sent_once() {
        let q = Quick::Todo {
            text: " Order\ntiles ".into(),
            home: "Kitchen".into(),
        };
        let away = fake(|_| Err("asleep".into()));
        let h = fake(|_| {
            say(
                200,
                &json!({"id": 1, "text": "Order tiles", "home": "Kitchen"}),
            )
        });
        with(&away, true, |w, f| {
            let r = run(&q, w);
            assert!(r.ok && r.kept, "{r:?}");
            assert_eq!(outbox::waiting(f)[0].shown(), "Order tiles");
            let a = account();
            assert_eq!(
                outbox::send(f, &Client::new(&h, &a, "t"), &|_, _| {})
                    .unwrap()
                    .len(),
                1
            );
            assert_eq!(outbox::waiting(f), []);
        });
        with(&h, true, |w, f| {
            assert_eq!(run(&q, w).say, "Added to Kitchen.");
            assert_eq!(outbox::waiting(f), []);
        });
        // the one kept and the one sent at once say the same thing, under the id they were made with
        for call in h.1.lock().unwrap().iter() {
            assert!(call.url.ends_with("/phone/v1/todo"), "{}", call.url);
            assert_eq!(
                serde_json::from_slice::<Value>(call.body.as_deref().unwrap()).unwrap(),
                json!({"uid": "N1", "text": "Order tiles", "home": "Kitchen"})
            );
        }
        let empty = Quick::Todo {
            text: " ".into(),
            home: String::new(),
        };
        with(&h, true, |w, _| assert!(!run(&empty, w).ok));
    }

    #[test]
    fn an_older_fusion_keeps_a_to_do_waiting_but_not_the_files_after_it() {
        let h = fake(|c| {
            if c.url.contains("/add?") {
                say(200, &json!({"ok": true}))
            } else {
                say(404, &json!({"error": "not found"}))
            }
        });
        with(&h, true, |w, f| {
            let r = run(
                &Quick::Home {
                    kind: "project".into(),
                    name: "Garden".into(),
                },
                w,
            );
            assert!(
                r.kept && r.say.contains("Update it on your computer"),
                "{r:?}"
            );
            let at = outbox::place(f, "N2", "after.txt").unwrap();
            std::fs::write(&at, "x").unwrap();
            outbox::keep(&at).unwrap();
            let a = account();
            let gone = outbox::send(f, &Client::new(&h, &a, "t"), &|_, _| {}).unwrap();
            assert_eq!(gone.len(), 1);
            // (alone, it's said why it waits)
            assert!(outbox::send(f, &Client::new(&h, &a, "t"), &|_, _| {}).is_err());
            let left: Vec<_> = outbox::waiting(f)
                .iter()
                .map(|w| w.shown().to_string())
                .collect();
            assert_eq!(left, ["Garden"]);
        });
    }

    #[test]
    fn to_dos_are_told_and_ticked() {
        let h = fake(|c| {
            if c.method == "PATCH" {
                return say(200, &json!({"id": 4}));
            }
            say(
                200,
                &json!({"open": 2, "todos": [
                {"id": 4, "text": "Pay the rent", "home": null, "due": "2027-01-31"},
                {"id": 2, "text": "Order tiles", "home": "Kitchen", "due": null}]}),
            )
        });
        with(&h, true, |w, _| {
            let r = run(&Quick::Todos, w);
            assert_eq!(r.say, "2 to-dos. The first ones: Pay the rent; Order tiles");
            assert_eq!(
                (r.things[0].detail.as_str(), r.things[1].detail.as_str()),
                ("due 31 January 2027", "Kitchen")
            );
            assert_eq!(run(&Quick::Tick { id: 4, yes: true }, w).say, "Done.");
        });
        assert!(h.1.lock().unwrap()[1].url.contains("/todo?id=4&_once="));
    }

    #[test]
    fn a_note_is_kept_when_fusion_is_away_and_sent_when_it_is_not() {
        let q = Quick::Note {
            text: " Buy lentils: 2 bags\nand cumin ".into(),
        };
        let h = fake(|_| Err("asleep".into()));
        with(&h, true, |w, f| {
            let r = run(&q, w);
            assert!(r.ok && r.kept, "{r:?}");
            assert_eq!(outbox::waiting(f)[0].name, "Buy lentils 2 bags.txt");
        });
        with(&h, false, |w, f| {
            let r = run(&q, w);
            assert!(r.kept && r.say.contains("Pair this device"));
            assert_eq!(outbox::waiting(f).len(), 1);
        });
        let h = fake(|_| say(200, &json!({"ok": true})));
        with(&h, true, |w, f| {
            // something bigger waits: it isn't sent on the way
            std::fs::write(f.outbox().join("x"), "").ok();
            let r = run(&q, w);
            assert_eq!(
                (r.ok, r.kept, r.say.as_str()),
                (true, false, "Added to your Fusion.")
            );
            assert_eq!(outbox::waiting(f), []);
        });
        assert_eq!(
            h.1.lock().unwrap()[0].body.as_deref(),
            Some("Buy lentils: 2 bags\nand cumin".as_bytes())
        );
        assert_eq!(name_of("...\n"), "Note.txt");
        assert_eq!(name_of("../../etc/passwd"), "etc passwd.txt");
    }

    #[test]
    fn what_waits_and_a_yes() {
        let h = fake(|c| {
            if c.url.contains("/waiting?") {
                say(
                    200,
                    &json!({"pending": 2, "approvals": [{"id": 4, "title": "Send the lease?"}, {"id": 5, "title": "B"}]}),
                )
            } else if c.url.ends_with("/faces") {
                say(200, &json!({"groups": [{}, {}]}))
            } else {
                say(200, &json!({"ok": true}))
            }
        });
        with(&h, true, |w, _| {
            let r = run(&Quick::Waiting, w);
            assert_eq!(
                r.say,
                "2 approvals wait. The first: Send the lease? 2 faces to name in the app."
            );
            assert!(r.things[0].decide && r.things[0].id == "4");
            assert_eq!(run(&Quick::Decide { id: 4, yes: true }, w).say, "Approved.");
        });
        let asked = h.1.lock().unwrap();
        assert!(asked[2].url.contains("/approve?id=4&_once="));
    }

    #[test]
    fn who_to_catch_up_with() {
        let h = fake(|_| {
            say(
                200,
                &json!({"me_known": true, "people": [
                {"name": "Maya", "why": "keep", "first": {"text": "Send them the photos", "due": "2026-12-28"}},
                {"name": "Daniel", "why": "ask", "first": {"text": "How did the interview go?"}},
                {"name": "Ali", "why": "while", "first": null, "since": 45},
                {"name": "Zed", "why": null}]}),
            )
        });
        let r = with(&h, true, |w, _| run(&Quick::CatchUp, w));
        assert_eq!(
            r.say,
            "Maya: You said you would send them the photos. Daniel: How did the interview go? Ali: 6 weeks since you talked."
        );
        assert_eq!(r.things.len(), 3);
        assert_eq!(r.things[0].detail, "28 December 2026");
    }

    #[test]
    fn a_note_named_by_its_first_words_is_said_once() {
        let note = Thing {
            title: "The key is with Foo".into(),
            text: "The key is with Foo. Ask before noon.".into(),
            ..Thing::default()
        };
        assert_eq!(
            told(vec![note]).say,
            "Found: The key is with Foo. Ask before noon."
        );
    }

    #[test]
    fn says_why_not() {
        let h = fake(|_| say(401, &json!({"error": "no"})));
        with(&h, true, |w, _| {
            let r = run(&Quick::Copied, w);
            assert!(!r.ok && r.say.contains("isn't paired"));
        });
        with(&h, false, |w, _| {
            assert_eq!(run(&Quick::CatchUp, w), Said::no(PAIR_FIRST));
        });
    }

    #[test]
    fn the_shape_swift_sends() {
        for (j, q) in [
            (
                r#"{"do":"ask","words":"a"}"#,
                Quick::Ask { words: "a".into() },
            ),
            (r#"{"do":"catch_up"}"#, Quick::CatchUp),
            (
                r#"{"do":"decide","id":4,"yes":false}"#,
                Quick::Decide { id: 4, yes: false },
            ),
        ] {
            assert_eq!(serde_json::from_str::<Quick>(j).unwrap(), q);
        }
    }

    #[test]
    fn a_long_answer_ends_well() {
        assert_eq!(short("One two. Three four five", 14), "One two.");
        assert_eq!(short("One two three four", 9), "One two…");
        assert_eq!(unsourced("a [b] c[3]"), "a [b] c");
    }

    #[test]
    fn a_question_is_answered_from_what_was_kept() {
        let up = std::sync::atomic::AtomicBool::new(true);
        let h = fake(|c| {
            if up.load(std::sync::atomic::Ordering::Relaxed) {
                library(c)
            } else {
                Err("no route".into())
            }
        });
        let d = tempfile::tempdir().unwrap();
        let folder = Folder::new(d.path());
        let kept = crate::kept::Kept::new(&d.path().join("kept"), "p1");
        let a = account();
        let ask = |q: &Quick| {
            let c = Client::new(&h, &a, "t").keeping(&kept);
            let w = With {
                folder: &folder,
                fusion: Some((&c, &a)),
                id: "N1".into(),
            };
            run(q, &w)
        };
        let q = |words: &str| Quick::Ask {
            words: words.into(),
        };
        assert!(ask(&q("rent")).ok);
        up.store(false, std::sync::atomic::Ordering::Relaxed);
        // other words than those asked before
        let said = ask(&q("is the rent due"));
        assert!(said.ok, "{said:?}");
        assert_eq!(said.say.matches("isn't connected").count(), 1, "{said:?}");
        assert_eq!(said.things[0].id, "m12");
        assert!(!ask(&q("submarine")).ok);
        // the same words
        let said = ask(&q("rent"));
        assert_eq!(said.say.matches("isn't connected").count(), 1, "{said:?}");
    }
}
