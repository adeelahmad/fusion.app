//! The rules on invented lines: what they keep, and the small talk they leave.

use crate::cues::{Found, Kind, Said, find, seems_done};
use crate::when::{Day, due};

fn talk(lines: &[(usize, &str)]) -> Vec<Found> {
    let l: Vec<Said> = lines
        .iter()
        .enumerate()
        .map(|(k, (who, t))| Said {
            idx: k as i64,
            who: *who,
            text: (*t).into(),
            ..Said::default()
        })
        .collect();
    let n = lines.iter().map(|l| l.0).max().unwrap_or(0) + 1;
    find(&l, n.max(2), Day::parse("2026-12-16")) // a Wednesday
}

#[test]
fn every_pattern_compiles() {
    assert!(crate::cues::compiled());
}

#[test]
fn days() {
    let wed = Day::parse("2026-12-16").unwrap();
    assert_eq!(wed.weekday(), 2);
    assert_eq!(wed.text(), "2026-12-16");
    for (said, want) in [
        ("I'll send it tonight", "2026-12-16"),
        ("tomorrow morning", "2026-12-17"),
        ("kal bhej dunga", "2026-12-17"),
        ("by Friday", "2026-12-18"),
        ("next Friday", "2026-12-25"),
        ("next Monday", "2026-12-21"),
        ("on Wednesday", "2026-12-23"),
        ("this weekend", "2026-12-20"),
        ("next week", "2026-12-27"),
        ("in two weeks", "2026-12-30"),
        ("a week on Saturday", "2026-12-26"),
        ("a week tomorrow", "2026-12-24"),
        ("three weeks today", "2027-01-06"),
        ("a fortnight today", "2026-12-30"),
        ("Friday week", "2026-12-25"),
        ("two weeks on Friday", "2027-01-01"),
        ("on the 5th", "2027-01-05"),
        ("on 3 January", "2027-01-03"),
        ("May 5th", "2027-05-05"),
        ("end of the month", "2026-12-31"),
        ("next month", "2027-01-31"),
    ] {
        assert_eq!(
            due(said, wed).map(Day::text).as_deref(),
            Some(want),
            "{said}"
        );
    }
    assert_eq!(due("some day", wed), None);
    assert_eq!(Day::parse("2026-02-30"), None);
}

#[test]
fn promises_kept() {
    for (said, want) in [
        (
            "I'll send you the photos from Lahore tomorrow.",
            "send you the photos from Lahore tomorrow",
        ),
        (
            "Don't worry, I'll definitely call your mum.",
            "call your mum",
        ),
        (
            "I'm going to bring the drill back on Saturday, so you can finish.",
            "bring the drill back on Saturday",
        ),
        ("I will pay you back next week.", "pay you back next week"),
        (
            "I'll drive you to the hospital, Mum.",
            "drive you to the hospital",
        ),
        (
            "I’ll introduce you to Hassan because he knows them.",
            "introduce you to Hassan",
        ),
        (
            "Okay, I'll let you know by Friday.",
            "let you know by Friday",
        ),
        ("I promise I'll come to the recital.", "come to the recital"),
    ] {
        let f = talk(&[(0, said), (1, "Thanks.")]);
        assert_eq!(f.len(), 1, "{said}: {f:?}");
        assert_eq!(
            (f[0].kind, f[0].text.as_str(), f[0].from, f[0].to),
            (Kind::Promise, want, 0, Some(1)),
            "{said}"
        );
    }
}

#[test]
fn small_talk_left_out() {
    for said in [
        "I'll have a coffee, please.",
        "Let me check.",
        "I'll tell you what, it was great.",
        "He said I'll send you the money and never did.",
        "I don't think I'll call them.",
        "I won't send it.",
        "I'll be right back.",
        "I'll give you that.",
        "Let me think about it.",
        "I'll call it a day.",
        "I can see your point.",
        "I'll go first.",
        "Can you hear me?",
        "Sometimes I will look at it and wonder.",
        "We'll see.",
        "Yoga is good for you.",
        "Us ne paise manga tha.",
        "Main nahi bhej dunga.",
        "I'm sick of it.",
        "My exam was last week.",
    ] {
        assert_eq!(talk(&[(0, said), (1, "Yes, sure.")]), vec![], "{said}");
    }
}

#[test]
fn asked_and_agreed() {
    let f = talk(&[
        (0, "Could you send me the plumber's number?"),
        (1, "Sure, tonight."),
    ]);
    assert_eq!(f.len(), 1);
    assert_eq!(
        (f[0].from, f[0].to, f[0].text.as_str()),
        (1, Some(0), "send me the plumber's number")
    );
    assert_eq!(f[0].due.map(Day::text).as_deref(), Some("2026-12-16"));
    assert!(
        talk(&[
            (0, "Could you send me the number?"),
            (1, "I can't, I lost it.")
        ])
        .is_empty()
    );
    assert!(
        talk(&[
            (0, "Could you send me the number?"),
            (0, "Never mind."),
            (0, "Anyway.")
        ])
        .is_empty()
    );
}

#[test]
fn other_languages() {
    for said in [
        "Main kal tumhe tasveerein bhej dunga.",
        "Acha main ammi ko call karungi",
        "Main tenu paise wapas kar dawanga",
        "میں کل آپ کو تصویریں بھیج دوں گا۔",
        "मैं कल तुम्हें फोटो भेज दूंगा।",
        "ਮੈਂ ਕੱਲ੍ਹ ਫੋਟੋਆਂ ਭੇਜ ਦਿਆਂਗਾ।",
    ] {
        let f = talk(&[(0, said), (1, "Shukriya.")]);
        assert_eq!(f.len(), 1, "{said}: {f:?}");
        assert_eq!(f[0].quote, said);
    }
    let l = vec![
        Said {
            who: 0,
            text: "Te enviaré las fotos mañana.".into(),
            english: Some("I'll send you the photos tomorrow.".into()),
            ..Said::default()
        },
        Said {
            idx: 1,
            who: 1,
            text: "Gracias.".into(),
            ..Said::default()
        },
    ];
    let f = find(&l, 2, None);
    assert_eq!(
        (f.len(), f[0].quote.as_str(), f[0].text.as_str()),
        (
            1,
            "Te enviaré las fotos mañana.",
            "send you the photos tomorrow"
        )
    );
}

#[test]
fn news_of_theirs() {
    for (said, topic, want) in [
        (
            "My daughter's driving test is on Friday.",
            "driving",
            "their daughter’s driving test",
        ),
        (
            "I have an interview at the hospital next week.",
            "interview",
            "their interview",
        ),
        ("My mum is in hospital again.", "ill", "their mother"),
        (
            "I've got my exam tomorrow and I'm nervous.",
            "exam",
            "their exam",
        ),
        (
            "We're fine, but my dad is having surgery on Monday.",
            "operation",
            "their operation",
        ),
        (
            "Meri ammi ki tabiyat theek nahi, hospital mein hain.",
            "ill",
            "their mother",
        ),
        (
            "Meri beti ka paper hai kal.",
            "exam",
            "their daughter’s exam",
        ),
    ] {
        let f = talk(&[(0, said), (1, "Oh.")]);
        let n: Vec<_> = f.iter().filter(|f| f.kind == Kind::News).collect();
        assert_eq!(n.len(), 1, "{said}: {f:?}");
        assert_eq!(n[0].topic, topic, "{said}");
        if topic != "operation" {
            assert_eq!(n[0].text, want, "{said}");
        } else {
            assert_eq!(n[0].text, "their father’s operation");
        }
    }
}

#[test]
fn said_twice_is_once_and_done_is_a_hint() {
    let f = talk(&[
        (0, "I'll send you the photos."),
        (1, "Great."),
        (0, "So I'll send you the photos on Friday."),
        (1, "Yes."),
    ]);
    assert_eq!((f.len(), f[0].line), (1, 2));
    assert!(seems_done(
        "I sent you the photos, did you see?",
        "send",
        "send you the photos"
    ));
    assert!(!seems_done(
        "I haven't sent the photos yet",
        "send",
        "send you the photos"
    ));
    assert!(!seems_done(
        "I sent the invoice",
        "send",
        "send you the photos"
    ));
}

#[test]
fn letters() {
    let day = Day::parse("2026-12-16");
    let texts = |t: &str, mine: bool| -> Vec<(String, Option<String>)> {
        crate::cues::in_letter(t, mine, day)
            .into_iter()
            .map(|f| (f.quote, f.due.map(Day::text)))
            .collect()
    };
    // a long line broken by the program that sent it is one sentence, and nothing under the signature counts
    let letter = "Hi Alex,\n\nIt was lovely to see you both on Sunday. Could you send me the\nnumber of the plumber by Friday?\n\n--\nMaya\nCould you call me back?";
    assert_eq!(
        texts(letter, false),
        [(
            "Could you send me the number of the plumber by Friday?".to_string(),
            Some("2026-12-18".to_string())
        )]
    );
    assert!(texts(letter, true).is_empty(), "the owner promised nothing");
    assert_eq!(texts("I'll bring the tent tomorrow.", true).len(), 1);
}
