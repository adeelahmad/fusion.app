//! People's birthdays and other days worth remembering (ADR-193): the nearest first, written down with a line of
//! words, and told of on the morning they come.

use serde_json::{Value, json};

use crate::client::{Client, Problem};
use crate::outside::Due;
use crate::page::{Act, Block, Button, Go, Lead, Row, State, Tell};
use crate::recording::write;
use crate::screens::{Here, button, first_letter, head, join, list, may_change, n, s};
use crate::when::Clock;

/// How many people without a birthday are offered.
const OFFERED: usize = 12;

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// `Omar’s`, `Omar Rivers’`: as Fusion's own notices say it.
fn whose(person: &str) -> String {
    format!("{person}{}", if person.ends_with('s') { "’" } else { "’s" })
}

/// `3 April`, with its year when that's known.
fn day(d: &Value) -> String {
    let month = usize::try_from(n(d, "month"))
        .ok()
        .and_then(|m| MONTHS.get(m.checked_sub(1)?))
        .copied()
        .unwrap_or_default();
    match d["year"].as_i64() {
        Some(y) => format!("{} {month} {y}", n(d, "day")),
        None => format!("{} {month}", n(d, "day")),
    }
}

fn soon(d: &Value) -> Option<String> {
    match d["in_days"].as_i64()? {
        0 => Some("Today".into()),
        1 => Some("Tomorrow".into()),
        k @ 2..=31 => Some(format!("In {k} days")),
        _ => None,
    }
}

fn at(d: &Value) -> String {
    format!("date?id={}", n(d, "id"))
}

fn add(person: &str, date: &str) -> Tell {
    Tell::call(
        "POST",
        "dates".into(),
        json!({"person": person, "date": date}),
    )
}

/// The way to write down somebody's birthday.
fn ask(person: &str) -> Act {
    write(
        &format!("When is {} birthday?", whose(person)),
        "3 April 1990, or 3 April",
        "",
        false,
        add(person, ""),
        "date",
    )
}

fn changes(d: &Value) -> Vec<Button> {
    let put = || Tell::call("PUT", at(d), json!({}));
    let title = s(d, "title");
    let never = d["remind"].as_i64() == Some(-1);
    let mut back = json!({"person": d["person"], "kind": d["kind"], "name": d["name"], "date": d["date"], "remind": d["remind"]});
    if !s(d, "note").is_empty() {
        back["note"] = d["note"].clone();
    }
    vec![
        button(
            "Change the day",
            false,
            write(
                &format!("{} {}", whose(s(d, "person")), title.to_lowercase()),
                "3 April 1990, or 3 April",
                &day(d),
                false,
                put(),
                "date",
            ),
        ),
        button(
            "Note",
            false,
            write(
                "Note",
                "What they'd like, what you gave",
                s(d, "note"),
                true,
                put(),
                "note",
            ),
        ),
        button(
            if never {
                "Remind me"
            } else {
                "Don’t remind me"
            },
            false,
            Act::Do {
                tell: Tell::call("PUT", at(d), json!({"remind": if never { 7 } else { -1 }})),
                said: if never {
                    "You'll hear a week before, and on the day"
                } else {
                    "You won't be reminded"
                }
                .into(),
                undo: Some(Tell::call("PUT", at(d), json!({"remind": d["remind"]}))),
            },
        ),
        button(
            "Remove",
            false,
            Act::Do {
                tell: Tell::call("DELETE", at(d), Value::Null),
                said: format!("{title} removed"),
                undo: Some(Tell::call("POST", "dates".into(), back)),
            },
        ),
    ]
}

/// One day. `whose`: beside other people's, so it says whose; else what it is.
fn row(d: &Value, whose: bool, may: bool) -> Row {
    let birthday = s(d, "kind") == "birthday";
    let (person, title) = (s(d, "person"), s(d, "title"));
    Row {
        lead: if whose {
            Lead::Letter(first_letter(person))
        } else {
            Lead::Icon("gift")
        },
        title: if whose { person } else { title }.into(),
        detail: join([
            if whose && !birthday {
                title.into()
            } else {
                String::new()
            },
            day(d),
            match d["turns"].as_i64() {
                Some(k) if birthday => format!("turns {k}"),
                Some(k) if k > 1 => format!("{k} years"),
                _ => String::new(),
            },
            s(d, "note").into(),
        ]),
        state: soon(d).map(|label| State { label, good: true }),
        act: whose.then(|| {
            Act::Open(Go::Person {
                name: person.into(),
            })
        }),
        menu: if may { changes(d) } else { Vec::new() },
        ..Row::default()
    }
}

/// Birthdays that documents say, each for a yes or no.
fn asked(v: &Value) -> Vec<Block> {
    let all = list(v, "suggested");
    if all.is_empty() {
        return Vec::new();
    }
    let mut b = vec![head("Is this right?", "From your documents")];
    b.extend(all.iter().map(|x| {
        let (person, date) = (s(x, "person"), s(x, "date"));
        let part = |i: usize| date.split('-').nth(i).and_then(|t| t.parse::<i64>().ok());
        let said = day(
            &json!({"year": part(0), "month": part(1).unwrap_or(0), "day": part(2).unwrap_or(0)}),
        );
        Block::Row(Row {
            lead: Lead::Icon("gift"),
            title: format!("Is {} birthday {said}?", whose(person)),
            detail: format!("“{}” says so", s(&x["from"], "title")),
            buttons: vec![
                button(
                    "Yes",
                    true,
                    Act::Do {
                        tell: Tell::call(
                            "POST",
                            "dates".into(),
                            json!({"person": person, "date": date, "read": true}),
                        ),
                        said: format!("{} birthday is written down", whose(person)),
                        undo: None,
                    },
                ),
                button(
                    "No",
                    false,
                    Act::Do {
                        tell: Tell::call(
                            "POST",
                            "notdate".into(),
                            json!({"person": person, "date": date}),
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

/// Everyone's days, the nearest first, then who has none yet.
pub(crate) fn page(c: &Client<'_>, here: &Here<'_>) -> Result<Vec<Block>, Problem> {
    let may = may_change(here);
    let v = c.json("GET", "dates", None)?;
    let all = list(&v, "items");
    let mut b = if may { asked(&v) } else { Vec::new() };
    if all.is_empty() {
        b.push(Block::Note(
            "No birthdays yet. Write down the first: Fusion reminds you a week before, and on the day.".into(),
        ));
    }
    let (near, later): (Vec<&Value>, Vec<&Value>) = all
        .iter()
        .partition(|d| d["in_days"].as_i64().is_some_and(|k| k <= 31));
    for (title, some) in [("Coming up", near), ("Later", later)] {
        if !some.is_empty() {
            b.push(head(title, ""));
            b.extend(some.into_iter().map(|d| Block::Row(row(d, true, may))));
        }
    }
    if !may {
        return Ok(b);
    }
    b.push(Block::Link {
        label: "Add a birthday".into(),
        act: write(
            "Whose birthday, and when?",
            "Omar Rivers, 3 April 1990",
            "",
            false,
            Tell::call("POST", "dates".into(), json!({})),
            "line",
        ),
    });
    let has = |name: &str| {
        all.iter()
            .any(|d| s(d, "kind") == "birthday" && s(d, "person").eq_ignore_ascii_case(name))
    };
    let people = c.json("GET", "choices", None).unwrap_or_default();
    let none: Vec<&str> = list(&people, "people")
        .iter()
        .filter_map(Value::as_str)
        .filter(|p| !has(p))
        .take(OFFERED)
        .collect();
    if !none.is_empty() {
        b.push(head("Not written down yet", ""));
        b.extend(none.into_iter().map(|p| {
            Block::Row(Row {
                lead: Lead::Letter(first_letter(p)),
                title: p.into(),
                detail: "Add their birthday".into(),
                act: Some(ask(p)),
                ..Row::default()
            })
        }));
    }
    Ok(b)
}

/// On somebody's page: their days, or the way to write down their birthday. `v`: what Fusion answered.
pub(crate) fn of_person(name: &str, v: &Value, may: bool) -> Vec<Block> {
    if !v.is_object() {
        return Vec::new();
    }
    let all = list(v, "items");
    let mut b: Vec<Block> = all.iter().map(|d| Block::Row(row(d, false, may))).collect();
    if !may {
        return b;
    }
    let maybe = asked(v);
    if !all.iter().any(|d| s(d, "kind") == "birthday") && maybe.is_empty() {
        b.push(Block::Row(Row {
            lead: Lead::Icon("gift"),
            title: "Add a birthday".into(),
            detail: "Fusion reminds you in time".into(),
            act: Some(ask(name)),
            ..Row::default()
        }));
    }
    b.extend(maybe);
    b
}

/// The mornings to be told on this device: the day itself, and some days before.
pub(crate) fn mornings(c: &Client<'_>, clock: &Clock) -> Vec<Due> {
    // (a computer with an older Fusion, or one that doesn't share the library, has none to give)
    let Ok(v) = c.json(
        "GET",
        &format!("dates?days={}", crate::outside::AHEAD),
        None,
    ) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for d in list(&v, "items") {
        let (Some(left), Some(remind)) = (d["in_days"].as_i64(), d["remind"].as_i64()) else {
            continue;
        };
        if remind < 0 {
            continue;
        }
        let (person, title) = (s(d, "person"), s(d, "title"));
        let what = format!(
            "{} {}",
            whose(person),
            if s(d, "kind") == "other" {
                title.into()
            } else {
                title.to_lowercase()
            }
        );
        let turns = match d["turns"].as_i64() {
            Some(k) if s(d, "kind") == "birthday" => format!("{person} turns {k}"),
            _ => String::new(),
        };
        out.push(Due {
            id: format!("date-{}", n(d, "id")),
            title: format!("{what} is today"),
            text: turns.clone(),
            day: s(d, "next").into(),
        });
        if remind > 0 && left >= remind {
            out.push(Due {
                id: format!("date-{}-before", n(d, "id")),
                title: format!(
                    "{what} is {}",
                    if remind == 1 {
                        "tomorrow".into()
                    } else {
                        format!("in {remind} days")
                    }
                ),
                text: turns,
                day: clock.date(left - remind),
            });
        }
    }
    out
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

    fn days() -> Value {
        json!({"items": [
            {"id": 3, "person": "Omar", "kind": "birthday", "name": "", "title": "Birthday", "date": "2012-05-25", "year": 2012,
             "month": 5, "day": 25, "note": "Trains", "remind": 3, "next": "2024-05-25", "in_days": 5, "turns": 12},
            {"id": 4, "person": "Sara", "kind": "other", "name": "First day", "title": "First day", "date": "--09-01", "year": null,
             "month": 9, "day": 1, "note": null, "remind": -1, "next": "2024-09-01", "in_days": 104, "turns": null}],
            "suggested": [{"person": "Hana", "date": "2015-05-04", "from": {"ref": "x7", "title": "Passport"}}]})
    }

    fn answered(path: &str) -> Value {
        match path.split('?').next().unwrap() {
            "dates" => days(),
            "choices" => json!({"people": ["omar", "Hana", "Sara"]}),
            _ => Value::Null,
        }
    }

    fn shown(change: bool) -> Page {
        let http = fake(|c| say(200, &answered(c.url.split_once("/phone/v1/").unwrap().1)));
        let mut a = account();
        a.change = change;
        let here = Here {
            account: Some(&a),
            clock: CLOCK,
            waiting: &[],
            offline: &[],
        };
        load(&Go::Birthdays, &Client::new(&http, &a, "t"), &here).unwrap()
    }

    fn rows(b: &[Block]) -> Vec<&Row> {
        b.iter()
            .filter_map(|b| if let Block::Row(r) = b { Some(r) } else { None })
            .collect()
    }

    #[test]
    fn birthdays_are_shown_and_written_down() {
        let p = shown(true);
        let r = rows(&p.blocks);
        assert_eq!(r[0].title, "Is Hana’s birthday 4 May 2015?");
        assert_eq!(
            (r[1].title.as_str(), r[1].detail.as_str()),
            ("Omar", "25 May 2012, turns 12, Trains")
        );
        assert_eq!(r[1].state.as_ref().unwrap().label, "In 5 days");
        assert_eq!(
            (r[2].title.as_str(), r[2].detail.as_str(), &r[2].state),
            ("Sara", "First day, 1 September", &None)
        );
        // (Omar has one; the others are offered)
        assert_eq!(
            r[3..].iter().map(|r| r.title.as_str()).collect::<Vec<_>>(),
            ["Hana", "Sara"]
        );
        let Some(Act::Write { tell, into, .. }) = &r[3].act else {
            panic!("asked for the day")
        };
        assert_eq!(tell.with(into, "3 April"), add("Hana", "3 April"));
        // taking one away can be taken back, whole
        let Act::Do {
            undo: Some(Tell::Call { body, .. }),
            ..
        } = &r[1].menu[3].act
        else {
            panic!("removed")
        };
        assert_eq!(
            (&body["date"], &body["note"], &body["remind"]),
            (&json!("2012-05-25"), &json!("Trains"), &json!(3))
        );
    }

    #[test]
    fn a_device_that_only_looks_changes_nothing() {
        let p = shown(false);
        let r = rows(&p.blocks);
        assert_eq!(r.len(), 2);
        assert!(r.iter().all(|r| r.menu.is_empty() && r.buttons.is_empty()));
        assert!(of_person("Hana", &json!({"items": [], "suggested": []}), false).is_empty());
    }

    #[test]
    fn a_birthday_is_told_before_and_on_its_morning() {
        let http = fake(|c| say(200, &answered(c.url.split_once("/phone/v1/").unwrap().1)));
        let a = account();
        let all = mornings(&Client::new(&http, &a, "t"), &CLOCK);
        let said: Vec<_> = all
            .iter()
            .map(|d| (d.day.as_str(), d.title.as_str(), d.text.as_str()))
            .collect();
        assert_eq!(
            said,
            [
                ("2024-05-25", "Omar’s birthday is today", "Omar turns 12"),
                (
                    "2024-05-22",
                    "Omar’s birthday is in 3 days",
                    "Omar turns 12"
                ),
            ]
        );
    }
}
