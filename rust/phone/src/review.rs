//! To review: everything that waits for its owner, from every part of Fusion, as one list of questions, each answered
//! on its row. The computer's own page reads the same (`web/src/review/model.ts`).

use serde_json::{Value, json};

use crate::client::{Client, Problem};
use crate::page::{Act, Among, Block, Button, Choice, Go, Lead, Page, Row, Span, Tell};
use crate::screens::{
    Here, LOOK_ONLY, button, chip, head, join, list, may_change, n, picture_call, s, unknown,
};
use crate::text::encode;
use crate::when::{Clock, count};

/// How many of a part come at once.
const PER: usize = 30;
/// Whose voices and faces are asked about: the people heard most, whose answers teach the most.
const KNOWN: usize = 4;

/// The parts, in the order they're shown.
pub const PARTS: [(&str, &str); 8] = [
    ("approvals", "Approvals"),
    ("papers", "Documents"),
    ("names", "Names"),
    ("homes", "Homes"),
    ("kinds", "Kinds"),
    ("email", "Email"),
    ("doubles", "Doubles"),
    ("answers", "Answers to check"),
];

struct Waits {
    part: &'static str,
    row: Row,
}

/// What waits, and how many there are of each part: more than are listed when there are many.
struct All {
    items: Vec<Waits>,
    counts: Vec<(&'static str, u64)>,
    /// The parts that couldn't be read.
    missing: Vec<&'static str>,
}

fn sure(v: &Value) -> String {
    v["similarity"]
        .as_f64()
        .map(|x| format!("{:.0}% alike", x * 100.0))
        .unwrap_or_default()
}

fn do_it(tell: Tell, said: String, undo: Option<Tell>) -> Act {
    Act::Do { tell, said, undo }
}

/// Is this somebody's voice, or somebody's face? (`now`: whose it's said to be at present)
fn is_it(
    who: &str,
    yes: Tell,
    no: Tell,
    undo: Tell,
    now: Option<Tell>,
    other: Tell,
    into: &str,
) -> Vec<Button> {
    vec![
        button("Yes", true, do_it(yes, format!("It's {who}"), now)),
        button(
            "No",
            false,
            do_it(
                no,
                format!("Not {who}: you won't be asked again"),
                Some(undo),
            ),
        ),
        button("Someone else", false, who_is_it(other, into)),
    ]
}

/// Pick somebody known, or type a new name.
pub(crate) fn who_is_it(tell: Tell, into: &str) -> Act {
    Act::Pick {
        title: "Who is this?".into(),
        among: Among::People,
        new: true,
        make: None,
        tell,
        into: into.into(),
    }
}

/// Voices and faces that may be this person's.
pub(crate) fn is_theirs(c: &Client<'_>, name: &str) -> Vec<Block> {
    let me = [json!({"name": name})];
    let known: Vec<&Value> = me.iter().collect();
    let found = asked_of(c, &known);
    if found.is_empty() {
        return Vec::new();
    }
    let mut b = vec![head("Is this them?", "")];
    b.extend(found.into_iter().map(|w| Block::Row(w.row)));
    b
}

fn names(c: &Client<'_>, voices: &[Value]) -> Vec<Waits> {
    let mut known: Vec<&Value> = voices.iter().filter(|v| n(v, "auto") == 0).collect();
    known.sort_by(|a, b| {
        let of = |v: &Value| v["minutes"].as_f64().unwrap_or(0.0);
        of(b).total_cmp(&of(a))
    });
    known.truncate(KNOWN);
    asked_of(c, &known)
}

fn asked_of(c: &Client<'_>, known: &[&Value]) -> Vec<Waits> {
    let calls: Vec<String> = known
        .iter()
        .flat_map(|v| {
            let who = encode(s(v, "name"));
            [
                format!("sounds?name={who}&limit=2"),
                format!("looks?person={who}&limit=2"),
            ]
        })
        .collect();
    let found = c.each(&calls);
    let mut out = Vec::new();
    for (two, v) in found.chunks(2).zip(known) {
        let who = s(v, "name");
        let at = encode(who);
        for x in two[0].iter().flat_map(|v| list(v, "suggestions")) {
            // (a voice in a file a workflow read, else a speaker of a recording)
            let print = x["print"].as_i64();
            let is = match print {
                Some(p) => json!({"prints": [p]}),
                None => json!({"ids": [x["id"]]}),
            };
            let was = s(x, "person");
            let with = |who: &str| {
                let mut b = is.clone();
                b["name"] = who.into();
                b
            };
            let (yes, other, into) = match print {
                Some(_) => (
                    Tell::call("POST", format!("voiceis?name={at}"), is.clone()),
                    Tell::call("POST", "voiceis".into(), is.clone()),
                    "?name",
                ),
                None => (
                    Tell::call("POST", "speaker".into(), with(who)),
                    Tell::call("POST", "speaker".into(), is.clone()),
                    "name",
                ),
            };
            let back = print.is_none().then(|| {
                if was.is_empty() {
                    Tell::call("POST", "unname".into(), is.clone())
                } else {
                    Tell::call("POST", "speaker".into(), with(was))
                }
            });
            let file = [s(x, "file"), s(x, "ref")]
                .into_iter()
                .find(|f| !f.is_empty())
                .unwrap_or_default();
            let hear = x["clip"]["t0"]
                .as_f64()
                .zip(x["media_id"].as_i64())
                .map(|(t, m)| Act::Hear {
                    id: format!("m{m}"),
                    name: file.into(),
                    at: (t - 0.5).max(0.0),
                });
            out.push(Waits {
                part: "names",
                row: Row {
                    lead: if hear.is_some() {
                        Lead::Play
                    } else {
                        Lead::Icon("person.wave.2")
                    },
                    lead_act: hear,
                    title: format!("Is this {who}?"),
                    detail: join([
                        file.to_string(),
                        sure(x),
                        if x["named"] == true && !was.is_empty() {
                            format!("now {was}")
                        } else {
                            String::new()
                        },
                    ]),
                    buttons: is_it(
                        who,
                        yes,
                        Tell::call("POST", format!("notvoice?name={at}"), is.clone()),
                        Tell::call("POST", format!("voiceagain?name={at}"), is.clone()),
                        back,
                        other,
                        into,
                    ),
                    ..Row::default()
                },
            });
        }
        for x in two[1].iter().flat_map(|v| list(v, "suggestions")) {
            let of = json!({"prints": [x["id"]], "name": who});
            out.push(Waits {
                part: "names",
                row: Row {
                    lead: picture_call(s(x, "image")).map_or(Lead::Icon("person"), Lead::Face),
                    title: format!("Is this {who}?"),
                    detail: join(["A face in a picture".into(), sure(x)]),
                    buttons: is_it(
                        who,
                        Tell::call("POST", "name".into(), of.clone()),
                        Tell::call("POST", "notthem".into(), of.clone()),
                        Tell::call("POST", "faceagain".into(), of.clone()),
                        None,
                        Tell::call("POST", "name".into(), of),
                        "name",
                    ),
                    ..Row::default()
                },
            });
        }
    }
    out
}

fn an(word: &str) -> String {
    let vowel = word
        .chars()
        .next()
        .is_some_and(|c| "aeiouAEIOU".contains(c));
    format!("{} {word}", if vowel { "an" } else { "a" })
}

/// Where a thing belongs, or what it is: a guess to take, or another.
#[expect(
    clippy::too_many_arguments,
    reason = "one call for each of the two parts"
)]
fn guess(
    part: &'static str,
    title: String,
    detail: String,
    yes: &str,
    said: String,
    call: &str,
    into: &'static str,
    (target, id): (&str, i64),
) -> Waits {
    let to = |id: Value| {
        let mut b = json!({"targets": [target]});
        b[into] = id;
        Tell::call("PUT", call.into(), b)
    };
    let homes = part == "homes";
    Waits {
        part,
        row: Row {
            lead: Lead::Icon(if homes { "folder" } else { "tag" }),
            title,
            detail,
            buttons: vec![
                button(yes, true, do_it(to(id.into()), said, Some(to(Value::Null)))),
                button(
                    "Choose",
                    false,
                    Act::Pick {
                        title: if homes {
                            "Where does it belong?"
                        } else {
                            "What is it?"
                        }
                        .into(),
                        among: if homes { Among::Homes } else { Among::Kinds },
                        new: false,
                        make: None,
                        tell: to(Value::Null),
                        into: into.into(),
                    },
                ),
            ],
            ..Row::default()
        },
    }
}

fn read(c: &Client<'_>, clock: &Clock) -> Result<All, Problem> {
    let calls = [
        ("Approvals", format!("waiting?state=pending&limit={PER}")),
        ("Voices", "voices".into()),
        ("Faces", "faces".into()),
        ("Homes", "homes".into()),
        ("Homes", "homeless?limit=200".into()),
        ("Kinds", "kinds".into()),
        ("Kinds", "kindless?limit=200".into()),
        ("Email", format!("mail?show=waiting&limit={PER}")),
        (
            "Doubles",
            format!("doubles?section=people&state=open&per={PER}"),
        ),
        (
            "Doubles",
            format!("doubles?section=other&state=open&per={PER}"),
        ),
        ("Datasets", "sets".into()),
        ("Same or not?", "same".into()),
        ("Documents", "papers?state=waiting".into()),
        ("Documents", "papers?due=1".into()),
    ];
    let paths: Vec<String> = calls.iter().map(|(_, p)| p.clone()).collect();
    let got = c.each(&paths);
    // (Fusion away, or this device not allowed: the whole screen says so)
    if let Some(Err(why)) = got.first() {
        return Err(why.clone());
    }
    let mut missing: Vec<&'static str> = calls
        .iter()
        .zip(&got)
        .filter(|(_, r)| r.is_err())
        .map(|((name, _), _)| *name)
        .collect();
    missing.dedup();
    let none = Value::Null;
    let v: Vec<&Value> = got.iter().map(|r| r.as_ref().unwrap_or(&none)).collect();
    let [
        approvals,
        voices,
        faces,
        homes,
        homeless,
        kinds,
        kindless,
        mail,
        people,
        things,
        sets,
        same,
        papers,
        due,
    ] = v[..]
    else {
        return Err(Problem::Said("Fusion's answer couldn't be read.".into()));
    };
    let mut items = Vec::new();
    let mut counts: Vec<(&'static str, u64)> = PARTS.iter().map(|(p, _)| (*p, 0)).collect();
    let mut counted = |part: &str, more: u64| {
        if let Some(c) = counts.iter_mut().find(|c| c.0 == part) {
            c.1 += more;
        }
    };

    for x in list(approvals, "approvals") {
        let id = x["id"].as_i64().unwrap_or(0);
        let flow = s(x, "flow");
        items.push(Waits {
            part: "approvals",
            row: Row {
                lead: Lead::Icon("checkmark"),
                title: s(x, "title").into(),
                detail: join([
                    match (s(x, "resource_name"), flow) {
                        ("", "assistant") => "From the assistant".into(),
                        ("", "") => String::new(),
                        ("", f) => format!("From the workflow {f}"),
                        (r, _) => r.into(),
                    },
                    x["created"]
                        .as_f64()
                        .map(|a| clock.moment(a))
                        .unwrap_or_default(),
                ]),
                text: match s(x, "message") {
                    "" => Vec::new(),
                    t => vec![Span::plain(t)],
                },
                buttons: vec![
                    button("Approve", true, Act::Tell(Tell::Approve { id, yes: true })),
                    button("Reject", false, Act::Tell(Tell::Approve { id, yes: false })),
                ],
                ..Row::default()
            },
        });
    }
    counted("approvals", n(approvals, "pending"));

    items.extend(list(papers, "items").iter().take(PER).map(|p| Waits {
        part: "papers",
        row: crate::papers::waits(p, clock),
    }));
    items.extend(list(due, "items").iter().map(|p| Waits {
        part: "papers",
        row: crate::papers::runs_out(p, clock),
    }));
    counted(
        "papers",
        (list(papers, "items").len() + list(due, "items").len()) as u64,
    );

    let guesses = names(c, list(voices, "voices"));
    let unnamed: Vec<&Value> = list(voices, "voices")
        .iter()
        .filter(|v| n(v, "auto") == 1)
        .collect();
    let groups = list(faces, "groups");
    counted(
        "names",
        (guesses.len() + groups.len() + unnamed.len()) as u64,
    );
    items.extend(guesses);
    items.extend(unknown(c, faces, true).into_iter().take(PER).map(|u| {
        let (title, sure, buttons) = match &u.like {
            Some((who, sure)) => {
                let of = json!({"group": u.group, "name": who});
                (
                    format!("Is this {who}?"),
                    format!("{sure}% alike"),
                    is_it(
                        who,
                        u.is(who),
                        Tell::call("POST", "notthem".into(), of.clone()),
                        Tell::call("POST", "faceagain".into(), of),
                        None,
                        u.is(""),
                        "name",
                    ),
                )
            }
            None => (
                "Who is this?".into(),
                "no match yet".into(),
                vec![button("Type a name", true, who_is_it(u.is(""), "name"))],
            ),
        };
        Waits {
            part: "names",
            row: Row {
                lead: u.picture.map_or(Lead::Icon("person"), Lead::Face),
                title,
                detail: format!("In {}, {sure}", count(u.pictures, "picture")),
                buttons,
                ..Row::default()
            },
        }
    }));
    items.extend(unnamed.into_iter().take(PER).map(|v| Waits {
        part: "names",
        row: unnamed_voice(v),
    }));

    // what Fusion has no guess for is one line, however much there is: that's sorting, for a larger screen
    let mut rest = |items: &mut Vec<Waits>, part: &'static str, left: u64, what: &str, at: &str| {
        if left > 0 {
            items.push(Waits {
                part,
                row: Row {
                    lead: Lead::Icon(if part == "homes" { "folder" } else { "tag" }),
                    title: format!("{} {what}", count(left, "thing")),
                    detail: "Sort them, or ask AI to guess".into(),
                    act: Some(Act::Web(at.into())),
                    ..Row::default()
                },
            });
        }
        counted(part, items.iter().filter(|i| i.part == part).count() as u64);
    };
    // (with no homes or kinds made yet, everything would be waiting: nothing is, then)
    if list(homes, "homes").iter().any(|h| h["archived"] != true) && homeless.is_object() {
        let all = list(homeless, "items");
        let sure: Vec<&Value> = all.iter().filter(|t| t["suggested"].is_object()).collect();
        for t in &sure {
            let home = s(&t["suggested"], "home");
            items.push(guess(
                "homes",
                format!("Where does {} belong?", s(t, "name")),
                format!("Guess: {home}"),
                home,
                format!("It's in {home} now"),
                "home",
                "home_id",
                (
                    s(t, "target"),
                    t["suggested"]["home_id"].as_i64().unwrap_or(0),
                ),
            ));
        }
        let left = n(homeless, "total").saturating_sub(sure.len() as u64);
        rest(&mut items, "homes", left, "without a home", "/homes/needs");
    }
    if !list(kinds, "classes").is_empty() && kindless.is_object() {
        let all = list(kindless, "items");
        let sure: Vec<&Value> = all.iter().filter(|t| t["guess"].is_object()).collect();
        for t in &sure {
            let kind = s(&t["guess"], "name");
            items.push(guess(
                "kinds",
                format!("Is {} {}?", s(t, "name"), an(kind)),
                match s(t, "type") {
                    "" => "No kind yet".into(),
                    k => k.into(),
                },
                "Yes",
                format!("It's {} now", an(kind)),
                "kind",
                "class_id",
                (s(t, "target"), t["guess"]["class_id"].as_i64().unwrap_or(0)),
            ));
        }
        let left = n(kindless, "total").saturating_sub(sure.len() as u64);
        rest(&mut items, "kinds", left, "without a kind", "/kinds/needs");
    }

    for m in list(mail, "items") {
        let id = n(m, "id");
        let subject = match s(m, "subject") {
            "" => "(no subject)",
            t => t,
        };
        let from = [s(&m["from"], "name"), s(&m["from"], "address")]
            .into_iter()
            .find(|f| !f.is_empty())
            .unwrap_or("an unknown sender");
        let leave = |b| Tell::call("POST", format!("mailleave?id={id}"), b);
        items.push(Waits {
            part: "email",
            row: Row {
                lead: Lead::Icon("envelope"),
                title: format!("Keep “{subject}”?"),
                detail: join([
                    format!("From {from}"),
                    list(m, "reasons")
                        .first()
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                ]),
                buttons: vec![
                    button(
                        "Keep",
                        true,
                        do_it(
                            Tell::call("POST", format!("mailkeep?id={id}"), Value::Null),
                            "Kept: it's in your library".into(),
                            None,
                        ),
                    ),
                    button(
                        "Leave out",
                        false,
                        do_it(
                            leave(Value::Null),
                            "Left out of your library: Fusion on your computer still has it, in Email"
                                .into(),
                            Some(leave(json!({"undo": true}))),
                        ),
                    ),
                ],
                ..Row::default()
            },
        });
    }
    counted("email", n(mail, "total"));

    for (d, what) in [(people, "person"), (things, "thing")] {
        for p in list(d, "pairs") {
            let (a, z) = (n(p, "a"), n(p, "b"));
            let first = n(p, "a_mentions") >= n(p, "b_mentions");
            let (keep, name) = if first {
                (a, s(p, "a_name"))
            } else {
                (z, s(p, "b_name"))
            };
            let why = match s(p, "why") {
                "" => list(p, "rules")
                    .first()
                    .and_then(Value::as_str)
                    .map(|r| s(&d["rules"], r))
                    .unwrap_or_default(),
                w => w,
            };
            let answer = |b| Tell::call("POST", format!("double?a={a}&b={z}"), b);
            let undo = || Some(Tell::call("POST", "undouble".into(), Value::Null));
            items.push(Waits {
                part: "doubles",
                row: Row {
                    lead: Lead::Icon("person.2"),
                    title: format!("Are {} and {} one {what}?", s(p, "a_name"), s(p, "b_name")),
                    detail: match join([
                        why.to_string(),
                        match n(p, "shared_docs") {
                            0 => String::new(),
                            k => count(k, "shared recording"),
                        },
                    ]) {
                        t if t.is_empty() => "Alike names".into(),
                        t => t,
                    },
                    buttons: vec![
                        button(
                            "Merge",
                            true,
                            do_it(
                                answer(json!({"action": "same", "keep": keep})),
                                format!("Merged into {name}"),
                                undo(),
                            ),
                        ),
                        button(
                            "Not the same",
                            false,
                            do_it(
                                answer(json!({"action": "different"})),
                                "Kept apart: you won't be asked again".into(),
                                undo(),
                            ),
                        ),
                    ],
                    ..Row::default()
                },
            });
        }
        counted("doubles", n(d, "total"));
    }

    let mut check = |title: String, detail: String, at: String| {
        items.push(Waits {
            part: "answers",
            row: Row {
                lead: Lead::Icon("checklist"),
                title,
                detail,
                act: Some(Act::Web(at)),
                ..Row::default()
            },
        });
        counted("answers", 1);
    };
    for x in list(sets, "datasets") {
        let left = n(&x["latest"]["counts"], "review");
        if s(&x["latest"], "state") == "draft" && left > 0 {
            check(
                format!("{} to check", count(left, "example")),
                format!("Dataset “{}”", s(x, "title")),
                format!("/datasets/{}", encode(s(x, "slug"))),
            );
        }
    }
    for k in list(same, "kinds") {
        let left = n(&k["answers"], "waiting");
        if left > 0 {
            check(
                format!("{} of {}s to judge", count(left, "pair"), s(k, "kind")),
                s(k, "question").into(),
                format!("/same?kind={}", encode(s(k, "kind"))),
            );
        }
    }
    Ok(All {
        items,
        counts,
        missing,
    })
}

/// A voice nobody named, to hear and name.
pub(crate) fn unnamed_voice(v: &Value) -> Row {
    let name = s(v, "name");
    Row {
        lead: Lead::Play,
        lead_act: Some(Act::HearVoice { name: name.into() }),
        title: "Whose voice is this?".into(),
        detail: join([
            name.to_string(),
            format!("in {}", count(n(v, "files"), "recording")),
        ]),
        buttons: vec![button(
            "Type a name",
            true,
            who_is_it(
                Tell::call("POST", format!("rename?name={}", encode(name)), json!({})),
                "to",
            ),
        )],
        ..Row::default()
    }
}

/// Where somebody talks longest: the recording, its name and the moment. For [`Act::HearVoice`].
pub fn voice_at(c: &Client<'_>, name: &str) -> Result<(String, String, f64), Problem> {
    let who = encode(name);
    let of = c.json("GET", &format!("speakers?voice={who}"), None)?;
    let clips = c.json("GET", &format!("clipsof?name={who}"), None)?;
    of.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| {
            let at = clips["clips"][n(x, "id").to_string()]["t0"].as_f64()?;
            Some((x["seconds"].as_f64().unwrap_or(0.0), x, at))
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, x, at)| {
            let file = [s(x, "file"), s(x, "name")]
                .into_iter()
                .find(|f| !f.is_empty())
                .unwrap_or(name);
            (
                format!("m{}", n(x, "media_id")),
                file.to_string(),
                (at - 0.5).max(0.0),
            )
        })
        .ok_or_else(|| Problem::Said("There is no clip of this voice to play.".into()))
}

/// How many things wait.
pub(crate) fn waiting(c: &Client<'_>, clock: &Clock) -> Result<u64, Problem> {
    Ok(read(c, clock)?.counts.iter().map(|c| c.1).sum())
}

/// What there is to pick from.
pub fn choices(c: &Client<'_>, among: &Among) -> Result<Vec<Choice>, Problem> {
    let mut all: Vec<Choice> = match among {
        Among::People => {
            let (v, f) = (
                c.json("GET", "voices", None)?,
                c.json("GET", "faces", None)?,
            );
            let mut names: Vec<&str> = list(&v, "voices")
                .iter()
                .filter(|v| n(v, "auto") == 0)
                .chain(list(&f, "people"))
                .map(|p| s(p, "name"))
                .collect();
            names.sort_unstable();
            names.dedup();
            names
                .into_iter()
                .map(|p| Choice {
                    label: p.into(),
                    detail: String::new(),
                    value: p.into(),
                })
                .collect()
        }
        Among::Homes => {
            let v = c.json("GET", "homes", None)?;
            let all = list(&v, "homes");
            all.iter()
                .filter(|h| h["archived"] != true)
                .map(|h| Choice {
                    label: s(h, "name").into(),
                    detail: within(h, all, home_kind(s(h, "kind"))),
                    value: h["id"].clone(),
                })
                .collect()
        }
        Among::Collections => {
            let v = c.json("GET", "collections", None)?;
            v.as_array()
                .into_iter()
                .flatten()
                .map(|x| Choice {
                    label: s(x, "name").into(),
                    detail: count(n(x, "members") + n(x, "docs"), "file"),
                    value: x["id"].clone(),
                })
                .collect()
        }
        Among::Folders => {
            let v = c.json("GET", "folders", None)?;
            list(&v, "folders")
                .iter()
                .map(|f| Choice {
                    label: s(f, "name").into(),
                    detail: s(f, "in").into(),
                    value: f["path"].clone(),
                })
                .collect()
        }
        // (each stands as the whole word it is: `person:Sana`)
        Among::Search(word) => {
            let v = c.json(
                "GET",
                &format!("complete?q={}&limit=100", encode(word)),
                None,
            )?;
            list(&v, "suggestions")
                .iter()
                .filter(|x| s(x, "kind") == "value")
                .filter_map(|x| s(x, "text").strip_prefix(word.as_str()))
                .map(|t| Choice {
                    label: t.into(),
                    detail: String::new(),
                    value: t.into(),
                })
                .collect()
        }
        Among::Tags => {
            let v = c.json("GET", "tags", None)?;
            list(&v, "tags")
                .iter()
                .map(|t| Choice {
                    label: s(t, "tag").into(),
                    detail: count(n(t, "resources"), "file"),
                    value: t["tag"].clone(),
                })
                .collect()
        }
        Among::Kinds => {
            let v = c.json("GET", "kinds", None)?;
            let all = list(&v, "classes");
            all.iter()
                .filter(|k| s(k, "state") == "accepted")
                .map(|k| Choice {
                    label: s(k, "name").into(),
                    detail: match s(k, "definition") {
                        "" => within(k, all, ""),
                        d => d.into(),
                    },
                    value: k["id"].clone(),
                })
                .collect()
        }
    };

    all.sort_by_key(|c| c.label.to_lowercase());
    Ok(all)
}

pub(crate) fn home_kind(kind: &str) -> &'static str {
    match kind {
        "project" => "Project",
        "area" => "Area",
        _ => "Resource",
    }
}

/// What it is, and what it's part of.
fn within(x: &Value, all: &[Value], what: &str) -> String {
    let of = x["parent_id"]
        .as_i64()
        .and_then(|p| all.iter().find(|a| a["id"].as_i64() == Some(p)))
        .map(|p| format!("in {}", s(p, "name")))
        .unwrap_or_default();
    join([what.to_string(), of])
}

pub(crate) fn page(c: &Client<'_>, here: &Here<'_>, part: &str) -> Result<Page, Problem> {
    let all = read(c, &here.clock)?;
    let change = may_change(here);
    let total: u64 = all.counts.iter().map(|c| c.1).sum();
    let mut b = Vec::new();
    if total > 0 {
        let of = |p: &str| all.counts.iter().find(|c| c.0 == p).map_or(0, |c| c.1);
        let mut tabs = vec![chip(
            "Everything",
            Some(total),
            part.is_empty(),
            Act::Swap(Go::ReviewOf {
                part: String::new(),
            }),
        )];
        tabs.extend(
            PARTS
                .iter()
                .filter(|(p, _)| of(p) > 0 || *p == part)
                .map(|(p, label)| {
                    chip(
                        label,
                        Some(of(p)),
                        *p == part,
                        Act::Swap(Go::ReviewOf { part: (*p).into() }),
                    )
                }),
        );
        b.push(Block::Sections(tabs));
    }
    if !all.missing.is_empty() {
        b.push(Block::Note(format!(
            "Couldn't read {}, so what waits there isn't here.",
            all.missing.join(", ")
        )));
    }
    if !change {
        b.push(Block::Note(LOOK_ONLY.into()));
    }
    let shown: Vec<Row> = all
        .items
        .into_iter()
        .filter(|i| part.is_empty() || i.part == part)
        .map(|i| i.row)
        .collect();
    if shown.is_empty() {
        b.push(Block::Note(
            "Nothing waits for you. Names, homes, email and approvals show up here when Fusion needs your answer."
                .into(),
        ));
    }
    let guesses = shown
        .iter()
        .filter(|r| r.buttons.iter().any(|b| b.label == "Choose"))
        .count();
    if change && guesses > 1 {
        b.push(Block::Head {
            title: String::new(),
            detail: String::new(),
            link: Some((
                "Take every guess".into(),
                Act::Sure {
                    title: "Take every guess?".into(),
                    detail: "Fusion puts each thing it has a guess for in that home or kind. You can change any of them later. Names, email, doubles and approvals still wait for you.".into(),
                    button: "Take them".into(),
                    tell: Tell::All(vec![
                        Tell::call("POST", "homeguesses".into(), json!({"limit": 500})),
                        Tell::call("POST", "kindguesses".into(), json!({"limit": 500})),
                    ]),
                },
            )),
        });
    }
    let listed = shown.len() as u64;
    b.extend(shown.into_iter().map(|mut r| {
        if !change {
            r.buttons.clear();
        }
        Block::Row(r)
    }));
    let of = if part.is_empty() {
        total
    } else {
        all.counts.iter().find(|c| c.0 == part).map_or(0, |c| c.1)
    };
    if of > listed {
        b.push(Block::Note(format!(
            "{} after these. They come up as you answer.",
            count(of - listed, "more thing")
        )));
    }
    Ok(Page {
        waiting: Some(total),
        ..Page::new("To review", b)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{account, fake, say};
    use crate::when::Clock;

    fn asked(part: &str) -> (Page, Vec<Choice>) {
        let all = json!({
            "waiting": {"pending": 0, "approvals": []},
            "voices": {"voices": [
                {"name": "Sana", "auto": 0, "minutes": 9.0, "files": 3},
                {"name": "Voice 4", "auto": 1, "minutes": 2.0, "files": 1}]},
            "faces": {"people": [{"name": "Omar"}, {"name": "Sana"}], "groups": []},
            "sounds": {"suggestions": [
                {"id": 8, "file": "Tea.m4a", "media_id": 2, "person": "Voice 4", "named": false, "similarity": 0.61, "clip": {"t0": 4.0}},
                {"print": 5, "ref": "x3", "similarity": 0.55}]},
            "looks": {"suggestions": []},
            "homes": {"homes": [
                {"id": 1, "name": "Family", "kind": "area", "parent_id": null, "archived": false},
                {"id": 2, "name": "Eid", "kind": "project", "parent_id": 1, "archived": false}]},
            "homeless": {"total": 5, "items": [
                {"target": "e7", "name": "Lahore", "suggested": {"home_id": 2, "home": "Eid"}}, {"target": "e8", "name": "Tea", "suggested": null}]},
            "kinds": {"classes": []},
            "kindless": {"items": [], "total": 0},
            "mail": {"total": 40, "items": [{"id": 9, "subject": "", "from": {"name": "", "address": "b@example.com"}, "reasons": ["Sent to many"]}]},
            "doubles": {"total": 1, "rules": {"B4": "initials"}, "pairs": [
                {"a": 3, "b": 4, "a_name": "S. Malik", "b_name": "Sana Malik", "a_mentions": 1, "b_mentions": 8, "rules": ["B4"], "shared_docs": 2}]},
            "sets": {"datasets": [{"slug": "tea", "title": "Tea", "latest": {"state": "draft", "counts": {"review": 3}}}]},
            "same": null,
            "papers": {"items": []},
        });
        let http = fake(|c| {
            let path = c.url.split_once("/phone/v1/").unwrap().1;
            match &all[path.split('?').next().unwrap()] {
                Value::Null => say(404, &json!({"error": "no"})),
                v => say(200, v),
            }
        });
        let a = account();
        let c = Client::new(&http, &a, "t");
        let here = Here {
            account: Some(&a),
            clock: Clock {
                now: 1_716_200_000,
                offset: |_| 0,
            },
            waiting: &[],
            offline: &[],
        };
        (
            page(&c, &here, part).unwrap(),
            choices(&c, &Among::Homes).unwrap(),
        )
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
    fn everything_that_waits_is_asked_on_its_row() {
        let (p, homes) = asked("");
        // 3 names, a home and the rest of them, 40 emails, a double for people and one for things, a dataset
        assert_eq!(p.waiting, Some(48));
        assert!(
            p.blocks
                .iter()
                .any(|b| matches!(b, Block::Note(t) if t.contains("Couldn't read Same or not?")))
        );
        let r = rows(&p);
        assert_eq!(r[0].title, "Is this Sana?");
        assert_eq!(r[0].detail, "Tea.m4a, 61% alike");
        assert_eq!(
            r[0].lead_act,
            Some(Act::Hear {
                id: "m2".into(),
                name: "Tea.m4a".into(),
                at: 3.5
            })
        );
        // the right voice's call for each: a speaker of a recording, a voice in a file
        let Act::Do { tell, undo, .. } = &r[0].buttons[0].act else {
            panic!("yes does it")
        };
        assert_eq!(
            *tell,
            Tell::call(
                "POST",
                "speaker".into(),
                json!({"ids": [8], "name": "Sana"})
            )
        );
        assert_eq!(
            *undo,
            Some(Tell::call(
                "POST",
                "speaker".into(),
                json!({"ids": [8], "name": "Voice 4"})
            ))
        );
        let Act::Pick { tell, into, .. } = &r[1].buttons[2].act else {
            panic!("someone else is picked")
        };
        assert_eq!(
            tell.with(into, "Omar K"),
            Tell::call(
                "POST",
                "voiceis?name=Omar%20K".into(),
                json!({"prints": [5]})
            )
        );
        assert!(matches!(&r[2].lead_act, Some(Act::HearVoice { name }) if name == "Voice 4"));
        let home = r
            .iter()
            .find(|r| r.title == "Where does Lahore belong?")
            .unwrap();
        let Act::Do { tell, .. } = &home.buttons[0].act else {
            panic!("the guess is taken")
        };
        assert_eq!(
            *tell,
            Tell::call(
                "PUT",
                "home".into(),
                json!({"targets": ["e7"], "home_id": 2})
            )
        );
        assert!(r.iter().any(|r| r.title == "4 things without a home"));
        assert!(r.iter().any(|r| r.title == "Keep “(no subject)”?"));
        assert!(r.iter().any(|r| r.title == "3 examples to check"));
        assert_eq!(homes[0].label, "Eid");
        assert_eq!(homes[0].detail, "Project, in Family");
    }

    #[test]
    fn a_double_is_kept_under_the_name_met_most() {
        let (p, _) = asked("doubles");
        let r = rows(&p);
        assert_eq!(r[0].detail, "initials, 2 shared recordings");
        let Act::Do { tell, .. } = &r[0].buttons[0].act else {
            panic!("merged")
        };
        assert_eq!(
            *tell,
            Tell::call(
                "POST",
                "double?a=3&b=4".into(),
                json!({"action": "same", "keep": 4})
            )
        );
    }
}
