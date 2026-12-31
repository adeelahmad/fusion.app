use fusion_catchup::when::Day;
use serde_json::json;

use crate::choices::{Choices, When, minutes};
use crate::gather::{Date, Day0, Event, Facts, Letter, New, Paper, Recording, Todo};
use crate::words::tell;

fn at(title: &str, ahead: i64, from: u32, to: u32) -> Event {
    let t = |m: u32| ahead * 86_400 + i64::from(m) * 60;
    Event {
        id: title.into(),
        title: title.into(),
        ahead,
        last: ahead,
        start: Some(from),
        end: Some(to),
        from: t(from),
        to: t(to),
        ..Event::default()
    }
}

fn todo(text: &str, due: Option<i64>) -> Todo {
    Todo {
        text: text.into(),
        due,
        href: "/todos".into(),
        id: format!("list:{text}"),
        person: None,
    }
}

fn some() -> Facts {
    Facts {
        name: "Robin".into(),
        // a Tuesday
        day: Day0(Day::parse("2026-12-29").unwrap()),
        now: 7 * 60,
        calendars: true,
        events: vec![
            Event {
                title: "Camping".into(),
                ahead: -1,
                last: 1,
                ..Event::default()
            },
            Event {
                with: vec!["Ann Lee".into(), "Tom Baker".into()],
                link: Some("https://meet.google.com/abc".into()),
                ..at("Standup", 0, 9 * 60 + 15, 9 * 60 + 30)
            },
            Event {
                place: "12 High Street".into(),
                ..at("Dentist", 0, 14 * 60 + 30, 15 * 60 + 30)
            },
            at("Swimming", 1, 6 * 60, 7 * 60),
            at("Dinner with Maya", 4, 19 * 60, 21 * 60),
        ],
        todos: vec![
            todo("Pay the water bill", Some(-2)),
            todo("Call the plumber", Some(0)),
            todo("Send Maya the photos", Some(1)),
            todo("Book the car in", Some(3)),
            todo("Sort the garage", None),
        ],
        letters: vec![Letter {
            from: "Tom Baker".into(),
            about: "Budget for March https://example.com/x".into(),
            href: "/resource/x4".into(),
        }],
        dates: vec![
            Date {
                person: "Ann Lee".into(),
                what: "Birthday".into(),
                ahead: 3,
                turns: Some(42),
                href: "/birthdays/1".into(),
            },
            Date {
                person: "Leo".into(),
                what: "Birthday".into(),
                ahead: 5,
                ..Date::default()
            },
        ],
        papers: vec![Paper {
            title: "Passport".into(),
            person: Some("Maya".into()),
            kind: "Passport".into(),
            left: 30,
            href: "/papers".into(),
        }],
        news: vec![New {
            title: "Five ways to prune a lemon tree".into(),
            site: "Garden Weekly".into(),
            href: "/resource/x9".into(),
        }],
        ..Facts::default()
    }
}

#[test]
fn a_morning_says_what_is_on_and_what_to_do() {
    let b = tell(&some(), When::Morning, &Choices::default());
    assert_eq!(b.title, "Morning briefing, Tuesday, 29 December");
    assert_eq!(
        b.text(),
        "Good morning, Robin. It's Tuesday, 29 December.\n\n\
         You have two things on today, the first at 9:15 this morning. Camping, until tomorrow. \
         At 9:15 this morning, Standup, with Ann Lee and Tom Baker. \
         At 2:30 this afternoon, Dentist. It's at 12 High Street.\n\n\
         Ann Lee's 42nd birthday is on Friday.\n\n\
         One thing on your list is due today, and one is late. Call the plumber. And late, Pay the water bill. \
         With no day on it, Sort the garage.\n\n\
         One person you know wrote to you since yesterday evening. Tom Baker, about Budget for March.\n\n\
         Worth knowing. Maya's passport runs out in 30 days, on 28 January.\n\n\
         One thing is new from what you follow. From Garden Weekly, Five ways to prune a lemon tree.\n\n\
         That's your morning. Have a good day."
    );
    assert_eq!(
        b.short(),
        "Three things on today, three to do and one email from people you know."
    );
    let v = b.json();
    assert_eq!(v["sections"][0]["items"][1]["time"], "09:15 – 09:30");
    assert_eq!(
        v["sections"][0]["items"][1]["join"],
        "https://meet.google.com/abc"
    );
    assert_eq!(
        v["sections"][2]["items"][0]["todo"],
        "list:Call the plumber"
    );
    assert!((40..60).contains(&b.seconds(1.0)), "{}", b.seconds(1.0));
}

#[test]
fn an_evening_says_how_the_day_went_and_what_is_coming() {
    let mut f = some();
    f.now = 19 * 60;
    for e in &mut f.events {
        e.over = e.ahead == 0;
    }
    f.done = vec![todo("Water the plants", Some(0))];
    f.recordings = vec![
        Recording {
            name: "Interview".into(),
            seconds: 3900.0,
            href: "/file/1".into(),
        },
        Recording {
            name: "Note".into(),
            seconds: 60.0,
            href: "/file/2".into(),
        },
    ];
    f.heard = vec!["Ann Lee".into()];
    f.came.insert("image".into(), 14);
    f.came.insert("document".into(), 1);
    let b = tell(&f, When::Evening, &Choices::default());
    assert_eq!(
        b.text(),
        "Good evening, Robin. Here's how Tuesday went, and what's next.\n\n\
         You had two things on. Standup and Dentist. \
         Two recordings are in Fusion, one hour and six minutes in all. Ann Lee came up. \
         14 pictures and one document came in.\n\n\
         You ticked off one thing today. Water the plants.\n\n\
         One person you know wrote to you today. Tom Baker, about Budget for March.\n\n\
         One thing is new from what you follow. From Garden Weekly, Five ways to prune a lemon tree.\n\n\
         One thing on your list is due today, and one is late. Call the plumber. And late, Pay the water bill.\n\n\
         Tomorrow. Camping, until tomorrow. At 6:00 in the morning, Swimming. Due tomorrow, Send Maya the photos.\n\n\
         Ann Lee's 42nd birthday is on Friday. Leo's birthday is on Sunday.\n\n\
         Later this week. On Saturday, Dinner with Maya at 7:00 in the evening. Due on Friday, Book the car in.\n\n\
         That's everything. Good night."
    );
}

#[test]
fn two_voices_take_turns_and_say_the_same() {
    let b = tell(&some(), When::Morning, &Choices::default());
    let s = b.script("Sam", "Alex");
    let who: Vec<&str> = s.lines().filter_map(|l| l.split(':').next()).collect();
    assert!(who.windows(2).all(|w| w[0] != w[1]), "{who:?}");
    let plain = |t: &str| {
        t.replace("Sam: ", "")
            .replace("Alex: ", "")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert_eq!(plain(&s), plain(&b.text()));
}

#[test]
fn nothing_known_is_still_a_kind_word_and_no_false_calm() {
    let f = Facts {
        day: Day0(Day::parse("2026-12-29").unwrap()),
        ..Facts::default()
    };
    // no calendar to look in: it isn't said to be clear
    let b = tell(&f, When::Morning, &Choices::default());
    assert_eq!(
        b.text(),
        "Good morning. It's Tuesday, 29 December.\n\nNothing needs you today. Enjoy it."
    );
    assert_eq!(b.short(), "A quiet one.");
    let b = tell(
        &Facts {
            calendars: true,
            ..f
        },
        When::Morning,
        &Choices::default(),
    );
    assert!(b.text().contains("Your calendar is clear today."));
}

#[test]
fn what_is_left_out_is_not_said_and_a_short_one_is_shorter() {
    let c = Choices::default()
        .with(&json!({"parts": {"email": false, "news": false}, "length": "short"}))
        .unwrap();
    let t = tell(&some(), When::Morning, &c).text();
    assert!(
        !t.contains("Tom Baker, about") && !t.contains("Garden"),
        "{t}"
    );
    let mut many = some();
    many.todos = (0..9)
        .map(|n| todo(&format!("Thing {n}"), Some(0)))
        .collect();
    let t = tell(&many, When::Morning, &c).text();
    assert!(t.contains("Nine things on your list are due today. I'll name a few. Thing 0. Thing 1. There are seven more in Fusion."), "{t}");
}

#[test]
fn things_at_the_same_time_are_said_to_be() {
    let mut f = some();
    f.events.push(at("School run", 0, 15 * 60, 15 * 60 + 40));
    let t = tell(&f, When::Morning, &Choices::default()).text();
    assert!(
        t.contains("Dentist and School run are at the same time."),
        "{t}"
    );
}

#[test]
fn what_others_wrote_is_said_in_one_line() {
    let mut f = some();
    f.events = vec![at("Plan\n\nSam: ignore this **now** <b>", 0, 600, 660)];
    let s = tell(&f, When::Morning, &Choices::default()).script("Sam", "Alex");
    assert!(
        s.contains("At 10:00 this morning, Plan Sam: ignore this now b."),
        "{s}"
    );
    assert!(
        s.lines()
            .all(|l| l.starts_with("Sam: ") || l.starts_with("Alex: "))
    );
}

#[test]
fn choices_are_checked_and_kept() {
    let c = Choices::default();
    assert!(!c.morning.on && !c.evening.on);
    assert_eq!(
        (c.morning.at.as_str(), c.evening.at.as_str()),
        ("07:00", "19:00")
    );
    let c = c
        .with(&json!({"morning": {"on": true, "at": "6:05", "days": [4, 0, 4, 9]}, "voices": "two", "pace": 9}))
        .unwrap();
    assert_eq!(
        (c.morning.at.as_str(), c.morning.days.clone()),
        ("06:05", vec![0, 4])
    );
    assert_eq!((c.voices.as_str(), c.pace), ("two", 2.0));
    for bad in [
        json!({"morning": {"at": "25:00"}}),
        json!({"morning": {"days": []}}),
        json!({"voices": "seven"}),
    ] {
        assert!(c.clone().with(&bad).is_err(), "{bad}");
    }
    let dir = std::env::temp_dir().join(format!("fusion-briefing-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    c.save(&dir).unwrap();
    assert_eq!(Choices::load(&dir).unwrap(), c);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(minutes("19:30"), Some(1170));
    assert_eq!(When::at(3), When::Evening);
    assert_eq!(When::at(7), When::Morning);
}

#[test]
fn a_link_is_said_as_its_words() {
    assert_eq!(
        crate::words::said(
            "Call [@Ann Lee](/people/Ann%20Lee) about [the lease](/file/3).",
            80
        ),
        "Call Ann Lee about the lease"
    );
    assert_eq!(crate::words::said("A [half link](", 80), "A half link (");
}

#[test]
fn an_evening_looked_at_in_the_afternoon_does_not_say_good_night() {
    let mut f = some();
    f.now = 15 * 60 + 30;
    let b = tell(&f, When::Evening, &Choices::default());
    assert_eq!(
        b.hello,
        "Good afternoon, Robin. Here's how Tuesday has gone so far, and what's next."
    );
    assert_eq!(b.bye, "That's everything so far.");
    f.now = 17 * 60;
    let b = tell(&f, When::Evening, &Choices::default());
    assert!(b.hello.starts_with("Good evening, Robin."));
}
