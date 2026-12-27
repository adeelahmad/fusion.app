//! Each screen of the app, made from what Fusion answers. The layout is Fusion's own (search first, then sections, a
//! list and the details), the same on a computer and here; what a screen holds is decided here, so it's tested on any
//! computer, and `ios/` only draws it.

use serde_json::{Value, json};

use crate::client::{Account, Client, Problem};
use crate::outbox::Waiting;
use crate::page::{
    Act, Block, Button, Chip, Field, Go, Lead, Page, Picture, Row, Span, State, Tell, Tile, Who,
};
use crate::text::encode;
use crate::when::{Clock, count, length, talk};

/// How many results, or things of the library, come at once.
const PER: usize = 20;

/// What screens need besides Fusion: who it's paired with, the time, and what waits here to be sent.
pub struct Here<'a> {
    pub account: Option<&'a Account>,
    pub clock: Clock,
    pub waiting: &'a [Waiting],
}

impl Go {
    pub fn results(words: &str) -> Go {
        Go::Results {
            words: words.into(),
            tab: "all".into(),
            page: 1,
        }
    }

    pub fn library(tab: &str) -> Go {
        Go::Library {
            tab: tab.into(),
            page: 1,
            day: String::new(),
        }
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
            Go::Home | Go::More | Go::Dictionary | Go::Copy | Go::SetUp
        )
    }
}

fn s<'v>(v: &'v Value, k: &str) -> &'v str {
    v[k].as_str().unwrap_or_default()
}

fn list<'v>(v: &'v Value, k: &str) -> &'v [Value] {
    v[k].as_array().map_or(&[], Vec::as_slice)
}

fn n(v: &Value, k: &str) -> u64 {
    v[k].as_u64()
        .or_else(|| v[k].as_f64().map(|x| x.max(0.0) as u64))
        .unwrap_or(0)
}

fn join(parts: impl IntoIterator<Item = String>) -> String {
    parts
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The call that answers an address of Fusion's own API with a picture. None: one a phone can't ask for.
pub fn picture_call(address: &str) -> Option<String> {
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
fn kind_name(t: &str) -> &'static str {
    match t {
        "recording" | "audio" => "Recording",
        "video" => "Video",
        "picture" | "image" | "sequence" => "Picture",
        "page" | "webpage" => "Web page",
        "email" | "mailbox" => "Email",
        _ => "Document",
    }
}

fn icon(t: &str) -> &'static str {
    match t {
        "recording" | "audio" => "waveform",
        "video" => "film",
        "picture" | "image" | "sequence" => "photo",
        "page" | "webpage" => "globe",
        "email" | "mailbox" => "envelope",
        _ => "doc.text",
    }
}

/// When a file was made; one that doesn't say, when it was added.
fn made(r: &Value) -> Option<f64> {
    r["dated"].as_f64().or_else(|| r["added"].as_f64())
}

/// The call the player makes for a recording or a video. A video whose format Apple's player doesn't know is heard
/// until your computer has made one it does: asking about it starts that.
pub fn plays(c: &Client<'_>, id: &str) -> Result<String, Problem> {
    let Some(n) = id.strip_prefix('m') else {
        // (asks one small thing, so the address is one that answers now)
        c.bytes("waiting?state=pending&limit=1")?;
        return Ok(format!("file?id={}", encode(id)));
    };
    let v = c.json("GET", &format!("film?id={n}&hevc=1"), None)?;
    let shows = v["video"] == true && v["ready"] == true;
    Ok(format!(
        "sound?id={n}{}",
        if shows { "&video=1&hevc=1" } else { "" }
    ))
}

/// A file as a result or in the library.
fn file_row(r: &Value, clock: &Clock, dated: bool) -> Row {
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
        "ur-latn" => "Roman Urdu".into(),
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

fn chip(label: &str, n: Option<u64>, on: bool, act: Act) -> Chip {
    Chip {
        label: label.into(),
        count: n,
        on,
        act,
    }
}

fn head(title: &str, detail: &str) -> Block {
    Block::Head {
        title: title.into(),
        detail: detail.into(),
        link: None,
    }
}

fn button(label: &str, main: bool, act: Act) -> Button {
    Button {
        label: label.into(),
        main,
        act,
    }
}

/// A row of a menu: an icon, a name, a line about it.
fn entry(icon: &'static str, title: &str, detail: &str, act: Act) -> Block {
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
        Go::Capture => Page::new("Capture", capture_tiles(here)),
        go => Page::new(title(go), Vec::new()),
    }
}

/// The large title.
pub fn title(go: &Go) -> &str {
    match go {
        Go::Library { .. } => "Library",
        Go::People { .. } => "People",
        Go::Person { name } | Go::Item { name, .. } => name,
        Go::Capture => "Capture",
        Go::Review | Go::Waiting => "To review",
        Go::More => "More",
        Go::Alerts => "Alerts",
        Go::Dictionary => "Dictionary",
        Go::SetUp => "Set up",
        Go::Copy => "Find text to copy",
        Go::Home | Go::Results { .. } | Go::Answer { .. } | Go::Suggest { .. } => "",
    }
}

/// A screen from what Fusion answers. For what's shown in place of a [`Block::Later`] or [`Block::More`], the page's
/// blocks take that place.
pub fn load(go: &Go, c: &Client<'_>, here: &Here<'_>) -> Result<Page, Problem> {
    let clock = &here.clock;
    let blocks = match go {
        Go::Results { words, tab, page } => results(c, clock, words, tab, *page)?,
        Go::Answer { words, asked } => answer(c, words, *asked)?,
        Go::Library { tab, page, day } => library(c, clock, tab, *page, day)?,
        Go::Item { id, name } => item(c, clock, id, name)?,
        Go::People { which, words } => people(c, *which, words, here)?,
        Go::Person { name } => person(c, clock, name)?,
        Go::Capture => {
            let mut b = capture_tiles(here);
            b.extend(coming_in(c)?);
            b
        }
        Go::Review => review(c, clock, here)?,
        Go::Waiting => {
            let a = c.json("GET", "waiting?state=pending&limit=1", None)?;
            let w = n(&a, "pending") + list(&c.json("GET", "faces", None)?, "groups").len() as u64;
            match w {
                0 => Vec::new(),
                w => vec![Block::Link {
                    label: format!("{} to review", count(w, "thing")),
                    act: Act::Open(Go::Review),
                }],
            }
        }
        Go::Alerts => alerts(c, clock)?,
        Go::Suggest { words } => suggest(c, words)?,
        Go::Home | Go::More | Go::Dictionary | Go::Copy | Go::SetUp => at_once(go, here).blocks,
    };
    Ok(Page::new(title(go), blocks))
}

/// Tell Fusion a change.
pub fn tell(c: &Client<'_>, t: &Tell) -> Result<(), Problem> {
    let (path, body) = match t {
        Tell::Approve { id, yes } => (
            format!("approve?id={id}"),
            json!({"approve": yes, "by": "you"}),
        ),
        Tell::Name { group, name } => ("name".into(), json!({"group": group, "name": name})),
        Tell::NotThem { group, name } => ("notthem".into(), json!({"group": group, "name": name})),
    };
    c.json("POST", &path, Some(&body)).map(|_| ())
}

fn results(
    c: &Client<'_>,
    clock: &Clock,
    words: &str,
    tab: &str,
    page: usize,
) -> Result<Vec<Block>, Problem> {
    let v = c.json(
        "GET",
        &format!(
            "search?q={}&tab={}&page={page}&per={PER}",
            encode(words),
            encode(tab)
        ),
        None,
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
                        }),
                    )
                })
                .collect(),
        ));
        if !s(&v, "warning").is_empty() {
            b.push(Block::Note(s(&v, "warning").into()));
        }
        if tab == "all" {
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
        }));
    }
    Ok(b)
}

/// Pictures side by side, each opening its page.
fn shown(all: &[&Value]) -> Vec<Picture> {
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
    clock: &Clock,
    tab: &str,
    page: usize,
    day: &str,
) -> Result<Vec<Block>, Problem> {
    // (the library is the search with no words, newest first)
    let v = c.json(
        "GET",
        &format!(
            "search?q=&sort=newest&tab={}&page={page}&per={PER}",
            encode(tab)
        ),
        None,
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
                .map(|(id, label)| chip(label, of(id), *id == tab, Act::Swap(Go::library(id))))
                .collect(),
        ));
    }
    let found = list(&v, "results");
    if found.is_empty() && page == 1 {
        b.push(Block::Note(
            "Nothing here yet. Add something under Capture.".into(),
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
        let at = made(r).unwrap_or(0.0);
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

fn size(bytes: u64) -> String {
    match bytes {
        0 => String::new(),
        1..=999_999 => format!("{} KB", bytes.div_ceil(1000)),
        1_000_000..=999_999_999 => format!("{:.1} MB", bytes as f64 / 1e6),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

/// The most lines of a transcript shown at once: a day-long recording has thousands.
const LINES: usize = 400;

fn item(c: &Client<'_>, clock: &Clock, id: &str, name: &str) -> Result<Vec<Block>, Problem> {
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
    if !s(&v, "description").is_empty() {
        b.push(Block::Card {
            title: "About".into(),
            link: None,
            text: vec![Span::plain(s(&v, "description"))],
            pictures: Vec::new(),
            buttons: Vec::new(),
            note: String::new(),
        });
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
        Some(m) => b.extend(transcript(c, m, name)?),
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

fn transcript(c: &Client<'_>, m: i64, name: &str) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", &format!("recording?id={m}"), None)?;
    let mut b = Vec::new();
    // (a voice Fusion made up a name for, "Speaker 4", is still to be named)
    let speakers: Vec<(&str, &str, bool)> = list(&v, "speakers")
        .iter()
        .map(|p| {
            let voice = s(p, "voice");
            let label = s(p, "label");
            (
                label,
                if voice.is_empty() { label } else { voice },
                !voice.is_empty() && n(p, "auto") == 0,
            )
        })
        .collect();
    let known: Vec<(String, Act)> = speakers
        .iter()
        .filter(|(_, _, named)| *named)
        .map(|(_, name, _)| {
            let name = (*name).to_string();
            (name.clone(), Act::Open(Go::Person { name }))
        })
        .collect();
    if !known.is_empty() {
        b.push(head("People in this", ""));
        b.push(Block::Faces(known));
    }
    let lines = list(&v, "segments");
    if lines.is_empty() {
        b.push(Block::Note(
            match s(&v["media"], "kind") {
                "no speech" => "Nobody speaks in this.",
                "failed" | "invalid" => {
                    "This couldn't be written down. Open it in Fusion to see why."
                }
                _ => "Nothing is written down yet. Fusion does it when your computer has time.",
            }
            .into(),
        ));
        return Ok(b);
    }
    b.push(head("What was said", &count(lines.len() as u64, "line")));
    let mut last = String::new();
    for l in lines.iter().take(LINES) {
        let label = s(l, "speaker");
        let who = speakers
            .iter()
            .find(|p| p.0 == label)
            .map_or(label, |p| p.1);
        let t = l["t0"].as_f64().unwrap_or(0.0);
        let mut text = vec![Span::plain(s(l, "text"))];
        if !s(l, "translation").is_empty() {
            text.push(Span::plain(format!("\n{}", s(l, "translation"))));
        }
        let same = who == last;
        last = who.to_string();
        b.push(Block::Row(Row {
            title: if same { String::new() } else { who.into() },
            detail: length(t),
            text,
            act: Some(Act::Play {
                id: format!("m{m}"),
                name: name.into(),
                at: t,
            }),
            ..Row::default()
        }));
    }
    if lines.len() > LINES {
        b.push(Block::Note(format!(
            "The first {LINES} lines are here. Open it in Fusion for the rest."
        )));
    }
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
struct Unknown {
    group: i64,
    picture: Option<String>,
    pictures: u64,
    /// Who it looks like, and how sure that is, in percent.
    like: Option<(String, u64)>,
}

/// How many unnamed groups are looked at closely: each is a question to Fusion.
const LOOKED_AT: usize = 8;

fn unknown(c: &Client<'_>, faces: &Value, closely: bool) -> Vec<Unknown> {
    list(faces, "groups")
        .iter()
        .enumerate()
        .filter_map(|(i, g)| {
            let group = g["group"].as_i64()?;
            let like = (closely && i < LOOKED_AT)
                .then(|| {
                    c.json("GET", &format!("looks?group={group}&limit=12"), None)
                        .ok()
                })
                .flatten()
                .and_then(|v| {
                    list(&v, "suggestions").iter().find_map(|x| {
                        let who = x["person"].as_str()?.to_string();
                        let sure = x["similarity"].as_f64().unwrap_or(0.0) * 100.0;
                        Some((who, sure.round() as u64))
                    })
                });
            Some(Unknown {
                group,
                picture: g["cover"]["image"].as_str().and_then(picture_call),
                pictures: n(g, "pictures"),
                like,
            })
        })
        .collect()
}

fn may_change(here: &Here<'_>) -> bool {
    here.account.is_some_and(|a| a.change)
}

fn review(c: &Client<'_>, clock: &Clock, here: &Here<'_>) -> Result<Vec<Block>, Problem> {
    let a = c.json("GET", "waiting?state=pending&limit=50", None)?;
    let f = c.json("GET", "faces", None)?;
    let faces = unknown(c, &f, true);
    let approvals = list(&a, "approvals");
    let change = may_change(here);
    let mut b = Vec::new();
    if faces.is_empty() && approvals.is_empty() {
        b.push(Block::Note("Nothing waits for you.".into()));
    }
    for x in approvals {
        let id = x["id"].as_i64().unwrap_or(0);
        let message = s(x, "message");
        b.push(Block::Row(Row {
            lead: Lead::Icon("checkmark"),
            title: s(x, "title").into(),
            detail: join([
                s(x, "resource_name").to_string(),
                x["created"]
                    .as_f64()
                    .map(|a| clock.moment(a))
                    .unwrap_or_default(),
            ]),
            text: if message.is_empty() {
                Vec::new()
            } else {
                vec![Span::plain(message)]
            },
            buttons: if change {
                vec![
                    button("Approve", true, Act::Tell(Tell::Approve { id, yes: true })),
                    button("Reject", false, Act::Tell(Tell::Approve { id, yes: false })),
                ]
            } else {
                Vec::new()
            },
            ..Row::default()
        }));
    }
    for u in faces {
        let (title, sure) = match &u.like {
            Some((who, sure)) => (format!("Is this {who}?"), format!("{sure}% alike")),
            None => ("Who is this?".to_string(), "no match yet".to_string()),
        };
        b.push(Block::Row(Row {
            lead: u.picture.clone().map_or(Lead::Icon("person"), Lead::Face),
            title,
            detail: format!("In {}, {sure}", count(u.pictures, "picture")),
            buttons: if change { face_buttons(&u) } else { Vec::new() },
            ..Row::default()
        }));
    }
    if !change {
        b.push(Block::Note(LOOK_ONLY.into()));
    }
    b.push(Block::Link {
        label: "More to review in Fusion".into(),
        act: Act::Web("/".into()),
    });
    Ok(b)
}

const LOOK_ONLY: &str = "This device can look but not change anything. On your computer, turn on Add and change for it in Settings › iPhone and iPad.";

fn face_buttons(u: &Unknown) -> Vec<Button> {
    let group = u.group;
    let ask = Act::AskName { group };
    match &u.like {
        Some((who, _)) => {
            let name = who.clone();
            let no = Tell::NotThem {
                group,
                name: name.clone(),
            };
            vec![
                button("Yes", true, Act::Tell(Tell::Name { group, name })),
                button("No", false, Act::Tell(no)),
                button("Someone else", false, ask),
            ]
        }
        None => vec![button("Type a name", true, ask)],
    }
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
                            Some((who, _)) => button(
                                &format!("Yes, {who}"),
                                true,
                                Act::Tell(Tell::Name {
                                    group: u.group,
                                    name: who.clone(),
                                }),
                            ),
                            None => button("Type a name", false, Act::AskName { group: u.group }),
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

fn first_letter(name: &str) -> String {
    name.chars()
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default()
}

fn person(c: &Client<'_>, clock: &Clock, name: &str) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", &format!("person?name={}", encode(name)), None)?;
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
        b.push(head("Pictures", ""));
        b.push(Block::Pictures(shown(&pictures)));
    }
    if !files.is_empty() {
        b.push(head("In these", &count(n(&f, "total"), "file")));
        b.extend(
            files
                .into_iter()
                .map(|r| Block::Row(file_row(r, clock, true))),
        );
    }
    b.push(Block::Link {
        label: "Open in Fusion".into(),
        act: Act::Web(format!("/people/{}", encode(name))),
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
    }
    if !here.waiting.is_empty() {
        b.push(head(
            "Waiting to be sent",
            "They go when your Fusion answers",
        ));
        b.extend(here.waiting.iter().map(|w| {
            Block::Row(Row {
                lead: Lead::Icon("arrow.up"),
                title: w.name.clone(),
                detail: size(w.size),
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

fn alerts(c: &Client<'_>, clock: &Clock) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", "alerts?limit=50", None)?;
    let items = list(&v, "items");
    if items.is_empty() {
        return Ok(vec![Block::Note("No alerts.".into())]);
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
                act: link.starts_with('/').then(|| Act::Web(link.into())),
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
    if let Some(a) = here.account {
        b.push(head("All of Fusion", ""));
        if a.web.is_empty() {
            b.push(Block::Note("The rest of Fusion opens in the browser once you allow it: on your computer, turn on Open Fusion to the internet in Settings › MCP and remote access.".into()));
        } else {
            b.extend([
                entry(
                    "bubble.left",
                    "Assistant",
                    "Ask it to do anything in Fusion",
                    Act::Web("/ask".into()),
                ),
                entry(
                    "graduationcap",
                    "Teach",
                    "Datasets, corrections and your own models",
                    Act::Web("/datasets".into()),
                ),
                entry(
                    "arrow.triangle.branch",
                    "Automate",
                    "Workflows and functions",
                    Act::Web("/workflows".into()),
                ),
                entry(
                    "gearshape",
                    "Settings",
                    "AI, machines, storage and costs",
                    Act::Web("/settings".into()),
                ),
            ]);
        }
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

    #[test]
    fn a_video_is_shown_once_its_format_is_ready() {
        let a = account();
        let at = |ready: bool, id: &str| {
            let http = fake(|_| say(200, &json!({"video": true, "ready": ready})));
            plays(&Client::new(&http, &a, "t"), id).unwrap()
        };
        assert_eq!(at(true, "m4"), "sound?id=4&video=1&hevc=1");
        assert_eq!(at(false, "m4"), "sound?id=4");
        assert_eq!(at(true, "x9"), "file?id=x9");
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
