//! A recording's page: what was said and by whom, its chapters, its summary and notes, and what can be done with them.

use serde_json::{Value, json};

use crate::client::{Client, Problem};
use crate::page::{Act, Block, Button, Chip, Field, Go, Lead, Row, Span, Tell};
use crate::screens::{
    Here, LOOK_ONLY, button, chip, entry, first_letter, head, join, list, may_change, n, s,
};
use crate::text::encode;
use crate::when::{Clock, count, length, talk};

/// How many lines come at once: a day-long recording has thousands.
const LINES: usize = 150;
/// How alike a voice must be to be offered as somebody's, as on the computer.
const LIKELY: f64 = 0.3;

/// Have a recording's sound without its noise made, and wait until it's there. Its call is then
/// [`crate::screens::plays`]'s with `&clean=1`.
pub fn cleaned(c: &Client<'_>, id: &str) -> Result<(), Problem> {
    // (an hour of sound takes minutes)
    for _ in 0..900 {
        let v = c.json("GET", &format!("clean?id={}", encode(number(id))), None)?;
        if v["ready"] == true {
            return Ok(());
        }
        if !s(&v, "error").is_empty() {
            return Err(Problem::Said(s(&v, "error").into()));
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    Err(Problem::Said(
        "Cleaning this takes long. It goes on in Fusion: try again later.".into(),
    ))
}

/// The number in a recording's reference (`m12`).
fn number(id: &str) -> &str {
    id.strip_prefix('m').unwrap_or(id)
}

fn read(c: &Client<'_>, id: &str) -> Result<Value, Problem> {
    let mut v = c.json("GET", &format!("recording?id={}", encode(number(id))), None)?;
    // (a line that was deleted is kept without its words, so it can come back)
    if let Some(lines) = v["segments"].as_array_mut() {
        lines.retain(|l| !s(l, "text").trim().is_empty());
    }
    Ok(v)
}

fn hear(id: &str, name: &str, at: f64) -> Act {
    Act::Hear {
        id: id.into(),
        name: name.into(),
        at,
    }
}

fn button_to(label: &str, act: Act) -> Button {
    button(label, false, act)
}

/// A line that asks for words and sends them.
pub(crate) fn write(
    title: &str,
    hint: &str,
    text: &str,
    long: bool,
    tell: Tell,
    into: &str,
) -> Act {
    Act::Write {
        title: title.into(),
        hint: hint.into(),
        text: text.into(),
        long,
        tell,
        into: into.into(),
    }
}

/// A file's name without its ending.
fn stem(file: &str) -> &str {
    file.rsplit_once('.')
        .map_or(file, |(a, _)| a)
        .trim_matches(' ')
}

/// What can be done with the whole of it, in a line under the play button.
pub(crate) fn actions(here: &Here<'_>, m: i64, name: &str, about: &str) -> Block {
    let export = |label: &str, format: &str, ending: &str| {
        button_to(
            label,
            Act::Send {
                call: format!("export?id={m}&format={format}"),
                name: format!("{}.{ending}", stem(name)),
            },
        )
    };
    let mut all = vec![
        chip(
            "Share or save",
            None,
            false,
            Act::Menu {
                title: "Share or save".into(),
                choices: vec![
                    export("The text", "txt", "txt"),
                    export("PDF", "pdf", "pdf"),
                    export("Text with names and times (Markdown)", "md", "md"),
                    export("Subtitles (SRT)", "srt", "srt"),
                    export("Subtitles for the web (VTT)", "vtt", "vtt"),
                    button_to(
                        "The recording itself",
                        Act::Send {
                            call: format!("export?id={m}&format=audio"),
                            name: name.into(),
                        },
                    ),
                ],
            },
        ),
        chip(
            "Copy the text",
            None,
            false,
            Act::CopyFrom(format!("export?id={m}&format=txt")),
        ),
        chip(
            "Written by AI",
            None,
            false,
            Act::Open(Go::Written {
                id: format!("m{m}"),
                name: name.into(),
            }),
        ),
    ];
    if may_change(here) {
        let meta = || Tell::call("PATCH", format!("about?id={m}"), json!({}));
        all.extend([
            chip(
                "Rename",
                None,
                false,
                write("Its title", "Title", name, false, meta(), "title"),
            ),
            chip(
                "Describe",
                None,
                false,
                write(
                    "What it's about",
                    "What it's about",
                    about,
                    true,
                    meta(),
                    "description",
                ),
            ),
            chip(
                "Undo a change",
                None,
                false,
                Act::Sure {
                    title: "Undo the last change to the text?".into(),
                    detail: "The last correction, deleted line or changed speaker goes back to how it was.".into(),
                    button: "Undo".into(),
                    tell: Tell::call("POST", format!("undo?id={m}"), Value::Null),
                },
            ),
        ]);
    }
    Block::Try(all)
}

/// Somebody who speaks in it.
struct Speaker {
    id: i64,
    label: String,
    /// Their name, or what Fusion calls them until they have one.
    name: String,
    named: bool,
    seconds: f64,
}

fn speakers(v: &Value) -> Vec<Speaker> {
    list(v, "speakers")
        .iter()
        .map(|p| {
            let (label, voice) = (s(p, "label"), s(p, "voice"));
            Speaker {
                id: p["id"].as_i64().unwrap_or(0),
                label: label.into(),
                name: if voice.is_empty() { label } else { voice }.into(),
                // (a voice Fusion made up a name for, "Unknown 4", is still to be named)
                named: !voice.is_empty() && n(p, "auto") == 0,
                seconds: p["seconds"].as_f64().unwrap_or(0.0),
            }
        })
        .collect()
}

/// The page under its play button.
pub(crate) fn page(
    c: &Client<'_>,
    here: &Here<'_>,
    m: i64,
    name: &str,
) -> Result<Vec<Block>, Problem> {
    let id = format!("m{m}");
    let v = read(c, &id)?;
    let change = may_change(here);
    let mut b = Vec::new();
    if let Some(d) = list(&v, "ai_docs")
        .iter()
        .find(|d| s(d, "workflow") == "summary")
        .and_then(|d| d["id"].as_i64())
    {
        // (without it the page still shows the rest)
        if let Ok(d) = c.json("GET", &format!("doc?id={d}"), None) {
            b.push(summary(&d, &id));
        }
    } else if change && !list(&v, "segments").is_empty() {
        b.push(Block::Link {
            label: "Write a summary".into(),
            act: Act::Tell(ask_ai(&id, "summary")),
        });
    }
    b.push(Block::Later {
        go: Go::Chapters {
            id: id.clone(),
            name: name.into(),
        },
        meanwhile: String::new(),
    });
    let all = speakers(&v);
    b.extend(who(c, &v, &all, &id, name, change));
    b.extend(notes(&v, &id, name, change));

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
    b.push(Block::Field {
        words: String::new(),
        hint: "Find in what was said".into(),
        of: Field::Lines,
    });
    b.extend(said(&v, &all, &id, name, change, 0, LINES));
    Ok(b)
}

fn summary(d: &Value, id: &str) -> Block {
    let text = s(d, "content");
    // the part that says it in short: "Overview", "Summary", else what stands before any heading
    let mut parts: Vec<(String, String)> = vec![(String::new(), String::new())];
    for l in text.lines() {
        match heading(l) {
            Some(h) => parts.push((h.to_lowercase(), String::new())),
            None => {
                if let Some((_, t)) = parts.last_mut() {
                    t.push_str(l);
                    t.push('\n');
                }
            }
        }
    }
    parts.retain(|(_, t)| !t.trim().is_empty());
    let short = parts
        .iter()
        .find(|(h, _)| {
            ["overview", "tl;dr", "tldr", "summary"]
                .iter()
                .any(|w| h.contains(w))
        })
        .or(parts.first())
        .map(|(_, t)| stamped(t.trim()).0)
        .unwrap_or_default();
    Block::Card {
        title: "Summary".into(),
        link: d["id"].as_i64().map(|doc| {
            (
                "All of it".into(),
                Act::Open(Go::Doc {
                    doc,
                    name: "Summary".into(),
                    of: id.into(),
                }),
            )
        }),
        text: bold(&short),
        pictures: Vec::new(),
        buttons: Vec::new(),
        note: "Written by AI. Check what matters.".into(),
    }
}

fn who(
    c: &Client<'_>,
    v: &Value,
    all: &[Speaker],
    id: &str,
    name: &str,
    change: bool,
) -> Vec<Block> {
    if all.is_empty() {
        return Vec::new();
    }
    // (only somebody without a name needs to be told whose voice it is like)
    let like = if change && all.iter().any(|p| !p.named) {
        c.json("GET", &format!("alike?id={}", number(id)), None)
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let whole: f64 = all.iter().map(|p| p.seconds).sum::<f64>().max(1.0);
    let mut order: Vec<&Speaker> = all.iter().collect();
    order.sort_by(|a, b| b.seconds.total_cmp(&a.seconds));
    let mut b = vec![head("Who speaks", "")];
    b.extend(order.into_iter().map(|p| {
        let first = list(v, "turns")
            .iter()
            .find(|t| s(t, "label") == p.label)
            .and_then(|t| t["t0"].as_f64());
        let name_it = |who: &str| {
            Tell::call(
                "POST",
                "speaker".into(),
                json!({"ids": [p.id], "name": who}),
            )
        };
        let ask = |title: &str| write(title, "Name", "", false, name_it(""), "name");
        let mut buttons = Vec::new();
        let mut menu = Vec::new();
        if change && !p.named {
            let mut likely: Vec<&str> = list(&like["speakers"][&p.label], "alternatives")
                .iter()
                .filter(|a| a["score"].as_f64().unwrap_or(0.0) >= LIKELY && a["auto"] != true)
                .map(|a| s(a, "name"))
                .take(2)
                .collect();
            likely.dedup();
            buttons.extend(
                likely
                    .iter()
                    .map(|w| button(&format!("It's {w}"), false, Act::Tell(name_it(w)))),
            );
            buttons.push(button("Name them", likely.is_empty(), ask("Who is this?")));
        } else if change {
            menu.push(button("Someone else", false, ask("Who is this?")));
            menu.push(button(
                &format!("Not {}", p.name),
                false,
                Act::Tell(Tell::call("POST", "unname".into(), json!({"ids": [p.id]}))),
            ));
        }
        Block::Row(Row {
            lead: Lead::Letter(first_letter(&p.name)),
            lead_act: first.map(|t| hear(id, name, t)),
            title: p.name.clone(),
            detail: join([
                format!("Talks for {}", talk(p.seconds)),
                format!("{:.0}% of it", p.seconds / whole * 100.0),
            ]),
            act: p.named.then(|| {
                Act::Open(Go::Person {
                    name: p.name.clone(),
                })
            }),
            buttons,
            menu,
            ..Row::default()
        })
    }));
    b
}

fn notes(v: &Value, id: &str, name: &str, change: bool) -> Vec<Block> {
    let all = list(v, "notes");
    if all.is_empty() && !change {
        return Vec::new();
    }
    let add = Tell::call("POST", format!("note?id={}", number(id)), json!({}));
    let mut b = vec![Block::Head {
        title: "Notes".into(),
        detail: String::new(),
        link: change.then(|| {
            (
                "Add a note".into(),
                write("A note", "Your note", "", true, add, "text"),
            )
        }),
    }];
    b.extend(all.iter().map(|x| {
        let at = x["t"].as_f64();
        let text = s(x, "text");
        let edit = |m: &str| Tell::call(m, format!("noted?nid={}", n(x, "id")), Value::Null);
        Block::Row(Row {
            detail: join([at.map(length).unwrap_or_default(), s(x, "line").to_string()]),
            text: vec![Span::plain(text)],
            act: at.map(|t| hear(id, name, t)),
            menu: if change {
                vec![
                    button("Copy", false, Act::Copy(text.into())),
                    button(
                        "Edit",
                        false,
                        write("A note", "Your note", text, true, edit("PATCH"), "text"),
                    ),
                    button(
                        "Delete",
                        false,
                        Act::Sure {
                            title: "Delete this note?".into(),
                            detail: text.into(),
                            button: "Delete".into(),
                            tell: edit("DELETE"),
                        },
                    ),
                ]
            } else {
                vec![button("Copy", false, Act::Copy(text.into()))]
            },
            ..Row::default()
        })
    }));
    if all.is_empty() {
        b.push(Block::Note("No notes yet.".into()));
    }
    b
}

/// The words of `text`, with `words` marked wherever they stand.
pub(crate) fn marked(text: &str, words: &str) -> Vec<Span> {
    // (letter by letter, since a letter's small form may be longer than itself)
    let small = |c: char| c.to_lowercase().next().unwrap_or(c);
    let all: Vec<(usize, char)> = text.char_indices().map(|(i, c)| (i, small(c))).collect();
    let want: Vec<char> = words.chars().map(small).collect();
    let mut out = Vec::new();
    let (mut from, mut i) = (0, 0);
    while !want.is_empty() && i + want.len() <= all.len() {
        if all[i..i + want.len()]
            .iter()
            .map(|x| x.1)
            .eq(want.iter().copied())
        {
            let a = all[i].0;
            let z = all.get(i + want.len()).map_or(text.len(), |x| x.0);
            if a > from {
                out.push(Span::plain(&text[from..a]));
            }
            out.push(Span {
                text: text[a..z].into(),
                hit: true,
                ..Span::default()
            });
            from = z;
            i += want.len();
        } else {
            i += 1;
        }
    }
    if from < text.len() {
        out.push(Span::plain(&text[from..]));
    }
    out
}

fn line_menu(l: &Value, all: &[Speaker], id: &str, change: bool) -> Vec<Button> {
    let text = s(l, "text");
    let mut menu = vec![button("Copy", false, Act::Copy(text.into()))];
    if !change {
        return menu;
    }
    let (m, idx) = (number(id), n(l, "idx"));
    let line = |method: &str| Tell::call(method, format!("line?id={m}&idx={idx}"), Value::Null);
    menu.push(button(
        "Correct the words",
        false,
        write(
            "What was said",
            "What was said",
            text,
            true,
            line("PATCH"),
            "text",
        ),
    ));
    let others: Vec<Button> = all
        .iter()
        .filter(|p| p.label != s(l, "speaker"))
        .map(|p| {
            button(
                &p.name,
                false,
                Act::Tell(Tell::call(
                    "POST",
                    format!("lines?id={m}"),
                    json!({"changes": [{"idx": idx, "speaker": p.label}], "source": "hand", "label": "speaker change"}),
                )),
            )
        })
        .collect();
    if !others.is_empty() {
        menu.push(button(
            "Someone else said this",
            false,
            Act::Menu {
                title: "Who said this?".into(),
                choices: others,
            },
        ));
    }
    menu.push(button(
        "Add a note here",
        false,
        write(
            "A note",
            "Your note",
            "",
            true,
            Tell::call("POST", format!("note?id={m}"), json!({"idx": idx})),
            "text",
        ),
    ));
    menu.push(button(
        "Delete this line",
        false,
        Act::Sure {
            title: "Delete this line?".into(),
            detail: "Undo a change, at the top of the page, brings it back.".into(),
            button: "Delete".into(),
            tell: line("DELETE"),
        },
    ));
    menu
}

fn name_of<'a>(all: &'a [Speaker], label: &'a str) -> &'a str {
    all.iter()
        .find(|p| p.label == label)
        .map_or(label, |p| &p.name)
}

/// The lines from `from` up to `upto`, and what asks for the next ones.
fn said(
    v: &Value,
    all: &[Speaker],
    id: &str,
    name: &str,
    change: bool,
    from: usize,
    upto: usize,
) -> Vec<Block> {
    let lines = list(v, "segments");
    let mut last = from
        .checked_sub(1)
        .and_then(|i| lines.get(i))
        .map(|l| s(l, "speaker"))
        .unwrap_or_default();
    let mut b: Vec<Block> = lines
        .iter()
        .take(upto)
        .skip(from)
        .map(|l| {
            let label = s(l, "speaker");
            let t = l["t0"].as_f64().unwrap_or(0.0);
            let mut text = vec![Span::plain(s(l, "text"))];
            if !s(l, "translation").is_empty() {
                text.push(Span::plain(format!("\n{}", s(l, "translation"))));
            }
            let same = label == last;
            last = label;
            Block::Row(Row {
                title: if same {
                    String::new()
                } else {
                    name_of(all, label).into()
                },
                detail: length(t),
                text,
                act: Some(hear(id, name, t)),
                menu: line_menu(l, all, id, change),
                said_at: Some(t),
                ..Row::default()
            })
        })
        .collect();
    if lines.len() > upto {
        b.push(Block::More(Go::Lines {
            id: id.into(),
            name: name.into(),
            from: upto,
            upto: upto + LINES,
        }));
    }
    b
}

pub(crate) fn more_lines(
    c: &Client<'_>,
    here: &Here<'_>,
    id: &str,
    name: &str,
    from: usize,
    upto: usize,
) -> Result<Vec<Block>, Problem> {
    let v = read(c, id)?;
    let upto = upto.max(from + LINES);
    Ok(said(
        &v,
        &speakers(&v),
        id,
        name,
        may_change(here),
        from,
        upto,
    ))
}

pub(crate) fn find(
    c: &Client<'_>,
    id: &str,
    name: &str,
    words: &str,
) -> Result<Vec<Block>, Problem> {
    let v = read(c, id)?;
    let all = speakers(&v);
    let found: Vec<(&Value, Vec<Span>)> = list(&v, "segments")
        .iter()
        .filter_map(|l| {
            let mut text = marked(s(l, "text"), words);
            let other = marked(s(l, "translation"), words);
            if other.iter().any(|p| p.hit) {
                text.push(Span::plain("\n"));
                text.extend(other);
            }
            text.iter().any(|p| p.hit).then_some((l, text))
        })
        .collect();
    let mut b = vec![
        Block::Field {
            words: words.into(),
            hint: "Find in what was said".into(),
            of: Field::Lines,
        },
        head(name, &count(found.len() as u64, "line")),
    ];
    if found.is_empty() {
        b.push(Block::Note(format!("Nobody says “{words}” in this.")));
    }
    b.extend(found.into_iter().map(|(l, text)| {
        let t = l["t0"].as_f64().unwrap_or(0.0);
        Block::Row(Row {
            title: name_of(&all, s(l, "speaker")).into(),
            detail: length(t),
            text,
            act: Some(hear(id, name, t)),
            menu: line_menu(l, &all, id, false),
            said_at: Some(t),
            ..Row::default()
        })
    }));
    Ok(b)
}

pub(crate) fn chapters(c: &Client<'_>, id: &str, name: &str) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", &format!("chapters?id={}", number(id)), None)?;
    let all = list(&v, "items");
    // (one chapter is the whole of it)
    if all.len() < 2 {
        return Ok(Vec::new());
    }
    let mut b = vec![head("Chapters", "")];
    b.extend(all.iter().map(|x| {
        let t = x["t"].as_f64().unwrap_or(0.0);
        Block::Row(Row {
            title: s(x, "title").into(),
            detail: length(t),
            text: match s(x, "text") {
                "" => Vec::new(),
                t => vec![Span::plain(t)],
            },
            act: Some(hear(id, name, t)),
            ..Row::default()
        })
    }));
    Ok(b)
}

fn ask_ai(id: &str, workflow: &str) -> Tell {
    let file = number(id).parse::<i64>().unwrap_or(0);
    Tell::call(
        "POST",
        "write".into(),
        json!({"file_id": file, "workflow": workflow}),
    )
}

pub(crate) fn written(
    c: &Client<'_>,
    clock: &Clock,
    here: &Here<'_>,
    id: &str,
    name: &str,
) -> Result<Vec<Block>, Problem> {
    let v = read(c, id)?;
    let change = may_change(here);
    let docs = list(&v, "ai_docs");
    let mut b = vec![Block::Note(name.into())];
    if docs.is_empty() {
        b.push(Block::Note("Nothing is written yet.".into()));
    }
    b.extend(docs.iter().filter_map(|d| {
        let doc = d["id"].as_i64()?;
        // ("Summary - the file's name": the file is known here)
        let title = s(d, "title");
        let title = title.split_once(" - ").map_or(title, |t| t.0);
        Some(Block::Row(Row {
            lead: Lead::Icon("doc.text"),
            title: title.into(),
            detail: join([
                d["created"]
                    .as_f64()
                    .map(|t| clock.moment(t))
                    .unwrap_or_default(),
                s(d, "model").to_string(),
            ]),
            act: Some(Act::Open(Go::Doc {
                doc,
                name: title.into(),
                of: id.into(),
            })),
            menu: if change {
                vec![button(
                    "Delete",
                    false,
                    Act::Sure {
                        title: format!("Delete “{title}”?"),
                        detail: "The AI can write it again.".into(),
                        button: "Delete".into(),
                        tell: Tell::call("DELETE", format!("doc?id={doc}"), Value::Null),
                    },
                )]
            } else {
                Vec::new()
            },
            ..Row::default()
        }))
    }));
    if !change {
        b.push(Block::Note(LOOK_ONLY.into()));
        return Ok(b);
    }
    let flows = c.json("GET", "workflows", None)?;
    b.push(head("Write", "With the AI your Fusion uses"));
    b.extend(flows.as_array().into_iter().flatten().map(|f| {
        entry(
            "sparkles",
            s(f, "title"),
            s(f, "description"),
            Act::Tell(ask_ai(id, s(f, "name"))),
        )
    }));
    Ok(b)
}

/// A heading's words.
fn heading(line: &str) -> Option<&str> {
    let t = line.trim_start();
    let words = t.trim_start_matches('#');
    let marks = t.len() - words.len();
    ((1..=6).contains(&marks) && words.starts_with(' ')).then(|| words.trim())
}

/// What follows a list's mark: `- `, `* `, `3. `.
fn listed(line: &str) -> Option<&str> {
    let t = line.trim_start();
    for mark in ["- ", "* ", "+ "] {
        if let Some(rest) = t.strip_prefix(mark) {
            return Some(rest.trim());
        }
    }
    let rest = t.trim_start_matches(|c: char| c.is_ascii_digit());
    (rest.len() < t.len())
        .then(|| rest.strip_prefix(". ").or(rest.strip_prefix(") ")))
        .flatten()
        .map(str::trim)
}

/// `00:01:09`, `1:09` or `01:09.5` in seconds.
fn seconds(t: &str) -> Option<f64> {
    let t = t.split('.').next()?;
    let parts: Vec<&str> = t.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    parts.iter().try_fold(0.0, |all, p| {
        let ok = (1..=2).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit());
        ok.then(|| p.parse::<f64>().ok())
            .flatten()
            .map(|p| all * 60.0 + p)
    })
}

/// The text without the times that say where it's from (`[#1 @ 00:01:09]`, `(1:09)`), and the first of them.
fn stamped(text: &str) -> (String, Option<f64>) {
    let mut out = String::new();
    let mut first = None;
    let mut rest = text;
    while let Some(i) = rest.find(['[', '(']) {
        let close = if rest[i..].starts_with('[') { ']' } else { ')' };
        let inside = rest[i + 1..].find(close).map(|z| &rest[i + 1..i + 1 + z]);
        let time = inside.and_then(|t| {
            let t = t.split_once('@').map_or(t, |(_, t)| t);
            seconds(t.trim())
        });
        match (inside, time) {
            (Some(inside), Some(t)) => {
                out.push_str(rest[..i].trim_end_matches(' '));
                first = first.or(Some(t));
                rest = &rest[i + inside.len() + 2..];
            }
            _ => {
                out.push_str(&rest[..=i]);
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(rest);
    // ("01:09 - They decide": a time that starts it)
    let t = out.trim();
    if let Some((a, more)) = t.split_once(' ')
        && let Some(at) = seconds(a.trim_matches(['*', ':']))
    {
        let more = more.trim_start_matches([' ', ':', '-', '–', '—']);
        return (more.to_string(), first.or(Some(at)));
    }
    (t.to_string(), first)
}

/// `**These words**` in bold.
fn bold(text: &str) -> Vec<Span> {
    text.split("**")
        .enumerate()
        .filter(|(_, t)| !t.is_empty())
        .map(|(i, t)| {
            if i % 2 == 1 {
                Span::bold(t)
            } else {
                Span::plain(t)
            }
        })
        .collect()
}

pub(crate) fn doc(
    c: &Client<'_>,
    clock: &Clock,
    doc: i64,
    name: &str,
    of: &str,
) -> Result<Vec<Block>, Problem> {
    let v = c.json("GET", &format!("doc?id={doc}"), None)?;
    let text = s(&v, "content");
    let copy: Vec<Chip> = vec![
        chip("Copy", None, false, Act::Copy(text.into())),
        chip(
            "Share or save",
            None,
            false,
            Act::Send {
                call: format!("written?id={doc}"),
                name: format!("{name}.md"),
            },
        ),
    ];
    let mut b = vec![
        Block::Note(join([
            "Written by AI".to_string(),
            s(&v, "model").to_string(),
            v["created"]
                .as_f64()
                .map(|t| clock.moment(t))
                .unwrap_or_default(),
        ])),
        Block::Try(copy),
    ];
    let line = |text: String, mark: &str| {
        let (text, at) = stamped(&text);
        let mut spans = bold(&text);
        if let Some(f) = spans.first_mut() {
            f.text = format!("{mark}{}", f.text);
        }
        Block::Row(Row {
            detail: at.map(length).unwrap_or_default(),
            text: spans,
            act: at.map(|t| hear(of, name, t)),
            ..Row::default()
        })
    };
    let mut said = String::new();
    // (lines in a row are one paragraph)
    for l in text.lines().chain([""]) {
        let (h, x) = (heading(l), listed(l));
        if (h.is_some() || x.is_some() || l.trim().is_empty()) && !said.is_empty() {
            b.push(line(std::mem::take(&mut said), ""));
        }
        if let Some(h) = h {
            b.push(head(&h.replace("**", ""), ""));
        } else if let Some(x) = x {
            let (mark, x) = if let Some(x) = x.strip_prefix("[ ] ") {
                ("☐ ", x)
            } else if let Some(x) = x.strip_prefix("[x] ") {
                ("☑ ", x)
            } else {
                ("• ", x)
            };
            b.push(line(x.into(), mark));
        } else if !l.trim().is_empty() {
            if !said.is_empty() {
                said.push(' ');
            }
            said.push_str(l.trim());
        }
    }
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::Account;
    use crate::client::tests::{account, fake, say};
    use crate::page::Page;
    use crate::screens::{load, tell};
    use std::sync::Mutex;

    fn answers() -> Value {
        let lines: Vec<Value> = (0..170)
            .map(|i| {
                json!({"idx": i, "t0": f64::from(i) * 2.0, "speaker": if i < 2 { "S1" } else { "S2" },
                       "text": format!("Line {i} about Tea"), "translation": null})
            })
            .collect();
        json!({
            "item": {"kind": "audio", "media_id": 4, "duration": 340.0, "name": "talk.wav"},
            "recording": {
                "media": {"kind": "ok"},
                "speakers": [
                    {"id": 1, "label": "S1", "seconds": 4.0, "voice": "Hina", "auto": 0},
                    {"id": 2, "label": "S2", "seconds": 336.0, "voice": "Unknown 1", "auto": 1}],
                "turns": [{"label": "S1", "t0": 0.0}, {"label": "S2", "t0": 4.0}],
                "segments": lines,
                "ai_docs": [{"id": 9, "workflow": "summary", "title": "Summary - talk.wav", "created": 1.0}],
                "notes": [{"id": 3, "t": 2.0, "text": "Ask her"}]},
            "doc": {"id": 9, "model": "m",
                "content": "## Overview\nThey plan **tea** [#1 @ 00:00:09].\n\n## To do\n- [ ] Hina - buy milk [#1 @ 00:01:04]\n- Nothing (else)"},
            "alike": {"speakers": {"S2": {"alternatives": [
                {"name": "Ali", "score": 0.6, "auto": false}, {"name": "Unknown 7", "score": 0.5, "auto": true},
                {"name": "Omar", "score": 0.1, "auto": false}]}}},
            "chapters": {"items": [{"t": 0.0, "title": "Start"}, {"t": 60.0, "title": "Tea"}]},
        })
    }

    fn page_for(go: &Go, change: bool) -> Page {
        let http = fake(|c| {
            let path = c.url.split_once("/phone/v1/").unwrap().1;
            say(200, &answers()[path.split('?').next().unwrap()])
        });
        let a = Account {
            change,
            ..account()
        };
        let here = Here {
            account: Some(&a),
            clock: Clock {
                now: 1_716_200_000,
                offset: |_| 0,
            },
            waiting: &[],
            offline: &[],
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

    fn whole() -> Go {
        Go::Item {
            id: "m4".into(),
            name: "talk.wav".into(),
        }
    }

    #[test]
    fn a_recording_shows_all_of_it_a_part_at_a_time() {
        let p = page_for(&whole(), true);
        let said: Vec<&Row> = rows(&p)
            .into_iter()
            .filter(|r| r.said_at.is_some())
            .collect();
        assert_eq!(said.len(), LINES);
        assert_eq!(said[0].title, "Hina");
        assert_eq!(said[1].title, "");
        assert_eq!(said[2].title, "Unknown 1");
        let Some(Block::More(next)) = p.blocks.iter().find(|b| matches!(b, Block::More(_))) else {
            panic!("no more?")
        };
        let rest = page_for(next, true);
        // (the same voice goes on, so it isn't named again)
        assert_eq!(rows(&rest).len(), 20);
        assert_eq!(rows(&rest)[0].title, "");
        assert!(!rest.blocks.iter().any(|b| matches!(b, Block::More(_))));
        assert!(p.blocks.iter().any(|b| matches!(b, Block::Card { text, .. }
            if text.iter().map(|t| t.text.as_str()).collect::<String>() == "They plan tea.")));
    }

    #[test]
    fn a_voice_without_a_name_is_offered_the_ones_it_is_like() {
        let p = page_for(&whole(), true);
        let r = rows(&p);
        let unnamed = r
            .iter()
            .find(|r| r.title == "Unknown 1" && r.said_at.is_none())
            .unwrap();
        let labels: Vec<&str> = unnamed.buttons.iter().map(|b| b.label.as_str()).collect();
        assert_eq!(labels, ["It's Ali", "Name them"]);
        assert!(unnamed.act.is_none());
        let named = r
            .iter()
            .find(|r| r.title == "Hina" && r.said_at.is_none())
            .unwrap();
        assert_eq!(named.menu.len(), 2);
    }

    #[test]
    fn a_device_that_only_looks_is_offered_no_change() {
        let p = page_for(&whole(), false);
        for r in rows(&p) {
            assert!(r.buttons.is_empty(), "{r:?}");
            assert!(r.menu.iter().all(|b| b.label == "Copy"), "{r:?}");
        }
    }

    #[test]
    fn words_are_found_in_any_letters_and_marked() {
        let p = page_for(
            &Go::Find {
                id: "m4".into(),
                name: "talk".into(),
                words: "TEA".into(),
            },
            true,
        );
        assert_eq!(rows(&p).len(), 170);
        assert!(rows(&p)[0].text.iter().any(|t| t.hit && t.text == "Tea"));
        let parts = marked("İstanbul chai İ", "chai");
        assert_eq!(parts[1].text, "chai");
        assert_eq!(marked("", "x"), Vec::new());
    }

    #[test]
    fn what_the_ai_wrote_reads_as_text_with_its_times_to_play() {
        let p = page_for(
            &Go::Doc {
                doc: 9,
                name: "Summary".into(),
                of: "m4".into(),
            },
            true,
        );
        let r = rows(&p);
        assert_eq!(r[1].text[0].text, "☐ Hina - buy milk");
        assert!(matches!(r[1].act, Some(Act::Hear { at, .. }) if at == 64.0));
        assert_eq!(r[2].text[0].text, "• Nothing (else)");
        assert_eq!(
            stamped("1:05 – They decide"),
            ("They decide".into(), Some(65.0))
        );
        assert_eq!(stamped("(sic [x"), ("(sic [x".into(), None));
    }

    #[test]
    fn what_was_typed_goes_with_the_call_and_a_job_is_waited_for() {
        let asked = Mutex::new(Vec::new());
        let http = fake(|c| {
            let path = c.url.split_once("/phone/v1/").unwrap().1.to_string();
            asked.lock().unwrap().push((
                c.method,
                path.clone(),
                String::from_utf8(c.body.clone().unwrap_or_default()).unwrap(),
            ));
            say(
                200,
                &if path.starts_with("job") {
                    json!({"status": "failed", "error": "No model"})
                } else {
                    json!({"job": "j1"})
                },
            )
        });
        let a = account();
        let t = Tell::call("PATCH", "line?id=4&idx=2".into(), Value::Null).with("text", "Chai");
        let r = tell(&Client::new(&http, &a, "t"), &t);
        assert_eq!(r, Err(Problem::Said("No model".into())));
        let asked = asked.lock().unwrap();
        assert_eq!(
            asked[0],
            (
                "PATCH",
                "line?id=4&idx=2".into(),
                r#"{"text":"Chai"}"#.into()
            )
        );
        assert_eq!(asked[1].1, "job?id=j1");
    }
}
