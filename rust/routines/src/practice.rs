//! Practice for a small model: tasks on fusion-pilot's invented Mac, made up here and done the right way, each step a
//! [`Lesson`]. Nobody's own words or files are in them.
//!
//! The tasks a model is judged by ([`held_out`]) are other tasks than those it practises: done in the same invented
//! apps, asked for in words it never saw.

use fusion_pilot::desk::Desk;
use fusion_pilot::desk::fake::Fake;
use fusion_pilot::screen::plain;
use fusion_pilot::{Role, Step};

use crate::lesson::{From, Lesson, follows, left};

/// Numbers that look random and are the same each time (SplitMix64).
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % n.max(1) as u64).unwrap_or_default()
    }
    fn one<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())]
    }
    /// So many different ones.
    fn some<T: Copy>(&mut self, of: &[T], n: usize) -> Vec<T> {
        let mut v = of.to_vec();
        for i in (1..v.len()).rev() {
            v.swap(i, self.below(i + 1));
        }
        v.truncate(n);
        v
    }
}

/// A step by what's written on the thing.
enum Do {
    Open(&'static str),
    Press(String),
    Type(&'static str, String),
    Keys(&'static str),
    Menu(&'static str, &'static str),
    /// Finished, with the answer when it was a question.
    Done(String),
}
use Do::{Keys, Menu, Open};

fn press(n: impl Into<String>) -> Do {
    Do::Press(n.into())
}
fn put(on: &'static str, text: impl Into<String>) -> Do {
    Do::Type(on, text.into())
}
fn done() -> Do {
    Do::Done(String::new())
}
fn say(answer: impl Into<String>) -> Do {
    Do::Done(answer.into())
}

const PEOPLE: [&str; 12] = [
    "Emma Lind",
    "Lucas Moreau",
    "Nina Farrow",
    "Hugo Brandt",
    "Rosa Pinto",
    "Felix Hahn",
    "Greta Olsen",
    "Simon Clarke",
    "Julia Novak",
    "Marcus Reed",
    "Paula Costa",
    "Ingrid Dahl",
];
const JOBS: [&str; 14] = [
    "Return the ladder",
    "Feed the cat",
    "Order the cake",
    "Pick up the parcel",
    "Fix the gate",
    "Book the train",
    "Sign the form",
    "Clean the garage",
    "Check the tyres",
    "Print the tickets",
    "Pay the electrician",
    "Wash the curtains",
    "Call the bank",
    "Buy batteries",
];
const TITLES: [&str; 10] = [
    "Trip ideas",
    "House rules",
    "Gift list",
    "Bike repairs",
    "Film club",
    "Paint colours",
    "Meeting notes",
    "Allotment plan",
    "Words to learn",
    "Bread recipe",
];
const LINES: [&str; 8] = [
    "Start with the blue one",
    "Ask at the front desk",
    "Two of each, not three",
    "Best in the morning",
    "The small one is enough",
    "Bring the old one along",
    "Closed on Mondays",
    "Costs about 30 euros",
];
const FILES: [&str; 10] = [
    "Contract.pdf",
    "Boat.jpg",
    "Rent 2026.xlsx",
    "Song list.txt",
    "Floor plan.pdf",
    "CV Clarke.docx",
    "Snow day.jpg",
    "Bill March.pdf",
    "Map of the coast.png",
    "Speech.docx",
];
const FOLDERS: [&str; 4] = ["Desktop", "Documents", "Downloads", "Pictures"];
const LISTS: [&str; 3] = ["Reminders", "Shopping", "Work"];
const MONTHS: [&str; 3] = ["January", "February", "March"];
const SUBJECTS: [&str; 6] = [
    "The keys",
    "Saturday",
    "Your order",
    "Photos from the lake",
    "New address",
    "Rehearsal",
];

/// The invented Mac with other things in it than it comes with, so a model learns to read and not to remember.
fn desk(d: &mut Dice) -> Fake {
    let mut w = Fake::default();
    let n = 2 + d.below(3);
    w.notes = d
        .some(&TITLES, n)
        .iter()
        .map(|t| format!("{t}\n{}", d.one(&LINES)))
        .collect();
    let n = 4 + d.below(3);
    w.reminders = d
        .some(&JOBS, n)
        .iter()
        .enumerate()
        .map(|(i, t)| (LISTS[i % 3].to_string(), (*t).to_string(), false))
        .collect();
    let people = d.some(&PEOPLE, 6);
    w.inbox = people[..4]
        .iter()
        .zip(d.some(&SUBJECTS, 4))
        .map(|(p, s)| {
            [
                (*p).to_string(),
                s.to_string(),
                format!("Hello, {}. {p}", d.one(&LINES).to_lowercase()),
            ]
        })
        .collect();
    w.chats = people[3..]
        .iter()
        .map(|p| ((*p).to_string(), vec![format!("{p}: {}", d.one(&LINES))]))
        .collect();
    let n = 5 + d.below(3);
    w.files = d
        .some(&FILES, n)
        .iter()
        .enumerate()
        .map(|(i, f)| (FOLDERS[i % 4].to_string(), (*f).to_string()))
        .collect();
    w.front = d
        .one(&["Finder", "Notes", "Safari", "Mail", "Music"])
        .to_string();
    w
}

/// A task to practise: what's asked, and the way to do it.
fn practice(kind: usize, d: &mut Dice, w: &Fake) -> (String, Vec<Do>) {
    let day = 1 + d.below(27);
    let date = format!("{day} {}", d.one(&MONTHS));
    let hour = format!("{}:{}", 8 + d.below(12), d.one(&["00", "15", "30"]));
    let (job, line, person) = (d.one(&JOBS), d.one(&LINES), d.one(&PEOPLE));
    match kind % PRACTICE {
        0 => {
            let look = d.one(&["Dark", "Light"]);
            let low = look.to_lowercase();
            (
                d.one(&["Turn on {} mode", "Make everything {}", "Switch to {} mode"])
                    .replace("{}", &low),
                vec![
                    Open("System Settings"),
                    press("Appearance"),
                    press(look),
                    done(),
                ],
            )
        }
        1 => {
            let on = w.is_on("Bluetooth");
            (
                format!("Turn {} Bluetooth", if on { "off" } else { "on" }),
                vec![
                    Open("System Settings"),
                    press("Bluetooth"),
                    press("#switch Bluetooth"),
                    done(),
                ],
            )
        }
        2 => (
            d.one(&[
                "Make a new note that says {}",
                "Note down: {}",
                "Write {} in a new note",
            ])
            .replace("{}", line),
            vec![
                Open("Notes"),
                press("New Note"),
                put("Note text", line),
                done(),
            ],
        ),
        3 => {
            let list = d.one(&LISTS);
            (
                format!(
                    "Add {} to my {} list",
                    job.to_lowercase(),
                    list.to_lowercase()
                ),
                vec![
                    Open("Reminders"),
                    press(format!("#row {list}")),
                    press("New Reminder"),
                    put("New reminder title", job),
                    Keys("return"),
                    done(),
                ],
            )
        }
        4 => {
            let (list, what, _) = &w.reminders[d.below(w.reminders.len())];
            (
                d.one(&["Tick off {} in my # list", "{} is done, mark it in #"])
                    .replace("{}", what)
                    .replace('#', &list.to_lowercase()),
                vec![
                    Open("Reminders"),
                    press(format!("#row {list}")),
                    press(what.as_str()),
                    done(),
                ],
            )
        }
        5 => (
            format!(
                "Send {person} an email with the subject {} saying {line}",
                SUBJECTS[day % 6]
            ),
            vec![
                Open("Mail"),
                press("New Message"),
                put("To", person),
                put("Subject", SUBJECTS[day % 6]),
                put("Message", line),
                press("Send"),
                done(),
            ],
        ),
        6 => {
            let (who, _) = &w.chats[d.below(w.chats.len())];
            (
                d.one(&["Write to {} in Messages: ", "Message {}: "])
                    .replace("{}", who)
                    + line,
                vec![
                    Open("Messages"),
                    press(who.as_str()),
                    put("Message", line),
                    Keys("return"),
                    done(),
                ],
            )
        }
        7 => {
            let minutes = 2 + d.below(50);
            (
                format!("Set a timer for {minutes} minutes"),
                vec![
                    Open("Clock"),
                    press("Timers"),
                    put("Minutes", minutes.to_string()),
                    press("Start"),
                    done(),
                ],
            )
        }
        8 => (
            format!("Add an event called {job} on {date} at {hour}"),
            vec![
                Open("Calendar"),
                press("New Event"),
                put("Title", job),
                put("Date", date),
                put("Starts", hour),
                press("Add"),
                done(),
            ],
        ),
        9 => {
            let song = d.one(&["Slow River", "Morning Tram", "Yellow Door"]);
            (
                d.one(&["Play {}", "Put on {}", "I want to hear {}"])
                    .replace("{}", song),
                vec![
                    Open("Music"),
                    press(format!("~{song}")),
                    press("Play"),
                    done(),
                ],
            )
        }
        10 => {
            let (folder, name) = (d.one(&FOLDERS), d.one(&TITLES));
            (
                format!("Make a folder called {name} in {folder}"),
                vec![
                    Open("Finder"),
                    press(folder),
                    Menu("File", "New Folder"),
                    put("Name", name),
                    Keys("return"),
                    done(),
                ],
            )
        }
        11 => {
            let (folder, file) = &w.files[d.below(w.files.len())];
            (
                format!("Move {file} from {folder} to the trash"),
                vec![
                    Open("Finder"),
                    press(folder.as_str()),
                    press(file.as_str()),
                    Menu("File", "Move to Trash"),
                    done(),
                ],
            )
        }
        12 => {
            let [from, subject, words] = &w.inbox[d.below(w.inbox.len())];
            (
                d.one(&[
                    "What does the email from {} say?",
                    "Read me the email from {}",
                ])
                .replace("{}", from),
                vec![
                    Open("Mail"),
                    press(format!("{from}: {subject}")),
                    say(words),
                ],
            )
        }
        13 => {
            let note = &w.notes[d.below(w.notes.len())];
            let (title, words) = note.split_once('\n').unwrap_or((note, ""));
            (
                format!("What did I write in the note {title}?"),
                vec![Open("Notes"), press(format!("#row {title}")), say(words)],
            )
        }
        14 => {
            let [_, subject, _] = &w.inbox[d.below(w.inbox.len())];
            (
                format!("Archive the email about {}", subject.to_lowercase()),
                vec![
                    Open("Mail"),
                    press(format!("~{subject}")),
                    press("Archive"),
                    done(),
                ],
            )
        }
        15 => (
            "Open library.example/hours in Safari and tell me when it opens on Saturday".into(),
            vec![
                Open("Safari"),
                put("Address and search", "library.example/hours\n"),
                say("It opens at 10:00 on Saturday."),
            ],
        ),
        16 => {
            let on = w.is_on("True Tone");
            (
                format!("Turn {} True Tone", if on { "off" } else { "on" }),
                vec![
                    Open("System Settings"),
                    press("Displays"),
                    press("True Tone"),
                    done(),
                ],
            )
        }
        _ => {
            let [from, subject, _] = &w.inbox[d.below(w.inbox.len())];
            (
                format!("Reply to {from}: {line}"),
                vec![
                    Open("Mail"),
                    press(format!("{from}: {subject}")),
                    press("Reply"),
                    put("Message", line),
                    press("Send"),
                    done(),
                ],
            )
        }
    }
}
const PRACTICE: usize = 18;

/// A task to be judged by.
fn held(kind: usize, d: &mut Dice, w: &Fake) -> (String, Vec<Do>) {
    match kind % HELD {
        0 => (
            "Start my Mac without the sound it makes".into(),
            vec![
                Open("System Settings"),
                press("Sound"),
                press("Play sound on startup"),
                done(),
            ],
        ),
        1 => (
            "Let me sleep: put the Sleep focus on".into(),
            vec![
                Open("System Settings"),
                press("Focus"),
                press("Sleep"),
                done(),
            ],
        ),
        2 => (
            "Wake me at 7:20, call it Market".into(),
            vec![
                Open("Clock"),
                press("Alarms"),
                press("Add Alarm"),
                put("Time", "7:20"),
                put("Label", "Market"),
                press("Save"),
                done(),
            ],
        ),
        3 => (
            "Keep the music going round and round".into(),
            vec![Open("Music"), press("Repeat"), done()],
        ),
        4 => {
            let (folder, file) = &w.files[d.below(w.files.len())];
            let to = format!("Old {file}");
            (
                format!("Rename {file} in {folder} to {to}"),
                vec![
                    Open("Finder"),
                    press(folder.as_str()),
                    press(file.as_str()),
                    Menu("File", "Rename"),
                    put("Name", to),
                    Keys("return"),
                    done(),
                ],
            )
        }
        5 => {
            let title = w.notes[d.below(w.notes.len())].lines().next().unwrap_or("");
            (
                format!("I don't need the note {title} any more, delete it"),
                vec![
                    Open("Notes"),
                    press(format!("#row {title}")),
                    press("Delete"),
                    done(),
                ],
            )
        }
        6 => {
            let (who, said) = &w.chats[d.below(w.chats.len())];
            (
                format!("What was the last thing {who} wrote to me in Messages?"),
                vec![
                    Open("Messages"),
                    press(who.as_str()),
                    say(said.last().cloned().unwrap_or_default()),
                ],
            )
        }
        _ => (
            "Look up lamps on the web and open the lamp shop".into(),
            vec![
                Open("Safari"),
                put("Address and search", "lamps\n"),
                press("~Lamp Shop"),
                done(),
            ],
        ),
    }
}
const HELD: usize = 8;

/// The step on this screen. None: it isn't there, which is a mistake in the tables above.
fn step(what: &Do, w: &Fake) -> Option<Step> {
    let s = w.screen();
    let find = |name: &str, only: Option<Role>| {
        let (name, starts) = match name.strip_prefix('~') {
            Some(n) => (plain(n), true),
            None => (plain(name), false),
        };
        let i = s.elements.iter().position(|e| {
            let n = plain(&e.name);
            e.role != Role::Text
                && only.is_none_or(|r| e.role == r)
                && (n == name || starts && n.contains(&name))
        })?;
        s.target_of(i)
    };
    Some(match what {
        Open(app) => Step::Open {
            app: (*app).to_string(),
        },
        Do::Press(n) => {
            let (name, role) = if let Some(n) = n.strip_prefix("#row ") {
                (n, Some(Role::Row))
            } else if let Some(n) = n.strip_prefix("#switch ") {
                (n, Some(Role::Switch))
            } else {
                (n.as_str(), None)
            };
            Step::press(find(name, role)?)
        }
        Do::Type(on, text) => Step::Type {
            on: Some(find(on, Some(Role::Field))?),
            text: text.clone(),
            secret: false,
            from: None,
        },
        Keys(k) => Step::Keys {
            keys: (*k).to_string(),
        },
        Menu(a, b) => Step::Menu {
            path: vec![(*a).to_string(), (*b).to_string()],
        },
        Do::Done(_) => return None,
    })
}

fn lessons(
    seed: u64,
    most: usize,
    of: impl Fn(usize, &mut Dice, &Fake) -> (String, Vec<Do>),
) -> Vec<Lesson> {
    let mut d = Dice(seed);
    let mut out: Vec<Lesson> = Vec::new();
    for kind in 0.. {
        // (every kind is there before one comes again, and a task is never cut in half)
        if out.len() >= most || kind > most {
            break;
        }
        let mut w = desk(&mut d);
        let (task, does) = of(kind, &mut d, &w);
        let mut did: Vec<Step> = Vec::new();
        let (mut before, first) = (None, out.len());
        for what in &does {
            let step = step(what, &w);
            let answer = match what {
                Do::Done(a) => a.clone(),
                _ if step.is_none() => break,
                _ => String::new(),
            };
            let screen = w.screen();
            let l = Lesson {
                task: task.clone(),
                did: did.clone(),
                changed: Vec::new(),
                effects: Vec::new(),
                screen: screen.clone(),
                step: step.clone(),
                left: String::new(),
                answer,
                from: From::Practice,
                routine: String::new(),
                at: 0,
            };
            out.push(l.after(before.as_ref()));
            before = Some(screen);
            if let Some(s) = step {
                if w.act(&s).is_err() {
                    break;
                }
                did.push(s);
            }
        }
        for (i, l) in out[first..].iter_mut().enumerate() {
            l.left = left(did.get(i..).unwrap_or_default());
        }
        follows(&mut out[first..]);
    }
    out
}

/// About so many lessons to practise with, the same ones for the same seed.
pub fn to_learn(seed: u64, most: usize) -> Vec<Lesson> {
    lessons(seed, most, practice)
}

/// About so many to judge by: other tasks than any practised.
pub fn held_out(most: usize) -> Vec<Lesson> {
    lessons(7, most, held)
}

#[cfg(test)]
pub(crate) const KINDS: (usize, usize) = (PRACTICE, HELD);
