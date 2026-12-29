//! The links that open the app (ADR-149): the pairing QR's ([`crate::link`]), and `fusion://x-callback-url/<action>?…`,
//! which any app, shortcut or web page can open, and which may ask for something back (x-callback-url.com's `x-success`,
//! `x-error` and `x-cancel`).
//!
//! iOS doesn't say which app opened a link, so a link proves nothing about who sent it. What follows from that:
//! - a link that only opens a screen does so;
//! - a link that adds something shows it and waits for a yes, each time;
//! - a link that wants an answer back waits for a yes too. The owner may allow the app that gets the answers for good:
//!   an app is known by the scheme of the links it opens with, never by the name it gives itself;
//! - answers never go to a web page or anywhere that isn't an app's own scheme.

use serde::{Deserialize, Serialize};

use crate::link::{self, Pair};
use crate::page::{Go, Who};
use crate::quick::{Quick, Said};
use crate::store::Folder;
use crate::text::{decode, encode};

/// The scheme of links to Fusion, on a phone as on a computer.
pub const SCHEME: &str = "fusion";
/// What the keyboard opens the app with when its microphone is tapped.
pub const DICTATE: &str = "fusion://dictate";
const CALL: &str = "://x-callback-url/";
/// The longest link read.
const LONGEST: usize = 200_000;

/// Schemes that aren't one app's own: the web, mail, calls, the system, and Fusion itself.
const NOT_AN_APP: [&str; 28] = [
    "http",
    "https",
    "ws",
    "wss",
    "ftp",
    "file",
    "data",
    "blob",
    "about",
    "javascript",
    "tel",
    "telprompt",
    "sms",
    "mailto",
    "facetime",
    "facetime-audio",
    "webcal",
    "maps",
    "prefs",
    "app-settings",
    "app-prefs",
    "itms",
    "itmss",
    "itms-apps",
    "itms-services",
    "x-apple-reminderkit",
    SCHEME,
    link::SCHEME,
];

/// Where an answer goes: links of one app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Back {
    /// The app's scheme: what it's known by.
    pub scheme: String,
    /// What it calls itself. Anyone can call themselves anything: shown as that.
    pub source: String,
    success: String,
    error: String,
    cancel: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    Pair(Pair),
    /// The keyboard's own: listen, if it just asked for that ([`crate::dictate`]). By itself it does nothing.
    Dictate,
    /// Open a screen; then, when it's asked for, go back to the app.
    Open(Go),
    /// Add this once the owner says yes.
    Add {
        what: Add,
        back: Option<Back>,
    },
    /// Answer this to the app once the owner says yes.
    Answer {
        what: Quick,
        back: Back,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Add {
    Text(String),
    /// A web page, by its address.
    Page(String),
    /// Something to do, and the project or area it's for ("": none).
    Todo {
        text: String,
        home: String,
    },
    /// A project or an area (`kind`).
    Home {
        kind: String,
        name: String,
    },
}

impl Add {
    /// What the owner is shown before they say yes.
    pub fn shown(&self) -> String {
        match self {
            Add::Text(t) | Add::Page(t) => t.clone(),
            Add::Todo { text, home } if home.is_empty() => text.clone(),
            Add::Todo { text, home } => format!("{text}\n\nIn: {home}"),
            Add::Home { name, .. } => name.clone(),
        }
    }

    /// The question they say yes to.
    pub fn asks(&self) -> &'static str {
        match self {
            Add::Text(_) => "Add this note to your Fusion?",
            Add::Page(_) => "Add this web page to your Fusion?",
            Add::Todo { .. } => "Add this to your to-dos?",
            Add::Home { kind, .. } if kind == "area" => "Add this area to your Fusion?",
            Add::Home { .. } => "Add this project to your Fusion?",
        }
    }

    /// What adds it. Err: a web page's address, which has to be fetched first.
    pub fn quick(self) -> Result<Quick, String> {
        match self {
            Add::Text(text) => Ok(Quick::Note { text }),
            Add::Todo { text, home } => Ok(Quick::Todo { text, home }),
            Add::Home { kind, name } => Ok(Quick::Home { kind, name }),
            Add::Page(address) => Err(address),
        }
    }
}

fn scheme_of(url: &str) -> Option<String> {
    let (scheme, _) = url.split_once(':')?;
    let ok = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    ok.then(|| scheme.to_ascii_lowercase())
}

/// The link's parts after `?`, decoded; the first of two of the same name counts.
struct Given(Vec<(String, String)>);

impl Given {
    fn of(query: &str) -> Given {
        // (a fragment isn't part of it)
        let query = query.split('#').next().unwrap_or_default();
        Given(
            query
                .split('&')
                .filter_map(|p| p.split_once('='))
                .map(|(k, v)| (decode(k).to_ascii_lowercase(), decode(v)))
                .collect(),
        )
    }

    fn get(&self, name: &str) -> &str {
        self.0
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.trim())
            .unwrap_or_default()
    }

    fn back(&self) -> Result<Option<Back>, String> {
        let urls = ["x-success", "x-error", "x-cancel"].map(|k| self.get(k).to_string());
        let Some(first) = urls.iter().find(|u| !u.is_empty()) else {
            return Ok(None);
        };
        let scheme = scheme_of(first)
            .filter(|s| !NOT_AN_APP.contains(&s.as_str()))
            .ok_or("This link wants Fusion's answer sent somewhere that isn't an app. Fusion sends answers only to apps on this device.")?;
        // (all to the one app the owner is asked about)
        let own = |u: &String| {
            if scheme_of(u).as_ref() == Some(&scheme) {
                u.clone()
            } else {
                String::new()
            }
        };
        let source: String = self
            .get("x-source")
            .chars()
            .filter(|c| !c.is_control())
            .take(40)
            .collect();
        Ok(Some(Back {
            source,
            success: own(&urls[0]),
            error: own(&urls[1]),
            cancel: own(&urls[2]),
            scheme,
        }))
    }
}

/// What a link asks for. Err: what to tell the person.
pub fn parse(url: &str) -> Result<Link, String> {
    let url = url.trim();
    let scheme = scheme_of(url).unwrap_or_default();
    if scheme == link::SCHEME {
        return link::parse(url).map(Link::Pair);
    }
    if url == DICTATE {
        return Ok(Link::Dictate);
    }
    let rest = (scheme == SCHEME && url.len() <= LONGEST)
        .then_some(&url[scheme.len()..])
        .and_then(|r| r.strip_prefix(CALL))
        .ok_or("Fusion can't open this link.")?;
    let (action, query) = rest.split_once('?').unwrap_or((rest, ""));
    let given = Given::of(query);
    let back = given.back()?;
    let words = || match given.get("q") {
        "" => Err(format!(
            "This link has nothing to look for: add q= to it ({action})."
        )),
        q => Ok(q.to_string()),
    };
    match action.trim_end_matches('/').to_ascii_lowercase().as_str() {
        "open" => Ok(Link::Open(screen(&given)?)),
        "ask" => {
            let words = words()?;
            Ok(match back {
                None => Link::Open(Go::results(&words)),
                Some(back) => Link::Answer {
                    what: Quick::Ask { words },
                    back,
                },
            })
        }
        "search" => {
            let words = words()?;
            Ok(match back {
                None => Link::Open(Go::results(&words)),
                Some(back) => Link::Answer {
                    what: Quick::Search {
                        words,
                        most: given.get("limit").parse().unwrap_or(0),
                    },
                    back,
                },
            })
        }
        "add" => {
            let what = match (given.get("text"), given.get("url")) {
                ("", "") => {
                    return Err("This link has nothing to add: add text= or url= to it.".into());
                }
                ("", page) if page.starts_with("https://") => Add::Page(page.into()),
                ("", _) => {
                    return Err("Only addresses that begin with https:// can be added.".into());
                }
                (text, _) => Add::Text(text.into()),
            };
            Ok(Link::Add { what, back })
        }
        "todo" => match given.get("text") {
            "" => Err("This link has nothing to do in it: add text= to it.".into()),
            text => Ok(Link::Add {
                what: Add::Todo {
                    text: text.into(),
                    home: given.get("home").into(),
                },
                back,
            }),
        },
        kind @ ("project" | "area") => match given.get("name") {
            "" => Err(format!("This link's {kind} has no name: add name= to it.")),
            name => Ok(Link::Add {
                what: Add::Home {
                    kind: kind.into(),
                    name: name.into(),
                },
                back,
            }),
        },
        // (never by itself: a web page can open a link, and mustn't turn on the microphone)
        "record" => Ok(Link::Open(Go::Capture)),
        other => Err(format!(
            "Fusion doesn't know this link's action, {other}. It knows ask, search, add, todo, project, area, record and open."
        )),
    }
}

fn screen(given: &Given) -> Result<Go, String> {
    let (id, person) = (given.get("ref"), given.get("person"));
    if !id.is_empty() {
        let ok = id.starts_with(['m', 'x']) && id[1..].parse::<i64>().is_ok_and(|n| n > 0);
        return if ok {
            Ok(Go::Item {
                id: id.into(),
                name: given.get("name").into(),
            })
        } else {
            Err("This link opens no file of Fusion's: ref is m or x and a number.".into())
        };
    }
    if !person.is_empty() {
        return Ok(Go::Person {
            name: person.into(),
        });
    }
    Ok(match given.get("screen") {
        "" | "home" => Go::Home,
        "library" => Go::library("all"),
        "people" => Go::people(Who::Everyone, ""),
        "capture" => Go::Capture,
        "review" => Go::Review,
        "todos" => Go::Todos { done: false },
        "catch-up" => Go::CatchUp,
        "alerts" => Go::Alerts,
        "dictionary" => Go::Dictionary,
        other => return Err(format!("Fusion has no screen called {other}.")),
    })
}

pub fn to_file(id: &str, name: &str) -> String {
    format!(
        "{SCHEME}{CALL}open?ref={}&name={}",
        encode(id),
        encode(name)
    )
}

pub fn to_person(name: &str) -> String {
    format!("{SCHEME}{CALL}open?person={}", encode(name))
}

fn with(url: &str, more: &[(&str, &str)]) -> Option<String> {
    if url.is_empty() {
        return None;
    }
    let (url, end) = url
        .split_once('#')
        .map_or((url, None), |(u, e)| (u, Some(e)));
    let mut out = url.to_string();
    for (k, v) in more {
        let join = match out.split_once('?') {
            None => "?",
            Some((_, "")) => "",
            Some((_, q)) if q.ends_with('&') => "",
            Some(_) => "&",
        };
        out.push_str(&format!("{join}{k}={}", encode(v)));
    }
    if let Some(e) = end {
        out.push('#');
        out.push_str(e);
    }
    Some(out)
}

impl Back {
    /// The app's link with what was said. None: it didn't ask to be told.
    pub fn told(&self, said: &Said) -> Option<String> {
        if !said.ok {
            return with(
                &self.error,
                &[("errorCode", "1"), ("errorMessage", &said.say)],
            );
        }
        let found = if said.things.is_empty() {
            String::new()
        } else {
            serde_json::to_string(&said.things).unwrap_or_default()
        };
        let mut more = vec![("text", said.text.as_str())];
        if !found.is_empty() {
            more.push(("found", &found));
        }
        if said.kept {
            more.push(("kept", "1"));
        }
        with(&self.success, &more)
    }

    /// The owner said no.
    pub fn cancelled(&self) -> Option<String> {
        with(&self.cancel, &[])
    }

    /// Who asks, as the owner is told it.
    pub fn who(&self) -> String {
        if self.source.is_empty() {
            format!("An app that opens {}:// links", self.scheme)
        } else {
            format!(
                "An app that opens {}:// links and calls itself “{}”",
                self.scheme, self.source
            )
        }
    }
}

const FILE: &str = "links.json";

/// The apps the owner allowed to get answers without being asked each time.
#[derive(Default, Serialize, Deserialize)]
struct Allowed {
    apps: Vec<String>,
}

pub fn allowed(folder: &Folder) -> Vec<String> {
    folder.read::<Allowed>(FILE).unwrap_or_default().apps
}

/// Allow an app from now on, or not any more.
pub fn allow(folder: &Folder, scheme: &str, on: bool) -> Result<(), String> {
    folder.edit(FILE, |a: &mut Allowed| {
        a.apps.retain(|x| x != scheme);
        if on {
            a.apps.push(scheme.into());
        }
    })
}

/// Forget them all, with the pairing.
pub(crate) const KEPT_IN: &str = FILE;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quick::Thing;

    #[test]
    fn adds_to_dos_and_homes_only_after_a_yes() {
        let add = |l: &str| match parse(l) {
            Ok(Link::Add { what, back: None }) => what,
            other => panic!("{other:?}"),
        };
        let t = add("fusion://x-callback-url/todo?text=Order+tiles&home=Kitchen");
        assert_eq!(t.shown(), "Order tiles\n\nIn: Kitchen");
        assert_eq!(
            t.quick(),
            Ok(Quick::Todo {
                text: "Order tiles".into(),
                home: "Kitchen".into()
            })
        );
        let a = add("fusion://x-callback-url/area?name=Health");
        assert_eq!(a.asks(), "Add this area to your Fusion?");
        for l in ["todo", "todo?home=x", "project", "area?name="] {
            assert!(
                parse(&format!("fusion://x-callback-url/{l}")).is_err(),
                "{l}"
            );
        }
    }

    #[test]
    fn opens_screens() {
        let open = |l: &str| match parse(l) {
            Ok(Link::Open(g)) => g,
            x => panic!("{l}: {x:?}"),
        };
        assert_eq!(open("fusion://x-callback-url/open"), Go::Home);
        assert_eq!(
            open("Fusion://x-callback-url/ask?q=who%20called%3F"),
            Go::results("who called?")
        );
        assert_eq!(open("fusion://x-callback-url/record"), Go::Capture);
        assert_eq!(
            open(&to_file("m12", "Call & tea")),
            Go::Item {
                id: "m12".into(),
                name: "Call & tea".into()
            }
        );
        assert_eq!(
            open(&to_person("Sana Malik")),
            Go::Person {
                name: "Sana Malik".into()
            }
        );
        assert!(matches!(
            parse("fusion-phone://pair?c=x&a=https%3A%2F%2Ff.example.com"),
            Ok(Link::Pair(_))
        ));
    }

    #[test]
    fn an_answer_goes_back_to_one_app_only() {
        let l = "fusion://x-callback-url/ask?q=rent&x-source=Notes&x-success=drafts%3A%2F%2Fnew%3Ftag%3Da&x-error=evil%3A%2F%2Fe&x-cancel=drafts%3A%2F%2Fno";
        let Ok(Link::Answer { what, back }) = parse(l) else {
            panic!()
        };
        assert_eq!(
            what,
            Quick::Ask {
                words: "rent".into()
            }
        );
        assert_eq!(back.scheme, "drafts");
        assert!(back.who().contains("drafts://") && back.who().contains("“Notes”"));
        let said = Said {
            ok: true,
            text: "900 a month & more".into(),
            ..Said::default()
        };
        assert_eq!(
            back.told(&said).as_deref(),
            Some("drafts://new?tag=a&text=900%20a%20month%20%26%20more")
        );
        assert_eq!(
            back.told(&Said::no("away")),
            None,
            "another app's link for errors isn't used"
        );
        assert_eq!(back.cancelled().as_deref(), Some("drafts://no"));
        let said = Said {
            things: vec![Thing::default()],
            kept: true,
            ..said
        };
        let u = back.told(&said).unwrap();
        assert!(u.contains("&found=%5B%7B") && u.ends_with("&kept=1"));
    }

    #[test]
    fn never_to_the_web_or_the_system() {
        for to in [
            "https://evil.example/?a=",
            "HTTPS://evil.example",
            "http://10.0.0.1",
            "mailto:a@example.com?body=",
            "sms:123",
            "javascript:alert(1)",
            "data:text/html,x",
            "file:///etc",
            "fusion://x-callback-url/add?text=x",
            "fusion-phone://pair",
            "//evil.example",
            "nothing",
            ":x",
        ] {
            let l = format!("fusion://x-callback-url/ask?q=a&x-success={}", encode(to));
            assert!(parse(&l).is_err(), "{to}");
            let l = format!("fusion://x-callback-url/ask?q=a&x-error={}", encode(to));
            assert!(parse(&l).is_err(), "{to}");
        }
    }

    #[test]
    fn adding_is_shown_first() {
        let Ok(Link::Add { what, back: None }) =
            parse("fusion://x-callback-url/add?text=Buy%20lentils")
        else {
            panic!()
        };
        assert_eq!(what.shown(), "Buy lentils");
        assert!(matches!(
            parse("fusion://x-callback-url/add?url=https%3A%2F%2Fexample.com%2Fa"),
            Ok(Link::Add { what: Add::Page(p), .. }) if p == "https://example.com/a"
        ));
        for l in [
            "fusion://x-callback-url/add",
            "fusion://x-callback-url/add?url=file%3A%2F%2F%2Fetc",
            "fusion://x-callback-url/ask",
            "fusion://x-callback-url/erase",
            "fusion://x-callback-url/open?ref=..%2Fx",
            "fusion://x-callback-url/open?ref=m",
            "fusion://settings",
            "https://x-callback-url/ask?q=a",
            "پ://x",
            "",
        ] {
            assert!(parse(l).is_err(), "{l}");
        }
    }

    #[test]
    fn an_app_is_allowed_until_it_is_not() {
        let d = tempfile::tempdir().unwrap();
        let f = Folder::new(d.path());
        assert!(allowed(&f).is_empty());
        allow(&f, "drafts", true).unwrap();
        allow(&f, "drafts", true).unwrap();
        assert_eq!(allowed(&f), ["drafts"]);
        allow(&f, "drafts", false).unwrap();
        assert!(allowed(&f).is_empty());
        allow(&f, "drafts", true).unwrap();
        f.unpaired().unwrap();
        assert!(allowed(&f).is_empty(), "another Fusion starts afresh");
    }
}
