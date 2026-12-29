//! Files (ADR-194): the folders on the computer as they are there, what's starred, and the trash.

use serde_json::{Value, json};

use crate::client::{Client, Problem};
use crate::offline;
use crate::page::{Act, Among, Block, Button, Go, Lead, Row, Tell};
use crate::recording::write;
use crate::screens::{Here, button, chip, file_row, join, list, may_change, n, s, size};
use crate::text::encode;
use crate::when::count;

fn open(path: &str, name: &str) -> Go {
    Go::Folder {
        path: path.into(),
        name: name.into(),
        from: 0,
    }
}

fn tell(what: &str, body: Value) -> Tell {
    Tell::call("POST", what.into(), body)
}

/// What fetches a file: by itself where Fusion knows it, so one that was moved is still found.
fn fetches(x: &Value, path: &str) -> String {
    match s(x, "ref") {
        "" => format!("save?path={}", encode(path)),
        r => format!("file?id={}", encode(r)),
    }
}

/// What may be done with a file or folder, behind its three dots.
fn menu(x: &Value, here: &Here<'_>) -> Vec<Button> {
    let (name, folder) = (s(x, "name"), x["folder"] == true);
    let mut m = Vec::new();
    let of = match x["path"].as_str() {
        Some(p) => json!({"paths": [p]}),
        None => json!({"refs": [x["ref"]]}),
    };
    if let Some(p) = x["path"].as_str().filter(|_| !folder) {
        m.push(button(
            "Share or save it",
            false,
            Act::Send {
                call: format!("save?path={}", encode(p)),
                name: name.into(),
            },
        ));
        let (label, act) = offline::switch(here, fetches(x, p), name);
        m.push(button(label, false, act));
    }
    if !may_change(here) {
        return m;
    }
    let star = |on: bool| {
        let mut b = of.clone();
        b["on"] = json!(on);
        tell("star", b)
    };
    let on = x["starred"] == true;
    m.push(button(
        if on { "Take the star off" } else { "Star" },
        false,
        Act::Do {
            tell: star(!on),
            said: if on { "Star taken off" } else { "Starred" }.into(),
            undo: Some(star(on)),
        },
    ));
    if let Some(p) = x["path"].as_str() {
        m.push(button(
            "Rename",
            false,
            write(
                "What should it be called?",
                "",
                name,
                false,
                tell("refile", json!({"path": p})),
                "name",
            ),
        ));
        m.push(button(
            "Move",
            false,
            Act::Pick {
                title: format!("Move {name} to"),
                among: Among::Folders,
                new: false,
                make: None,
                tell: tell("move", of.clone()),
                into: "to".into(),
            },
        ));
        m.push(button(
            "Move to the trash",
            false,
            Act::Do {
                tell: tell("trash", of.clone()),
                said: "Moved to the trash".into(),
                undo: Some(tell("restore", of)),
            },
        ));
    }
    m
}

fn row(x: &Value, here: &Here<'_>) -> Row {
    let clock = &here.clock;
    let (name, folder, which) = (s(x, "name"), x["folder"] == true, s(x, "ref"));
    let mut r = if folder {
        Row {
            lead: Lead::Icon("folder"),
            act: x["path"].as_str().map(|p| Act::Open(open(p, name))),
            ..Row::default()
        }
    } else if which.is_empty() {
        // (nothing has read it yet, so there's no page of it to open)
        Row {
            lead: Lead::Icon("doc"),
            act: x["path"].as_str().map(|p| Act::Send {
                call: format!("save?path={}", encode(p)),
                name: name.into(),
            }),
            ..Row::default()
        }
    } else {
        let kind = match s(x, "kind") {
            "audio" => "recording",
            "image" => "picture",
            "webpage" => "page",
            k => k,
        };
        file_row(
            &json!({"ref": which, "type": kind, "title": name, "name": name, "image": x["image"], "duration": x["duration"]}),
            clock,
            true,
        )
    };
    r.title = name.into();
    r.detail = join([
        if x["starred"] == true {
            "Starred".into()
        } else {
            String::new()
        },
        match s(x, "in") {
            "" => String::new(),
            f => format!("in {f}"),
        },
        x["changed"]
            .as_f64()
            .map(|a| clock.day(a))
            .unwrap_or_default(),
        if folder {
            String::new()
        } else {
            size(n(x, "size"))
        },
    ]);
    r.menu = menu(x, here);
    r
}

/// The folders there are, with what's starred and the trash.
pub(crate) fn places(c: &Client<'_>) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", "places", None)?;
    let mut b = vec![Block::Try(vec![
        chip("Starred", None, false, Act::Open(Go::Starred)),
        chip("Trash", None, false, Act::Open(Go::Trash)),
        chip("On this device", None, false, Act::Open(Go::Offline)),
    ])];
    b.extend(list(&v, "places").iter().map(|p| {
        let here = p["here"] == true;
        Block::Row(Row {
            lead: Lead::Icon("folder"),
            title: s(p, "name").into(),
            detail: match (here, s(p, "kind")) {
                (false, _) => "Its disk isn't connected to your computer",
                (_, "mine") => "What you add by hand",
                (_, "devices") => "What this and your other devices sent",
                _ => "",
            }
            .into(),
            act: here.then(|| Act::Open(open(s(p, "path"), s(p, "name")))),
            ..Row::default()
        })
    }));
    Ok(b)
}

pub(crate) fn folder(
    c: &Client<'_>,
    here: &Here<'_>,
    path: &str,
    from: usize,
) -> Result<Vec<Block>, Problem> {
    let v = c.json(
        "GET",
        &format!("folder?path={}&from={from}", encode(path)),
        None,
    )?;
    let items = list(&v, "items");
    let mut b = Vec::new();
    if from == 0 && may_change(here) {
        b.push(Block::Try(vec![
            chip(
                "Add here",
                None,
                false,
                Act::Menu {
                    title: format!("Add to {}", s(&v, "name")),
                    choices: vec![
                        button("Photos and videos", false, Act::Photos),
                        button("Files from this device", false, Act::Files),
                        button("Take a photo", false, Act::Camera),
                        button("Scan paper", false, Act::Scan),
                    ],
                },
            ),
            chip(
                "New folder",
                None,
                false,
                write(
                    "New folder",
                    "Taxes 2026",
                    "",
                    false,
                    tell("folder", json!({"in": path})),
                    "name",
                ),
            ),
        ]));
    }
    if from == 0 && items.is_empty() {
        b.push(Block::Note("Nothing in this folder yet.".into()));
    }
    b.extend(items.iter().map(|x| Block::Row(row(x, here))));
    let next = from + items.len();
    if !items.is_empty() && (next as u64) < n(&v, "total") {
        b.push(Block::More(Go::Folder {
            path: path.into(),
            name: s(&v, "name").into(),
            from: next,
        }));
    }
    Ok(b)
}

pub(crate) fn starred(c: &Client<'_>, here: &Here<'_>) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", "starred", None)?;
    let items = list(&v, "items");
    if items.is_empty() {
        return Ok(vec![Block::Note(
            "Nothing starred yet. Star a file or folder you use often, and it's here.".into(),
        )]);
    }
    Ok(items.iter().map(|x| Block::Row(row(x, here))).collect())
}

pub(crate) fn trash(c: &Client<'_>, here: &Here<'_>) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", "trash", None)?;
    let items = list(&v, "items");
    if items.is_empty() {
        return Ok(vec![Block::Note("The trash is empty.".into())]);
    }
    let mut b = vec![Block::Note(format!(
        "What's here is deleted for good {} after it came in.",
        count(n(&v, "days"), "day")
    ))];
    b.extend(items.iter().map(|x| {
        Block::Row(Row {
            lead: Lead::Icon(if x["folder"] == true { "folder" } else { "doc" }),
            title: s(x, "name").into(),
            detail: join([
                match s(x, "from") {
                    "" => String::new(),
                    f => format!("was in {f}"),
                },
                x["until"]
                    .as_f64()
                    .map(|a| format!("until {}", here.clock.day(a)))
                    .unwrap_or_default(),
            ]),
            buttons: if may_change(here) {
                vec![button(
                    "Put back",
                    false,
                    Act::Do {
                        tell: tell("restore", json!({"entries": [x["id"]]})),
                        said: "Put back".into(),
                        undo: None,
                    },
                )]
            } else {
                Vec::new()
            },
            ..Row::default()
        })
    }));
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::account;
    use crate::when::Clock;

    const CLOCK: Clock = Clock {
        now: 1_798_416_000, // 2026-12-28, midnight
        offset: |_| 0,
    };

    fn on<T>(change: bool, f: impl FnOnce(&Here<'_>) -> T) -> T {
        let a = crate::client::Account {
            change,
            ..account()
        };
        f(&Here {
            account: Some(&a),
            clock: CLOCK,
            waiting: &[],
            offline: &[],
        })
    }

    fn labels(r: &Row) -> Vec<&str> {
        r.menu.iter().map(|b| b.label.as_str()).collect()
    }

    #[test]
    fn a_file_opens_moves_and_goes_to_the_trash_only_where_the_phone_may() {
        let x = json!({"path": "/home/ada/Trip/hotel.pdf", "name": "hotel.pdf", "folder": false, "size": 2048, "changed": 1_798_416_000.0,
            "kind": "document", "ref": "x7", "title": "", "starred": true, "image": null});
        let r = on(true, |h| row(&x, h));
        assert_eq!(r.title, "hotel.pdf");
        assert!(
            r.detail.starts_with("Starred, 28 December 2026, "),
            "{}",
            r.detail
        );
        assert!(matches!(&r.act, Some(Act::Open(Go::Item { id, .. })) if id == "x7"));
        assert_eq!(
            labels(&r),
            [
                "Share or save it",
                "Keep on this device",
                "Take the star off",
                "Rename",
                "Move",
                "Move to the trash"
            ]
        );
        assert!(matches!(&r.menu[5].act, Act::Do { undo: Some(u), .. }
            if *u == tell("restore", json!({"paths": ["/home/ada/Trip/hotel.pdf"]}))));
        assert_eq!(
            labels(&on(false, |h| row(&x, h))),
            ["Share or save it", "Keep on this device"]
        );
        assert!(matches!(&r.menu[1].act, Act::Keep { call, .. } if call == "file?id=x7"));
    }

    #[test]
    fn a_folder_opens_and_a_file_nothing_has_read_is_shared() {
        let x = json!({"path": "/home/ada/Trip", "name": "Trip", "folder": true, "size": null, "changed": null, "kind": "folder",
            "ref": null, "starred": false, "image": null});
        let r = on(false, |h| row(&x, h));
        assert_eq!(r.act, Some(Act::Open(open("/home/ada/Trip", "Trip"))));
        assert!(r.menu.is_empty() && r.detail.is_empty());
        let x = json!({"path": "/home/ada/a b.key", "name": "a b.key", "folder": false, "kind": "file", "ref": null});
        assert!(
            matches!(on(false, |h| row(&x, h)).act, Some(Act::Send { call, .. }) if call == "save?path=%2Fhome%2Fada%2Fa%20b.key")
        );
    }
}
