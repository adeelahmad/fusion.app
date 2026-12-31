//! The games (ADR-224) on the phone: the questions about what Fusion found, played one at a time, and the person's own
//! AI, which grows with what it's taught. The rules are the computer's (`web/src/games`): the same questions, the same
//! answers, the same AI. A game here is one line of [`GAMES`] and what its question looks like ([`Play`]).

use serde_json::{Value, json};

use crate::client::{Client, Problem};
use crate::page::{
    Act, Among, Block, Button, Card, Go, Lead, Odd, Page, Pal, Row, Span, Tell, Tile,
};
use crate::screens::{Here, LOOK_ONLY, button, head, join, list, may_change, n, picture_call, s};
use crate::text::encode;
use crate::when::count;

/// Answers in a round.
pub const ROUND: u64 = 5;
/// People to pick from in "Who's that?".
const OFFERED: usize = 4;
/// What the AI answers at once on its turn.
const TURN: usize = 6;

struct Game {
    id: &'static str,
    name: &'static str,
    icon: &'static str,
    how: &'static str,
    /// Which questions, as /api/questions takes them.
    ask: &'static str,
    fits: fn(&Value) -> bool,
    play: Play,
}

/// A question as its screen's blocks.
type Play = fn(&Value, &Value) -> Vec<Block>;

const GAMES: [Game; 5] = [
    Game {
        id: "swipe",
        name: "Swipe",
        icon: "hand.draw",
        how: "Right for yes, left for no, up if you’re not sure.",
        ask: "ask=is,person,name,link",
        fits: |_| true,
        play: swipe,
    },
    Game {
        id: "who",
        name: "Who’s that?",
        icon: "person.fill.questionmark",
        how: "Listen or look, then pick who it is.",
        ask: "ask=voice,face,person",
        fits: |_| true,
        play: who,
    },
    Game {
        id: "odd",
        name: "Odd one out",
        icon: "square.grid.3x3",
        how: "Tap any that don’t belong.",
        ask: "ask=is,person&members=9&clip=picture,video",
        fits: |q| {
            list(q, "members").len() >= 3 && list(q, "members").iter().all(|m| shown(m).is_some())
        },
        play: odd,
    },
    Game {
        id: "connect",
        name: "Connect",
        icon: "point.3.connected.trianglepath.dotted",
        how: "Two people. How are they linked?",
        ask: "ask=link",
        fits: |q| q["link"].is_object(),
        play: connect,
    },
    Game {
        id: "line",
        name: "Fix the line",
        icon: "text.bubble",
        how: "Play it, then pick the word you hear.",
        ask: "ask=word",
        fits: |q| q["clip"]["t0"].is_number(),
        play: line,
    },
];

pub(crate) fn title(id: &str) -> &'static str {
    GAMES
        .iter()
        .find(|g| g.id == id)
        .map_or("Your AI’s turn", |g| g.name)
}

/// The picture of a clip, by its call.
fn shown(clip: &Value) -> Option<String> {
    let call = clip["image"].as_str().and_then(picture_call)?;
    // (what's asked about, close to: in a crowd it has to be clear whose face it is)
    let at: Vec<String> = list(clip, "box")
        .iter()
        .filter_map(Value::as_f64)
        .map(|n| format!("{:.4}", n.clamp(0.0, 1.0)))
        .collect();
    Some(if at.len() == 4 {
        format!("{call}&near={}", at.join(","))
    } else {
        call
    })
}

/// Where it was found: a file's name, or what it is.
fn from(clip: &Value) -> String {
    match (s(clip, "name"), s(clip, "kind")) {
        ("", "picture") => "A picture",
        ("", "video") => "A video",
        ("", "sound") => "A recording",
        ("", _) => "A document",
        (name, _) => name,
    }
    .into()
}

/// Hear the clip, when it has a sound of its own.
fn hear(clip: &Value) -> Option<Act> {
    let at = clip["t0"].as_f64()?;
    s(clip, "ref").starts_with('m').then(|| Act::Hear {
        id: s(clip, "ref").into(),
        name: from(clip),
        at: (at - 0.5).max(0.0),
    })
}

/// The last answer given on this kind of device, taken back.
pub(crate) fn unsay(via: &str) -> Tell {
    Tell::call("POST", "unsay".into(), json!({"undo": "last", "via": via}))
}

fn undo() -> Tell {
    unsay("phone")
}

/// An answer to a question.
fn say(q: &Value, mut answer: Value) -> Tell {
    answer["via"] = "phone".into();
    Tell::call("POST", format!("said?id={}", encode(s(q, "id"))), answer)
}

fn kept(q: &Value, answer: Value, said: String) -> Act {
    Act::Do {
        tell: say(q, answer),
        said,
        undo: Some(undo()),
    }
}

/// What a yes or no is about: the clip that was shown, where the answer covers several.
fn about(q: &Value, answer: &str) -> Value {
    let mut a = json!({"answer": answer});
    if matches!(s(q, "ask"), "is" | "person" | "name") {
        a["find"] = q["clip"]["find"].clone();
    }
    a
}

fn settles(q: &Value) -> String {
    match n(&q["covers"], "finds") {
        0 | 1 => "That’s one settled".into(),
        k => format!("That settled {}", count(k, "find")),
    }
}

pub(crate) fn yes(q: &Value) -> Act {
    kept(q, about(q, "yes"), settles(q))
}

pub(crate) fn no(q: &Value) -> Act {
    kept(q, about(q, "no"), "Fixed: it had that wrong".into())
}

fn unsure(q: &Value) -> Act {
    kept(
        q,
        json!({"answer": "unsure"}),
        "It goes to the back of the line".into(),
    )
}

fn not_sure(q: &Value) -> Button {
    button("Not sure", false, unsure(q))
}

fn swipe(q: &Value, _: &Value) -> Vec<Block> {
    let clip = &q["clip"];
    vec![Block::Swipe(Card {
        title: s(q, "question").into(),
        picture: shown(clip),
        text: s(clip, "text").into(),
        hear: hear(clip),
        note: join([from(clip), s(q, "why").trim_end_matches('.').into()]),
        right: yes(q),
        left: no(q),
        up: unsure(q),
    })]
}

/// What a question is about, large: a face, or a voice to play.
fn clip_of(q: &Value) -> Block {
    let clip = &q["clip"];
    Block::Swipe(Card {
        title: if s(clip, "kind") == "sound" {
            "Whose voice is this?"
        } else {
            "Who is this?"
        }
        .into(),
        picture: shown(clip),
        text: String::new(),
        hear: hear(clip),
        note: from(clip),
        ..Card::still()
    })
}

/// The guess and those there's most of, in an order that says nothing about which it is.
fn offered(q: &Value, town: &Value) -> Vec<String> {
    let guess = s(q, "guess");
    let people = list(town, "people");
    let mut near: Vec<&str> = people
        .iter()
        .map(|p| s(p, "name"))
        .filter(|p| *p != guess)
        .take(6)
        .collect();
    let turn = s(q, "id")
        .bytes()
        .fold(7usize, |a, b| a.wrapping_mul(31).wrapping_add(b.into()));
    if !near.is_empty() {
        let k = turn % near.len();
        near.rotate_left(k);
    }
    let mut out: Vec<String> = people
        .iter()
        .map(|p| s(p, "name"))
        .filter(|p| *p == guess)
        .chain(near)
        .take(OFFERED)
        .map(str::to_string)
        .collect();
    out.sort_by_key(|a| a.to_lowercase());
    out
}

fn who(q: &Value, town: &Value) -> Vec<Block> {
    let (guess, find) = (s(q, "guess"), &q["clip"]["find"]);
    let mut keys: Vec<Button> = offered(q, town)
        .into_iter()
        .map(|name| {
            let act = if name == guess {
                kept(q, about(q, "yes"), settles(q))
            } else {
                kept(
                    q,
                    json!({"answer": "other", "value": name, "find": find}),
                    format!("Now it knows {name}"),
                )
            };
            button(&name, false, act)
        })
        .collect();
    keys.push(button(
        "Someone else",
        false,
        Act::Pick {
            title: "Who is this?".into(),
            among: Among::People,
            new: true,
            make: None,
            tell: say(q, json!({"answer": "other", "find": find})),
            into: "value".into(),
        },
    ));
    keys.push(not_sure(q));
    vec![clip_of(q), Block::Keys(keys)]
}

fn odd(q: &Value, _: &Value) -> Vec<Block> {
    let all = list(q, "members");
    let guess = s(q, "guess");
    let title = if s(q, "ask") == "person" {
        format!("Are these all {guess}?")
    } else {
        format!("{}, every time?", s(q, "question").trim_end_matches('?'))
    };
    let first = all.first().map_or(Value::Null, |m| m["find"].clone());
    let last = all.last().map_or(Value::Null, |m| m["find"].clone());
    vec![
        head(&title, ""),
        Block::Odd(Odd {
            all: all
                .iter()
                .filter_map(|m| Some((m["find"].as_i64()?, shown(m)?, from(m))))
                .collect(),
            // (the ones tapped go in as its `leave_out`)
            keep: say(q, json!({"answer": "yes", "find": first, "leave_out": []})),
            none: say(q, json!({"answer": "no", "find": last})),
            said: settles(q),
            undo: undo(),
        }),
        Block::Keys(vec![not_sure(q)]),
    ]
}

fn connect(q: &Value, _: &Value) -> Vec<Block> {
    let link = &q["link"];
    let (a, b, what) = (
        s(&link["a"], "name"),
        s(&link["b"], "name"),
        s(link, "what"),
    );
    vec![
        Block::Swipe(Card {
            title: format!("{a} and {b}"),
            text: format!("{a} is {what} {b}?"),
            note: join([from(&q["clip"]), s(&q["clip"], "text").into()]),
            hear: hear(&q["clip"]),
            right: yes(q),
            left: no(q),
            up: unsure(q),
            picture: None,
        }),
        Block::Keys(vec![button(
            "Linked another way",
            false,
            Act::Write {
                title: format!("How is {a} linked to {b}?"),
                hint: "neighbour of".into(),
                text: String::new(),
                long: false,
                tell: say(q, json!({"answer": "other"})),
                into: "value".into(),
            },
        )]),
    ]
}

/// The line, with the word that's asked about marked.
fn marked(text: &str, word: &Value) -> Vec<Span> {
    let at = |k: usize| word[k].as_u64().and_then(|n| usize::try_from(n).ok());
    let letters: Vec<char> = text.chars().collect();
    let (Some(a), Some(b)) = (at(0), at(1)) else {
        return vec![Span::plain(text)];
    };
    if a >= b || b > letters.len() {
        return vec![Span::plain(text)];
    }
    let part = |r: &[char]| r.iter().collect::<String>();
    [
        Span::plain(part(&letters[..a])),
        Span {
            hit: true,
            ..Span::bold(part(&letters[a..b]))
        },
        Span::plain(part(&letters[b..])),
    ]
    .into_iter()
    .filter(|x| !x.text.is_empty())
    .collect()
}

fn line(q: &Value, _: &Value) -> Vec<Block> {
    let (clip, heard) = (&q["clip"], s(q, "guess"));
    let other = |w: &str| json!({"answer": "other", "value": w, "find": clip["find"]});
    let mut keys = vec![button(
        heard,
        false,
        kept(
            q,
            json!({"answer": "yes", "find": clip["find"]}),
            settles(q),
        ),
    )];
    keys.extend(
        list(q, "others")
            .iter()
            .filter_map(Value::as_str)
            .map(|w| button(w, false, kept(q, other(w), format!("Got it: “{w}”")))),
    );
    keys.push(button(
        "Another word",
        false,
        Act::Write {
            title: "What did they say?".into(),
            hint: heard.into(),
            text: String::new(),
            long: false,
            tell: say(q, json!({"answer": "other", "find": clip["find"]})),
            into: "value".into(),
        },
    ));
    keys.push(not_sure(q));
    vec![
        head("What did they say?", ""),
        Block::Row(Row {
            lead: Lead::Play,
            lead_act: hear(clip),
            detail: from(clip),
            text: marked(s(clip, "text"), &clip["word"]),
            ..Row::default()
        }),
        Block::Keys(keys),
    ]
}

/// The person's AI, saying this.
fn pal(ai: &Value, says: String) -> Block {
    let sizes = n(ai, "sizes").max(2) as f64;
    Block::Pal(Pal {
        name: s(ai, "name").into(),
        shape: s(ai, "shape").into(),
        colour: s(ai, "colour").into(),
        grown: (n(ai, "size").max(1) as f64 - 1.0) / (sizes - 1.0),
        full: (n(&ai["today"], "answers") as f64 / 20.0).min(1.0),
        says,
    })
}

fn go(id: &str, ai: &Value) -> Go {
    Go::Game {
        id: id.into(),
        began: n(ai, "answers"),
    }
}

/// All of them, who the person's AI is, and the people it knows.
pub(crate) fn hub(c: &Client<'_>, here: &Here<'_>) -> Result<Page, Problem> {
    let mut calls = vec!["yourai".to_string(), "town".to_string()];
    calls.extend(GAMES.iter().map(|g| format!("questions?n=20&{}", g.ask)));
    let got = c.each(&calls);
    let ai = got[0].as_ref().map_err(Clone::clone)?;
    let none = Value::Null;
    let town = got[1].as_ref().unwrap_or(&none);
    let named = !s(ai, "name").is_empty();
    let mut b = vec![pal(
        ai,
        match (named, n(ai, "knows")) {
            (false, _) => "I’m new here. What will you call me?".into(),
            (true, 0) => "Teach me something. Pick a game.".into(),
            (true, k) => format!(
                "You’ve taught me {}. {} today.",
                count(k, "thing"),
                n(&ai["today"], "settled")
            ),
        },
    )];
    if !may_change(here) {
        b.push(Block::Note(LOOK_ONLY.into()));
        return Ok(Page::new("Games", b));
    }
    b.push(Block::Keys(looks(ai, named)));
    let open: Vec<Tile> = GAMES
        .iter()
        .zip(&got[2..])
        .filter_map(|(g, r)| {
            let q = r.as_ref().ok()?;
            let k = list(q, "questions").iter().filter(|q| (g.fits)(q)).count();
            (k > 0).then(|| Tile {
                icon: g.icon,
                title: g.name.into(),
                detail: g.how.into(),
                main: false,
                act: Act::Open(go(g.id, ai)),
            })
        })
        .collect();
    if open.is_empty() {
        b.push(Block::Note(
            "Nothing to ask about yet. Games fill up as Fusion looks through your photos, videos and recordings.".into(),
        ));
    } else {
        b.push(Block::Tiles(open));
        b.push(Block::Row(Row {
            lead: Lead::Icon("sparkles"),
            title: if named {
                format!("{}’s turn", s(ai, "name"))
            } else {
                "Your AI’s turn".into()
            },
            detail: "It answers what it’s surest of. You take out what’s wrong.".into(),
            act: Some(Act::Open(go("turn", ai))),
            ..Row::default()
        }));
    }
    let people = list(town, "people");
    if !people.is_empty() {
        b.push(head("People it knows", ""));
        b.extend(people.iter().take(12).map(|p| {
            let (known, waits) = (n(p, "known"), n(p, "waiting"));
            let share = known as f64 / (known + waits).max(1) as f64;
            Block::Row(Row {
                lead: p["face"].as_str().and_then(picture_call).map_or_else(
                    || {
                        Lead::Letter(
                            s(p, "name")
                                .chars()
                                .take(1)
                                .collect::<String>()
                                .to_uppercase(),
                        )
                    },
                    Lead::Face,
                ),
                title: s(p, "name").into(),
                detail: if waits == 0 {
                    format!("{known} confirmed")
                } else {
                    format!("{known} confirmed, {waits} to ask about")
                },
                done: Some(share),
                act: Some(Act::Open(Go::Person {
                    name: s(p, "name").into(),
                })),
                ..Row::default()
            })
        }));
    }
    Ok(Page::new("Games", b))
}

/// What it's called and how it looks, to change.
fn looks(ai: &Value, named: bool) -> Vec<Button> {
    let set = |k: &str, v: &str| Tell::call("POST", "yourai".into(), json!({k: v}));
    let pick = |title: &str, k: &str, all: &[(&str, &str)]| Act::Menu {
        title: title.into(),
        choices: all
            .iter()
            .map(|(v, label)| button(label, s(ai, k) == *v, Act::Tell(set(k, v))))
            .collect(),
    };
    vec![
        button(
            if named { "Rename" } else { "Name your AI" },
            !named,
            Act::Write {
                title: "Name your AI".into(),
                hint: "Its name".into(),
                text: s(ai, "name").into(),
                long: false,
                tell: Tell::call("POST", "yourai".into(), json!({})),
                into: "name".into(),
            },
        ),
        button(
            "Shape",
            false,
            pick(
                "Its shape",
                "shape",
                &[("drop", "Drop"), ("block", "Block"), ("cloud", "Cloud")],
            ),
        ),
        button(
            "Colour",
            false,
            pick(
                "Its colour",
                "colour",
                &[
                    ("coral", "Coral"),
                    ("sun", "Sun"),
                    ("mint", "Mint"),
                    ("sky", "Sky"),
                    ("pink", "Pink"),
                ],
            ),
        ),
    ]
}

/// One game's next question. `began`: how many answers there were as the round started.
pub(crate) fn game(c: &Client<'_>, here: &Here<'_>, id: &str, began: u64) -> Result<Page, Problem> {
    if !may_change(here) {
        return Ok(Page::new(title(id), vec![Block::Note(LOOK_ONLY.into())]));
    }
    let Some(g) = GAMES.iter().find(|g| g.id == id) else {
        return turn(c);
    };
    let got = c.each(&[
        "yourai".into(),
        format!("questions?n=20&{}", g.ask),
        "town".into(),
    ]);
    let ai = got[0].as_ref().map_err(Clone::clone)?;
    let asked = got[1].as_ref().map_err(Clone::clone)?;
    let none = Value::Null;
    let town = got[2].as_ref().unwrap_or(&none);
    let done = n(ai, "answers").saturating_sub(began);
    let next = list(asked, "questions").iter().find(|q| (g.fits)(q));
    let b = match next {
        None => vec![
            pal(ai, "That’s everything for this one. Thank you.".into()),
            again("Other games", Go::Games),
        ],
        Some(_) if done >= ROUND => vec![
            pal(
                ai,
                format!(
                    "Round over. You settled {} today.",
                    count(n(&ai["today"], "settled"), "find")
                ),
            ),
            again("Another round", go(id, ai)),
            again("Other games", Go::Games),
        ],
        Some(q) => {
            let mut b = (g.play)(q, town);
            b.push(pal(
                ai,
                if done == 0 {
                    g.how.into()
                } else {
                    format!("{done} of {ROUND}. {}", g.how)
                },
            ));
            b
        }
    };
    Ok(Page::new(g.name, b))
}

fn again(label: &str, to: Go) -> Block {
    Block::Link {
        label: label.into(),
        act: Act::Swap(to),
    }
}

/// The AI's turn: what it's surest of, for the person to take out what's wrong and keep the rest.
fn turn(c: &Client<'_>) -> Result<Page, Problem> {
    let got = c.each(&[
        "yourai".into(),
        format!("questions?n={TURN}&by=sure&ask=is,person"),
    ]);
    let ai = got[0].as_ref().map_err(Clone::clone)?;
    let asked = got[1].as_ref().map_err(Clone::clone)?;
    let all = list(asked, "questions");
    if all.is_empty() {
        return Ok(Page::new(
            title("turn"),
            vec![
                pal(ai, "I’m not sure enough of anything now. Your turn.".into()),
                again("Other games", Go::Games),
            ],
        ));
    }
    let mut b = vec![pal(
        ai,
        "I’m surest of these. Take out what’s wrong.".into(),
    )];
    b.extend(all.iter().map(|q| {
        Block::Row(Row {
            lead: shown(&q["clip"]).map_or_else(
                || {
                    if hear(&q["clip"]).is_some() {
                        Lead::Play
                    } else {
                        Lead::Icon("sparkles")
                    }
                },
                Lead::Picture,
            ),
            lead_act: shown(&q["clip"])
                .is_none()
                .then(|| hear(&q["clip"]))
                .flatten(),
            title: s(q, "question").into(),
            detail: format!("I say yes. {}", s(q, "why")),
            buttons: vec![button("That’s wrong", false, no(q)), not_sure(q)],
            ..Row::default()
        })
    }));
    b.push(Block::Keys(vec![button(
        if all.len() == 1 {
            "Keep it"
        } else {
            "Keep all of these"
        },
        true,
        Act::Do {
            tell: Tell::All(all.iter().map(|q| say(q, about(q, "yes"))).collect()),
            said: format!("{} kept", count(all.len() as u64, "answer")),
            undo: Some(Tell::All(all.iter().map(|_| undo()).collect())),
        },
    )]));
    Ok(Page::new(title("turn"), b))
}

/// The question the Watch asks: one with a yes or no, and a picture or words to go by. With its picture's call.
pub(crate) fn for_watch(c: &Client<'_>) -> Result<Option<(Value, Option<String>)>, Problem> {
    let v = c.json("GET", "questions?n=5&ask=is,person,name", None)?;
    Ok(list(&v, "questions").iter().find_map(|q| {
        let picture = shown(&q["clip"]);
        (picture.is_some() || !s(&q["clip"], "text").is_empty()).then(|| (q.clone(), picture))
    }))
}

/// An answer from the Watch: the question's id and the find it showed (`is-12/7`).
pub(crate) fn from_watch(of: &str, answer: &str) -> Option<Tell> {
    let (id, find) = of.split_once('/')?;
    if !matches!(answer, "yes" | "no" | "unsure") {
        return None;
    }
    let mut a = json!({"answer": answer, "via": "watch"});
    if let Some(find) = find.parse::<i64>().ok().filter(|f| *f > 0) {
        a["find"] = find.into();
    }
    Some(Tell::call("POST", format!("said?id={}", encode(id)), a))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{account, fake, say as told};
    use crate::when::Clock;

    fn answers(path: &str) -> Value {
        let clip = json!({"find": 7, "ref": "m1", "kind": "sound", "name": "Call", "t0": 4.0, "text": "by the key again",
            "word": [7, 10], "image": null});
        let pic = |f: i64| {
            json!({"find": f, "ref": "x3", "kind": "picture", "name": "Park", "t0": null, "text": null,
            "image": "/api/resources/x3/derivatives/9/file"})
        };
        let covers = json!({"finds": 4, "files": 2});
        if path.contains("yourai") {
            return json!({"name": "Pip", "shape": "drop", "colour": "mint", "size": 3, "sizes": 12, "knows": 40, "answers": 9,
                "today": {"settled": 6, "answers": 2}});
        }
        if path.contains("town") {
            return json!({"people": [{"id": 1, "name": "Maya", "known": 3, "waiting": 1, "face": null},
                {"id": 2, "name": "Tom", "known": 1, "waiting": 0, "face": null}]});
        }
        let q = |v: Value| json!({"questions": [v], "total": 1});
        if path.contains("ask=word") {
            q(
                json!({"id": "word-1", "ask": "word", "question": "Did they say “key”?", "guess": "key", "others": ["quay"], "clip": clip, "covers": covers}),
            )
        } else if path.contains("ask=link") {
            q(
                json!({"id": "link-1", "ask": "link", "question": "Is Maya the sister of Tom?", "guess": "sister of", "clip": clip,
                "link": {"a": {"id": 1, "name": "Maya"}, "b": {"id": 2, "name": "Tom"}, "what": "sister of"}, "covers": covers}),
            )
        } else if path.contains("ask=voice") {
            q(
                json!({"id": "face-1", "ask": "face", "question": "Who is this?", "guess": null, "clip": pic(5), "covers": covers}),
            )
        } else {
            q(
                json!({"id": "is-1", "ask": "is", "question": "Is this a boat?", "guess": "boat", "why": "A model saw it.", "clip": pic(4),
                "members": [pic(4), pic(5), pic(6)], "covers": covers}),
            )
        }
    }

    fn page(go: &Go) -> Page {
        let net = fake(|call| told(200, &answers(&call.url)));
        let mut a = account();
        a.change = true;
        let c = Client::new(&net, &a, "t");
        let here = Here {
            account: Some(&a),
            clock: Clock {
                now: 1_716_236_000,
                offset: |_| 0,
            },
            waiting: &[],
            offline: &[],
        };
        crate::screens::load(go, &c, &here).unwrap()
    }

    fn body(a: &Act) -> (String, Value) {
        match a {
            Act::Do {
                tell: Tell::Call { path, body, .. },
                undo: Some(_),
                ..
            } => (path.clone(), body.clone()),
            a => panic!("{a:?}"),
        }
    }

    #[test]
    fn every_game_has_its_own_screen() {
        let hub = page(&Go::Games);
        let tiles = hub.blocks.iter().find_map(|b| match b {
            Block::Tiles(t) => Some(t.iter().map(|t| t.title.as_str()).collect::<Vec<_>>()),
            _ => None,
        });
        assert_eq!(
            tiles.unwrap(),
            [
                "Swipe",
                "Who’s that?",
                "Odd one out",
                "Connect",
                "Fix the line"
            ]
        );
        let game = |id: &str| {
            page(&Go::Game {
                id: id.into(),
                began: 9,
            })
        };
        let p = game("swipe");
        let Block::Swipe(card) = &p.blocks[0] else {
            panic!("{p:?}")
        };
        assert_eq!(
            body(&card.right),
            (
                "said?id=is-1".into(),
                json!({"answer": "yes", "find": 4, "via": "phone"})
            )
        );
        assert_eq!(body(&card.left).1["answer"], "no");
        assert_eq!(body(&card.up).1["answer"], "unsure");
        assert!(card.picture.as_ref().unwrap().starts_with("picture?id=x3"));
        // a photo of theirs, and which face in it is asked about
        assert_eq!(
            shown(
                &json!({"image": "/api/gallery/small/x177?side=1280", "box": [0.1488, 0.1385, 0.05, 0.0918]})
            )
            .as_deref(),
            Some("photosmall?ref=x177&side=1600&small=1&near=0.1488,0.1385,0.0500,0.0918")
        );

        let p = game("who");
        let Block::Keys(k) = &p.blocks[1] else {
            panic!("{p:?}")
        };
        assert_eq!(
            k.iter().map(|b| b.label.as_str()).collect::<Vec<_>>(),
            ["Maya", "Tom", "Someone else", "Not sure"]
        );
        assert_eq!(body(&k[0].act).1["value"], "Maya");

        let p = game("odd");
        let Block::Odd(o) = &p.blocks[1] else {
            panic!("{p:?}")
        };
        assert_eq!(o.all.len(), 3);
        assert_eq!(
            o.left_out(&[5]).clone(),
            say(
                &json!({"id": "is-1"}),
                json!({"answer": "yes", "find": 4, "leave_out": [5]})
            )
        );
        assert_eq!(o.left_out(&[4, 5, 6]), o.none);

        let p = game("line");
        let Block::Row(r) = &p.blocks[1] else {
            panic!("{p:?}")
        };
        assert_eq!(r.text[1].text, "key");
        assert!(r.text[1].hit && r.lead_act.is_some());
        let Block::Keys(k) = &p.blocks[2] else {
            panic!("{p:?}")
        };
        assert_eq!(body(&k[1].act).1["value"], "quay");

        assert!(
            matches!(&game("connect").blocks[0], Block::Swipe(c) if c.text == "Maya is sister of Tom?")
        );
        assert!(matches!(game("turn").blocks.last(), Some(Block::Keys(k)) if k[0].main));
    }

    #[test]
    fn the_watch_says_which_find_it_showed() {
        assert_eq!(
            from_watch("is-12/7", "no"),
            Some(Tell::call(
                "POST",
                "said?id=is-12".into(),
                json!({"answer": "no", "via": "watch", "find": 7})
            ))
        );
        assert_eq!(from_watch("is-12/7", "maybe"), None);
        assert_eq!(from_watch("is-12", "yes"), None);
    }

    #[test]
    fn a_round_ends() {
        let p = page(&Go::Game {
            id: "swipe".into(),
            began: 4,
        });
        assert!(
            matches!(&p.blocks[0], Block::Pal(x) if x.says.starts_with("Round over") && x.name == "Pip")
        );
        assert!(matches!(
            &p.blocks[1],
            Block::Link {
                act: Act::Swap(Go::Game { began: 9, .. }),
                ..
            }
        ));
    }
}
