//! What's put in order: homes, collections, tags, kinds, days, and the people, places and topics files are about.

use serde_json::{Value, json};

use crate::client::{Client, Problem};
use crate::page::{Act, Among, Block, Button, Chip, Field, Go, Lead, Picture, Row, Span, Tell};
use crate::recording::write;
use crate::review::home_kind;
use crate::screens::{
    Here, button, chip, entry, first_letter, head, join, list, may_change, n, s, text_card,
};
use crate::text::{decode, encode};
use crate::when::{Clock, count, length, talk};

/// A search for exactly this: `tag:tea`, `in:"Summer trip"`.
fn only(what: &str, name: &str) -> Go {
    let name = name.replace('"', "");
    Go::results(&if name.contains(char::is_whitespace) {
        format!("{what}:\"{name}\"")
    } else {
        format!("{what}:{name}")
    })
}

/// Where a link inside Fusion leads here; what this app has no page for opens as Fusion's own.
pub(crate) fn follow(href: &str, name: &str) -> Act {
    if let Some(go) = crate::places::own(href) {
        return Act::Open(go);
    }
    let path = href.split(['?', '#']).next().unwrap_or_default();
    let mut parts = path.trim_start_matches('/').splitn(2, '/');
    let (kind, rest) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    );
    let name = name.to_string();
    let number = |t: &str| t.parse::<i64>().ok();
    let go = match kind {
        "file" => number(rest).map(|i| Go::Item {
            id: format!("m{i}"),
            name,
        }),
        "resource" if !rest.is_empty() && !rest.contains('/') => Some(Go::Item {
            id: rest.into(),
            name,
        }),
        "people" if !rest.is_empty() => Some(Go::Person { name: decode(rest) }),
        "homes" => match rest {
            "" => Some(Go::Homes),
            "needs" => Some(Go::ReviewOf {
                part: "homes".into(),
            }),
            i => number(i).map(|id| Go::InHome { id, name }),
        },
        "todos" => Some(Go::Todos { done: false }),
        "collections" => match rest {
            "" => Some(Go::Collections),
            i => number(i).map(|id| Go::Collection { id, name }),
        },
        "graph" | "datasets" => rest
            .strip_prefix("node/")
            .or_else(|| rest.strip_prefix("topic/"))
            .filter(|i| i.starts_with('e') && number(&i[1..]).is_some())
            .map(|i| Go::Thing { id: i.into(), name }),
        "review" | "approvals" => Some(Go::Review),
        "capture" | "watch" => Some(Go::Capture),
        _ => None,
    };
    match go {
        Some(go) if path == href || kind != "capture" => Act::Open(go),
        _ => Act::Web(href.into()),
    }
}

fn plain(icon: &'static str, title: &str, detail: String, act: Act) -> Row {
    Row {
        lead: Lead::Icon(icon),
        title: title.into(),
        detail,
        act: Some(act),
        ..Row::default()
    }
}

/// The ways the library is put in order, over its list.
pub(crate) fn ways() -> [Chip; 7] {
    [
        ("Photos", crate::photos::go("")),
        ("Homes", Go::Homes),
        ("Collections", Go::Collections),
        ("Tags", Go::Tags),
        ("Topics and places", Go::topics("", "")),
        ("Kinds", Go::Kinds),
        ("Days", Go::Day { from: 0, to: 0 }),
    ]
    .map(|(label, go)| chip(label, None, false, Act::Open(go)))
}

// ---- homes

fn home_row(h: &Value) -> Row {
    let id = h["id"].as_i64().unwrap_or(0);
    let name = s(h, "name");
    plain(
        "folder",
        name,
        join([
            match n(h, "filed") {
                0 => "Nothing in it yet".into(),
                k => count(k, "thing"),
            },
            match n(h, "children") {
                0 => String::new(),
                k => format!("{} inside it", count(k, "home")),
            },
            match s(h, "status") {
                "done" => "done".into(),
                "paused" => "paused".into(),
                _ => String::new(),
            },
            if h["due"] == true {
                "time to look it over".into()
            } else {
                String::new()
            },
        ]),
        Act::Open(Go::InHome {
            id,
            name: name.into(),
        }),
    )
}

fn new_home(parent: Option<i64>) -> Act {
    Act::Menu {
        title: "What kind of home?".into(),
        choices: [
            ("A project, with an end", "project", "Move to the new flat"),
            ("An area you keep up", "area", "Family"),
            ("A subject you collect", "resource", "Recipes"),
        ]
        .map(|(label, kind, hint)| {
            button(
                label,
                false,
                write(
                    "New home",
                    hint,
                    "",
                    false,
                    Tell::call(
                        "POST",
                        "homes".into(),
                        json!({"kind": kind, "parent_id": parent}),
                    ),
                    "name",
                ),
            )
        })
        .into(),
    }
}

pub(crate) fn homes(c: &Client<'_>, here: &Here<'_>) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", "homes", None)?;
    let all = list(&v, "homes");
    let mut b = Vec::new();
    let mut top = Vec::new();
    if may_change(here) {
        top.push(chip("New home", None, false, new_home(None)));
    }
    if !all.is_empty() && n(&v, "needs") > 0 {
        top.push(chip(
            "Needs a home",
            Some(n(&v, "needs")),
            false,
            Act::Open(Go::ReviewOf {
                part: "homes".into(),
            }),
        ));
    }
    if !top.is_empty() {
        b.push(Block::Try(top));
    }
    if all.is_empty() {
        b.push(Block::Note(
            "Homes are where things belong for you: projects you finish, areas you keep up, subjects you collect. Put a topic in one and its recordings follow.".into(),
        ));
    }
    for (kind, title) in [
        ("project", "Projects"),
        ("area", "Areas"),
        ("resource", "Resources"),
    ] {
        let these: Vec<&Value> = all
            .iter()
            .filter(|h| s(h, "kind") == kind && h["archived"] != true)
            .collect();
        if !these.is_empty() {
            b.push(head(title, ""));
            b.extend(these.into_iter().map(|h| Block::Row(home_row(h))));
        }
    }
    let away: Vec<&Value> = all.iter().filter(|h| h["archived"] == true).collect();
    if !away.is_empty() {
        b.push(head("Archived", ""));
        b.extend(away.into_iter().map(|h| Block::Row(home_row(h))));
    }
    Ok(b)
}

pub(crate) fn home(c: &Client<'_>, here: &Here<'_>, id: i64) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", &format!("inhome?id={id}"), None)?;
    let h = &v["home"];
    let name = s(h, "name");
    let change = may_change(here);
    let mut b = Vec::new();
    let above = list(&v, "path");
    b.push(Block::Note(join([
        home_kind(s(h, "kind")).into(),
        above
            .iter()
            .filter(|p| p["id"] != h["id"])
            .map(|p| s(p, "name"))
            .next_back()
            .map(|p| format!("in {p}"))
            .unwrap_or_default(),
        match s(h, "status") {
            "" | "active" => String::new(),
            t => t.into(),
        },
        if h["archived"] == true {
            "archived".into()
        } else {
            String::new()
        },
    ])));
    if !s(h, "note").is_empty() {
        b.push(text_card("Note", s(h, "note")));
    }
    if change {
        let set = |body: Value| Tell::call("PATCH", format!("inhome?id={id}"), body);
        let mut all = vec![
            chip(
                "Rename",
                None,
                false,
                write("Its name", "Name", name, false, set(json!({})), "name"),
            ),
            chip(
                "Note",
                None,
                false,
                write("Note", "Note", s(h, "note"), true, set(json!({})), "note"),
            ),
        ];
        if h["due"] == true {
            all.push(chip(
                "Looked over",
                None,
                false,
                Act::Tell(Tell::call(
                    "POST",
                    format!("lookedover?id={id}"),
                    Value::Null,
                )),
            ));
        }
        if s(h, "kind") == "project" {
            let done = s(h, "status") == "done";
            all.push(chip(
                if done { "Not done yet" } else { "It's done" },
                None,
                false,
                Act::Tell(set(json!({"status": if done { "active" } else { "done" }}))),
            ));
        }
        let away = h["archived"] == true;
        all.extend([
            chip("Add a to-do", None, false, crate::todos::add(Some(id))),
            chip("New home in it", None, false, new_home(Some(id))),
            chip(
                "Move",
                None,
                false,
                Act::Pick {
                    title: "Which home is it part of?".into(),
                    among: Among::Homes,
                    new: false,
                    make: None,
                    tell: set(json!({})),
                    into: "parent_id".into(),
                },
            ),
            chip(
                if away { "Bring back" } else { "Archive" },
                None,
                false,
                Act::Tell(set(json!({"archived": !away}))),
            ),
            chip(
                "Delete",
                None,
                false,
                Act::Sure {
                    title: format!("Delete {name}?"),
                    detail: "What's in it stays in your library, without a home.".into(),
                    button: "Delete".into(),
                    tell: Tell::call("DELETE", format!("inhome?id={id}"), Value::Null),
                },
            ),
        ]);
        b.push(Block::Try(all));
    }
    let todos = crate::todos::of_home(c, here, id);
    let nothing_to_do = todos.is_empty();
    b.extend(todos);
    let inside = list(&v, "children");
    if !inside.is_empty() {
        b.push(head("Homes in it", ""));
        b.extend(inside.iter().map(|h| Block::Row(home_row(h))));
    }
    let filed = list(&v, "filed");
    if !filed.is_empty() {
        b.push(head("In it", &count(filed.len() as u64, "thing")));
    }
    b.extend(filed.iter().map(|x| {
        let name = s(x, "name");
        let mut r = plain(
            thing_icon(s(x, "kind"), s(x, "detail")),
            name,
            join([
                thing_kind(s(x, "kind"), s(x, "detail")),
                if x["home_id"].as_i64() == Some(id) {
                    String::new()
                } else {
                    format!("in {}", s(x, "home"))
                },
            ]),
            follow(s(x, "href"), name),
        );
        if change {
            let to = |home: Value| {
                Tell::call(
                    "PUT",
                    "home".into(),
                    json!({"targets": [x["target"]], "home_id": home}),
                )
            };
            r.menu = vec![
                button(
                    "Move to another home",
                    false,
                    Act::Pick {
                        title: "Where does it belong?".into(),
                        among: Among::Homes,
                        new: false,
                        make: None,
                        tell: to(Value::Null),
                        into: "home_id".into(),
                    },
                ),
                button(
                    "Take it out",
                    false,
                    Act::Do {
                        tell: to(Value::Null),
                        said: "Taken out".into(),
                        undo: Some(to(x["home_id"].clone())),
                    },
                ),
            ];
        }
        Block::Row(r)
    }));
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
    }
    let heard = list(&v, "recordings");
    if !heard.is_empty() {
        b.push(head("Recordings about it", ""));
        b.extend(heard.iter().map(|x| {
            let name = s(x, "name");
            Block::Row(plain(
                "waveform",
                name,
                join([
                    x["duration"].as_f64().map(length).unwrap_or_default(),
                    match n(x, "mentions") {
                        0 => String::new(),
                        k => format!("comes up {}", times(k)),
                    },
                ]),
                follow(s(x, "href"), name),
            ))
        }));
    }
    if nothing_to_do && inside.is_empty() && filed.is_empty() && heard.is_empty() {
        b.push(Block::Note(
            "Nothing in it yet. Open a topic, a person or a file and choose Home.".into(),
        ));
    }
    Ok(b)
}

fn times(k: u64) -> String {
    match k {
        1 => "once".into(),
        k => format!("{k} times"),
    }
}

fn thing_icon(kind: &str, detail: &str) -> &'static str {
    match (kind, detail) {
        ("person", _) | (_, "Person") => "person",
        ("recording", _) => "waveform",
        ("dataset", _) => "graduationcap",
        ("collection", _) => "square.stack",
        ("file" | "document", _) => "doc.text",
        (_, "Location") => "mappin.and.ellipse",
        (_, "Organization") => "building.2",
        (_, "Event") => "calendar",
        _ => "tag",
    }
}

/// The graph's own word for a kind of thing, in plain words.
fn thing_kind(kind: &str, detail: &str) -> String {
    match (kind, detail) {
        (_, "Location") => "Place".into(),
        (_, "Organization") => "Organisation".into(),
        ("topic", d) if !d.is_empty() => d.into(),
        (k, _) => {
            let mut c = k.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or_default()
        }
    }
}

/// Where this thing belongs: its home, to open, change or take it out of.
fn home_chip(target: &str, home: &Value, change: bool) -> Option<Chip> {
    let to = |id: Value| {
        Tell::call(
            "PUT",
            "home".into(),
            json!({"targets": [target], "home_id": id}),
        )
    };
    let pick = |label: &str| {
        button(
            label,
            false,
            Act::Pick {
                title: "Where does it belong?".into(),
                among: Among::Homes,
                new: false,
                make: None,
                tell: to(Value::Null),
                into: "home_id".into(),
            },
        )
    };
    let (id, name) = (home["id"].as_i64(), s(home, "name"));
    match (id, change) {
        (Some(id), change) => {
            let open = Act::Open(Go::InHome {
                id,
                name: name.into(),
            });
            let label = format!("Home: {name}");
            Some(chip(
                &label,
                None,
                false,
                if change {
                    Act::Menu {
                        title: label.clone(),
                        choices: vec![
                            button(&format!("Open {name}"), false, open),
                            pick("Move to another home"),
                            button("Take it out", false, Act::Tell(to(Value::Null))),
                        ],
                    }
                } else {
                    open
                },
            ))
        }
        (None, true) => Some(chip("Home", None, false, pick("").act)),
        (None, false) => None,
    }
}

/// What a file is in: its home, its collections, its tags, each to open or change.
pub(crate) fn filed(c: &Client<'_>, here: &Here<'_>, id: &str, item: &Value) -> Vec<Block> {
    let change = may_change(here);
    let at = encode(id);
    let mine = list(item, "collections");
    let mut calls = vec![format!("about?id={at}"), format!("homeof?target={at}")];
    if !mine.is_empty() {
        calls.push("collections".into());
    }
    let got = c.each(&calls);
    let none = Value::Null;
    let of = |i: usize| got.get(i).and_then(|r| r.as_ref().ok()).unwrap_or(&none);
    let mut all = Vec::new();
    all.extend(home_chip(id, &of(1)["home"], change));
    let tag = |body: Value| Tell::call("POST", format!("tag?id={at}"), body);
    for t in list(of(0), "tags").iter().filter_map(Value::as_str) {
        let open = Act::Open(only("tag", t));
        all.push(chip(
            &format!("#{t}"),
            None,
            false,
            if change {
                Act::Menu {
                    title: format!("#{t}"),
                    choices: vec![
                        button("Everything with this tag", false, open),
                        button(
                            "Remove the tag",
                            false,
                            Act::Tell(tag(json!({"remove": [t]}))),
                        ),
                    ],
                }
            } else {
                open
            },
        ));
    }
    let collect = |which: Value, action: &str| {
        Tell::call(
            "POST",
            "collect".into(),
            json!({"collection": which, "resources": [id], "action": action}),
        )
    };
    for x in of(2)
        .as_array()
        .into_iter()
        .flatten()
        .filter(|x| mine.contains(&x["id"]))
    {
        let name = s(x, "name");
        let open = Act::Open(Go::Collection {
            id: x["id"].as_i64().unwrap_or(0),
            name: name.into(),
        });
        all.push(chip(
            &format!("In {name}"),
            None,
            false,
            if change {
                Act::Menu {
                    title: name.into(),
                    choices: vec![
                        button("Open the collection", false, open),
                        button(
                            "Take it out",
                            false,
                            Act::Tell(collect(
                                x["id"].clone(),
                                if s(x, "text").is_empty() {
                                    "remove"
                                } else {
                                    "exclude"
                                },
                            )),
                        ),
                    ],
                }
            } else {
                open
            },
        ));
    }
    if change {
        all.extend([
            chip(
                "Add a tag",
                None,
                false,
                Act::Pick {
                    title: "Add a tag".into(),
                    among: Among::Tags,
                    new: true,
                    make: None,
                    tell: tag(json!({})),
                    into: "add[]".into(),
                },
            ),
            chip(
                "Add to a collection",
                None,
                false,
                Act::Pick {
                    title: "Add to a collection".into(),
                    among: Among::Collections,
                    new: true,
                    make: Some(Tell::call("POST", "collections".into(), json!({}))),
                    tell: collect(Value::Null, "add"),
                    into: "collection".into(),
                },
            ),
        ]);
    }
    let mut b = Vec::new();
    if !all.is_empty() {
        b.push(Block::Try(all));
    }
    let made = crate::tape::told(&of(0)["own"]["recorded"]);
    if !made.is_empty() {
        b.push(Block::Note(made.join("\n")));
    }
    b
}

// ---- collections and tags

pub(crate) fn collections(c: &Client<'_>, here: &Here<'_>) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", "collections", None)?;
    let mut b = Vec::new();
    if may_change(here) {
        b.push(Block::Try(vec![chip(
            "New collection",
            None,
            false,
            write(
                "New collection",
                "Summer trip",
                "",
                false,
                Tell::call("POST", "collections".into(), json!({})),
                "name",
            ),
        )]));
    }
    // (a computer that isn't up to date yet can't say: its recordings are counted then)
    let holds = c.json("GET", "holds", None).unwrap_or_default();
    let all: Vec<&Value> = v.as_array().into_iter().flatten().collect();
    if all.is_empty() {
        b.push(Block::Note(
            "No collections yet. Make one, or open a file and choose Add to a collection.".into(),
        ));
    }
    b.extend(all.into_iter().map(|x| {
        let name = s(x, "name");
        let mut r = plain(
            "square.stack",
            name,
            join([
                match kinds_of(&holds["collections"][n(x, "id").to_string()]["counts"]) {
                    k if k.is_empty() => count(n(x, "members"), "recording"),
                    k => k,
                },
                match x["seconds"].as_f64() {
                    Some(t) if t > 0.0 => talk(t),
                    _ => String::new(),
                },
                match n(x, "new") {
                    0 => String::new(),
                    k => format!("{k} new"),
                },
            ]),
            Act::Open(Go::Collection {
                id: x["id"].as_i64().unwrap_or(0),
                name: name.into(),
            }),
        );
        if !s(x, "description").is_empty() {
            r.text = vec![Span::plain(s(x, "description"))];
        }
        Block::Row(r)
    }));
    Ok(b)
}

/// "12 recordings, 3 documents", from how many of each kind there are.
fn kinds_of(counts: &Value) -> String {
    const KINDS: [(&str, &str); 12] = [
        ("recording", "recording"),
        ("video", "video"),
        ("picture", "picture"),
        ("document", "document"),
        ("page", "web page"),
        ("email", "email"),
        ("collection", "collection"),
        ("person", "person"),
        ("topic", "topic"),
        ("group", "group"),
        ("dataset", "dataset"),
        ("workflow", "workflow"),
    ];
    KINDS
        .iter()
        .filter_map(|(k, word)| match n(counts, k) {
            0 => None,
            x if x > 1 && *k == "person" => Some(format!("{x} people")),
            x => Some(count(x, word)),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// What's in a collection, of any kind, in the order it was put in; its own columns' values under each.
fn things(c: &Client<'_>, clock: &Clock, id: &str, page: usize) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", &format!("things?id={id}&page={page}&per=30"), None)?;
    let columns = list(&v, "columns");
    let mut b = Vec::new();
    if page == 1 {
        b.push(head("In it", &kinds_of(&v["counts"])));
    }
    b.extend(list(&v, "items").iter().map(|x| {
        let (kind, name) = (s(x, "type"), s(x, "title"));
        let said = columns
            .iter()
            .filter_map(|k| match &x["values"][s(k, "name")] {
                Value::String(t) if !t.is_empty() && s(k, "type") != "link" => Some(t.clone()),
                Value::Number(t) => Some(format!("{}: {t}", s(k, "label"))),
                Value::Bool(true) => Some(s(k, "label").to_string()),
                _ => None,
            })
            .take(3)
            .collect::<Vec<_>>();
        let mut row = if s(x, "ref").starts_with(['m', 'x']) {
            crate::screens::file_row(x, clock, true)
        } else {
            let mut r = plain(
                crate::screens::icon(kind),
                name,
                crate::screens::kind_name(kind).to_string(),
                follow(s(x, "href"), name),
            );
            if !s(x, "description").is_empty() {
                r.text = vec![Span::plain(s(x, "description"))];
            }
            r
        };
        row.tags.extend(said);
        Block::Row(row)
    }));
    if v["more"] == true {
        b.push(Block::More(Go::Files {
            with: format!("{THINGS}{id}"),
            page: page + 1,
        }));
    }
    Ok(b)
}

/// How [`Go::Files`] says "everything in this collection" rather than one of the search's filters.
const THINGS: &str = "things=";

pub(crate) fn collection(c: &Client<'_>, here: &Here<'_>, id: i64) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", &format!("collection?id={id}"), None)?;
    let name = s(&v, "name");
    let mut b = vec![Block::Note(join([
        match v["seconds"].as_f64() {
            Some(t) if t > 0.0 => talk(t),
            _ => String::new(),
        },
        if s(&v, "text").is_empty() {
            String::new()
        } else {
            format!("fills itself: {}", s(&v, "text"))
        },
    ]))];
    if !s(&v, "description").is_empty() {
        b.push(text_card("About", s(&v, "description")));
    }
    if may_change(here) {
        let set = || Tell::call("PATCH", format!("collection?id={id}"), json!({}));
        b.push(Block::Try(vec![
            chip(
                "Rename",
                None,
                false,
                write("Its name", "Name", name, false, set(), "name"),
            ),
            chip(
                "Describe",
                None,
                false,
                write(
                    "What it's about",
                    "What it's about",
                    s(&v, "description"),
                    true,
                    set(),
                    "description",
                ),
            ),
            chip(
                "Delete",
                None,
                false,
                Act::Sure {
                    title: format!("Delete {name}?"),
                    detail: "The files in it stay in your library.".into(),
                    button: "Delete".into(),
                    tell: Tell::call("DELETE", format!("collection?id={id}"), Value::Null),
                },
            ),
        ]));
    }
    b.push(crate::fields::later(format!("c{id}")));
    let docs = list(&v, "docs");
    if !docs.is_empty() {
        b.push(head("Written by AI", ""));
        b.extend(docs.iter().filter_map(|d| {
            let name = s(d, "title");
            Some(entry(
                "sparkles",
                name,
                "",
                Act::Open(Go::Doc {
                    doc: d["id"].as_i64()?,
                    name: name.into(),
                    of: String::new(),
                }),
            ))
        }));
    }
    b.push(Block::Later {
        go: Go::Files {
            with: format!("{THINGS}{id}&collection={}", encode(name)),
            page: 1,
        },
        meanwhile: "Looking for its files".into(),
    });
    b.push(Block::Link {
        label: "Its rules and questions in Fusion".into(),
        act: Act::Web(format!("/collections/{id}")),
    });
    Ok(b)
}

pub(crate) fn tags(c: &Client<'_>) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", "tags", None)?;
    let all = list(&v, "tags");
    if all.is_empty() {
        return Ok(vec![Block::Note(
            "No tags yet. Open a file and choose Add a tag.".into(),
        )]);
    }
    Ok(all
        .iter()
        .map(|t| {
            let name = s(t, "tag");
            Block::Row(plain(
                "number",
                name,
                count(n(t, "resources"), "file"),
                Act::Open(only("tag", name)),
            ))
        })
        .collect())
}

// ---- kinds

pub(crate) fn kinds(c: &Client<'_>, here: &Here<'_>) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", "kinds", None)?;
    let all = list(&v, "classes");
    let mut b = Vec::new();
    if n(&v, "needs") > 0 && !all.is_empty() {
        b.push(Block::Try(vec![chip(
            "Needs a kind",
            Some(n(&v, "needs")),
            false,
            Act::Open(Go::ReviewOf {
                part: "kinds".into(),
            }),
        )]));
    }
    if all.is_empty() {
        b.push(Block::Note(
            "Kinds say what a thing is: a person, a place, a bill, a trip. There are none yet."
                .into(),
        ));
        if may_change(here) {
            b.push(Block::Link {
                label: "Start with the usual ones".into(),
                act: Act::Tell(Tell::call("POST", "firstkinds".into(), json!({}))),
            });
        }
    }
    b.extend(all.iter().map(|k| {
        let mut r = plain(
            "tag",
            s(k, "name"),
            count(n(k, "things"), "thing"),
            Act::Web(format!("/kinds/{}", n(k, "id"))),
        );
        if !s(k, "definition").is_empty() {
            r.text = vec![Span::plain(s(k, "definition"))];
        }
        Block::Row(r)
    }));
    Ok(b)
}

// ---- days

/// What happened on a day; 0 to 0: today.
pub(crate) fn day(
    c: &Client<'_>,
    clock: &Clock,
    from: i64,
    to: i64,
) -> Result<Vec<Block>, Problem> {
    let (from, to) = if to > from {
        (from, to)
    } else {
        clock.day_of(clock.now as f64)
    };
    let v = c.json("GET", &format!("day?from={from}&to={to}"), None)?;
    let at = from as f64;
    let mut b = vec![head(&clock.day(at), clock.weekday(at))];
    let to_day = |label: &str, at: Option<f64>| {
        at.map(|t| {
            let (from, to) = clock.day_of(t);
            chip(
                &format!("{label}: {}", clock.day(t)),
                None,
                false,
                Act::Swap(Go::Day { from, to }),
            )
        })
    };
    let mut moves: Vec<_> = to_day("Before", v["prev"].as_f64()).into_iter().collect();
    moves.extend(to_day("After", v["next"].as_f64()));
    if from != clock.day_of(clock.now as f64).0 {
        moves.push(chip(
            "Today",
            None,
            false,
            Act::Swap(Go::Day { from: 0, to: 0 }),
        ));
    }
    b.push(Block::Try(moves));
    let who: Vec<(String, Act)> = list(&v, "people")
        .iter()
        .map(|p| {
            let name = s(p, "name");
            (name.into(), follow(s(p, "href"), name))
        })
        .collect();
    if !who.is_empty() {
        b.push(head("People", "Heard or talked about"));
        b.push(Block::Faces(who));
    }
    for (part, title, icon) in [
        ("recordings", "Recordings", "waveform"),
        ("files", "Files", "doc.text"),
        ("filed", "Put in a home", "folder"),
        ("notes", "Notes", "note.text"),
    ] {
        let these = list(&v, part);
        if these.is_empty() {
            continue;
        }
        b.push(head(title, ""));
        b.extend(these.iter().map(|x| {
            let name = match (s(x, "name"), s(x, "text")) {
                ("", t) => t,
                (n, _) => n,
            };
            let mut r = plain(
                icon,
                name,
                join([
                    x["t"].as_f64().map(|t| clock.time(t)).unwrap_or_default(),
                    x["duration"].as_f64().map(length).unwrap_or_default(),
                    match s(&x["home"], "name") {
                        "" => String::new(),
                        h => format!("in {h}"),
                    },
                ]),
                follow(s(x, "href"), name),
            );
            if !s(x, "text").is_empty() && s(x, "text") != name {
                r.text = vec![Span::plain(s(x, "text"))];
            }
            Block::Row(r)
        }));
    }
    if b.len() == 2 {
        b.push(Block::Note("Nothing from this day.".into()));
    }
    Ok(b)
}

// ---- topics and places

const TYPES: [(&str, &str); 5] = [
    ("", "Everything"),
    ("Location", "Places"),
    ("Event", "Events"),
    ("Organization", "Organisations"),
    ("Concept", "Subjects"),
];
/// How many topics are listed.
const SHOWN: usize = 100;

/// What files are about, the things met most first.
pub(crate) fn topics(c: &Client<'_>, of: &str, words: &str) -> Result<Vec<Block>, Problem> {
    let v = c.json(
        "GET",
        &format!(
            "map?limit=400&min=0&min_recs=1&types={}&q={}",
            encode(of),
            encode(words)
        ),
        None,
    )?;
    let mut all: Vec<&Value> = list(&v, "nodes")
        .iter()
        .filter(|x| {
            let t = s(x, "type");
            s(x, "kind") == "entity"
                && if of.is_empty() {
                    t != "Person" && t != "Date"
                } else {
                    t == of
                }
        })
        .collect();
    all.sort_by_key(|x| std::cmp::Reverse((n(x, "recs"), n(x, "mentions"))));
    let mut b = vec![
        Block::Field {
            words: words.into(),
            hint: "Find a topic or a place".into(),
            of: Field::Topics,
        },
        Block::Sections(
            TYPES
                .map(|(t, label)| chip(label, None, t == of, Act::Swap(Go::topics(t, words))))
                .into(),
        ),
    ];
    if all.is_empty() {
        b.push(Block::Note(if words.is_empty() {
            "Nothing here yet. Fusion finds topics and places in what's said and written.".into()
        } else {
            "Nothing by that name.".into()
        }));
    }
    b.extend(all.into_iter().take(SHOWN).map(|x| {
        let (name, t) = (s(x, "name"), s(x, "type"));
        Block::Row(plain(
            thing_icon("topic", t),
            name,
            join([
                thing_kind("topic", t),
                format!("comes up {}", times(n(x, "mentions"))),
                format!("in {}", count(n(x, "recs"), "file")),
            ]),
            Act::Open(Go::Thing {
                id: s(x, "id").into(),
                name: name.into(),
            }),
        ))
    }));
    Ok(b)
}

/// One topic, place or thing: who talks about it, what it's linked with, and each time it's said.
pub(crate) fn thing(
    c: &Client<'_>,
    here: &Here<'_>,
    id: &str,
    name: &str,
) -> Result<Vec<Block>, Problem> {
    let (at, change) = (encode(id), may_change(here));
    let got = c.each(&[
        format!("thing?nid={at}"),
        format!("homeof?target={at}"),
        format!("kindof?target={at}"),
    ]);
    let mut got = got.into_iter();
    let v = got.next().unwrap_or(Err(Problem::Unreachable))?;
    let home = got.next().and_then(Result::ok).unwrap_or_default();
    let kind = got.next().and_then(Result::ok).unwrap_or_default();
    let e = &v["entity"];
    let mut b = vec![Block::Note(join([
        thing_kind("topic", s(e, "type")),
        format!("comes up {}", times(n(&v, "mentions"))),
        format!("in {}", count(n(&v, "recordings"), "file")),
    ]))];
    let about = [s(e, "description"), s(e, "profile")]
        .into_iter()
        .find(|t| !t.is_empty())
        .unwrap_or_default();
    if !about.is_empty() {
        b.push(text_card("About", about));
    }
    let entity = n(e, "id");
    let mut top = Vec::new();
    if change {
        let set = || Tell::call("PATCH", format!("thing?id={entity}"), json!({}));
        top.extend([
            chip(
                "Rename",
                None,
                false,
                write("Its name", "Name", name, false, set(), "name"),
            ),
            chip(
                "Describe",
                None,
                false,
                write(
                    "What it is",
                    "What it is",
                    s(e, "description"),
                    true,
                    set(),
                    "description",
                ),
            ),
        ]);
    }
    top.extend(home_chip(id, &home["home"], change));
    if change {
        let is = s(&kind["kind"], "name");
        let label = if is.is_empty() {
            "Kind".to_string()
        } else {
            format!("Kind: {is}")
        };
        top.push(chip(
            &label,
            None,
            false,
            Act::Pick {
                title: "What is it?".into(),
                among: Among::Kinds,
                new: false,
                make: None,
                tell: Tell::call("PUT", "kind".into(), json!({"targets": [id]})),
                into: "class_id".into(),
            },
        ));
    }
    if !top.is_empty() {
        b.push(Block::Try(top));
    }
    b.push(crate::fields::later(id.into()));
    let who: Vec<(String, Act)> = list(&v, "said_by")
        .iter()
        .filter(|p| !s(p, "name").is_empty())
        .map(|p| {
            let name = s(p, "name").to_string();
            (name.clone(), Act::Open(Go::Person { name }))
        })
        .collect();
    if !who.is_empty() {
        b.push(head("Who talks about it", ""));
        b.push(Block::Faces(who));
    }
    let links = list(&v, "relations");
    if !links.is_empty() {
        b.push(head("Linked with", ""));
        b.extend(links.iter().take(12).map(|l| {
            let name = s(l, "other_name");
            let act = if l["other_voice"].is_i64() {
                Go::Person { name: name.into() }
            } else {
                Go::Thing {
                    id: format!("e{}", n(l, "other")),
                    name: name.into(),
                }
            };
            Block::Row(plain(
                thing_icon("topic", s(l, "other_type")),
                name,
                s(l, "seen_as").replace('_', " "),
                Act::Open(act),
            ))
        }));
    }
    for f in list(&v, "files") {
        let file = s(f, "name");
        let Some(m) = f["media_id"].as_i64() else {
            continue;
        };
        let open = Act::Open(Go::Item {
            id: format!("m{m}"),
            name: file.into(),
        });
        b.push(Block::Head {
            title: file.into(),
            detail: f["dated"]
                .as_f64()
                .map(|t| here.clock.day(t))
                .unwrap_or_default(),
            link: Some(("Open".into(), open)),
        });
        b.extend(list(f, "items").iter().take(5).map(|x| {
            Block::Row(Row {
                title: s(x, "said_by").into(),
                detail: x["t"].as_f64().map(length).unwrap_or_default(),
                text: crate::recording::marked(s(x, "line"), s(x, "quote")),
                act: x["t"].as_f64().map(|t| Act::Hear {
                    id: format!("m{m}"),
                    name: file.into(),
                    at: t,
                }),
                ..Row::default()
            })
        }));
    }
    b.push(Block::Link {
        label: "On the map in Fusion".into(),
        act: Act::Web(format!("/graph/node/{at}")),
    });
    Ok(b)
}

// ---- a person

/// What can be changed about somebody.
pub(crate) fn person_top(home: &Value, id: Option<i64>, name: &str, change: bool) -> Vec<Block> {
    let mut all = Vec::new();
    if change {
        all.extend([
            chip(
                "Rename",
                None,
                false,
                write(
                    "Their name",
                    "Name",
                    name,
                    false,
                    Tell::call("POST", format!("rename?name={}", encode(name)), json!({})),
                    "to",
                ),
            ),
            chip(
                "Same person as…",
                None,
                false,
                Act::Pick {
                    title: format!("Who else is {name}?"),
                    among: Among::People,
                    new: false,
                    make: None,
                    tell: Tell::call("POST", "merge".into(), json!({"into": name})),
                    into: "names[]".into(),
                },
            ),
        ]);
    }
    if let Some(id) = id {
        all.extend(home_chip(&format!("v{id}"), &home["home"], change));
    }
    if all.is_empty() {
        return Vec::new();
    }
    vec![Block::Try(all)]
}

/// The words somebody says most.
pub(crate) fn says(v: &Value) -> Vec<Block> {
    let words: Vec<&str> = list(v, "words")
        .iter()
        .take(12)
        .map(|w| s(w, "word"))
        .collect();
    if words.is_empty() {
        return Vec::new();
    }
    vec![
        head("Says most", ""),
        Block::Try(
            words
                .into_iter()
                .map(|w| chip(w, None, false, Act::Open(Go::results(w))))
                .collect(),
        ),
    ]
}

/// The merges into somebody, each to take back.
pub(crate) fn merged(v: &Value, change: bool) -> Vec<Block> {
    let all: Vec<&Value> = v
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| n(m, "still") + n(m, "links_still") > 0)
        .collect();
    if all.is_empty() || !change {
        return Vec::new();
    }
    let mut b = vec![head("Also known as", "Merged into them")];
    b.extend(all.into_iter().map(|m| {
        let name = s(m, "name");
        Block::Row(Row {
            lead: Lead::Letter(first_letter(name)),
            title: name.into(),
            buttons: vec![button(
                "Take out",
                false,
                Act::Tell(Tell::call(
                    "POST",
                    format!("unmerge?id={}", n(m, "id")),
                    json!({}),
                )),
            )],
            ..Row::default()
        })
    }));
    b
}

// ---- catching up

/// How long it's been: "5 days", "3 weeks", "4 months".
fn stretch(days: u64) -> String {
    match days {
        0..=13 => count(days, "day"),
        14..=59 => count((days + 3) / 7, "week"),
        _ => count((days + 15) / 30, "month"),
    }
}

fn since(p: &Value) -> String {
    match p["since"].as_u64() {
        None => String::new(),
        Some(0) => "Talked today".into(),
        Some(1) => "Talked yesterday".into(),
        Some(d) => format!("Talked {} ago", stretch(d)),
    }
}

pub(crate) fn catch_up(c: &Client<'_>) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", "catchup", None)?;
    let mut b = vec![Block::Note(
        "What you said you'd do for people, what they said they'd do for you, and what to ask about. Found on your computer, by rules.".into(),
    )];
    // (whose Fusion it is, is a setting: a device changes none)
    if v["me_known"] != true {
        b.push(Block::Note(
            "Fusion doesn't know yet which of the voices is yours.".into(),
        ));
        b.push(Block::Link {
            label: "Tell it in Fusion".into(),
            act: Act::Web("/catch-up".into()),
        });
    }
    let all = list(&v, "people");
    if all.is_empty() && v["me_known"] == true {
        b.push(Block::Note(
            "Nothing to catch up on. Once you've recorded a talk with someone, they show up here."
                .into(),
        ));
    }
    b.extend(all.iter().map(|p| {
        let name = s(p, "name");
        Block::Row(Row {
            lead: Lead::Letter(first_letter(name)),
            title: name.into(),
            detail: join([
                since(p),
                match n(p, "mine") {
                    0 => String::new(),
                    k => format!("{} for you to do", count(k, "thing")),
                },
                match n(p, "news") {
                    0 => String::new(),
                    k => format!("{k} to ask about"),
                },
            ]),
            text: match s(&p["first"], "text") {
                "" => Vec::new(),
                t => vec![Span::plain(t)],
            },
            act: Some(Act::Open(Go::CatchUpWith { name: name.into() })),
            ..Row::default()
        })
    }));
    Ok(b)
}

fn promise(i: &Value, name: &str, change: bool) -> Block {
    let id = n(i, "id");
    let (kind, state) = (s(i, "kind"), s(i, "state"));
    let set = |to: &str| Tell::call("PATCH", format!("caught?id={id}"), json!({"state": to}));
    let done = state == "done";
    let act = |label: &str, to: &str, said: &str| -> Button {
        button(
            label,
            to == "done",
            Act::Do {
                tell: set(to),
                said: said.into(),
                undo: Some(set(state)),
            },
        )
    };
    let title = s(i, "title");
    let hear = i["recording"]
        .as_i64()
        .zip(i["t"].as_f64())
        .map(|(m, t)| Act::Hear {
            id: format!("m{m}"),
            name: title.into(),
            at: t,
        });
    let mut text = Vec::new();
    if !s(i, "quote").is_empty() {
        text.push(Span::plain(format!("“{}”", s(i, "quote"))));
    }
    if !done && !s(&i["maybe_done"], "quote").is_empty() {
        text.push(Span::plain(format!(
            "\nThis may be done: “{}”",
            s(&i["maybe_done"], "quote")
        )));
    }
    Block::Row(Row {
        lead: if hear.is_some() {
            Lead::Play
        } else {
            Lead::Icon("note.text")
        },
        lead_act: hear,
        title: s(i, "text").into(),
        detail: match s(i, "due") {
            "" => String::new(),
            d if i["late"] == true => format!("Was for {d}"),
            d => format!("For {d}"),
        },
        text,
        buttons: match (change, done) {
            (false, _) => Vec::new(),
            (true, true) => vec![act("Put back", "open", "Put back")],
            (true, false) => {
                let mut all = vec![act(
                    match (s(i, "side"), kind) {
                        ("theirs", _) => "They did this",
                        (_, "news") => "I asked",
                        _ => "Done",
                    },
                    "done",
                    "Marked as done",
                )];
                if i["recording"].is_i64() {
                    all.push(act(
                        if kind == "news" {
                            "Nothing to ask"
                        } else {
                            "Not a promise"
                        },
                        "no",
                        "Taken off",
                    ));
                } else {
                    all.push(button(
                        "Delete",
                        false,
                        Act::Sure {
                            title: "Delete this?".into(),
                            detail: format!("You wrote it about {name}."),
                            button: "Delete".into(),
                            tell: Tell::call("DELETE", format!("caught?id={id}"), Value::Null),
                        },
                    ));
                }
                all
            }
        },
        ..Row::default()
    })
}

pub(crate) fn catch_up_with(
    c: &Client<'_>,
    clock: &Clock,
    name: &str,
    change: bool,
) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", &format!("catchupwith?name={}", encode(name)), None)?;
    let mut b = vec![Block::Note(join([
        match since(&v) {
            t if t.is_empty() => "You haven't recorded a talk yet".into(),
            t => t,
        },
        match v["every"].as_f64() {
            Some(d) if d >= 1.0 => format!("usually every {}", stretch(d.round() as u64)),
            _ => String::new(),
        },
    ]))];
    let mut top = vec![chip(
        "Their page",
        None,
        false,
        Act::Open(Go::Person { name: name.into() }),
    )];
    if change {
        for (label, hint, kind, side) in [
            (
                "I said I would…",
                "Lend them the tent",
                "promise",
                Some("mine"),
            ),
            (
                "They said they would…",
                "Send the photos",
                "promise",
                Some("theirs"),
            ),
            ("Remember…", "Allergic to nuts", "note", None),
        ] {
            top.push(chip(
                label,
                None,
                false,
                write(
                    label.trim_end_matches('…'),
                    hint,
                    "",
                    true,
                    Tell::call(
                        "POST",
                        "caught".into(),
                        json!({"person": name, "kind": kind, "side": side}),
                    ),
                    "text",
                ),
            ));
        }
    }
    b.push(Block::Try(top));
    let empty = b.len();
    for (part, title) in [
        ("mine", "You said you would".to_string()),
        ("theirs", format!("{name} said they would")),
        ("news", "To ask about".into()),
        ("notes", "To remember".into()),
        ("done", "Done".into()),
    ] {
        let these = list(&v, part);
        if !these.is_empty() {
            b.push(head(&title, ""));
            b.extend(these.iter().map(|i| promise(i, name, change)));
        }
    }
    if b.len() == empty {
        b.push(Block::Note(format!("Nothing open with {name}.")));
    }
    let talks = list(&v, "talks");
    if !talks.is_empty() {
        b.push(head("When you talked", ""));
        b.extend(talks.iter().map(|t| {
            let title = match s(t, "title") {
                "" => "A talk",
                x => x,
            };
            Block::Row(Row {
                lead: Lead::Icon(if t["recording"].is_i64() {
                    "waveform"
                } else {
                    "envelope"
                }),
                title: title.into(),
                detail: join([
                    t["at"].as_f64().map(|a| clock.day(a)).unwrap_or_default(),
                    list(t, "about")
                        .iter()
                        .map(|a| s(a, "name"))
                        .take(4)
                        .collect::<Vec<_>>()
                        .join(", "),
                ]),
                act: t["recording"].as_i64().map(|m| {
                    Act::Open(Go::Item {
                        id: format!("m{m}"),
                        name: title.into(),
                    })
                }),
                ..Row::default()
            })
        }));
    }
    Ok(b)
}

/// Files by one of the search's own filters (`collection=…`), newest first, for a page about it.
pub(crate) fn files(
    c: &Client<'_>,
    clock: &Clock,
    with: &str,
    page: usize,
) -> Result<Vec<Block>, Problem> {
    let mut with = with;
    if let Some(of) = with.strip_prefix(THINGS) {
        let (id, name) = of.split_once('&').unwrap_or((of, ""));
        match things(c, clock, id, page) {
            // (a computer that isn't up to date yet: its files, by the search)
            Err(_) if !name.is_empty() => with = name,
            r => return r,
        }
    }
    let v = c.json(
        "GET",
        &format!("search?q=&{with}&sort=newest&page={page}&per=30"),
        None,
    )?;
    let (pictures, rest): (Vec<&Value>, Vec<&Value>) = list(&v, "results")
        .iter()
        .partition(|r| s(r, "type") == "picture");
    let mut b = Vec::new();
    if page == 1 {
        b.push(head("In it", &count(n(&v, "total"), "file")));
    }
    b.extend(
        rest.into_iter()
            .map(|r| Block::Row(crate::screens::file_row(r, clock, true))),
    );
    let shown: Vec<Picture> = crate::screens::shown(&pictures);
    if !shown.is_empty() {
        b.push(Block::Pictures(shown));
    }
    if v["more"] == true {
        b.push(Block::More(Go::Files {
            with: with.into(),
            page: page + 1,
        }));
    }
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_of_fusions_opens_here_when_there_is_a_screen_for_it() {
        let web = |at: &str| Act::Web(at.into());
        for (at, act) in [
            (
                "/file/12",
                Act::Open(Go::Item {
                    id: "m12".into(),
                    name: "Tea".into(),
                }),
            ),
            (
                "/resource/x7",
                Act::Open(Go::Item {
                    id: "x7".into(),
                    name: "Tea".into(),
                }),
            ),
            // (an alert's title isn't the person's name)
            (
                "/people/Sana%20Khan",
                Act::Open(Go::Person {
                    name: "Sana Khan".into(),
                }),
            ),
            (
                "/homes/needs",
                Act::Open(Go::ReviewOf {
                    part: "homes".into(),
                }),
            ),
            (
                "/homes/3",
                Act::Open(Go::InHome {
                    id: 3,
                    name: "Tea".into(),
                }),
            ),
            (
                "/graph/node/e5",
                Act::Open(Go::Thing {
                    id: "e5".into(),
                    name: "Tea".into(),
                }),
            ),
            ("/people?show=faces", web("/people?show=faces")),
            ("/settings/models", web("/settings/models")),
            ("/workflows/runs/9", web("/workflows/runs/9")),
        ] {
            assert_eq!(follow(at, "Tea"), act, "{at}");
        }
    }
}
