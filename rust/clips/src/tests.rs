use super::*;

struct Home(PathBuf);
impl Home {
    fn new(name: &str) -> Home {
        let d = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-homes")
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Home(d)
    }
    fn clips(&self) -> Clips {
        Clips::open(&self.0).unwrap()
    }
    /// The bytes `word` anywhere under the home.
    fn holds(&self, word: &str) -> bool {
        fn walk(d: &Path, w: &[u8]) -> bool {
            std::fs::read_dir(d).unwrap().flatten().any(|f| {
                let p = f.path();
                if p.is_dir() {
                    walk(&p, w)
                } else {
                    std::fs::read(&p).unwrap().windows(w.len()).any(|x| x == w)
                }
            })
        }
        walk(&self.0, word.as_bytes())
    }
    fn files(&self) -> usize {
        std::fs::read_dir(self.0.join(DIR))
            .unwrap()
            .flatten()
            .filter(|d| d.path().is_dir())
            .map(|d| std::fs::read_dir(d.path()).unwrap().count())
            .sum()
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(t: &str) -> New<'_> {
    New {
        kind: Kind::Text,
        content: t.as_bytes(),
        mime: "text/plain",
        app: App {
            id: "com.example.notes".into(),
            name: "Notes".into(),
        },
    }
}

fn picture(b: &[u8]) -> New<'_> {
    New {
        kind: Kind::Picture,
        content: b,
        mime: "image/png",
        app: App::default(),
    }
}

fn found(c: &Clips, q: &str) -> Vec<String> {
    let ask = Ask {
        q,
        limit: 50,
        ..Ask::default()
    };
    c.list(&ask)
        .unwrap()
        .items
        .into_iter()
        .map(|c| c.text)
        .collect()
}

#[test]
fn the_newest_first_and_the_same_thing_once() {
    let h = Home::new("order");
    let mut c = h.clips();
    let first = c.add(&text("one apple"), 1).unwrap();
    c.add(&text("two pears"), 2).unwrap();
    assert!(c.used(&first.id).unwrap());
    let again = c.add(&text("one apple"), 3).unwrap();
    assert_eq!(
        (again.id, again.made, again.last, again.uses),
        (first.id, 1, 3, 1)
    );
    assert_eq!(found(&c, ""), ["one apple", "two pears"]);
    assert_eq!(
        c.size().unwrap(),
        Size {
            clips: 2,
            bytes: 18
        }
    );
    assert_eq!(c.apps().unwrap().len(), 1);
}

#[test]
fn found_by_the_start_of_each_word_in_any_language() {
    let h = Home::new("search");
    let mut c = h.clips();
    for (i, t) in [
        "The lease ends in May",
        "یہ کرایہ نامہ ہے",
        "Café \"bill\" OR lease",
        "a_b-c.txt",
    ]
    .iter()
    .enumerate()
    {
        c.add(&text(t), i as i64).unwrap();
    }
    assert_eq!(
        found(&c, "lea"),
        ["Café \"bill\" OR lease", "The lease ends in May"]
    );
    assert_eq!(found(&c, "may lease"), ["The lease ends in May"]);
    assert_eq!(found(&c, "cafe"), ["Café \"bill\" OR lease"]);
    assert_eq!(found(&c, "کرا"), ["یہ کرایہ نامہ ہے"]);
    assert_eq!(found(&c, "b-c.txt"), ["a_b-c.txt"]);
    for odd in ["\"", "* OR (", "NEAR(", "--"] {
        let _ = found(&c, odd);
    }
    assert!(found(&c, "\"*").is_empty());
}

#[test]
fn pages_and_filters() {
    let h = Home::new("pages");
    let mut c = h.clips();
    for i in 0..25 {
        c.add(&text(&format!("line {i}")), i).unwrap();
    }
    c.add(&picture(b"\x89PNG"), 99).unwrap();
    for q in ["", "line"] {
        let (mut before, mut all) = (None, vec![]);
        loop {
            let p = c
                .list(&Ask {
                    q,
                    before,
                    limit: 10,
                    ..Ask::default()
                })
                .unwrap();
            all.extend(p.items.into_iter().map(|c| c.last));
            before = p.next;
            if before.is_none() {
                break;
            }
        }
        assert_eq!(all.iter().filter(|t| **t < 99).count(), 25, "{q}");
        assert!(all.is_sorted_by(|a, b| a > b));
    }
    let only = |kind, app| {
        c.list(&Ask {
            kind,
            app,
            limit: 50,
            ..Ask::default()
        })
        .unwrap()
        .items
        .len()
    };
    assert_eq!(only(Some(Kind::Picture), ""), 1);
    assert_eq!(only(None, "com.example.notes"), 25);
    assert_eq!(only(Some(Kind::Picture), "com.example.notes"), 0);
    assert_eq!(only(None, "com.example.other"), 0);
}

#[test]
fn big_things_are_files_kept_once() {
    let h = Home::new("files");
    let mut c = h.clips();
    let long = "word ".repeat(40_000) + "end";
    let l = c.add(&text(&long), 1).unwrap();
    let p = c.add(&picture(&[7; 9000]), 2).unwrap();
    c.add(&picture(&[7; 9000]), 3).unwrap();
    assert!(l.cut && l.text.chars().count() == CUT && !p.cut);
    assert_eq!(h.files(), 2);
    assert_eq!(c.content(&l.id).unwrap().unwrap().1, long.as_bytes());
    assert_eq!(
        c.content(&p.id).unwrap().unwrap(),
        ("image/png".into(), vec![7; 9000])
    );
    assert!(c.set_words(&p.id, "invoice 42").unwrap());
    assert_eq!(found(&c, "invoice").len(), 1);
    // copied again, it keeps the words read in it
    c.add(&picture(&[7; 9000]), 4).unwrap();
    assert_eq!(found(&c, "invoice").len(), 1);
    assert!(c.delete(&p.id).unwrap() && !c.delete(&p.id).unwrap());
    assert_eq!(h.files(), 1);
    assert!(c.content("nonsense").unwrap().is_none());
}

#[test]
fn whats_deleted_is_gone_from_the_disk() {
    let h = Home::new("gone");
    let mut c = h.clips();
    let s = c.add(&text("the word is xyzzyplugh today"), 1).unwrap();
    for i in 0..50 {
        c.add(&text(&format!("other {i}")), 2).unwrap();
    }
    assert!(h.holds("xyzzyplugh"));
    c.delete(&s.id).unwrap();
    assert!(!h.holds("xyzzyplugh"));
    c.add(&text("again xyzzyplugh"), 3).unwrap();
    c.add(&picture(&[1; 10]), 4).unwrap();
    c.clear().unwrap();
    assert!(!h.holds("xyzzyplugh"));
    assert_eq!((h.files(), c.size().unwrap()), (0, Size::default()));
    c.add(&text("a fresh start"), 5).unwrap();
    assert_eq!(found(&c, "fresh").len(), 1);
    c.delete(
        &c.list(&Ask {
            limit: 1,
            ..Ask::default()
        })
        .unwrap()
        .items[0]
            .id
            .clone(),
    )
    .unwrap();
    assert_eq!(c.size().unwrap().clips, 0);
}

#[test]
fn limits_let_the_oldest_go_and_no_limit_keeps_all() {
    const DAY: i64 = 86_400_000;
    let h = Home::new("limits");
    let mut c = h.clips();
    for i in 0..10 {
        c.add(&picture(&[i as u8; 1000]), i * DAY).unwrap();
    }
    let none = Settings::default();
    assert!(!c.prune(&none, 999 * DAY, 100).unwrap());
    assert_eq!(c.size().unwrap().clips, 10);
    let days = Settings {
        days: 5,
        ..Settings::default()
    };
    c.prune(&days, 10 * DAY, 100).unwrap();
    assert_eq!(c.size().unwrap().clips, 5);
    let gb = Settings {
        gb: 0.000_002_5,
        ..Settings::default()
    };
    c.prune(&gb, 10 * DAY, 100).unwrap();
    assert_eq!((c.size().unwrap().clips, h.files()), (2, 2));
}

#[test]
fn settings_are_off_first_and_a_broken_file_is_off() {
    let h = Home::new("settings");
    let mut s = Settings::load(&h.0);
    assert_eq!(
        s.refuses("com.example.notes"),
        Some("Clipboard history is off.")
    );
    s.on = true;
    s.gb = f64::NAN;
    s.forbidden.push(App {
        id: " com.example.Bank ".into(),
        name: "Bank".into(),
    });
    s.clean().save(&h.0).unwrap();
    let s = Settings::load(&h.0);
    assert!(s.on && s.gb == 0.0 && s.refuses("com.example.notes").is_none());
    assert!(
        s.refuses("COM.example.bank").is_some() && s.refuses("com.1password.1password").is_some()
    );
    std::fs::write(h.0.join(SETTINGS), "{").unwrap();
    assert!(!Settings::load(&h.0).on);
}

#[test]
fn clips_go_to_another_device_and_take_their_place_there() {
    let (a, b) = (Home::new("shared-a"), Home::new("shared-b"));
    let mut from = a.clips();
    from.add(&text("first"), 10).unwrap();
    from.add(&picture(b"pixels"), 30).unwrap();
    let long = "long ".repeat(INLINE / 4);
    from.add(&text(&long), 50).unwrap();
    let mut to = b.clips();
    to.add(&text("mine, early"), 20).unwrap();
    to.add(&text("mine, late"), 40).unwrap();
    let sent = from.since(0).unwrap();
    assert_eq!(sent.len(), 3);
    assert_eq!(from.since(30).unwrap().len(), 2);
    for c in &sent {
        let content = c.file.then(|| from.content(&c.id).unwrap().unwrap().1);
        assert!(to.take_in(c, content.as_deref()).unwrap());
        assert!(!to.take_in(c, content.as_deref()).unwrap()); // once
    }
    to.in_order(10).unwrap();
    let order = |c: &Clips| {
        c.list(&Ask {
            limit: 10,
            ..Ask::default()
        })
        .unwrap()
        .items
        .iter()
        .map(|c| c.last)
        .collect::<Vec<_>>()
    };
    assert_eq!(order(&to), [50, 40, 30, 20, 10]);
    assert_eq!(to.size().unwrap().clips, 5);
    let found = |q: &str| {
        to.list(&Ask {
            q,
            limit: 10,
            ..Ask::default()
        })
        .unwrap()
        .items
        .len()
    };
    assert_eq!((found("early"), found("first"), found("long")), (1, 1, 1));
    // copied again there, later: it moves here too, and what isn't what it says isn't taken
    from.add(&text("first"), 60).unwrap();
    let again = from.since(60).unwrap();
    assert!(to.take_in(&again[0], None).unwrap());
    to.in_order(60).unwrap();
    assert_eq!(order(&to), [60, 50, 40, 30, 20]);
    let odd = Shared {
        text: "changed".into(),
        last: 99,
        ..again[0].clone()
    };
    assert!(to.take_in(&odd, None).is_err());
}

#[test]
fn nothing_copied_during_a_pause_is_kept_not_even_after_it() {
    const MIN: i64 = 60_000;
    let mut s = Settings {
        on: true,
        ..Settings::default()
    };
    assert_eq!(s.too_early(10 * MIN, Some(10 * MIN)), None);
    // a quarter of an hour
    s.pause(10 * MIN, Some(15));
    assert!(s.paused(10 * MIN) && s.paused(25 * MIN - 1) && !s.paused(25 * MIN));
    assert!(s.too_early(11 * MIN, Some(11 * MIN)).is_some());
    // it ran out: what may have been copied before then stays out, what came later is kept
    assert!(s.too_early(30 * MIN, Some(24 * MIN)).is_some());
    assert!(s.too_early(30 * MIN, Some(25 * MIN)).is_none());
    // paused again before anybody wrote that down: it still counts
    s.pause(40 * MIN, None);
    assert_eq!((s.since, s.until), (25 * MIN, FOR_GOOD));
    assert!(s.paused(i64::MAX));
    s.resume(90 * MIN);
    assert_eq!((s.since, s.until), (90 * MIN, 0));
    assert!(s.too_early(91 * MIN, Some(89 * MIN)).is_some());
    assert!(s.too_early(91 * MIN, Some(90 * MIN)).is_none());
    // Resume when nothing is paused takes nothing away
    s.resume(95 * MIN);
    assert_eq!(s.since, 90 * MIN);
    // settings from before there were pauses
    let old: Settings = serde_json::from_str(r#"{"on": true}"#).unwrap();
    assert!(old.closed && !old.paused(0) && old.too_early(5, Some(0)).is_none());
}
