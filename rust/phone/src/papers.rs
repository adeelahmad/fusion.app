//! Documents about people and what's expiring, and who is what to whom (ADR-148). Fusion says what a paper is; its
//! owner files it with a tap. A hidden number (a passport's) isn't in what Fusion answers: it's read off the file.

use serde_json::{Value, json};

use crate::client::{Client, Problem};
use crate::page::{Act, Among, Block, Button, Go, Lead, Row, Span, State, Tell};
use crate::recording::write;
use crate::screens::{Here, button, chip, entry, head, join, list, may_change, n, s};
use crate::text::encode;
use crate::when::{Clock, count};

fn names(p: &Value) -> Vec<String> {
    list(p, "people")
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

/// `OMAR RIVERS` as a name is written.
fn as_name(t: &str) -> String {
    if t.chars().any(char::is_lowercase) {
        return t.into();
    }
    let mut start = true;
    t.chars()
        .map(|c| {
            let c = if start {
                c.to_string()
            } else {
                c.to_lowercase().collect()
            };
            start = c.ends_with([' ', '-', '\'']);
            c
        })
        .collect()
}

/// Whose it would be: those Fusion knows, else the name written on it.
fn whose(p: &Value) -> Vec<String> {
    let known = names(p);
    if !known.is_empty() {
        return known;
    }
    let on = list(p, "unknown")
        .first()
        .and_then(Value::as_str)
        .or_else(|| {
            list(p, "fields")
                .iter()
                .find(|f| s(f, "key") == "name")
                .and_then(|f| f["value"].as_str())
        });
    on.filter(|t| !t.is_empty())
        .map(as_name)
        .into_iter()
        .collect()
}

/// `Expires in 40 days`, `Expired 3 months ago`; nothing for one without a last day.
fn expiry(p: &Value, clock: &Clock) -> String {
    let (Some(day), Some(left)) = (p["expires"].as_str(), p["days_left"].as_i64()) else {
        return String::new();
    };
    let on = || date(day, clock);
    let far = |d: u64| match d {
        0..60 => Some(count(d, "day")),
        60..700 => Some(count((d as f64 / 30.4).round() as u64, "month")),
        _ => None,
    };
    let d = left.unsigned_abs();
    match left {
        0 => "Expires today".into(),
        ..0 => far(d).map_or_else(
            || format!("Expired {}", on()),
            |t| format!("Expired {t} ago"),
        ),
        1..=400 => far(d).map_or_else(
            || format!("Expires {}", on()),
            |t| format!("Expires in {t}"),
        ),
        _ => format!("Expires {}", on()),
    }
}

/// `2027-03-04` as `4 March 2027`; anything else as it is.
fn date(day: &str, clock: &Clock) -> String {
    let part = |i: usize| day.split('-').nth(i).and_then(|t| t.parse::<i64>().ok());
    let (Some(y), Some(m @ 1..=12), Some(d @ 1..=31)) = (part(0), part(1), part(2)) else {
        return day.into();
    };
    // (days since 1970-01-01: Howard Hinnant's days_from_civil; a calendar day has no time zone)
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Clock {
        now: clock.now,
        offset: |_| 0,
    }
    .day((days * 86400) as f64)
}

fn called(p: &Value) -> &str {
    // (a scan's own name, `scan0001`, says less than what it is)
    [
        s(p, "own_title"),
        s(p, "type_name"),
        s(p, "title"),
        s(p, "name"),
    ]
    .into_iter()
    .find(|t| !t.is_empty())
    .unwrap_or("Document")
}

fn open(p: &Value) -> Act {
    Act::Open(Go::Item {
        id: s(p, "ref").into(),
        name: called(p).into(),
    })
}

fn state(p: &Value, body: Value) -> Tell {
    Tell::call("POST", format!("paperis?id={}", encode(s(p, "ref"))), body)
}

fn change(p: &Value, body: Value) -> Tell {
    Tell::call("PUT", format!("paper?id={}", encode(s(p, "ref"))), body)
}

fn whose_is_it(p: &Value) -> Act {
    Act::Pick {
        title: "Whose is it?".into(),
        among: Among::People,
        new: true,
        make: None,
        tell: change(p, json!({})),
        into: "people[]".into(),
    }
}

/// Somebody it belongs to as well, or not any more.
fn owners(p: &Value) -> Vec<Button> {
    let all = names(p);
    let mut b = vec![button(
        "Someone else’s too",
        false,
        Act::Pick {
            title: "Whose is it as well?".into(),
            among: Among::People,
            new: true,
            make: None,
            tell: change(p, json!({"people": all})),
            into: "people[]".into(),
        },
    )];
    if all.len() > 1 {
        b.extend(all.iter().map(|out| {
            let left: Vec<&String> = all.iter().filter(|x| *x != out).collect();
            button(
                &format!("Not {out}’s"),
                false,
                Act::Tell(change(p, json!({"people": left}))),
            )
        }));
    } else {
        b.push(button("Not theirs: pick who", false, whose_is_it(p)));
    }
    b
}

/// File it as it stands, say whose it is, or leave it out.
fn answers(p: &Value) -> Vec<Button> {
    let who = whose(p);
    let again = || Some(state(p, json!({"state": "waiting"})));
    let mut b = Vec::new();
    if who.is_empty() {
        b.push(button("Say whose it is", true, whose_is_it(p)));
    } else {
        let tell = if s(p, "state") == "waiting" && !names(p).is_empty() {
            state(p, json!({"state": "filed"}))
        } else {
            change(p, json!({"people": who}))
        };
        let took = match s(&p["replaces"], "title") {
            "" => String::new(),
            t => format!(". “{t}” is marked as replaced"),
        };
        b.push(button(
            "File it",
            true,
            Act::Do {
                tell,
                said: format!("Filed under {}{took}", who.join(" and ")),
                undo: again(),
            },
        ));
        b.push(button("Someone else’s", false, whose_is_it(p)));
    }
    if s(p, "state") == "waiting" {
        b.push(button(
            "No",
            false,
            Act::Do {
                tell: state(p, json!({"state": "no"})),
                said: "Left out: you won't be asked about it again".into(),
                undo: again(),
            },
        ));
    }
    b
}

/// A paper Fusion found, asked about on its row.
pub(crate) fn waits(p: &Value, clock: &Clock) -> Row {
    let who = whose(p);
    let new = !who.is_empty() && names(p).is_empty();
    let what = match s(p, "type_name") {
        "" => "document".to_string(),
        t => lower(t),
    };
    Row {
        lead: Lead::Icon("doc.text"),
        title: format!("File this {what}?"),
        detail: join([
            match who.join(" and ") {
                w if w.is_empty() => "Whose isn't clear".into(),
                w if new => format!("{w} (new in People)"),
                w => w,
            },
            s(p, "section_name").into(),
            expiry(p, clock),
            match s(&p["replaces"], "title") {
                "" => String::new(),
                t => format!("takes the place of “{t}”"),
            },
        ]),
        buttons: answers(p),
        act: Some(open(p)),
        ..Row::default()
    }
}

/// `Passport` within a sentence; `ID card` stays.
fn lower(t: &str) -> String {
    let mut c = t.chars();
    match (c.next(), c.clone().next()) {
        (Some(a), Some(z)) if z.is_lowercase() => a.to_lowercase().chain(c).collect(),
        _ => t.into(),
    }
}

/// One that runs out, until its owner has seen it.
pub(crate) fn runs_out(p: &Value, clock: &Clock) -> Row {
    Row {
        lead: Lead::Icon("clock"),
        title: format!(
            "{}: {}",
            names(p).join(" and "),
            match s(p, "type_name") {
                "" => called(p),
                t => t,
            }
        ),
        detail: expiry(p, clock),
        buttons: vec![button(
            "Got it",
            true,
            Act::Do {
                tell: state(p, json!({"seen": true})),
                said: "You'll hear again when it has expired".into(),
                undo: Some(state(p, json!({"seen": false}))),
            },
        )],
        act: Some(open(p)),
        ..Row::default()
    }
}

fn row(p: &Value, clock: &Clock, whose: bool) -> Row {
    let old = p["old"] == true;
    Row {
        lead: Lead::Icon("doc.text"),
        title: called(p).into(),
        detail: join([
            if whose {
                names(p).join(" and ")
            } else {
                String::new()
            },
            s(p, "section_name").into(),
            if old { String::new() } else { expiry(p, clock) },
        ]),
        state: match s(p, "status") {
            _ if old => Some(("Replaced", true)),
            "expired" => Some(("Expired", false)),
            "soon" => Some(("Soon", false)),
            _ => None,
        }
        .map(|(label, good)| State {
            label: label.into(),
            good,
        }),
        act: Some(open(p)),
        ..Row::default()
    }
}

/// The documents: what's to file, then what's filed, by section. `person`: only theirs.
pub(crate) fn page(
    c: &Client<'_>,
    here: &Here<'_>,
    person: &str,
    section: &str,
) -> Result<Vec<Block>, Problem> {
    let (clock, may) = (&here.clock, may_change(here));
    let of = match person {
        "" => String::new(),
        p => format!("&person={}", encode(p)),
    };
    let v = c.json("GET", &format!("papers?state=any{of}"), None)?;
    let all = list(&v, "items");
    let filed: Vec<&Value> = all.iter().filter(|p| s(p, "state") == "filed").collect();
    let waiting: Vec<&Value> = all.iter().filter(|p| s(p, "state") == "waiting").collect();
    let mut b = Vec::new();
    if section.is_empty() && !waiting.is_empty() && may {
        let sure: Vec<&str> = waiting
            .iter()
            .filter(|p| !names(p).is_empty())
            .map(|p| s(p, "ref"))
            .collect();
        b.push(Block::Head {
            title: "To file".into(),
            detail: count(waiting.len() as u64, "document"),
            link: (sure.len() > 1).then(|| {
                let several = |state: &str| {
                    Tell::call(
                        "POST",
                        "papersare".into(),
                        json!({"ids": sure, "state": state}),
                    )
                };
                (
                    "File all".into(),
                    Act::Do {
                        tell: several("filed"),
                        said: format!("{} filed", count(sure.len() as u64, "document")),
                        undo: Some(several("waiting")),
                    },
                )
            }),
        });
        b.extend(waiting.iter().map(|p| Block::Row(waits(p, clock))));
    }
    let sections = list(&v, "sections");
    let go = |id: &str| {
        Act::Swap(Go::Papers {
            person: person.into(),
            section: id.into(),
        })
    };
    if sections.len() > 1 || !section.is_empty() {
        let mut chips = vec![chip(
            "All",
            Some(filed.len() as u64),
            section.is_empty(),
            go(""),
        )];
        chips.extend(sections.iter().map(|x| {
            let id = s(x, "id");
            chip(s(x, "name"), Some(n(x, "count")), id == section, go(id))
        }));
        b.push(Block::Sections(chips));
    }
    let (old, now): (Vec<&Value>, Vec<&Value>) = filed
        .into_iter()
        .filter(|p| section.is_empty() || s(p, "section") == section)
        .partition(|p| p["old"] == true);
    if now.is_empty() && old.is_empty() {
        b.push(Block::Note(if waiting.is_empty() || !may {
            "No documents here yet. Scan a passport, a school report or a lease in Capture: Fusion says what it is and whose, and you file it with a tap.".into()
        } else {
            "Nothing filed yet.".into()
        }));
    }
    b.extend(
        now.iter()
            .map(|p| Block::Row(row(p, clock, person.is_empty()))),
    );
    if !old.is_empty() {
        b.push(head("Old and replaced", ""));
        b.extend(
            old.iter()
                .map(|p| Block::Row(row(p, clock, person.is_empty()))),
        );
    }
    if may {
        b.push(Block::Tiles(vec![crate::page::Tile {
            icon: "doc.viewfinder",
            title: "Scan a paper".into(),
            detail: "Fusion reads it and says what it is".into(),
            main: false,
            act: Act::Scan,
        }]));
        if person.is_empty() {
            b.push(Block::Link {
                label: "Look through my files for documents".into(),
                act: Act::Do {
                    tell: Tell::call("POST", "paperlook".into(), json!({})),
                    said: "Looked through your files".into(),
                    undo: None,
                },
            });
        }
    }
    Ok(b)
}

/// What a file is as a document, on its own page; nothing for one that isn't any.
pub(crate) fn part(c: &Client<'_>, here: &Here<'_>, id: &str) -> Result<Vec<Block>, Problem> {
    let (clock, may) = (&here.clock, may_change(here));
    let p = c.json("GET", &format!("paper?id={}", encode(id)), None)?;
    let (is, kind) = (s(&p, "state"), s(&p, "type_name"));
    if is != "filed" && (kind.is_empty() || is == "no" || !may) {
        return Ok(Vec::new());
    }
    if is != "filed" {
        return Ok(vec![Block::Row(Row {
            act: None,
            ..waits(&p, clock)
        })]);
    }
    let mut b = vec![Block::Head {
        title: match kind {
            "" => "Document".into(),
            k => k.into(),
        },
        detail: s(&p, "section_name").into(),
        link: None,
    }];
    if p["old"] == true {
        b.push(match s(&p["replaced_by"], "title") {
            "" => Block::Note("An old one.".into()),
            t => Block::Row(Row {
                lead: Lead::Icon("arrow.right"),
                title: "Replaced by a newer one".into(),
                detail: t.into(),
                act: Some(open(&p["replaced_by"])),
                ..Row::default()
            }),
        });
    } else if p["due"] == true && may {
        b.push(Block::Row(Row {
            act: None,
            ..runs_out(&p, clock)
        }));
    }
    b.push(Block::Faces(
        names(&p)
            .into_iter()
            .map(|name| (name.clone(), Act::Open(Go::Person { name })))
            .collect(),
    ));
    for f in list(&p, "fields") {
        let value = f["value"].as_str().unwrap_or_default();
        let hidden = f["hidden"] == true;
        if value.is_empty() && !hidden {
            continue;
        }
        let value = if s(f, "kind") == "date" {
            date(value, clock)
        } else {
            value.into()
        };
        b.push(Block::Row(Row {
            title: s(f, "label").into(),
            detail: if hidden {
                "Hidden: open the file to read it".into()
            } else {
                value.clone()
            },
            act: (!hidden).then_some(Act::Copy(value)),
            ..Row::default()
        }));
    }
    if !s(&p, "note").is_empty() {
        b.push(Block::Card {
            title: "Note".into(),
            link: None,
            text: vec![Span::plain(s(&p, "note"))],
            pictures: Vec::new(),
            buttons: Vec::new(),
            note: String::new(),
        });
    }
    if may {
        let sections = list(&p, "sections")
            .iter()
            .filter(|x| x["id"] != p["section"])
            .map(|x| {
                button(
                    s(x, "name"),
                    false,
                    Act::Tell(change(&p, json!({"section": x["id"]}))),
                )
            })
            .collect();
        b.push(Block::Try(vec![
            chip(
                "Whose it is",
                None,
                false,
                Act::Menu {
                    title: "Whose it is".into(),
                    choices: owners(&p),
                },
            ),
            chip(
                "Section",
                None,
                false,
                Act::Menu {
                    title: "Put it in".into(),
                    choices: sections,
                },
            ),
            chip(
                "Title",
                None,
                false,
                write(
                    "Its title",
                    "Title",
                    s(&p, "own_title"),
                    false,
                    change(&p, json!({})),
                    "title",
                ),
            ),
            chip(
                "Note",
                None,
                false,
                write(
                    "Note",
                    "Note",
                    s(&p, "note"),
                    true,
                    change(&p, json!({})),
                    "note",
                ),
            ),
            chip(
                "Take it out",
                None,
                false,
                Act::Do {
                    tell: state(&p, json!({"state": "no"})),
                    said: "Not filed as a document any more: the file stays".into(),
                    undo: Some(state(&p, json!({"state": "filed"}))),
                },
            ),
        ]));
    }
    Ok(b)
}

/// What's what to somebody: the tie, the other one's name, and what they are.
fn around<'v>(name: &str, ties: &'v [Value]) -> Vec<(&'v Value, &'v str, &'v str)> {
    ties.iter()
        .filter_map(|t| {
            if s(t, "src_name") == name {
                Some((t, s(t, "dst_name"), s(t, "dst_word")))
            } else if s(t, "dst_name") == name {
                Some((t, s(t, "src_name"), s(t, "src_word")))
            } else {
                None
            }
        })
        .collect()
}

fn upper(t: &str) -> String {
    let mut c = t.chars();
    c.next()
        .map(|a| a.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

fn tie(person: &str, other: &str, word: &str) -> Tell {
    Tell::call(
        "POST",
        "tie".into(),
        json!({"person": person, "other": other, "word": word}),
    )
}

/// What seems to follow from what was said, asked one by one.
fn maybe(v: &Value) -> Vec<Block> {
    let asked = list(v, "maybe");
    if asked.is_empty() {
        return Vec::new();
    }
    let mut b = vec![head("Is this right?", "")];
    b.extend(asked.iter().take(4).map(|m| {
        let (person, other, word) = (s(m, "person"), s(m, "other"), s(m, "word"));
        Block::Row(Row {
            lead: Lead::Icon("person.2"),
            title: format!("Is {other} {person}’s {word}?"),
            detail: s(m, "why").into(),
            buttons: vec![
                button(
                    "Yes",
                    true,
                    Act::Do {
                        tell: tie(person, other, word),
                        said: format!("{other} is {person}’s {word}"),
                        undo: None,
                    },
                ),
                button(
                    "No",
                    false,
                    Act::Do {
                        tell: Tell::call(
                            "POST",
                            "nottie".into(),
                            json!({"person": person, "other": other, "relation": m["relation"]}),
                        ),
                        said: "You won't be asked that again".into(),
                        undo: None,
                    },
                ),
            ],
            ..Row::default()
        })
    }));
    b
}

/// Somebody's ties, each to be taken away, and adding one: what they are, then who.
fn ties(name: &str, v: &Value, may: bool) -> Vec<Block> {
    let mut b: Vec<Block> = around(name, list(v, "ties"))
        .into_iter()
        .map(|(t, other, word)| {
            Block::Row(Row {
                lead: Lead::Letter(crate::screens::first_letter(other)),
                title: other.into(),
                detail: upper(word),
                act: Some(Act::Open(Go::Person { name: other.into() })),
                menu: if may {
                    vec![button(
                        "Remove",
                        false,
                        Act::Do {
                            tell: Tell::call(
                                "DELETE",
                                format!("tie?id={}", n(t, "id")),
                                Value::Null,
                            ),
                            said: format!("{name} and {other} aren't linked any more"),
                            undo: Some(tie(name, other, word)),
                        },
                    )]
                } else {
                    Vec::new()
                },
                ..Row::default()
            })
        })
        .collect();
    let words: Vec<&str> = list(v, "words").iter().filter_map(Value::as_str).collect();
    if may && !words.is_empty() {
        b.push(Block::Link {
            label: format!("Add {name}’s family or friends"),
            act: Act::Menu {
                title: format!("Who are they to {name}?"),
                choices: words
                    .into_iter()
                    .map(|w| {
                        button(
                            &upper(w),
                            false,
                            Act::Pick {
                                title: format!("Who is {name}’s {w}?"),
                                among: Among::People,
                                new: true,
                                make: None,
                                tell: tie(name, "", w),
                                into: "other".into(),
                            },
                        )
                    })
                    .collect(),
            },
        });
    }
    b
}

/// Who is what to whom: everyone, each with what they are to the owner, or to those they're linked with.
pub(crate) fn family(c: &Client<'_>, here: &Here<'_>) -> Result<Vec<Block>, Problem> {
    let may = may_change(here);
    let v = c.json("GET", "family", None)?;
    let all = list(&v, "ties");
    let me = s(&v, "me");
    let mut b = if may { maybe(&v) } else { Vec::new() };
    if all.is_empty() {
        b.push(Block::Note(if me.is_empty() {
            "Nobody linked yet. Open somebody in People, and add their family there.".into()
        } else {
            "Nobody linked yet. Start with someone close: your mother, your partner, a child. A new name is added to People.".into()
        }));
    }
    if !me.is_empty() {
        if !all.is_empty() {
            b.push(head("You", me));
        }
        b.extend(ties(me, &v, may));
    }
    let near: Vec<&str> = around(me, all).iter().map(|x| x.1).collect();
    let rest: Vec<Block> = list(&v, "people")
        .iter()
        .map(|p| (p, s(p, "name")))
        .filter(|(p, name)| p["me"] != true && !near.contains(name))
        .map(|(p, name)| {
            let to: Vec<String> = around(name, all)
                .into_iter()
                .map(|(t, other, _)| {
                    let word = if s(t, "src_name") == name {
                        s(t, "src_word")
                    } else {
                        s(t, "dst_word")
                    };
                    format!("{other}’s {word}")
                })
                .collect();
            Block::Row(Row {
                lead: Lead::Letter(crate::screens::first_letter(name)),
                title: name.into(),
                detail: join([
                    upper(&to.join(", ")),
                    match n(p, "documents") {
                        0 => String::new(),
                        k => count(k, "document"),
                    },
                ]),
                act: Some(Act::Open(Go::Person { name: name.into() })),
                ..Row::default()
            })
        })
        .collect();
    if !rest.is_empty() {
        b.push(head("Also", ""));
        b.extend(rest);
    }
    Ok(b)
}

/// On somebody's page: their documents, and their family. `papers`, `family`: what Fusion answered about them.
pub(crate) fn of_person(name: &str, papers: &Value, family: &Value, here: &Here<'_>) -> Vec<Block> {
    let mut b = Vec::new();
    let has = n(papers, "filed") + n(papers, "waiting");
    if papers.is_object() {
        let more = [
            (n(papers, "due"), "running out"),
            (n(papers, "waiting"), "to file"),
        ]
        .into_iter()
        .filter(|(k, _)| *k > 0)
        .map(|(k, what)| format!("{k} {what}"));
        b.push(entry(
            "doc.text",
            "Documents",
            &match has {
                0 => "Passport, reports, health and more".into(),
                _ => join(
                    [match n(papers, "filed") {
                        0 => String::new(),
                        k => format!("{k} filed"),
                    }]
                    .into_iter()
                    .chain(more),
                ),
            },
            Act::Open(Go::Papers {
                person: name.into(),
                section: String::new(),
            }),
        ));
    }
    if family.is_object() {
        let may = may_change(here);
        let all = ties(name, family, may);
        let asked = if may { maybe(family) } else { Vec::new() };
        if !all.is_empty() {
            b.push(head("Family and others", ""));
            b.extend(all);
        }
        b.extend(asked);
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{account, fake, say};
    use crate::page::Page;
    use crate::screens::load;

    const CLOCK: Clock = Clock {
        now: 1_716_200_000,
        offset: |_| 10 * 3600,
    };

    fn passport(state: &str) -> Value {
        json!({"id": 7, "ref": "x7", "state": state, "type": "passport", "type_name": "Passport", "title": "scan.pdf",
            "section": "identity", "section_name": "Identity", "people": ["Omar"], "expires": "2024-08-28", "days_left": 100,
            "status": "soon", "due": state == "filed", "old": false, "replaces": {"ref": "x3", "title": "Old passport"},
            "sections": [{"id": "identity", "name": "Identity"}, {"id": "visas", "name": "Visas and travel"}],
            "fields": [{"key": "number", "label": "Number", "kind": "id", "value": null, "hidden": true},
                       {"key": "expires", "label": "Expires", "kind": "date", "value": "2024-08-28", "hidden": false}]})
    }

    fn shown(go: &Go) -> Page {
        let http = fake(|c| {
            let path = c.url.split_once("/phone/v1/").unwrap().1;
            say(
                200,
                &match path.split('?').next().unwrap() {
                    "papers" => {
                        json!({"items": [passport("waiting"), {"ref": "x9", "state": "waiting", "people": [], "unknown": ["HANA RIVERS"]},
                        {"ref": "x4", "title": "Lease", "state": "filed", "section": "home", "people": ["Omar", "Sara"], "old": true}],
                    "sections": [{"id": "home", "name": "Home", "count": 1}], "filed": 1, "waiting": 2, "due": 0})
                    }
                    "paper" => passport("filed"),
                    "family" => {
                        json!({"me": "Ali", "people": [{"name": "Ali", "me": true}, {"name": "Omar", "me": false}, {"name": "Hana", "me": false, "documents": 2}],
                    "ties": [{"id": 5, "src_name": "Ali", "src_word": "father", "dst_name": "Omar", "dst_word": "son"},
                             {"id": 6, "src_name": "Omar", "src_word": "brother", "dst_name": "Hana", "dst_word": "sister"}],
                    "maybe": [{"person": "Hana", "other": "Ali", "word": "father", "relation": "parent_of", "why": "Omar's sister"}],
                    "words": ["mother", "son"]})
                    }
                    _ => Value::Null,
                },
            )
        });
        let a = account();
        let here = Here {
            account: Some(&a),
            clock: CLOCK,
            waiting: &[],
        };
        load(go, &Client::new(&http, &a, "t"), &here).unwrap()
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
    fn a_paper_is_filed_with_a_tap() {
        let p = shown(&Go::Papers {
            person: String::new(),
            section: String::new(),
        });
        let r = rows(&p);
        assert_eq!(r[0].title, "File this passport?");
        assert_eq!(
            r[0].detail,
            "Omar, Identity, Expires in 3 months, takes the place of “Old passport”"
        );
        let Act::Do { tell, said, .. } = &r[0].buttons[0].act else {
            panic!("filed at once")
        };
        assert_eq!(
            *tell,
            Tell::call("POST", "paperis?id=x7".into(), json!({"state": "filed"}))
        );
        assert_eq!(
            said,
            "Filed under Omar. “Old passport” is marked as replaced"
        );
        // a name nobody in People has yet makes that person
        assert_eq!(r[1].title, "File this document?");
        assert_eq!(r[1].detail, "Hana Rivers (new in People)");
        let Act::Do { tell, .. } = &r[1].buttons[0].act else {
            panic!("filed at once")
        };
        assert_eq!(
            *tell,
            Tell::call(
                "PUT",
                "paper?id=x9".into(),
                json!({"people": ["Hana Rivers"]})
            )
        );
        assert_eq!(r[2].state.as_ref().unwrap().label, "Replaced");
    }

    #[test]
    fn a_filed_paper_shows_its_fields_but_no_hidden_number() {
        let p = shown(&Go::Paper { id: "x7".into() });
        let r = rows(&p);
        assert_eq!(r[0].title, "Omar: Passport");
        assert_eq!((r[1].title.as_str(), &r[1].act), ("Number", &None));
        assert!(r[1].detail.starts_with("Hidden"));
        assert_eq!(r[2].detail, "28 August 2024");
        // somebody else is added to those it has
        let Some(Block::Try(chips)) = p.blocks.last() else {
            panic!("what can be changed")
        };
        let Act::Menu { choices, .. } = &chips[0].act else {
            panic!("whose it is")
        };
        let Act::Pick { tell, into, .. } = &choices[0].act else {
            panic!("someone else's too")
        };
        assert_eq!(
            tell.with(into, "Sara"),
            Tell::call(
                "PUT",
                "paper?id=x7".into(),
                json!({"people": ["Omar", "Sara"]})
            )
        );
    }

    #[test]
    fn a_family_is_read_both_ways() {
        let p = shown(&Go::Family);
        let r = rows(&p);
        assert_eq!(r[0].title, "Is Ali Hana’s father?");
        assert_eq!((r[1].title.as_str(), r[1].detail.as_str()), ("Omar", "Son"));
        assert_eq!(
            (r[2].title.as_str(), r[2].detail.as_str()),
            ("Hana", "Omar’s sister, 2 documents")
        );
    }

    #[test]
    fn days_are_said_plainly() {
        let of = |left: i64, day: &str| expiry(&json!({"expires": day, "days_left": left}), &CLOCK);
        assert_eq!(of(0, "2024-05-20"), "Expires today");
        assert_eq!(of(-1, "2024-05-19"), "Expired 1 day ago");
        assert_eq!(of(900, "2026-02-28"), "Expires 28 February 2026");
        assert_eq!(date("2024-02-29", &CLOCK), "29 February 2024");
        assert_eq!(date("2024", &CLOCK), "2024");
        assert_eq!(lower("ID card"), "ID card");
        assert_eq!(as_name("SARA O'NEIL"), "Sara O'Neil");
    }
}
