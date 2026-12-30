//! What a device shows of Fusion outside the app (ADR-187): the widgets' few lines, a notice when something waits, the
//! device's own search, the page to go on with on another device. All of it is an extra door: nothing here is needed for
//! anything else, and each part has a switch in More › Set up.
//!
//! Only names and first lines leave the app's own folder, and only for this device: a free Apple account has no notices
//! from a server, so the device asks Fusion now and then (`ios/src/later.rs`) and makes them itself.

use serde::{Deserialize, Serialize};

use crate::client::{Account, Client, Problem};
use crate::page::{Go, Who};
use crate::quick::{self, Quick, Said, Thing};
use crate::screens::{list, s};
use crate::store::Folder;
use crate::text::encode;
use crate::when::{Clock, count};

/// What the widgets read, in the folder they share with the app.
pub const GLANCE: &str = "glance.json";
/// What the person chose, and what they've been told.
pub const FILE: &str = "outside.json";
/// The most lines a widget has.
const LINES: usize = 8;
/// How many to-dos have a notice of their own: iOS keeps 64 at most for one app.
const DUE: usize = 40;
/// How many days ahead birthdays are looked for: the device is asked again long before.
pub(crate) const AHEAD: usize = 60;
/// How many of the newest files the device's own search knows, and how many are asked for at once.
const FILES: usize = 1000;
const PER: usize = 50;
/// How long the device's search is left as it is, in ms.
const SEARCH_EVERY: i64 = 3 * 3_600_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Outside {
    /// The newest files and the people are in the device's own search.
    pub search: bool,
    /// A notice when something waits for a yes or no, and on the morning a to-do is due.
    pub notices: bool,
    /// While the computer is away, the device's own AI may answer from what's kept here.
    pub mind: bool,
    /// A Focus keeps Fusion quiet now.
    pub quiet: bool,
    /// The approvals that were told of.
    pub told: Vec<String>,
    /// When the device's search was last filled (ms).
    pub filled: i64,
}

impl Default for Outside {
    fn default() -> Outside {
        Outside {
            search: true,
            notices: false,
            mind: true,
            quiet: false,
            told: Vec::new(),
            filled: 0,
        }
    }
}

impl Outside {
    pub fn of(folder: &Folder) -> Outside {
        folder.read(FILE).unwrap_or_default()
    }

    pub fn change(folder: &Folder, f: impl FnOnce(&mut Outside)) -> Result<(), String> {
        folder.edit(FILE, f)
    }

    /// Whether the device's search should be filled now.
    pub fn wants_filling(&self, now: i64) -> bool {
        self.search && !(0..SEARCH_EVERY).contains(&(now - self.filled))
    }
}

/// A line of a widget.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub id: String,
    pub title: String,
    pub detail: String,
}

/// What the widgets show. Swift reads it (`ios/widgets/Glance.swift`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Glance {
    /// When it was so (ms).
    pub at: i64,
    pub todos: Vec<Line>,
    pub todos_all: usize,
    pub waiting: Vec<Line>,
    /// What waits in one line, faces to name too.
    pub waiting_say: String,
    /// This device may tick a to-do off.
    pub change: bool,
}

/// A notice to show now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
    /// The approval, when it's only one and this device may answer it.
    pub decide: Option<i64>,
}

/// A notice for a day to come.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Due {
    pub id: String,
    pub title: String,
    pub text: String,
    /// `2027-01-31`.
    pub day: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Looked {
    pub notice: Option<Notice>,
    /// All of them: they take the place of those from the last time. None: there are to be none.
    pub due: Vec<Due>,
}

fn lines(things: &[Thing]) -> Vec<Line> {
    things
        .iter()
        .take(LINES)
        .map(|t| Line {
            id: t.id.clone(),
            title: t.title.clone(),
            detail: t.detail.clone(),
        })
        .collect()
}

/// Ask Fusion what there is to do and what waits: kept for the widgets, and what there is to say of it.
pub fn look(
    folder: &Folder,
    c: &Client<'_>,
    a: &Account,
    clock: &Clock,
) -> Result<Looked, Problem> {
    let ask = |q: &Quick| -> Result<Said, Problem> { quick::read(q, c, a) };
    let (todos, waiting) = (ask(&Quick::Todos)?, ask(&Quick::Waiting)?);
    let glance = Glance {
        at: c.old().unwrap_or_else(crate::now_ms),
        todos: lines(&todos.things),
        todos_all: todos.things.len(),
        waiting: lines(&waiting.things),
        waiting_say: waiting.say,
        change: a.change,
    };
    folder.write(GLANCE, &glance).map_err(Problem::Said)?;
    let o = Outside::of(folder);
    if !o.notices {
        return Ok(Looked::default());
    }
    let due = if c.old().is_some() {
        // (what's due is told from what's known, and that hasn't changed)
        due(c, clock).unwrap_or_default()
    } else {
        due(c, clock)?
    };
    // (while a Focus keeps it quiet nothing counts as told: it's told once the Focus is over)
    let new: Vec<&Thing> = waiting
        .things
        .iter()
        .filter(|t| !o.quiet && !o.told.contains(&t.id))
        .collect();
    let notice = notice(&new);
    if !o.quiet {
        let ids: Vec<String> = waiting.things.iter().map(|t| t.id.clone()).collect();
        if ids != o.told {
            Outside::change(folder, |o| o.told = ids).map_err(Problem::Said)?;
        }
    }
    Ok(Looked { notice, due })
}

/// A to-do was ticked off outside the app: it leaves the widget now, before Fusion is asked again.
pub fn ticked(folder: &Folder, id: i64) -> Result<(), String> {
    let id = id.to_string();
    folder.edit(GLANCE, |g: &mut Glance| {
        let had = g.todos.len();
        g.todos.retain(|l| l.id != id);
        g.todos_all = g.todos_all.saturating_sub(had - g.todos.len());
    })
}

fn notice(new: &[&Thing]) -> Option<Notice> {
    let first = new.first()?;
    Some(if new.len() == 1 {
        Notice {
            title: first.title.clone(),
            body: [first.text.as_str(), first.detail.as_str()]
                .into_iter()
                .find(|t| !t.is_empty())
                .unwrap_or("Fusion waits for your yes or no.")
                .into(),
            decide: first.id.parse().ok().filter(|_| first.decide),
        }
    } else {
        Notice {
            title: format!(
                "{} wait for your yes or no",
                count(new.len() as u64, "thing")
            ),
            body: format!("The first: {}", first.title),
            decide: None,
        }
    })
}

/// The to-dos that are due today or later, and people's birthdays.
fn due(c: &Client<'_>, clock: &Clock) -> Result<Vec<Due>, Problem> {
    let (v, today) = (c.json("GET", "todos", None)?, clock.date(0));
    let mut all: Vec<Due> = list(&v, "todos")
        .iter()
        .filter(|t| t["done"].is_null() && s(t, "due") >= today.as_str())
        .map(|t| Due {
            id: t["id"].to_string(),
            title: "Due today".into(),
            text: s(t, "text").into(),
            day: s(t, "due").into(),
        })
        .collect();
    all.extend(crate::days::mornings(c, clock));
    all.sort_by(|a, b| a.day.cmp(&b.day));
    all.truncate(DUE);
    Ok(all)
}

/// Something the device's own search finds.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// The link that opens it, which is also what it's known by.
    pub link: String,
    pub title: String,
    pub text: String,
    /// When it's from, in seconds since 1970.
    pub at: Option<f64>,
}

/// The newest files and everyone with a name. The text is what a results page shows of a file, no more.
pub fn entries(c: &Client<'_>) -> Result<Vec<Entry>, Problem> {
    let mut out = Vec::new();
    for page in 1..=FILES / PER {
        let v = c.json(
            "GET",
            &format!("search?q=&sort=newest&tab=all&page={page}&per={PER}"),
            None,
        )?;
        let found = list(&v, "results");
        out.extend(found.iter().filter(|r| !s(r, "ref").is_empty()).map(|r| {
            let what = crate::screens::kind_name(s(r, "type"));
            let more = s(r, "description");
            Entry {
                link: crate::links::to_file(s(r, "ref"), s(r, "title")),
                title: s(r, "title").into(),
                text: if more.is_empty() {
                    what.into()
                } else {
                    format!("{what}. {more}")
                },
                at: r["dated"].as_f64().or_else(|| r["added"].as_f64()),
            }
        }));
        if found.is_empty() || !v["more"].as_bool().unwrap_or(false) {
            break;
        }
    }
    let people = crate::review::choices(c, &crate::page::Among::People)?;
    out.extend(people.into_iter().map(|p| Entry {
        link: crate::links::to_person(&p.label),
        title: p.label,
        text: "Person".into(),
        at: None,
    }));
    Ok(out)
}

/// The same screen on the whole Fusion in a browser, as its path; None: it has none worth going on with.
pub fn web_page(go: &Go) -> Option<String> {
    Some(match go {
        Go::Home => "/".into(),
        Go::Results { words, .. } => format!("/find?q={}", encode(words)),
        Go::Library { .. } => "/resources?tab=all".into(),
        Go::Photos { with, .. } => match with.strip_prefix("person=") {
            Some(name) => format!("/photos?person={name}"),
            None => "/photos".into(),
        },
        Go::Item { id, .. } => match (id.get(..1)?, id.get(1..)?) {
            ("m", n) => format!("/file/{}", encode(n)),
            (_, n) => format!("/resource/{}", encode(n)),
        },
        Go::Person { name } => format!("/people/{}", encode(name)),
        Go::People {
            which: Who::Everyone,
            ..
        } => "/people".into(),
        Go::Todos { .. } => "/todos".into(),
        Go::Review => "/review".into(),
        Go::Games => "/games".into(),
        Go::Game { id, .. } => format!("/games?play={}", encode(id)),
        Go::Homes => "/homes".into(),
        Go::InHome { id, .. } => format!("/homes/{id}"),
        Go::Folders => "/files".into(),
        Go::Folder { path, .. } => format!("/files?path={}", encode(path)),
        Go::Collections => "/collections".into(),
        Go::Collection { id, .. } => format!("/collections/{id}"),
        Go::CatchUp => "/catch-up".into(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{account, fake, say};
    use serde_json::json;
    use std::sync::atomic::{AtomicI64, Ordering};

    const CLOCK: Clock = Clock {
        now: 1_716_236_000, // 20 May 2024
        offset: |_| 0,
    };

    fn folder() -> (tempfile::TempDir, Folder) {
        let d = tempfile::tempdir().unwrap();
        let f = Folder::new(d.path());
        (d, f)
    }

    #[test]
    fn what_waits_is_told_once_and_not_while_a_focus_is_on() {
        let (_d, f) = folder();
        let last = AtomicI64::new(1);
        let h = fake(|c| {
            let at = c.url.split_once("/phone/v1/").unwrap().1;
            if at.starts_with("waiting") {
                let n = last.load(Ordering::Relaxed);
                let all: Vec<_> = (1..=n)
                    .map(|i| json!({"id": i, "title": format!("Send {i}"), "message": "To John"}))
                    .collect();
                say(200, &json!({"pending": n, "approvals": all}))
            } else if at.starts_with("faces") {
                say(200, &json!({"groups": []}))
            } else {
                say(
                    200,
                    &json!({"todos": [
                    {"id": 4, "text": "Pay Bar", "due": "2024-05-22", "done": null},
                    {"id": 3, "text": "Call Foo", "due": "2024-05-20", "done": null},
                    {"id": 2, "text": "Late", "due": "2024-05-01", "done": null},
                    {"id": 1, "text": "Some day", "due": "", "done": null}]}),
                )
            }
        });
        let mut a = account();
        a.change = true;
        let see = || look(&f, &Client::new(&h, &a, "t"), &a, &CLOCK).unwrap();
        // notices are off until they're turned on; the widgets have their lines
        assert_eq!(see(), Looked::default());
        let g: Glance = f.read(GLANCE).unwrap();
        assert_eq!((g.todos_all, g.waiting.len(), g.change), (4, 1, true));
        assert_eq!(g.todos[0].title, "Pay Bar");
        ticked(&f, 4).unwrap();
        let g: Glance = f.read(GLANCE).unwrap();
        assert_eq!((g.todos_all, g.todos.len()), (3, 3));

        Outside::change(&f, |o| o.notices = true).unwrap();
        let l = see();
        let n = l.notice.unwrap();
        assert_eq!((n.title.as_str(), n.body.as_str()), ("Send 1", "To John"));
        assert_eq!(n.decide, Some(1));
        let days: Vec<_> = l.due.iter().map(|d| d.text.as_str()).collect();
        assert_eq!(days, ["Call Foo", "Pay Bar"]);
        assert_eq!(see().notice, None);

        Outside::change(&f, |o| o.quiet = true).unwrap();
        last.store(3, Ordering::Relaxed);
        assert_eq!(see().notice, None);
        Outside::change(&f, |o| o.quiet = false).unwrap();
        let n = see().notice.unwrap();
        assert_eq!(n.title, "2 things wait for your yes or no");
        assert_eq!(n.decide, None);

        // none of it stays once the device isn't paired
        f.unpaired().unwrap();
        assert!(f.read::<Glance>(GLANCE).is_none());
        assert_eq!(Outside::of(&f), Outside::default());
    }

    #[test]
    fn the_devices_search_gets_files_and_people() {
        let h = fake(|c| {
            let at = c.url.split_once("/phone/v1/").unwrap().1;
            if at.starts_with("search") {
                let two = at.contains("page=2");
                say(
                    200,
                    &json!({"more": !two, "results": [{"ref": if two { "x7" } else { "m12" },
                        "type": "recording", "title": "Call", "description": "About rent", "dated": 5.0}]}),
                )
            } else if at.starts_with("voices") {
                say(200, &json!({"voices": [{"name": "Foo", "auto": 0}]}))
            } else {
                say(200, &json!({"people": []}))
            }
        });
        let a = account();
        let e = entries(&Client::new(&h, &a, "t")).unwrap();
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].text, "Recording. About rent");
        assert_eq!(e[2].title, "Foo");
        for x in e {
            assert!(matches!(
                crate::links::parse(&x.link),
                Ok(crate::links::Link::Open(_))
            ));
        }
        let o = Outside {
            filled: 1000,
            ..Outside::default()
        };
        assert!(!o.wants_filling(2000) && o.wants_filling(1000 + SEARCH_EVERY));
    }

    #[test]
    fn a_screen_goes_on_in_a_browser() {
        let item = |id: &str| Go::Item {
            id: id.into(),
            name: String::new(),
        };
        assert_eq!(web_page(&item("m12")).unwrap(), "/file/12");
        assert_eq!(web_page(&item("x7")).unwrap(), "/resource/7");
        assert_eq!(
            web_page(&Go::results("rent due")).unwrap(),
            "/find?q=rent%20due"
        );
        assert_eq!(web_page(&Go::SetUp), None);
    }
}
