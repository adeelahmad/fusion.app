//! The app's three lists: search, the dictionary, and setting up.

use std::cell::RefCell;

use fusion_dictionary::writing::Shown;
use fusion_dictionary::{Entry, Kind};
use fusion_phone::client::{self, Client, Clip, Found, Problem};
use fusion_phone::keyboard::Order;
use fusion_phone::outside::Outside;
use fusion_phone::roll::Roll;
use fusion_phone::store::Secrets;
use fusion_phone::{link, links, now_ms};
use objc2::MainThreadOnly;
use objc2::rc::Weak;
use objc2_foundation::{NSDictionary, NSURL};
use objc2_ui_kit::{
    UIAlertActionStyle, UIApplication, UIApplicationOpenSettingsURLString, UIDevice, UIPasteboard,
};

use crate::form::Form;
use crate::list::{Item, List, Screen, Section, ask};
use crate::platform::{
    Keychain, NO_FOLDER, Net, background, clock, folder, kept, ns, offline, sync,
};
use crate::{outside, roll};

/// How many results a search asks for.
const RESULTS: usize = 30;

#[derive(Default)]
struct Results {
    words: String,
    near: Vec<Entry>,
    found: Vec<Found>,
    clips: Vec<Clip>,
    looking: bool,
    problem: String,
}

/// Search: the dictionary here, the archive and the clipboard history on the computer.
#[derive(Default)]
pub struct Archive(RefCell<Results>);

pub fn look(words: &str) -> Result<(Vec<Found>, Vec<Clip>), Problem> {
    let folder = folder().ok_or_else(|| Problem::Said(NO_FOLDER.into()))?;
    let (Some(a), Some(token)) = (folder.account(), Keychain.token()) else {
        return Err(Problem::Said(
            "Pair this device with your Fusion first: open the Fusion app, then Set up.".into(),
        ));
    };
    let net = Net::new();
    let c = Client::new(&net, &a, &token);
    let found = c.archive(words, RESULTS)?;
    // the archive's answer stands without the clips
    let clips = if a.clips {
        c.clips(words, RESULTS).unwrap_or_default()
    } else {
        Vec::new()
    };
    Ok((found, clips))
}

pub fn copy_text(text: &str) {
    // SAFETY: the clipboard takes any string
    unsafe { UIPasteboard::generalPasteboard().setString(Some(&ns(text))) };
}

fn pasted() -> String {
    // SAFETY: reading the clipboard's text has no requirements
    unsafe { UIPasteboard::generalPasteboard().string() }
        .map(|s| s.to_string())
        .unwrap_or_default()
}

/// Copy a text, or keep it as an entry.
fn offer(text: String, list: &List) {
    let (copy, keep) = (text.clone(), text.clone());
    let to: Weak<List> = Weak::new(list);
    let short: String = text.chars().take(600).collect();
    ask(
        list,
        "Use this text",
        &short,
        vec![
            (
                "Copy",
                UIAlertActionStyle::Default,
                Box::new(move || copy_text(&copy)),
            ),
            (
                "Add to dictionary",
                UIAlertActionStyle::Default,
                Box::new(move || {
                    if let Some(l) = to.load() {
                        l.push(&Form::new(None, &keep, l.mtm()));
                    }
                }),
            ),
        ],
    );
}

impl Screen for Archive {
    fn title(&self) -> &'static str {
        "Find text to copy"
    }

    fn search_hint(&self) -> Option<&'static str> {
        Some("Search your archive")
    }

    fn sections(&self) -> Vec<Section> {
        let r = self.0.borrow();
        if r.words.is_empty() {
            return vec![Section {
                footer: "Search what you've recorded, written and read, on your own Fusion. Your dictionary is searched here, without a connection.".into(),
                ..Section::default()
            }];
        }
        let item = |title: &str, detail: String, icon| Item {
            title: title.into(),
            detail,
            icon,
            tap: true,
            delete: false,
        };
        let mut out = Vec::new();
        if !r.near.is_empty() {
            out.push(Section {
                header: "Dictionary".into(),
                items: r
                    .near
                    .iter()
                    .map(|e| item(&e.text, detail_of(e), "character.book.closed"))
                    .collect(),
                ..Section::default()
            });
        }
        out.push(Section {
            header: "Archive".into(),
            footer: if !r.problem.is_empty() {
                r.problem.clone()
            } else if r.looking {
                "Searching…".into()
            } else if r.found.is_empty() {
                "Nothing found.".into()
            } else {
                String::new()
            },
            items: r
                .found
                .iter()
                .map(|f| item(&f.text, f.title.clone(), "doc.text.magnifyingglass"))
                .collect(),
        });
        if !r.clips.is_empty() {
            out.push(Section {
                header: "Clipboard history".into(),
                items: r
                    .clips
                    .iter()
                    .map(|c| item(&c.text, c.app_name.clone(), "doc.on.clipboard"))
                    .collect(),
                ..Section::default()
            });
        }
        out
    }

    fn search(&self, words: &str, list: &List) {
        {
            let mut r = self.0.borrow_mut();
            if r.words == words {
                return;
            }
            let near = folder().and_then(|f| f.look().ok()).map(|s| {
                let i = s.index();
                i.suggest(words, 5).into_iter().cloned().collect()
            });
            *r = Results {
                words: words.into(),
                near: near.unwrap_or_default(),
                looking: !words.is_empty(),
                ..Results::default()
            };
        }
        list.reload();
        if words.is_empty() {
            return;
        }
        let (asked, to) = (words.to_string(), Weak::<List>::new(list));
        let still = asked.clone();
        // once the typing rests: only the last words asked for are searched
        let turn = TURN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        background(
            list.mtm(),
            move || {
                std::thread::sleep(std::time::Duration::from_millis(350));
                (TURN.load(std::sync::atomic::Ordering::SeqCst) == turn).then(|| look(&asked))
            },
            move |answer, _| {
                let (Some(answer), Some(l)) = (answer, to.load()) else {
                    return;
                };
                l.answered(&still, answer);
            },
        );
    }

    fn tap(&self, section: usize, row: usize, list: &List) {
        let text = {
            let r = self.0.borrow();
            let archive = usize::from(!r.near.is_empty());
            if section < archive {
                r.near.get(row).map(|e| e.text.clone())
            } else if section == archive {
                r.found.get(row).map(|f| f.text.clone())
            } else {
                match r.clips.get(row) {
                    Some(c) if c.cut => {
                        whole_clip(c.id.clone(), list);
                        None
                    }
                    c => c.map(|c| c.text.clone()),
                }
            }
        };
        if let Some(t) = text {
            offer(t, list);
        }
    }

    fn answered(&self, words: &str, answer: Result<(Vec<Found>, Vec<Clip>), Problem>) {
        let mut r = self.0.borrow_mut();
        if r.words != words {
            return;
        }
        r.looking = false;
        match answer {
            Ok((found, clips)) => (r.found, r.clips) = (found, clips),
            Err(p) => r.problem = p.to_string(),
        }
    }
}

/// Counts the searches typed, so that only the last is sent.
static TURN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A clip whole. Blocking.
pub fn clip_text(id: &str) -> Result<String, Problem> {
    let folder = folder().ok_or_else(|| Problem::Said(NO_FOLDER.into()))?;
    let (Some(a), Some(token)) = (folder.account(), Keychain.token()) else {
        return Err(Problem::Unpaired);
    };
    let net = Net::new();
    Client::new(&net, &a, &token).clip_text(id)
}

/// Have the owner's Fusion write this (ADR-174). Blocking, a minute or more with a small model, unless `stop`.
pub fn reword(order: &Order, stop: &dyn Fn() -> bool) -> Result<(String, String), Problem> {
    let folder = folder().ok_or_else(|| Problem::Said(NO_FOLDER.into()))?;
    let (Some(a), Some(token)) = (folder.account(), Keychain.token()) else {
        return Err(Problem::Unpaired);
    };
    let net = Net::new();
    Client::new(&net, &a, &token).reword(order, stop)
}

/// Keep a prompt as a template of the owner's own; the menu as it is then. Blocking.
pub fn keep_prompt(name: &str, ask: &str) -> Result<Shown, Problem> {
    let folder = folder().ok_or_else(|| Problem::Said(NO_FOLDER.into()))?;
    let (Some(a), Some(token)) = (folder.account(), Keychain.token()) else {
        return Err(Problem::Unpaired);
    };
    let net = Net::new();
    let c = Client::new(&net, &a, &token);
    c.keep_template(name, ask)?;
    let all = c.templates()?;
    folder.set_templates(&all).map_err(Problem::Said)?;
    Ok(all)
}

fn whole_clip(id: String, list: &List) {
    let to: Weak<List> = Weak::new(list);
    background(
        list.mtm(),
        move || clip_text(&id),
        move |r, _| {
            let Some(l) = to.load() else { return };
            match r {
                Ok(t) => offer(t, &l),
                Err(p) => ask(&l, "This clip didn't come", &p.to_string(), Vec::new()),
            }
        },
    );
}

fn detail_of(e: &Entry) -> String {
    [&e.shortcut, &e.note]
        .into_iter()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The owner's words and snippets.
#[derive(Default)]
pub struct Dictionary {
    words: RefCell<String>,
    /// As shown: the words, then the snippets.
    shown: RefCell<[Vec<Entry>; 2]>,
    problem: RefCell<String>,
}

impl Dictionary {
    fn read(&self) {
        let words = self.words.borrow().to_lowercase();
        let all: Result<Vec<Entry>, String> = folder()
            .ok_or(NO_FOLDER.to_string())
            .and_then(|f| f.look())
            .map(|s| {
                let mut all: Vec<Entry> = s
                    .entries()
                    .filter(|e| {
                        [&e.text, &e.shortcut, &e.note]
                            .iter()
                            .any(|t| t.to_lowercase().contains(&words))
                    })
                    .cloned()
                    .collect();
                all.sort_by_cached_key(|e| e.text.to_lowercase());
                all
            });
        let (all, problem) = match all {
            Ok(a) => (a, String::new()),
            Err(e) => (Vec::new(), e),
        };
        let (a, b) = all.into_iter().partition(|e| e.kind == Kind::Word);
        self.shown.replace([a, b]);
        self.problem.replace(problem);
    }

    fn at(&self, section: usize, row: usize) -> Option<Entry> {
        self.shown.borrow().get(section)?.get(row).cloned()
    }
}

impl Screen for Dictionary {
    fn title(&self) -> &'static str {
        "Dictionary"
    }

    fn search_hint(&self) -> Option<&'static str> {
        Some("Search words and snippets")
    }

    fn adds(&self) -> bool {
        true
    }

    fn add(&self, list: &List) {
        list.push(&Form::new(None, "", list.mtm()));
    }

    fn appeared(&self, _list: &List) {
        self.read();
    }

    fn search(&self, words: &str, list: &List) {
        self.words.replace(words.into());
        self.read();
        list.reload();
    }

    fn sections(&self) -> Vec<Section> {
        let shown = self.shown.borrow();
        let empty = shown.iter().all(Vec::is_empty);
        let problem = self.problem.borrow().clone();
        ["Words", "Snippets"]
            .iter()
            .zip(shown.iter())
            .map(|(name, entries)| Section {
                header: if entries.is_empty() { String::new() } else { (*name).into() },
                footer: if !empty || *name == "Snippets" {
                    String::new()
                } else if !problem.is_empty() {
                    problem.clone()
                } else if self.words.borrow().is_empty() {
                    "Names and spellings you use, and texts a shortcut types for you. Press + to add the first one, or tap Add on the Fusion keyboard as you type.".into()
                } else {
                    "Nothing found.".into()
                },
                items: entries
                    .iter()
                    .map(|e| Item {
                        title: e.text.clone(),
                        detail: detail_of(e),
                        icon: "",
                        tap: true,
                        delete: true,
                    })
                    .collect(),
            })
            .collect()
    }

    fn tap(&self, section: usize, row: usize, list: &List) {
        if let Some(e) = self.at(section, row) {
            list.push(&Form::new(Some(e), "", list.mtm()));
        }
    }

    fn delete(&self, section: usize, row: usize, list: &List) {
        let Some(e) = self.at(section, row) else {
            return;
        };
        let done = folder()
            .ok_or(NO_FOLDER.to_string())
            .and_then(|f| f.dictionary(|s| s.delete(&e.id, now_ms()).map_err(|e| e.to_string())));
        self.read();
        list.reload();
        if let Err(why) = done {
            ask(list, "This wasn't deleted", &why, Vec::new());
        }
    }
}

/// Pairing, turning the keyboard on, and syncing.
pub struct SetUp;

#[derive(Clone, Copy, PartialEq)]
enum Act {
    None,
    Paste,
    Settings,
    Sync,
    Unpair,
    /// Turn one of these on or off.
    Switch(Door),
    /// The same for the photos that send themselves.
    Photos(Of),
    /// Stop answering the app at this place in the list.
    Refuse(usize),
}

/// What Fusion may show or use on this device outside its own screens (ADR-187).
#[derive(Clone, Copy, PartialEq)]
enum Door {
    Search,
    Notices,
    Mind,
}

impl Door {
    fn of(self, o: &mut Outside) -> &mut bool {
        match self {
            Door::Search => &mut o.search,
            Door::Notices => &mut o.notices,
            Door::Mind => &mut o.mind,
        }
    }

    /// Turn it on or off, and do what follows from that.
    fn flip(self, list: &List) {
        let Some(f) = folder() else { return };
        let on = !*self.of(&mut Outside::of(&f));
        let set = move |on: bool, list: &List| {
            let done = Outside::change(&f, |o| {
                *self.of(o) = on;
                match self {
                    // (all that waits now is news)
                    Door::Notices => o.told.clear(),
                    Door::Search => o.filled = 0,
                    Door::Mind => {}
                }
            });
            if let Err(why) = done {
                ask(list, "This wasn't saved", &why, Vec::new());
            }
            list.reload();
            match self {
                Door::Search if !on => outside::empty_search(),
                Door::Search => {
                    std::thread::spawn(outside::fill_search);
                }
                Door::Notices => outside::look_soon(),
                Door::Mind => {}
            }
        };
        if self != Door::Notices || !on {
            return set(on, list);
        }
        let to: Weak<List> = Weak::new(list);
        outside::ask(list.mtm(), move |yes, _| {
            let Some(l) = to.load() else { return };
            if yes {
                set(true, &l);
            } else {
                ask(
                    &l,
                    "Notices are turned off for Fusion",
                    "Turn them on in Settings › Apps › Fusion › Notifications, then come back here.",
                    Vec::new(),
                );
            }
        });
    }
}

/// What there is to choose about the photos that send themselves (ADR-195).
#[derive(Clone, Copy, PartialEq)]
enum Of {
    New,
    Videos,
    Mobile,
}

impl Of {
    fn flip(self, list: &List) {
        let Some(f) = folder() else { return };
        let r = Roll::of(&f);
        match self {
            Of::New if r.on => Self::set(list, |r| {
                r.on = false;
                r.why.clear();
            }),
            Of::New => Self::start(list),
            Of::Videos => Self::set(list, |r| r.videos = !r.videos),
            Of::Mobile => Self::set(list, |r| r.mobile = !r.mobile),
        }
    }

    fn set(list: &List, change: impl FnOnce(&mut Roll)) {
        if let Some(Err(why)) = folder().map(|f| Roll::change(&f, change)) {
            ask(list, "This wasn't saved", &why, Vec::new());
        }
        list.reload();
        std::thread::spawn(roll::turn);
    }

    /// iOS asks first; then which ones is the owner's to say.
    fn start(list: &List) {
        let to: Weak<List> = Weak::new(list);
        background(
            list.mtm(),
            || {
                let (said, heard) = std::sync::mpsc::channel();
                roll::ask(move |yes| {
                    let _ = said.send(yes);
                });
                heard.recv().unwrap_or(false)
            },
            move |yes, _| {
                let Some(l) = to.load() else { return };
                if !yes {
                    return ask(
                        &l,
                        "Fusion may not see your photos",
                        "Turn it on in Settings › Apps › Fusion › Photos, then come back here.",
                        Vec::new(),
                    );
                }
                let pick = |since: f64| {
                    let to = to.clone();
                    Box::new(move || {
                        let Some(l) = to.load() else { return };
                        Self::set(&l, |r| {
                            r.on = true;
                            r.since = since;
                            r.left = None;
                        });
                    })
                };
                ask(
                    &l,
                    "Which photos?",
                    "Each goes to your own computer once, as it was taken. Ones your Fusion has already aren't sent again. Nothing on this device changes.",
                    vec![
                        ("All of them", UIAlertActionStyle::Default, pick(0.0)),
                        (
                            "Only new ones from now on",
                            UIAlertActionStyle::Default,
                            pick(clock().now as f64),
                        ),
                    ],
                );
            },
        );
    }

    /// The section, and what each of its rows does.
    fn rows(r: &Roll) -> (Vec<Item>, Vec<Act>) {
        let said = |on: bool| if on { "On" } else { "Off" };
        let item = |title: &str, detail: &str, icon| Item {
            title: title.into(),
            detail: detail.into(),
            icon,
            tap: true,
            delete: false,
        };
        let mut items = vec![item(
            "Send new photos by itself",
            &r.say(),
            "photo.on.rectangle",
        )];
        let mut acts = vec![Act::Photos(Of::New)];
        if r.on {
            items.push(item("Videos too", said(r.videos), "video"));
            items.push(item(
                "Over mobile data too",
                said(r.mobile),
                "antenna.radiowaves.left.and.right",
            ));
            acts.extend([Act::Photos(Of::Videos), Act::Photos(Of::Mobile)]);
        }
        (items, acts)
    }
}

fn paired() -> Option<client::Account> {
    folder().and_then(|f| f.account())
}

/// When, in words.
fn ago(at: i64) -> String {
    if at == 0 {
        return "Not synced yet".into();
    }
    match (now_ms() - at) / 60_000 {
        ..1 => "Synced just now".into(),
        1 => "Synced 1 minute ago".into(),
        m @ 2..120 => format!("Synced {m} minutes ago"),
        m @ 120..2880 => format!("Synced {} hours ago", m / 60),
        m => format!("Synced {} days ago", m / 1440),
    }
}

impl SetUp {
    fn rows() -> Vec<(Section, Vec<Act>)> {
        let item = |title: &str, detail: &str, icon, tap| Item {
            title: title.into(),
            detail: detail.into(),
            icon,
            tap,
            delete: false,
        };
        let mut out = Vec::new();
        match paired() {
            None => out.push((
                Section {
                    header: "Pair with your Fusion".into(),
                    footer: "On your computer, open Fusion › Settings › iPhone and iPad and press Pair a device. Point this device's camera at the code and tap the link. Or copy the link to this device and paste it here.".into(),
                    items: vec![item("Paste the pairing link", "", "link", true)],
                },
                vec![Act::Paste],
            )),
            Some(a) => {
                let at = folder().map_or(0, |f| f.synced().at);
                let where_ = a.addresses.first().cloned().unwrap_or_default();
                out.push((
                    Section {
                        header: "Your Fusion".into(),
                        footer: "Your dictionary is kept on this device and works without a connection. Searching your archive needs your computer awake with Fusion running.".into(),
                        items: vec![
                            item(&format!("Paired as {}", a.name), &where_, "checkmark.circle", false),
                            item("Sync now", &ago(at), "arrow.triangle.2.circlepath", true),
                            item("Unpair this device", "", "xmark.circle", true),
                        ],
                    },
                    vec![Act::None, Act::Sync, Act::Unpair],
                ));
                let now = folder().map(|f| Outside::of(&f)).unwrap_or_default();
                let said = |on: bool| if on { "On" } else { "Off" };
                let mut items = vec![
                    item(
                        "Your files in this device's search",
                        said(now.search),
                        "magnifyingglass",
                        true,
                    ),
                    item(
                        "Tell me what waits and what's due",
                        said(now.notices),
                        "bell",
                        true,
                    ),
                ];
                let mut acts = vec![Act::Switch(Door::Search), Act::Switch(Door::Notices)];
                if outside::has_mind() {
                    items.push(item(
                        "Answer here while your computer is away",
                        said(now.mind),
                        "sparkles",
                        true,
                    ));
                    acts.push(Act::Switch(Door::Mind));
                }
                out.push((
                    Section {
                        header: "On this device".into(),
                        footer: "The names of your newest files and the people in them can be found from the Home Screen. A to-do is told of at 9:00 on its day. What waits for your yes or no is told of when iOS lets Fusion look, which can take hours. All of it stays on this device.".into(),
                        items,
                    },
                    acts,
                ));
                let (items, acts) = Of::rows(&folder().map(|f| Roll::of(&f)).unwrap_or_default());
                out.push((
                    Section {
                        header: "Your photos".into(),
                        footer: "New photos and videos go to your own Fusion when this app is open, and when iOS gives it time in the background, mostly while charging. Nothing on this device is changed or deleted.".into(),
                        items,
                    },
                    acts,
                ));
            }
        }
        let apps = folder().map(|f| links::allowed(&f)).unwrap_or_default();
        if !apps.is_empty() {
            let acts = (0..apps.len()).map(Act::Refuse).collect();
            out.push((
                Section {
                    header: "Apps that get answers".into(),
                    footer: "These apps may ask your Fusion through a link without you being asked each time. Tap one to stop it.".into(),
                    items: apps
                        .iter()
                        .map(|a| item(&format!("{a}://"), "", "arrow.uturn.left.circle", true))
                        .collect(),
                },
                acts,
            ));
        }
        out.push((
            Section {
                header: "Turn on the keyboard".into(),
                footer: "Full Access lets the keyboard reach your Fusion and add to your dictionary. It sends only the words you search for, and the text you tap the pencil for, and only to your own Fusion.".into(),
                items: vec![
                    item("1. Open Settings, then tap Keyboards", "", "gearshape", true),
                    item("2. Turn on Fusion", "", "keyboard", false),
                    item("3. Turn on Allow Full Access", "", "lock.open", false),
                    item("4. In any app, hold the globe key and pick Fusion", "", "globe", false),
                ],
            },
            vec![Act::Settings, Act::None, Act::None, Act::None],
        ));
        out
    }
}

/// Pair with a link from the camera, or pasted.
pub fn pair_with(text: &str, list: &List) {
    let l = match link::parse(text) {
        Ok(l) => l,
        Err(why) => return ask(list, "This link can't be used", &why, Vec::new()),
    };
    let device = UIDevice::currentDevice(list.mtm());
    let (name, model) = (device.name().to_string(), device.model().to_string());
    let to: Weak<List> = Weak::new(list);
    background(
        list.mtm(),
        move || -> Result<(), String> {
            let folder = folder().ok_or(NO_FOLDER)?;
            let (account, token) =
                client::pair(&Net::new(), &l, &name, &model).map_err(|e| e.to_string())?;
            Keychain.set_token(Some(&token))?;
            folder.joined(&account)?;
            // paired already, whatever this first sync does: Sync now says what's wrong
            let _ = sync();
            Ok(())
        },
        move |r, _| {
            let Some(l) = to.load() else { return };
            l.reload();
            match r {
                Ok(()) => ask(
                    &l,
                    "Paired",
                    "This device has your dictionary now. Next, turn on the keyboard.",
                    Vec::new(),
                ),
                Err(why) => ask(&l, "This device wasn't paired", &why, Vec::new()),
            }
        },
    );
}

fn unpair(list: &List) {
    let to: Weak<List> = Weak::new(list);
    background(
        list.mtm(),
        || -> Result<bool, String> {
            let folder = folder().ok_or(NO_FOLDER)?;
            let told = match (folder.account(), Keychain.token()) {
                (Some(a), Some(t)) => {
                    let left = Client::new(&Net::new(), &a, &t).leave();
                    matches!(left, Ok(()) | Err(Problem::Unpaired))
                }
                _ => true,
            };
            Keychain.set_token(None)?;
            if let Some(k) = kept() {
                k.clear();
            }
            if let Some(o) = offline() {
                o.clear();
            }
            folder.clear()?;
            outside::clear();
            Ok(told)
        },
        move |r, _| {
            crate::media::forget();
            crate::player::stop();
            let Some(l) = to.load() else { return };
            l.reload();
            match r {
                Ok(true) => {}
                Ok(false) => ask(
                    &l,
                    "Unpaired here only",
                    "Your Fusion couldn't be reached, so it still lists this device. Remove it there in Settings › iPhone and iPad.",
                    Vec::new(),
                ),
                Err(why) => ask(&l, "This device wasn't unpaired", &why, Vec::new()),
            }
        },
    );
}

impl Screen for SetUp {
    fn title(&self) -> &'static str {
        "Set up"
    }

    fn sections(&self) -> Vec<Section> {
        Self::rows().into_iter().map(|(s, _)| s).collect()
    }

    fn tap(&self, section: usize, row: usize, list: &List) {
        let act = Self::rows()
            .get(section)
            .and_then(|(_, a)| a.get(row).copied())
            .unwrap_or(Act::None);
        match act {
            Act::None => {}
            Act::Paste => {
                let text = pasted();
                pair_with(&text, list);
            }
            Act::Settings => {
                // SAFETY: a constant of UIKit's
                let at = unsafe { UIApplicationOpenSettingsURLString };
                if let Some(u) = NSURL::URLWithString(at) {
                    // SAFETY: no options, so none of a wrong type
                    unsafe {
                        UIApplication::sharedApplication(list.mtm())
                            .openURL_options_completionHandler(&u, &NSDictionary::new(), None);
                    }
                }
            }
            Act::Switch(door) => door.flip(list),
            Act::Photos(of) => of.flip(list),
            Act::Sync => {
                let to: Weak<List> = Weak::new(list);
                background(list.mtm(), sync, move |r, _| {
                    let Some(l) = to.load() else { return };
                    l.reload();
                    match r {
                        Ok(d) if d.refused.is_empty() => {}
                        Ok(d) => ask(
                            &l,
                            "Some entries weren't taken",
                            &d.refused
                                .iter()
                                .map(|(_, why)| why.as_str())
                                .collect::<Vec<_>>()
                                .join("\n"),
                            Vec::new(),
                        ),
                        Err(p) => ask(&l, "This didn't sync", &p.to_string(), Vec::new()),
                    }
                });
            }
            Act::Refuse(n) => {
                let Some((folder, app)) =
                    folder().and_then(|f| links::allowed(&f).get(n).cloned().map(|a| (f, a)))
                else {
                    return list.reload();
                };
                let to: Weak<List> = Weak::new(list);
                ask(
                    list,
                    "Stop answering this app?",
                    &format!("The next link from {app}:// that wants an answer asks you first."),
                    vec![(
                        "Stop",
                        UIAlertActionStyle::Destructive,
                        Box::new(move || {
                            let Some(l) = to.load() else { return };
                            if let Err(why) = links::allow(&folder, &app, false) {
                                ask(&l, "This wasn't saved", &why, Vec::new());
                            }
                            l.reload();
                        }),
                    )],
                );
            }
            Act::Unpair => {
                let to: Weak<List> = Weak::new(list);
                ask(
                    list,
                    "Unpair this device?",
                    "Your dictionary and pairing are removed from this device. Anything added here that hasn't synced is lost. Your Fusion keeps its own copy.",
                    vec![(
                        "Unpair",
                        UIAlertActionStyle::Destructive,
                        Box::new(move || {
                            if let Some(l) = to.load() {
                                unpair(&l);
                            }
                        }),
                    )],
                );
            }
        }
    }
}
