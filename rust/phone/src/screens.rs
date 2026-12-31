//! Each screen of the app, made from what Fusion answers. The layout is Fusion's own (search first, then sections, a
//! list and the details), the same on a computer and here; what a screen holds is decided here, so it's tested on any
//! computer, and `ios/` only draws it.

use serde_json::{Value, json};

use crate::client::{Account, Client, Problem};
use crate::offline::{self, Stays};
use crate::outbox::Waiting;
use crate::page::{
    Act, Block, Button, Chip, Field, Go, Lead, Page, Picture, Row, Span, State, Tell, Tile, Who,
};
use crate::text::encode;
use crate::when::{Clock, count, length, talk};
use crate::{
    days, fields, files, games, narrow, organise, papers, photos, places, recording, review, todos,
    typing,
};

/// How many results, or things of the library, come at once.
const PER: usize = 20;

/// What screens need besides Fusion: who it's paired with, the time, and what waits here to be sent.
pub struct Here<'a> {
    pub account: Option<&'a Account>,
    pub clock: Clock,
    pub waiting: &'a [Waiting],
    /// The files kept on this device.
    pub offline: &'a [Stays],
}

impl Go {
    pub fn results(words: &str) -> Go {
        Go::Results {
            words: words.into(),
            tab: "all".into(),
            page: 1,
            with: String::new(),
        }
    }

    pub fn library(tab: &str) -> Go {
        Go::Library {
            tab: tab.into(),
            page: 1,
            day: String::new(),
            with: String::new(),
        }
    }

    pub fn topics(of: &str, words: &str) -> Go {
        Go::Topics {
            of: of.into(),
            words: words.into(),
        }
    }

    /// What it shows changes by itself, or while another screen was over it: it's asked for again.
    pub fn changes(&self) -> bool {
        matches!(
            self,
            Go::Home
                | Go::Capture
                | Go::Games
                | Go::Game { .. }
                | Go::Review
                | Go::ReviewOf { .. }
                | Go::More
                | Go::Alerts
                | Go::Homes
                | Go::Todos { .. }
                | Go::InHome { .. }
                | Go::Folders
                | Go::Folder { .. }
                | Go::Starred
                | Go::Trash
                | Go::Offline
                | Go::Collections
                | Go::Collection { .. }
                | Go::Tags
                | Go::Kinds
                | Go::Writing
                | Go::CatchUp
                | Go::Papers { .. }
                | Go::PaperSetup
                | Go::Family
                | Go::Birthdays
                | Go::CatchUpWith { .. }
        )
    }

    pub fn people(which: Who, words: &str) -> Go {
        Go::People {
            which,
            words: words.into(),
        }
    }

    /// It shows something of Fusion's: it's asked for when the screen opens.
    pub fn asks(&self) -> bool {
        !matches!(
            self,
            Go::Home
                | Go::More
                | Go::Place { .. }
                | Go::Dictionary
                | Go::Copy
                | Go::SetUp
                | Go::Offline
        )
    }
}

pub(crate) fn s<'v>(v: &'v Value, k: &str) -> &'v str {
    v[k].as_str().unwrap_or_default()
}

pub(crate) fn list<'v>(v: &'v Value, k: &str) -> &'v [Value] {
    v[k].as_array().map_or(&[], Vec::as_slice)
}

pub(crate) fn n(v: &Value, k: &str) -> u64 {
    v[k].as_u64()
        .or_else(|| v[k].as_f64().map(|x| x.max(0.0) as u64))
        .unwrap_or(0)
}

pub(crate) fn join(parts: impl IntoIterator<Item = String>) -> String {
    parts
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The call that answers an address of Fusion's own API with a picture. None: one a phone can't ask for.
pub fn picture_call(address: &str) -> Option<String> {
    if let Some(rest) = address.strip_prefix("/api/gallery/small/") {
        let of = rest.split(['?', '/']).next().unwrap_or_default();
        return Some(format!("photosmall?ref={}&side=1600&small=1", encode(of)));
    }
    let rest = address.strip_prefix("/api/resources/")?;
    let parts: Vec<&str> = rest.split('/').collect();
    match parts[..] {
        [id, "file"] => Some(format!("file?id={}&small=1", encode(id))),
        [id, "derivatives", did, "file"] => Some(format!(
            "picture?id={}&did={}&small=1",
            encode(id),
            encode(did)
        )),
        _ => None,
    }
}

/// What a kind of file is called, one and many.
pub(crate) fn kind_name(t: &str) -> &'static str {
    match t {
        "recording" | "audio" => "Recording",
        "video" => "Video",
        "picture" | "image" | "sequence" => "Picture",
        "page" | "webpage" => "Web page",
        "email" | "mailbox" => "Email",
        "collection" => "Collection",
        "person" => "Person",
        "topic" => "Topic",
        "group" => "Group of people",
        "dataset" => "Dataset",
        "workflow" => "Workflow",
        _ => "Document",
    }
}

pub(crate) fn icon(t: &str) -> &'static str {
    match t {
        "recording" | "audio" => "waveform",
        "video" => "film",
        "picture" | "image" | "sequence" => "photo",
        "page" | "webpage" => "globe",
        "email" | "mailbox" => "envelope",
        "collection" => "square.stack",
        "person" => "person",
        "topic" => "tag",
        "group" => "person.2",
        "dataset" => "tablecells",
        "workflow" => "arrow.triangle.branch",
        _ => "doc.text",
    }
}

/// When a file was made; one that doesn't say, when it was added.
fn made(r: &Value) -> Option<f64> {
    r["dated"].as_f64().or_else(|| r["added"].as_f64())
}

/// Above this (kbit/s), a video comes in pieces, as in a browser on another computer (`web/src/pieces.ts`).
const HEAVY: f64 = 1500.0;

/// What a recording or a video is opened for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum For {
    /// Its sound.
    Hearing,
    Watching,
    /// The same, but never in pieces: they didn't play.
    Whole,
}

/// How the player gets a recording or a video.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plays {
    /// The call that answers all of it; for one in pieces, each of them with `&part=` after it ([`crate::stream`]).
    pub call: String,
    pub pieces: bool,
    /// What it answers has a picture.
    pub film: bool,
    /// It can be watched, whether or not this is its picture.
    pub watch: bool,
}

/// Whether Fusion gives this device the pieces. (One from before they were a phone's call says no.)
fn begins(c: &Client<'_>, call: &str) -> Result<bool, Problem> {
    match c.fresh(&format!("{call}&part=index.m3u8")) {
        Ok(b) => Ok(b.starts_with(b"#EXTM3U")),
        Err(Problem::Said(_)) => Ok(false),
        Err(e) => Err(e),
    }
}

/// How a recording or a video plays here. A long or heavy video, or one whose format Apple's player doesn't know, comes
/// in pieces. From a Fusion that doesn't make them, such a format is heard until your computer has made a copy the
/// player does know: asking about it starts that.
pub fn plays(c: &Client<'_>, id: &str, to: For) -> Result<Plays, Problem> {
    let pieces = |call: String| Plays {
        call,
        pieces: true,
        film: true,
        watch: true,
    };
    let Some(n) = id.strip_prefix('m') else {
        let id = encode(id);
        if to == For::Watching {
            let call = format!("pieces?id={id}");
            if begins(c, &call)? {
                return Ok(pieces(call));
            }
        } else {
            // (asks one small thing, so the address is one that answers now)
            c.bytes("waiting?state=pending&limit=1")?;
        }
        return Ok(Plays {
            call: format!("file?id={id}"),
            ..Plays::default()
        });
    };
    let asked = |more: &str| c.json("GET", &format!("film?id={n}&hevc=1{more}"), None);
    let shows = |v: &Value| v["video"] == true && v["ready"] == true;
    let mut v = asked(if to == For::Whole { "" } else { "&stream=1" })?;
    let offered = v["stream"].is_string();
    if to == For::Watching && offered {
        let heavy = v["kbps"].as_f64().is_none_or(|k| k == 0.0 || k > HEAVY);
        let call = format!("stream?id={n}");
        if (heavy || !shows(&v)) && begins(c, &call)? {
            return Ok(pieces(call));
        }
        if !shows(&v) {
            // (then a copy, which wasn't begun)
            v = asked("")?;
        }
    }
    let film = shows(&v);
    Ok(Plays {
        call: format!("sound?id={n}{}", if film { "&video=1&hevc=1" } else { "" }),
        pieces: false,
        film,
        watch: film || offered,
    })
}

/// A file as a result or in the library.
pub(crate) fn file_row(r: &Value, clock: &Clock, dated: bool) -> Row {
    let (id, kind) = (s(r, "ref"), s(r, "type"));
    let name = s(r, "title").to_string();
    let playable = matches!(kind, "recording" | "video");
    let picture = r["image"].as_str().and_then(picture_call);
    let at = made(r);
    let first = list(r, "snippets").first();
    let start = r["moment"]["t0"]
        .as_f64()
        .or_else(|| first.and_then(|f| f["t0"].as_f64()))
        .unwrap_or(0.0);
    let mut text = Vec::new();
    if let Some(f) = first {
        let who = s(f, "speaker");
        let when = f["t0"].as_f64().map(length).unwrap_or_default();
        let page = f["page"]
            .as_u64()
            .map(|p| format!("Page {p}"))
            .unwrap_or_default();
        let head = join([who.to_string(), when, page]);
        if !head.is_empty() {
            text.push(Span::bold(format!("{head}  ")));
        }
        for p in list(f, "parts") {
            text.push(Span {
                text: s(p, "t").into(),
                hit: p["hit"].as_bool().unwrap_or(false),
                ..Span::default()
            });
        }
    } else if !s(r, "description").is_empty() {
        text.push(Span::plain(s(r, "description")));
    }
    let from = s(&r["email"], "from");
    let mut kind_text = kind_name(kind).to_string();
    if !from.is_empty() {
        kind_text = format!("Email from {}", name_of(from));
    }
    let detail = join([
        kind_text,
        s(r, "site").to_string(),
        r["duration"].as_f64().map(length).unwrap_or_default(),
        r["pages"]
            .as_u64()
            .filter(|_| kind == "document")
            .map(|p| count(p, "page"))
            .unwrap_or_default(),
        match n(&r["email"], "attachments") {
            0 => String::new(),
            a => count(a, "attachment"),
        },
        if dated {
            at.map(|a| clock.day(a)).unwrap_or_default()
        } else {
            language(s(r, "language"))
        },
    ]);
    let tags = if dated {
        Vec::new()
    } else {
        let mut names: Vec<&str> = list(r, "people").iter().map(|p| s(p, "name")).collect();
        names.dedup();
        let more = names.len().saturating_sub(3);
        let mut tags: Vec<String> = names.into_iter().take(3).map(str::to_string).collect();
        if more > 0 {
            tags.push(format!("{more} more"));
        }
        tags
    };
    Row {
        lead: match picture {
            Some(p) => Lead::Picture(p),
            None if playable => Lead::Play,
            None => Lead::Icon(icon(kind)),
        },
        lead_act: playable.then(|| Act::Play {
            id: id.into(),
            name: name.clone(),
            at: start,
        }),
        title: name.clone(),
        detail,
        text,
        tags,
        act: Some(Act::Open(Go::Item {
            id: id.into(),
            name,
        })),
        ..Row::default()
    }
}

/// `Sana Malik` of `Sana Malik <sana@example.com>`.
fn name_of(address: &str) -> &str {
    match address.split_once('<') {
        Some((name, rest)) => {
            let name = name.trim().trim_matches('"');
            if name.is_empty() {
                rest.trim_end_matches('>')
            } else {
                name
            }
        }
        None => address,
    }
}

/// A language as it's kept (`en`, `ur-Latn`, or a name already), in words for those most met.
fn language(tag: &str) -> String {
    match tag.to_lowercase().as_str() {
        "en" => "English".into(),
        "ur" => "Urdu".into(),
        "ur-latn" | "roman-urdu" => "Roman Urdu".into(),
        "pa" | "pa-arab" | "pa-guru" => "Punjabi".into(),
        "hi" => "Hindi".into(),
        "ar" => "Arabic".into(),
        "de" => "German".into(),
        "fr" => "French".into(),
        "es" => "Spanish".into(),
        "zh" => "Chinese".into(),
        "und" | "mul" => String::new(),
        _ => {
            let mut c = tag.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or_default()
        }
    }
}

pub(crate) fn chip(label: &str, n: Option<u64>, on: bool, act: Act) -> Chip {
    Chip {
        label: label.into(),
        count: n,
        on,
        act,
    }
}

pub(crate) fn head(title: &str, detail: &str) -> Block {
    Block::Head {
        title: title.into(),
        detail: detail.into(),
        link: None,
    }
}

pub(crate) fn button(label: &str, main: bool, act: Act) -> Button {
    Button {
        label: label.into(),
        main,
        act,
    }
}

/// Some text that stands out, under a title.
pub(crate) fn text_card(title: &str, text: &str) -> Block {
    Block::Card {
        title: title.into(),
        link: None,
        text: vec![Span::plain(text)],
        pictures: Vec::new(),
        buttons: Vec::new(),
        note: String::new(),
    }
}

/// A row of a menu: an icon, a name, a line about it.
pub(crate) fn entry(icon: &'static str, title: &str, detail: &str, act: Act) -> Block {
    Block::Row(Row {
        lead: Lead::Icon(icon),
        title: title.into(),
        detail: detail.into(),
        act: Some(act),
        ..Row::default()
    })
}

/// What's on a screen that needs no answer from Fusion, or before one comes.
pub fn at_once(go: &Go, here: &Here<'_>) -> Page {
    let paired = here.account.is_some();
    match go {
        Go::Home => {
            let mut b = vec![Block::Brand, Block::Ask];
            if paired {
                b.push(Block::Later {
                    go: Go::Suggest {
                        words: String::new(),
                    },
                    meanwhile: String::new(),
                });
                b.push(Block::Later {
                    go: Go::Waiting,
                    meanwhile: String::new(),
                });
            } else {
                b.push(Block::Note(
                    "This device isn't paired with your Fusion yet.".into(),
                ));
                b.push(Block::Link {
                    label: "Pair it".into(),
                    act: Act::Open(Go::SetUp),
                });
            }
            Page::new("", b)
        }
        Go::More => more(here),
        Go::Place { id } => Page::new(places::title(id), places::page(id, here)),
        Go::Capture => Page::new("Capture", capture_tiles(here)),
        Go::Offline => Page::new(title(go), offline::page(here)),
        go => Page::new(title(go), Vec::new()),
    }
}

/// The large title.
pub fn title(go: &Go) -> &str {
    match go {
        Go::Library { .. } => "Library",
        Go::Photos { .. } => "Photos",
        Go::People { .. } => "People",
        Go::Person { name }
        | Go::Item { name, .. }
        | Go::Doc { name, .. }
        | Go::InHome { name, .. }
        | Go::Collection { name, .. }
        | Go::Folder { name, .. }
        | Go::Thing { name, .. } => name,
        Go::Homes => "Homes",
        Go::Todos { .. } => "To-dos",
        Go::Folders => "Files",
        Go::Starred => "Starred",
        Go::Trash => "Trash",
        Go::Offline => "On this device",
        Go::Collections => "Collections",
        Go::Tags => "Tags",
        Go::Kinds => "Kinds",
        Go::Day { .. } => "Days",
        Go::Topics { .. } => "Topics and places",
        Go::CatchUp | Go::CatchUpWith { .. } => "Catch up",
        Go::Papers { .. } => "Documents",
        Go::PaperSetup => "Sections and kinds",
        Go::Family => "Family",
        Go::Birthdays => "Birthdays",
        Go::Find { .. } => "Find",
        Go::Written { .. } => "Written by AI",
        Go::Capture => "Capture",
        Go::Review | Go::ReviewOf { .. } | Go::Waiting => "To review",
        Go::Games => "Games",
        Go::Game { id, .. } => games::title(id),
        Go::More => "More",
        Go::Place { id } => places::title(id),
        Go::Alerts => "Alerts",
        Go::Dictionary => "Dictionary",
        Go::Ideas => "Suggested words",
        Go::Writing => "AI writing",
        Go::Clips { .. } => "Clipboard",
        Go::SetUp => "Set up",
        Go::Copy => "Find text to copy",
        Go::Home
        | Go::Results { .. }
        | Go::Answer { .. }
        | Go::Suggest { .. }
        | Go::Lines { .. }
        | Go::Files { .. }
        | Go::Fields { .. }
        | Go::Paper { .. }
        | Go::Chapters { .. } => "",
    }
}

/// A screen from what Fusion answers. For what's shown in place of a [`Block::Later`] or [`Block::More`], the page's
/// blocks take that place.
pub fn load(go: &Go, c: &Client<'_>, here: &Here<'_>) -> Result<Page, Problem> {
    let clock = &here.clock;
    let blocks = match go {
        Go::Results {
            words, tab, page, ..
        } => match results(c, here, go, (words, tab, *page)) {
            Err(Problem::Unreachable) if *page == 1 => {
                apart(c, words).ok_or(Problem::Unreachable)?
            }
            r => r?,
        },
        Go::Answer { words, asked } => match answer(c, words, *asked) {
            Err(Problem::Unreachable) => apart_answer(c, words).ok_or(Problem::Unreachable)?,
            r => r?,
        },
        Go::Library { tab, page, day, .. } => library(c, here, go, (tab, *page, day))?,
        Go::Photos { with, from, day } => photos::page(c, with, *from, day)?,
        Go::Item { id, name } => item(c, here, id, name)?,
        Go::Lines {
            id,
            name,
            from,
            upto,
        } => recording::more_lines(c, here, id, name, *from, *upto)?,
        Go::Find { id, name, words } => recording::find(c, id, name, words)?,
        Go::Chapters { id, name } => recording::chapters(c, id, name)?,
        Go::Written { id, name } => recording::written(c, clock, here, id, name)?,
        Go::Doc { doc, name, of } => recording::doc(c, clock, *doc, name, of)?,
        Go::People { which, words } => people(c, *which, words, here)?,
        Go::Person { name } => person(c, here, name)?,
        Go::Homes => organise::homes(c, here)?,
        Go::Todos { done } => todos::page(c, here, *done)?,
        Go::InHome { id, .. } => organise::home(c, here, *id)?,
        Go::Folders => match files::places(c) {
            Err(Problem::Unreachable) if !here.offline.is_empty() => offline::page(here),
            r => r?,
        },
        Go::Folder { path, from, .. } => files::folder(c, here, path, *from)?,
        Go::Starred => files::starred(c, here)?,
        Go::Trash => files::trash(c, here)?,
        Go::Collections => organise::collections(c, here)?,
        Go::Collection { id, .. } => organise::collection(c, here, *id)?,
        Go::Tags => organise::tags(c)?,
        Go::Kinds => organise::kinds(c, here)?,
        Go::Day { from, to } => organise::day(c, clock, *from, *to)?,
        Go::Topics { of, words } => organise::topics(c, of, words)?,
        Go::Thing { id, name } => organise::thing(c, here, id, name)?,
        Go::Fields { target } => fields::shown(c, here, target)?,
        Go::Ideas => typing::ideas(c, here)?,
        Go::Writing => typing::writing(c, here)?,
        Go::Clips { words } => typing::clips(c, here, words)?,
        Go::Papers { person, section } => papers::page(c, here, person, section)?,
        Go::Paper { id } => papers::part(c, here, id)?,
        Go::PaperSetup => papers::setup(c, here)?,
        Go::Family => papers::family(c, here)?,
        Go::Birthdays => days::page(c, here)?,
        Go::CatchUp => organise::catch_up(c)?,
        Go::CatchUpWith { name } => organise::catch_up_with(c, clock, name, may_change(here))?,
        Go::Files { with, page } => organise::files(c, clock, with, *page)?,
        Go::Capture => {
            let mut b = capture_tiles(here);
            b.extend(coming_in(c)?);
            b
        }
        Go::Games => return games::hub(c, here),
        Go::Game { id, began } => return games::game(c, here, id, *began),
        Go::Review => return review::page(c, here, ""),
        Go::ReviewOf { part } => return review::page(c, here, part),
        Go::Waiting => {
            let w = review::waiting(c, clock)?;
            let link = (w > 0).then(|| Block::Link {
                label: format!("{} to review", count(w, "thing")),
                act: Act::Open(Go::Review),
            });
            return Ok(Page {
                waiting: Some(w),
                ..Page::new("", link.into_iter().collect())
            });
        }
        Go::Alerts => alerts(c, clock, may_change(here))?,
        Go::Suggest { words } => suggest(c, words)?,
        Go::Home
        | Go::More
        | Go::Place { .. }
        | Go::Dictionary
        | Go::Copy
        | Go::SetUp
        | Go::Offline => at_once(go, here).blocks,
    };
    Ok(Page::new(title(go), blocks))
}

/// Tell Fusion a change.
pub fn tell(c: &Client<'_>, t: &Tell) -> Result<(), Problem> {
    tell_once(c, t, "", true)
}

/// Tell Fusion a change under an id ("": none), so that it counts once however often it's told. `wait`: for what takes
/// its time to be over.
pub(crate) fn tell_once(c: &Client<'_>, t: &Tell, id: &str, wait: bool) -> Result<(), Problem> {
    let once = |path: &str| match id {
        "" => path.to_string(),
        id => format!(
            "{path}{}_once={}",
            if path.contains('?') { '&' } else { '?' },
            encode(id)
        ),
    };
    let (path, body) = match t {
        Tell::Approve { id, yes } => (
            format!("approve?id={id}"),
            json!({"approve": yes, "by": "you"}),
        ),
        Tell::All(all) => {
            return all.iter().enumerate().try_for_each(|(i, t)| match id {
                "" => tell_once(c, t, "", wait),
                id => tell_once(c, t, &format!("{id}-{i}"), wait),
            });
        }
        Tell::Call { method, path, body } => {
            let method = ["POST", "PATCH", "PUT", "DELETE"]
                .into_iter()
                .find(|m| m == method)
                .ok_or_else(|| Problem::Said("This change isn't one Fusion knows.".into()))?;
            let v = c.json(method, &once(path), (!body.is_null()).then_some(body))?;
            // (of several things, none could be done: why, in Fusion's words)
            if let (Some([]), Some(left)) = (
                v["done"].as_array().map(Vec::as_slice),
                list(&v, "left").first(),
            ) {
                return Err(Problem::Said(s(left, "why").into()));
            }
            // (what takes its time, such as writing a summary, goes on in Fusion; its end is waited for here)
            return match v["job"].as_str() {
                Some(job) if wait => finished(c, job),
                _ => Ok(()),
            };
        }
    };
    c.json("POST", &once(&path), Some(&body)).map(|_| ())
}

/// How long a job is waited for: after that it goes on by itself, and its result is there when the screen is opened
/// again.
const WAITED: u32 = 600;

fn finished(c: &Client<'_>, job: &str) -> Result<(), Problem> {
    for i in 0..WAITED {
        let j = c.json("GET", &format!("job?id={}", encode(job)), None)?;
        match s(&j, "status") {
            "done" => return Ok(()),
            "error" | "failed" | "cancelled" | "canceled" => {
                return Err(Problem::Said(match s(&j, "error") {
                    "" => "It was stopped before it was done.".into(),
                    why => why.into(),
                }));
            }
            _ => {}
        }
        if i + 1 < WAITED {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
    Ok(())
}

fn results(
    c: &Client<'_>,
    here: &Here<'_>,
    go: &Go,
    (words, tab, page): (&str, &str, usize),
) -> Result<Vec<Block>, Problem> {
    let clock = &here.clock;
    let (v, tools) = narrow::ask(
        c,
        format!(
            "search?q={}&tab={}&page={page}&per={PER}&{}",
            encode(words),
            encode(tab),
            go.with()
        ),
        page == 1,
    )?;
    let mut b = Vec::new();
    if page == 1 {
        b.push(Block::Field {
            words: words.into(),
            hint: "Search or ask anything".into(),
            of: Field::Search,
        });
        b.push(Block::Tabs(
            list(&v, "tabs")
                .iter()
                .map(|t| {
                    let id = s(t, "id");
                    chip(
                        s(t, "label"),
                        t["count"].as_u64().filter(|n| *n > 0 && id != "all"),
                        id == tab,
                        Act::Swap(Go::Results {
                            words: words.into(),
                            tab: id.into(),
                            page: 1,
                            with: go.with().into(),
                        }),
                    )
                })
                .collect(),
        ));
        b.push(Block::Try(narrow::chips(&tools, go, may_change(here))));
        if !s(&v, "warning").is_empty() {
            b.push(Block::Note(s(&v, "warning").into()));
        }
        if tab == "all" && go.with().is_empty() {
            b.push(Block::Later {
                go: Go::Answer {
                    words: words.into(),
                    asked: false,
                },
                meanwhile: String::new(),
            });
        }
    }
    let found = list(&v, "results");
    if page == 1 {
        let who: Vec<(String, Act)> = list(&v, "people")
            .iter()
            .map(|p| {
                let name = s(p, "name").to_string();
                (name.clone(), Act::Open(Go::Person { name }))
            })
            .collect();
        if !who.is_empty() {
            b.push(head("People", ""));
            b.push(Block::Faces(who));
        } else if found.is_empty() {
            b.push(Block::Note(
                "Nothing found. Try other words, or fewer of them.".into(),
            ));
        }
    }
    let (pictures, rest): (Vec<&Value>, Vec<&Value>) =
        found.iter().partition(|r| s(r, "type") == "picture");
    if tab == "pictures" {
        b.push(Block::Pictures(shown(&pictures)));
    } else {
        b.extend(
            rest.iter()
                .map(|r| Block::Row(file_row(r, clock, true)))
                .collect::<Vec<_>>(),
        );
        if !pictures.is_empty() {
            b.push(head("Pictures", ""));
            b.push(Block::Pictures(shown(&pictures)));
        }
    }
    if v["more"].as_bool().unwrap_or(false) {
        b.push(Block::More(Go::Results {
            words: words.into(),
            tab: tab.into(),
            page: page + 1,
            with: go.with().into(),
        }));
    }
    Ok(b)
}

/// The computer is away: what this device kept that has these words.
fn apart(c: &Client<'_>, words: &str) -> Option<Vec<Block>> {
    let found = crate::apart::find(c.kept()?, words, PER);
    if found.is_empty() {
        return None;
    }
    let mut b = vec![
        Block::Field {
            words: words.into(),
            hint: "Search or ask anything".into(),
            of: Field::Search,
        },
        Block::Note("Only from what you opened on this device before.".into()),
        Block::Later {
            go: Go::Answer {
                words: words.into(),
                asked: false,
            },
            meanwhile: String::new(),
        },
    ];
    b.extend(found.into_iter().map(|p| {
        Block::Row(Row {
            title: p.title.clone(),
            text: vec![Span::plain(p.text)],
            act: Some(Act::Open(Go::Item {
                id: p.id,
                name: p.title,
            })),
            ..Row::default()
        })
    }));
    Some(b)
}

/// The same, answered by the device's own AI.
fn apart_answer(c: &Client<'_>, words: &str) -> Option<Vec<Block>> {
    let found = crate::apart::find(c.kept()?, words, 8);
    let text = crate::apart::answer(words, &found)?;
    Some(vec![
        Block::Card {
            title: String::new(),
            link: None,
            text: vec![Span::plain(text)],
            pictures: Vec::new(),
            buttons: Vec::new(),
            note: "Written by the AI in this device, from what you opened here before. Check what matters.".into(),
        },
        head("Results", ""),
    ])
}

/// Pictures side by side, each opening its page.
pub(crate) fn shown(all: &[&Value]) -> Vec<Picture> {
    all.iter()
        .filter_map(|r| {
            let name = s(r, "title").to_string();
            Some(Picture {
                path: picture_call(r["image"].as_str()?)?,
                label: name.clone(),
                detail: String::new(),
                act: Some(Act::Open(Go::Item {
                    id: s(r, "ref").into(),
                    name,
                })),
                button: None,
            })
        })
        .collect()
}

/// An answer's text with its `[2]` as numbers that stand out.
fn sourced(text: &str) -> Vec<Span> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('[') {
        let (before, after) = rest.split_at(at);
        plain.push_str(before);
        let number = after[1..]
            .split_once(']')
            .and_then(|(n, _)| n.trim().parse::<usize>().ok())
            .filter(|n| *n > 0);
        if let Some(n) = number {
            out.push(Span::plain(std::mem::take(&mut plain)));
            out.push(Span {
                text: n.to_string(),
                source: n,
                ..Span::default()
            });
            rest = after.split_once(']').map_or("", |x| x.1);
        } else {
            plain.push('[');
            rest = &after[1..];
        }
    }
    plain.push_str(rest);
    out.push(Span::plain(plain));
    out.retain(|p| !p.text.is_empty());
    out
}

fn answer(c: &Client<'_>, words: &str, asked: bool) -> Result<Vec<Block>, Problem> {
    let v = c.json(
        "GET",
        &format!(
            "answer?q={}{}",
            encode(words),
            if asked { "&ask=1" } else { "" }
        ),
        None,
    )?;
    let text = s(&v, "answer");
    if text.is_empty() {
        // why there's none matters only when one was asked for
        let why = s(&v, "message");
        return Ok(if asked || s(&v, "status") == "downloading" {
            vec![Block::Note(if why.is_empty() {
                "Your files don't answer this.".into()
            } else {
                why.into()
            })]
        } else {
            Vec::new()
        });
    }
    let mut b = vec![Block::Card {
        title: String::new(),
        link: None,
        text: sourced(text),
        pictures: Vec::new(),
        buttons: vec![button("Ask something else", false, Act::AskAgain)],
        note: match s(&v, "warning") {
            "" => "Written by AI from your files. Check what matters.".into(),
            m => m.to_string(),
        },
    }];
    let sources = list(&v, "sources");
    if !sources.is_empty() {
        b.push(head("From these", ""));
        b.extend(sources.iter().enumerate().map(|(i, r)| {
            let name = s(r, "title").to_string();
            Block::Row(Row {
                title: format!("{}. {name}", i + 1),
                detail: join([
                    kind_name(s(r, "type")).to_string(),
                    r["t0"].as_f64().map(length).unwrap_or_default(),
                    r["page"]
                        .as_u64()
                        .map(|p| format!("page {p}"))
                        .unwrap_or_default(),
                ]),
                act: Some(Act::Open(Go::Item {
                    id: s(r, "ref").into(),
                    name,
                })),
                ..Row::default()
            })
        }));
    }
    b.push(head("Results", ""));
    Ok(b)
}

/// While a search is typed: how it may go on. Before that, the latest ones, to ask again.
fn suggest(c: &Client<'_>, words: &str) -> Result<Vec<Block>, Problem> {
    let v = c.json(
        "GET",
        &format!("complete?q={}&limit=6", encode(words)),
        None,
    )?;
    let all = list(&v, "suggestions");
    if words.is_empty() {
        let latest: Vec<Chip> = all
            .iter()
            .take(4)
            .map(|x| chip(s(x, "text"), None, false, Act::Open(Go::results(s(x, "q")))))
            .collect();
        return Ok(if latest.is_empty() {
            Vec::new()
        } else {
            vec![Block::Try(latest)]
        });
    }
    Ok(all
        .iter()
        // (an operator still to be finished is for a keyboard with a cursor, not for a tap)
        .filter(|x| s(x, "kind") != "operator")
        .map(|x| {
            let (kind, text) = (s(x, "kind"), s(x, "text"));
            let act = if kind == "person" {
                Go::Person { name: text.into() }
            } else {
                Go::results(s(x, "q").trim())
            };
            Block::Row(Row {
                lead: Lead::Icon(match kind {
                    "person" => "person",
                    "recent" => "clock",
                    "collection" => "folder",
                    _ => "magnifyingglass",
                }),
                title: text.into(),
                detail: match kind {
                    "person" => "Person",
                    "collection" => "Collection",
                    _ => "",
                }
                .into(),
                act: Some(Act::Open(act)),
                ..Row::default()
            })
        })
        .collect())
}

/// The library's sections and the tab of the search each is.
const SECTIONS: [(&str, &str); 6] = [
    ("all", "Everything"),
    ("recordings", "Recordings"),
    ("videos", "Videos"),
    ("pictures", "Pictures"),
    ("documents", "Documents"),
    ("email", "Email"),
];

fn library(
    c: &Client<'_>,
    here: &Here<'_>,
    go: &Go,
    (tab, page, day): (&str, usize, &str),
) -> Result<Vec<Block>, Problem> {
    let clock = &here.clock;
    // (the library is the search with no words, newest first)
    let sort = match narrow::value(go.with(), "sort") {
        Some(_) => "",
        None => "&sort=newest",
    };
    let (v, tools) = narrow::ask(
        c,
        format!(
            "search?q={sort}&tab={}&page={page}&per={PER}&{}",
            encode(tab),
            go.with()
        ),
        page == 1,
    )?;
    let mut b = Vec::new();
    if page == 1 {
        b.push(Block::Field {
            words: String::new(),
            hint: "Search your library".into(),
            of: Field::Search,
        });
        let of = |id: &str| {
            list(&v, "tabs")
                .iter()
                .find(|t| s(t, "id") == id)
                .and_then(|t| t["count"].as_u64())
        };
        b.push(Block::Sections(
            SECTIONS
                .iter()
                .map(|(id, label)| {
                    let to = Go::Library {
                        tab: (*id).into(),
                        page: 1,
                        day: String::new(),
                        with: go.with().into(),
                    };
                    chip(label, of(id), *id == tab, Act::Swap(to))
                })
                .collect(),
        ));
        let (mut tools, ways) = (
            narrow::chips(&tools, go, may_change(here)),
            organise::ways(),
        );
        if go.with().is_empty() {
            tools.extend(ways);
        }
        b.push(Block::Try(tools));
    }
    let found = list(&v, "results");
    if found.is_empty() && page == 1 {
        b.push(Block::Note(
            if go.with().is_empty() {
                "Nothing here yet. Add something under Capture."
            } else {
                "Nothing like that here. Try another filter."
            }
            .into(),
        ));
    }
    let mut day = day.to_string();
    let mut strip: Vec<&Value> = Vec::new();
    let flush = |strip: &mut Vec<&Value>, b: &mut Vec<Block>| {
        if !strip.is_empty() {
            b.push(Block::Pictures(shown(strip)));
            strip.clear();
        }
    };
    for r in found {
        let at = if narrow::value(go.with(), "sort").as_deref() == Some("added") {
            r["added"].as_f64()
        } else {
            made(r)
        }
        .unwrap_or(0.0);
        let d = clock.day(at);
        if d != day {
            flush(&mut strip, &mut b);
            b.push(head(&d, clock.weekday(at)));
            day = d;
        }
        // a day's pictures stand side by side, not one under another
        if s(r, "type") == "picture" && r["image"].as_str().and_then(picture_call).is_some() {
            strip.push(r);
        } else {
            flush(&mut strip, &mut b);
            b.push(Block::Row(file_row(r, clock, false)));
        }
    }
    flush(&mut strip, &mut b);
    if v["more"].as_bool().unwrap_or(false) {
        b.push(Block::More(Go::Library {
            tab: tab.into(),
            page: page + 1,
            day,
            with: go.with().into(),
        }));
    }
    Ok(b)
}

/// A label and what it says, for a file's details.
fn fact(label: &str, value: String) -> Option<Block> {
    (!value.is_empty()).then(|| {
        Block::Row(Row {
            title: label.into(),
            detail: value,
            ..Row::default()
        })
    })
}

pub(crate) fn size(bytes: u64) -> String {
    match bytes {
        0 => String::new(),
        1..=999_999 => format!("{} KB", bytes.div_ceil(1000)),
        1_000_000..=999_999_999 => format!("{:.1} MB", bytes as f64 / 1e6),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

fn item(c: &Client<'_>, here: &Here<'_>, id: &str, name: &str) -> Result<Vec<Block>, Problem> {
    let clock = &here.clock;
    let v = c.json("GET", &format!("item?id={}", encode(id)), None)?;
    let kind = s(&v, "kind");
    let when = v["dated"]
        .as_f64()
        .map(|a| clock.moment(a))
        .unwrap_or_default();
    let mut b = Vec::new();
    let media = v["media_id"].as_i64();
    if let Some(m) = media {
        b.push(Block::Row(Row {
            lead: Lead::Play,
            title: "Play".into(),
            detail: join([
                v["duration"].as_f64().map(length).unwrap_or_default(),
                when,
                language(s(&v, "language")),
            ]),
            act: Some(Act::Play {
                id: format!("m{m}"),
                name: name.into(),
                at: 0.0,
            }),
            ..Row::default()
        }));
        b.push(recording::actions(here, m, name, s(&v, "description")));
    } else {
        // (its name says what kind of file it is, for what opens it)
        let file = match s(&v, "name") {
            "" => name,
            n => n,
        };
        if kind == "image" {
            let small = format!("file?id={}&small=1", encode(id));
            b.push(Block::Pictures(vec![Picture {
                act: Some(Act::File {
                    id: id.into(),
                    name: file.into(),
                }),
                path: small,
                label: s(&v, "description").into(),
                detail: String::new(),
                button: None,
            }]));
        }
        let detail = join([
            kind_name(kind).to_string(),
            v["pages"]
                .as_u64()
                .map(|p| count(p, "page"))
                .unwrap_or_default(),
            when,
            language(s(&v, "language")),
        ]);
        if v["path"].is_string() && kind != "image" {
            b.push(Block::Row(Row {
                lead: Lead::Icon(icon(kind)),
                title: "Open the file".into(),
                detail,
                act: Some(Act::File {
                    id: id.into(),
                    name: file.into(),
                }),
                ..Row::default()
            }));
        } else {
            b.push(Block::Note(detail));
        }
    }
    // (its name with its ending says what opens it)
    let file = match s(&v, "name") {
        "" => name,
        n => n,
    };
    if v["path"].is_string() {
        let (label, act) = offline::switch(here, format!("file?id={}", encode(id)), file);
        b.push(Block::Try(vec![chip(label, None, false, act)]));
    }
    b.extend(organise::filed(c, here, id, &v));
    if media.is_some() {
        b.push(fields::later(id.into()));
    } else if matches!(kind, "document" | "image") {
        b.push(Block::Later {
            go: Go::Paper { id: id.into() },
            meanwhile: String::new(),
        });
    }
    if !s(&v, "description").is_empty() {
        b.push(text_card("About", s(&v, "description")));
    }
    if matches!(kind, "video" | "audio") && v["has_video"].as_bool().unwrap_or(kind == "video") {
        let f = c.json("GET", &format!("frames?id={}&limit=30", encode(id)), None);
        let mut shown = Vec::new();
        let frames: Vec<Picture> = f
            .iter()
            .flat_map(|f| list(f, "frames"))
            .filter_map(|f| {
                let t = f["t0"].as_f64().unwrap_or(0.0);
                // (two workflows may each have kept a picture of one moment)
                if shown.contains(&length(t)) {
                    return None;
                }
                shown.push(length(t));
                Some(Picture {
                    path: picture_call(s(f, "url")).or_else(|| {
                        f["id"]
                            .as_i64()
                            .map(|d| format!("picture?id={}&did={d}&small=1", encode(id)))
                    })?,
                    label: length(t),
                    detail: String::new(),
                    act: Some(Act::Play {
                        id: id.into(),
                        name: name.into(),
                        at: t,
                    }),
                    button: None,
                })
            })
            .collect();
        if !frames.is_empty() {
            b.push(head("Scenes", ""));
            b.push(Block::Pictures(frames));
        }
    }
    match media {
        Some(m) => b.extend(recording::page(c, here, m, name)?),
        None => b.extend(read_text(c, id)?),
    }
    let facts: Vec<Block> = [
        fact("Name", s(&v, "name").to_string()),
        fact("Size", size(n(&v, "size"))),
        fact("From", s(&v, "author").to_string()),
        fact("Address", s(&v, "url").to_string()),
        fact("Where it is", s(&v, "path").to_string()),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !facts.is_empty() {
        b.push(head("Details", ""));
        b.extend(facts);
    }
    b.push(Block::Link {
        label: "Open in Fusion".into(),
        act: Act::Web(match media {
            Some(m) => format!("/file/{m}"),
            None => format!("/resource/{id}"),
        }),
    });
    Ok(b)
}

fn read_text(c: &Client<'_>, id: &str) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", &format!("text?id={}&limit=60", encode(id)), None)?;
    let blocks = list(&v, "blocks");
    let mut b = Vec::new();
    if !blocks.is_empty() {
        b.push(head("What it says", ""));
    }
    for x in blocks {
        let page = x["page"].as_u64().map(|p| format!("Page {p}"));
        b.push(Block::Row(Row {
            detail: page.unwrap_or_default(),
            text: vec![Span::plain(s(x, "text"))],
            ..Row::default()
        }));
    }
    if n(&v, "total") > blocks.len() as u64 {
        b.push(Block::Note(
            "This is the start of it. Open it in Fusion for the rest.".into(),
        ));
    }
    Ok(b)
}

/// A group of faces nobody has named yet.
pub(crate) struct Unknown {
    pub group: i64,
    pub picture: Option<String>,
    pub pictures: u64,
    /// Who it looks like, and how sure that is, in percent.
    pub like: Option<(String, u64)>,
}

impl Unknown {
    /// These faces are this person's.
    pub fn is(&self, name: &str) -> Tell {
        Tell::call(
            "POST",
            "name".into(),
            json!({"group": self.group, "name": name}),
        )
    }
}

pub(crate) const LOOK_ONLY: &str = "This device can look but not change anything. On your computer, turn on Add and change for it in Settings › iPhone and iPad.";

/// How many unnamed groups are looked at closely: each is a question to Fusion.
const LOOKED_AT: usize = 8;

pub(crate) fn unknown(c: &Client<'_>, faces: &Value, closely: bool) -> Vec<Unknown> {
    let groups = list(faces, "groups");
    let asked: Vec<String> = groups
        .iter()
        .take(if closely { LOOKED_AT } else { 0 })
        .map(|g| format!("looks?group={}&limit=12", n(g, "group")))
        .collect();
    let found = c.each(&asked);
    groups
        .iter()
        .enumerate()
        .filter_map(|(i, g)| {
            let like = found.get(i).and_then(|v| v.as_ref().ok()).and_then(|v| {
                list(v, "suggestions").iter().find_map(|x| {
                    let who = x["person"].as_str()?.to_string();
                    let sure = x["similarity"].as_f64().unwrap_or(0.0) * 100.0;
                    Some((who, sure.round() as u64))
                })
            });
            Some(Unknown {
                group: g["group"].as_i64()?,
                picture: g["cover"]["image"].as_str().and_then(picture_call),
                pictures: n(g, "pictures"),
                like,
            })
        })
        .collect()
}

pub(crate) fn may_change(here: &Here<'_>) -> bool {
    here.account.is_some_and(|a| a.change)
}

/// Someone known by voice, face or both.
struct Known {
    name: String,
    face: Option<String>,
    minutes: f64,
    recordings: u64,
    pictures: u64,
    /// Fusion's own name for a voice nobody named.
    auto: bool,
}

fn people(c: &Client<'_>, which: Who, words: &str, here: &Here<'_>) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", "voices", None)?;
    let f = c.json("GET", "faces", None)?;
    let mut all: Vec<Known> = list(&v, "voices")
        .iter()
        .map(|p| Known {
            name: s(p, "name").into(),
            face: None,
            minutes: p["minutes"].as_f64().unwrap_or(0.0),
            recordings: n(p, "files"),
            pictures: 0,
            auto: n(p, "auto") == 1,
        })
        .collect();
    for p in list(&f, "people") {
        let name = s(p, "name");
        let face = p["cover"]["image"].as_str().and_then(picture_call);
        let pictures = n(p, "pictures");
        match all.iter_mut().find(|k| k.name == name) {
            Some(k) => (k.face, k.pictures) = (face, pictures),
            None => all.push(Known {
                name: name.into(),
                face,
                minutes: 0.0,
                recordings: 0,
                pictures,
                auto: false,
            }),
        }
    }
    let to_name = unknown(c, &f, words.is_empty() && which != Who::Voices);
    let unnamed = all.iter().filter(|k| k.auto).count();
    let of = |w: Who| match w {
        Who::Everyone => all.iter().filter(|k| !k.auto).count(),
        Who::ToName => to_name.len() + unnamed,
        Who::Voices => all.iter().filter(|k| !k.auto && k.recordings > 0).count(),
        Who::Faces => all.iter().filter(|k| k.pictures > 0).count(),
    } as u64;
    let mut b = vec![
        Block::Field {
            words: words.into(),
            hint: "Find a person".into(),
            of: Field::People,
        },
        Block::Sections(
            [
                (Who::Everyone, "Everyone"),
                (Who::ToName, "To name"),
                (Who::Voices, "Voices"),
                (Who::Faces, "Faces"),
            ]
            .map(|(w, label)| {
                chip(
                    label,
                    Some(of(w)),
                    w == which,
                    Act::Swap(Go::people(w, words)),
                )
            })
            .into(),
        ),
    ];
    if words.is_empty() && which == Who::Everyone {
        b.push(Block::Try(vec![
            chip("Catch up", None, false, Act::Open(Go::CatchUp)),
            chip(
                "Possible doubles",
                None,
                false,
                Act::Open(Go::ReviewOf {
                    part: "doubles".into(),
                }),
            ),
            chip("Groups", None, false, Act::Web("/graph?tab=groups".into())),
        ]));
    }
    if words.is_empty() && matches!(which, Who::Everyone | Who::ToName) && !to_name.is_empty() {
        let few = if which == Who::ToName { usize::MAX } else { 6 };
        b.push(Block::Card {
            title: "Who are these?".into(),
            link: (which == Who::Everyone).then(|| {
                (
                    format!("All {}", to_name.len()),
                    Act::Swap(Go::people(Who::ToName, "")),
                )
            }),
            text: Vec::new(),
            pictures: to_name
                .iter()
                .take(few)
                .filter_map(|u| {
                    Some(Picture {
                        path: u.picture.clone()?,
                        label: format!("In {}", count(u.pictures, "picture")),
                        detail: match &u.like {
                            Some((who, sure)) => format!("Looks like {who}, {sure}%"),
                            None => "No match yet".into(),
                        },
                        act: None,
                        button: may_change(here).then(|| match &u.like {
                            Some((who, _)) => {
                                button(&format!("Yes, {who}"), true, Act::Tell(u.is(who)))
                            }
                            None => {
                                button("Type a name", false, review::who_is_it(u.is(""), "name"))
                            }
                        }),
                    })
                })
                .collect(),
            buttons: Vec::new(),
            note: String::new(),
        });
    }
    let typed = words.to_lowercase();
    let mut shown: Vec<&Known> = all
        .iter()
        .filter(|k| match which {
            Who::Everyone => !k.auto,
            Who::ToName => k.auto,
            Who::Voices => !k.auto && k.recordings > 0,
            Who::Faces => k.pictures > 0,
        })
        .filter(|k| k.name.to_lowercase().contains(&typed))
        .collect();
    shown.sort_by(|a, b| {
        b.minutes
            .total_cmp(&a.minutes)
            .then(b.pictures.cmp(&a.pictures))
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    if shown.is_empty() {
        if to_name.is_empty() || !words.is_empty() {
            b.push(Block::Note(if words.is_empty() {
                "Nobody here yet. Fusion lists people once it hears or sees them.".into()
            } else {
                "Nobody by that name.".to_string()
            }));
        }
        return Ok(b);
    }
    b.push(head(
        match which {
            Who::ToName => "Voices without a name",
            Who::Voices => "Voices",
            Who::Faces => "Faces",
            Who::Everyone => "Everyone",
        },
        "Most heard first",
    ));
    b.extend(shown.into_iter().map(|k| {
        Block::Row(Row {
            lead: match &k.face {
                Some(p) => Lead::Face(p.clone()),
                None => Lead::Letter(first_letter(&k.name)),
            },
            title: k.name.clone(),
            detail: join([
                if k.recordings > 0 { "Voice" } else { "" }.to_string(),
                match (k.pictures, k.recordings) {
                    (0, _) => String::new(),
                    (p, 0) => format!("Face in {}", count(p, "picture")),
                    (p, _) => format!("face in {}", count(p, "picture")),
                },
                if k.recordings > 0 {
                    format!(
                        "{} in {}",
                        talk(k.minutes * 60.0),
                        count(k.recordings, "recording")
                    )
                } else {
                    String::new()
                },
            ]),
            act: Some(Act::Open(Go::Person {
                name: k.name.clone(),
            })),
            ..Row::default()
        })
    }));
    Ok(b)
}

pub(crate) fn first_letter(name: &str) -> String {
    name.chars()
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default()
}

fn person(c: &Client<'_>, here: &Here<'_>, name: &str) -> Result<Vec<Block>, Problem> {
    let (clock, change) = (&here.clock, may_change(here));
    let at = encode(name);
    // (somebody known by face alone has no voice's page: the rest of theirs still shows)
    let got = c.each(&[
        format!("person?name={at}"),
        format!("words?voice={at}&limit=12"),
        format!("merges?name={at}"),
        format!("catchupwith?name={at}"),
        format!("papers?person={at}"),
        format!("family?person={at}"),
        format!("dates?person={at}"),
    ]);
    let mut got = got.into_iter();
    let v = match got.next().unwrap_or(Err(Problem::Unreachable)) {
        Err(Problem::Said(_)) => Value::Null,
        v => v?,
    };
    let [words, merges, open, papers, family, dates] =
        std::array::from_fn(|_| got.next().and_then(Result::ok).unwrap_or_default());
    let id = v["voice"]["id"].as_i64();
    let home = id
        .and_then(|i| c.json("GET", &format!("homeof?target=v{i}"), None).ok())
        .unwrap_or_default();
    let st = &v["stats"];
    let mut b = Vec::new();
    let heard = n(st, "recordings");
    b.push(Block::Note(if heard == 0 {
        "Not heard in a recording yet.".into()
    } else {
        join([
            format!(
                "Talks for {} in {}",
                talk(st["seconds"].as_f64().unwrap_or(0.0)),
                count(heard, "recording")
            ),
            st["last"]
                .as_f64()
                .map(|a| format!("last on {}", clock.day(a)))
                .unwrap_or_default(),
        ])
    }));
    b.extend(organise::person_top(&home, id, name, change));
    b.extend(id.map(|i| fields::later(format!("v{i}"))));
    let waiting = (list(&open, "mine").len() + list(&open, "news").len()) as u64;
    b.push(entry(
        "hand.wave",
        "Catch up",
        &match waiting {
            0 => "What you said you'd do, and what to ask about".into(),
            k => format!("{} open", count(k, "thing")),
        },
        Act::Open(Go::CatchUpWith { name: name.into() }),
    ));
    b.extend(days::of_person(name, &dates, change));
    b.extend(papers::of_person(name, &papers, &family, here));
    if change {
        b.extend(review::is_theirs(c, name));
    }
    let together: Vec<(String, Act)> = list(&v, "together")
        .iter()
        .filter(|p| n(p, "auto") == 0)
        .take(8)
        .map(|p| {
            let name = s(p, "name").to_string();
            (name.clone(), Act::Open(Go::Person { name }))
        })
        .collect();
    if !together.is_empty() {
        b.push(head("Often with", ""));
        b.push(Block::Faces(together));
    }
    let f = c.json(
        "GET",
        &format!("search?q=&person={}&sort=newest&per=50", encode(name)),
        None,
    )?;
    let (pictures, files): (Vec<&Value>, Vec<&Value>) = list(&f, "results")
        .iter()
        .partition(|r| s(r, "type") == "picture");
    if !pictures.is_empty() {
        b.push(Block::Head {
            title: "Pictures".into(),
            detail: String::new(),
            link: Some((
                "All by day".into(),
                Act::Open(photos::go(&format!("person={}", encode(name)))),
            )),
        });
        b.push(Block::Pictures(shown(&pictures)));
    }
    b.extend(organise::says(&words));
    b.extend(organise::merged(&merges, change));
    if !files.is_empty() {
        b.push(head("In these", &count(n(&f, "total"), "file")));
        b.extend(
            files
                .into_iter()
                .map(|r| Block::Row(file_row(r, clock, true))),
        );
    }
    b.push(Block::Link {
        label: "Their profile, words and mood in Fusion".into(),
        act: Act::Web(format!("/people/{at}")),
    });
    Ok(b)
}

fn capture_tiles(here: &Here<'_>) -> Vec<Block> {
    let tile = |icon, title: &str, detail: &str, main, act| Tile {
        icon,
        title: title.into(),
        detail: detail.into(),
        main,
        act,
    };
    let mut b = Vec::new();
    if here.account.is_some() && !may_change(here) {
        b.push(Block::Note(LOOK_ONLY.into()));
    } else {
        b.push(Block::Tiles(vec![
            tile("mic", "Record", "Talk or a meeting", true, Act::Record),
            tile("video", "Film", "With either camera", false, Act::Film),
            tile(
                "rectangle.dashed.badge.record",
                "Record screen",
                "With its sound",
                false,
                Act::Screen,
            ),
            tile("camera", "Camera", "A photo", false, Act::Camera),
            tile(
                "doc.viewfinder",
                "Scan paper",
                "Pages into one PDF",
                false,
                Act::Scan,
            ),
            tile(
                "photo.on.rectangle",
                "Photos",
                "Pictures and videos",
                false,
                Act::Photos,
            ),
            tile("plus", "Add files", "From this device", false, Act::Files),
            tile("link", "Paste a link", "A web page", false, Act::Link),
        ]));
        b.push(Block::Note(
            "This device can send its new photos and videos by itself: More › Set up. From any other app: share it and choose Fusion. In the Files app: put it in Send to Fusion, in Fusion's own folder.".into(),
        ));
    }
    let (now, waits): (Vec<_>, Vec<_>) = here.waiting.iter().partition(|w| w.now);
    if !now.is_empty() {
        b.push(head("Recording now", ""));
        b.extend(now.iter().map(|w| {
            Block::Row(Row {
                lead: Lead::Icon("record.circle"),
                title: w.name.clone(),
                detail: match (w.sent * 100.0) as u32 {
                    0 => format!("{} so far, kept on this device", size(w.size)),
                    n => format!("{} so far, your Fusion has {n}% of it", size(w.size)),
                },
                ..Row::default()
            })
        }));
    }
    if !waits.is_empty() {
        b.push(head(
            "Waiting to be sent",
            "They go when your Fusion answers",
        ));
        b.extend(waits.iter().map(|w| {
            Block::Row(Row {
                lead: Lead::Icon("arrow.up"),
                title: w.shown().into(),
                detail: size(w.size),
                // (one that was sent in part goes on from there)
                done: (w.sent > 0.0).then_some(w.sent),
                buttons: vec![button("Remove", false, Act::Forget(w.id.clone()))],
                ..Row::default()
            })
        }));
    }
    b
}

/// The last part of a path, from any system.
fn base(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
}

/// What Fusion is working on, and where things come from by themselves.
fn coming_in(c: &Client<'_>) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", "watching", None)?;
    let mut b = Vec::new();
    let now = list(&v["status"], "current");
    if !now.is_empty() {
        b.push(head("Working on now", ""));
        b.extend(now.iter().map(|f| {
            Block::Row(Row {
                title: base(s(f, "file")).into(),
                detail: s(f, "stage").into(),
                done: f["percent"].as_f64().map(|p| (p / 100.0).clamp(0.0, 1.0)),
                ..Row::default()
            })
        }));
    }
    let just: Vec<&Value> = list(&v, "recent").iter().take(5).collect();
    if !just.is_empty() {
        b.push(head("Just in", ""));
        b.extend(just.iter().map(|f| {
            Block::Row(Row {
                lead: Lead::Icon("waveform"),
                title: base(s(f, "file")).into(),
                detail: match s(f, "outcome") {
                    "" => s(f, "kind").to_string(),
                    o => o.to_string(),
                },
                act: f["media_id"].as_i64().map(|m| {
                    Act::Open(Go::Item {
                        id: format!("m{m}"),
                        name: base(s(f, "file")).into(),
                    })
                }),
                ..Row::default()
            })
        }));
    }
    let folders = list(&v, "folders");
    b.push(head("Comes in by itself", ""));
    if folders.is_empty() {
        b.push(Block::Note(
            "No folder is watched yet. Add one on your computer, under Capture.".into(),
        ));
    }
    let active = v["active"].as_bool().unwrap_or(false);
    b.extend(folders.iter().map(|f| {
        let on = active && (n(f, "enabled") == 1 || f["enabled"].as_bool() == Some(true));
        let there = f["seen"].as_i64().is_none_or(|n| n >= 0);
        let taken = n(&f["progress"], "done");
        Block::Row(Row {
            lead: Lead::Icon("folder"),
            title: base(s(f, "path")).into(),
            detail: join([
                "Watched folder".to_string(),
                if there {
                    format!("{taken} taken in")
                } else {
                    "can't be reached now".into()
                },
            ]),
            state: Some(State {
                label: match (on, there) {
                    (true, true) => "On",
                    (true, false) => "Waiting",
                    (false, _) => "Off",
                }
                .into(),
                good: on && there,
            }),
            ..Row::default()
        })
    }));
    Ok(b)
}

fn alerts(c: &Client<'_>, clock: &Clock, change: bool) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", "alerts?limit=50", None)?;
    let items = list(&v, "items");
    if items.is_empty() {
        return Ok(vec![Block::Note("No alerts.".into())]);
    }
    // (seen now; what's new is still marked this once)
    if change && n(&v, "unread") > 0 {
        let _ = c.json("POST", "seen", Some(&json!({})));
    }
    Ok(items
        .iter()
        .map(|a| {
            let link = s(a, "link");
            let new = !a["read"].as_bool().unwrap_or(true);
            Block::Row(Row {
                lead: Lead::Icon("bell"),
                title: s(a, "title").into(),
                detail: a["updated"]
                    .as_f64()
                    .map(|t| clock.moment(t))
                    .unwrap_or_default(),
                text: match s(a, "body") {
                    "" => Vec::new(),
                    t => vec![Span::plain(t)],
                },
                state: new.then(|| State {
                    label: "New".into(),
                    good: true,
                }),
                act: link
                    .starts_with('/')
                    .then(|| organise::follow(link, s(a, "title"))),
                ..Row::default()
            })
        })
        .collect())
}

fn more(here: &Here<'_>) -> Page {
    let mut b = vec![
        entry(
            "checklist",
            "To review",
            "Names, faces and approvals that wait for you",
            Act::Open(Go::Review),
        ),
        entry(
            "checkmark.circle",
            "To-dos",
            "What there is to do, in your projects and areas",
            Act::Open(Go::Todos { done: false }),
        ),
        entry(
            "bell",
            "Alerts",
            "What Fusion told you lately",
            Act::Open(Go::Alerts),
        ),
        head("On this device", ""),
        entry(
            "character.book.closed",
            "Dictionary",
            "Your words and snippets, for the keyboard",
            Act::Open(Go::Dictionary),
        ),
        entry(
            "doc.on.clipboard",
            "Find text to copy",
            "In your files, your dictionary and what you copied",
            Act::Open(Go::Copy),
        ),
        entry(
            "keyboard",
            "Set up",
            match here.account {
                Some(_) => "Pairing, syncing and the keyboard",
                None => "Pair this device and turn on the keyboard",
            },
            Act::Open(Go::SetUp),
        ),
    ];
    if here.account.is_some() {
        b.extend([
            head("For typing", ""),
            entry(
                "pencil.and.outline",
                "AI writing",
                "What the pencil on the Fusion keyboard does, and your own prompts",
                Act::Open(Go::Writing),
            ),
            entry(
                "sparkles",
                "Suggested words",
                "Names and lines from your archive, to add to the dictionary",
                Act::Open(Go::Ideas),
            ),
            entry(
                "list.clipboard",
                "Clipboard",
                "What you copied on your computer",
                Act::Open(Go::clips("")),
            ),
        ]);
        b.extend(places::all());
    }
    Page::new("More", b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{account, fake, say};

    fn here(account: Option<&Account>) -> Here<'_> {
        Here {
            account,
            clock: Clock {
                now: 1_716_200_000,
                offset: |_| 0,
            },
            waiting: &[],
            offline: &[],
        }
    }

    /// A screen when Fusion answers by the call's name.
    fn page(go: &Go, answers: &Value) -> Page {
        let http = fake(|c| {
            let path = c.url.split_once("/phone/v1/").unwrap().1;
            let name = path.split('?').next().unwrap();
            match &answers[name] {
                Value::Null => say(404, &json!({"error": format!("{name}?")})),
                v => say(200, v),
            }
        });
        let a = account();
        load(go, &Client::new(&http, &a, "t"), &here(Some(&a))).unwrap()
    }

    fn rows(p: &Page) -> Vec<&Row> {
        p.blocks
            .iter()
            .filter_map(|b| match b {
                Block::Row(r) => Some(r),
                _ => None,
            })
            .collect()
    }

    /// How it plays with a Fusion that says this of the video; `cut`: it gives a phone the pieces.
    fn way(film: &Value, cut: bool, id: &str, to: For) -> (Plays, Vec<String>) {
        let asked = std::sync::Mutex::new(Vec::new());
        let http = fake(|c| {
            let call = c.url.split_once("/phone/v1/").unwrap().1.to_string();
            asked.lock().unwrap().push(call.clone());
            match call.split('?').next().unwrap() {
                "film" => say(200, film),
                "waiting" => say(200, &json!({"items": []})),
                "stream" | "pieces" if cut => Ok(crate::client::Answer {
                    status: 200,
                    body: b"#EXTM3U\n".to_vec(),
                }),
                _ => say(404, &json!({"error": "no such call"})),
            }
        });
        let p = plays(&Client::new(&http, &account(), "t"), id, to).unwrap();
        (p, asked.into_inner().unwrap())
    }

    #[test]
    fn a_video_is_shown_once_its_format_is_ready() {
        let at = |ready: bool, id: &str| {
            way(
                &json!({"video": true, "ready": ready}),
                false,
                id,
                For::Watching,
            )
            .0
        };
        let p = at(true, "m4");
        assert!(p.call == "sound?id=4&video=1&hevc=1" && p.film && p.watch && !p.pieces);
        let p = at(false, "m4");
        assert!(p.call == "sound?id=4" && !p.film && !p.watch);
        assert_eq!(at(true, "x9").call, "file?id=x9");
    }

    #[test]
    fn a_heavy_video_or_one_iphones_dont_know_comes_in_pieces() {
        let film = |ready: bool, kbps: f64| json!({"video": true, "ready": ready, "kbps": kbps, "stream": "/media/4/stream/index.m3u8"});
        for (ready, kbps) in [(true, 9000.0), (true, 0.0), (false, 800.0)] {
            let (p, asked) = way(&film(ready, kbps), true, "m4", For::Watching);
            assert!(
                p.pieces && p.film && p.watch && p.call == "stream?id=4",
                "{p:?}"
            );
            // (nothing asked for a copy to be made)
            assert_eq!(
                asked,
                ["film?id=4&hevc=1&stream=1", "stream?id=4&part=index.m3u8"]
            );
        }
        let (p, _) = way(&film(true, 800.0), true, "m4", For::Watching);
        assert!(!p.pieces && p.film, "a light one as it is: {p:?}");
        let (p, _) = way(&film(false, 9000.0), true, "m4", For::Hearing);
        assert!(
            p.call == "sound?id=4" && !p.film && p.watch,
            "heard, and it can be watched: {p:?}"
        );
        let (p, asked) = way(&film(false, 9000.0), true, "m4", For::Whole);
        assert!(
            !p.pieces && asked == ["film?id=4&hevc=1"],
            "{p:?} {asked:?}"
        );
        // a Fusion that makes them for browsers alone: a copy is asked for, as before
        let (p, asked) = way(&film(false, 9000.0), false, "m4", For::Watching);
        assert!(
            !p.pieces && asked.last().unwrap() == "film?id=4&hevc=1",
            "{asked:?}"
        );
        let (p, _) = way(&json!({}), true, "x9", For::Watching);
        assert!(p.pieces && p.call == "pieces?id=x9");
        let (p, _) = way(&json!({}), true, "x9", For::Hearing);
        assert_eq!(p.call, "file?id=x9");
    }

    #[test]
    fn numbers_that_name_a_source_stand_out() {
        let parts = sourced("It's 900 pounds [1][2]. See [the lease] and [x");
        let numbers: Vec<usize> = parts.iter().map(|p| p.source).filter(|n| *n > 0).collect();
        assert_eq!(numbers, [1, 2]);
        let all: String = parts
            .iter()
            .filter(|p| p.source == 0)
            .map(|p| p.text.as_str())
            .collect();
        assert_eq!(all, "It's 900 pounds . See [the lease] and [x");
    }

    #[test]
    fn a_picture_is_asked_for_only_by_a_phones_call() {
        assert_eq!(
            picture_call("/api/resources/x12/file").as_deref(),
            Some("file?id=x12&small=1")
        );
        assert_eq!(
            picture_call("/api/resources/x12/derivatives/9/file").as_deref(),
            Some("picture?id=x12&did=9&small=1")
        );
        assert_eq!(
            picture_call("/api/gallery/small/x177?side=1280").as_deref(),
            Some("photosmall?ref=x177&side=1600&small=1")
        );
        assert_eq!(picture_call("/api/settings"), None);
        assert_eq!(picture_call("https://elsewhere.example/x.jpg"), None);
    }

    #[test]
    fn the_library_goes_by_day_with_a_days_pictures_side_by_side() {
        let day = 86_400.0;
        let of = |id: &str, kind: &str, at: f64| {
            json!({"ref": id, "type": kind, "title": id, "dated": at,
                   "image": (kind == "picture").then(|| format!("/api/resources/{id}/file"))})
        };
        let p = page(
            &Go::library("all"),
            &json!({"search": {"tabs": [{"id": "all", "label": "All", "count": 4}], "more": true, "results": [
                of("x1", "picture", 10.0 * day), of("x2", "picture", 10.0 * day), of("m3", "recording", 10.0 * day),
                of("x4", "document", 9.0 * day),
            ]}}),
        );
        let heads = p
            .blocks
            .iter()
            .filter(|b| matches!(b, Block::Head { .. }))
            .count();
        assert_eq!(heads, 2);
        assert!(
            p.blocks
                .iter()
                .any(|b| matches!(b, Block::Pictures(l) if l.len() == 2))
        );
        let r = rows(&p);
        assert_eq!(r.len(), 2);
        assert!(matches!(&r[0].lead_act, Some(Act::Play { id, .. }) if id == "m3"));
        // the next page goes on in the same day, without its heading again
        assert!(matches!(
            p.blocks.last(),
            Some(Block::More(Go::Library { page: 2, day, .. })) if !day.is_empty()
        ));
    }

    #[test]
    fn an_answer_shows_its_sources_and_silence_when_nobody_asked() {
        let go = |asked| Go::Answer {
            words: "rent?".into(),
            asked,
        };
        let none = json!({"answer": {"status": "not_a_question", "answer": "", "message": "", "sources": []}});
        assert!(page(&go(false), &none).blocks.is_empty());
        assert_eq!(page(&go(true), &none).blocks.len(), 1);
        let p = page(
            &go(false),
            &json!({"answer": {"status": "done", "answer": "900 [1].",
                "sources": [{"ref": "x1", "type": "document", "title": "Lease", "page": 2}]}}),
        );
        assert_eq!(rows(&p)[0].title, "1. Lease");
        assert!(rows(&p)[0].detail.contains("page 2"));
    }

    fn faces() -> Value {
        json!({
            "waiting": {"pending": 1, "approvals": [{"id": 7, "title": "Send it?", "message": "", "created": 1.0}]},
            "faces": {"people": [], "groups": [
                {"group": 3, "pictures": 5, "cover": {"image": "/api/resources/x1/derivatives/2/file"}}]},
            "looks": {"suggestions": [{"person": null, "similarity": 0.9}, {"person": "Sana", "similarity": 0.713}]},
        })
    }

    #[test]
    fn what_waits_can_be_answered_only_by_a_device_that_may() {
        let p = page(&Go::Review, &faces());
        let r = rows(&p);
        assert_eq!(r.len(), 2);
        assert!(matches!(
            r[0].buttons[0].act,
            Act::Tell(Tell::Approve { id: 7, yes: true })
        ));
        assert_eq!(r[1].title, "Is this Sana?");
        assert!(r[1].detail.contains("71%"), "{}", r[1].detail);
        assert_eq!(r[1].buttons.len(), 3);

        let http = fake(|c| {
            let path = c.url.split_once("/phone/v1/").unwrap().1;
            say(200, &faces()[path.split('?').next().unwrap()])
        });
        let a = Account {
            change: false,
            ..account()
        };
        let p = load(&Go::Review, &Client::new(&http, &a, "t"), &here(Some(&a))).unwrap();
        assert!(rows(&p).iter().all(|r| r.buttons.is_empty()));
        assert!(p.blocks.contains(&Block::Note(LOOK_ONLY.into())));
    }

    #[test]
    fn a_voice_and_a_face_of_one_name_are_one_person() {
        let p = page(
            &Go::people(Who::Everyone, ""),
            &json!({
                "voices": {"voices": [
                    {"name": "Sana", "minutes": 30.0, "files": 2, "auto": 0},
                    {"name": "Speaker 4", "minutes": 90.0, "files": 1, "auto": 1}]},
                "faces": {"groups": [], "people": [
                    {"name": "Sana", "pictures": 4, "cover": {"image": "/api/resources/x1/derivatives/2/file"}},
                    {"name": "Bilal", "pictures": 1, "cover": null}]},
            }),
        );
        let names: Vec<&str> = rows(&p).iter().map(|r| r.title.as_str()).collect();
        assert_eq!(names, ["Sana", "Bilal"]);
        assert!(matches!(rows(&p)[0].lead, Lead::Face(_)));
    }

    #[test]
    fn an_unpaired_device_is_shown_the_way_to_pair() {
        let p = at_once(&Go::Home, &here(None));
        assert!(
            p.blocks
                .iter()
                .any(|b| matches!(b, Block::Link { act, .. } if *act == Act::Open(Go::SetUp)))
        );
        let a = account();
        assert!(
            !at_once(&Go::Home, &here(Some(&a)))
                .blocks
                .iter()
                .any(|b| matches!(b, Block::Note(_)))
        );
    }
}
