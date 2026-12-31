use std::collections::BTreeMap;

use fusion_pilot::step::Side;
use fusion_pilot::{Element, Role, Screen, Step, Target, Way};
use serde_json::json;

use crate::blocks;
use crate::heard::{Heard, Key, steps};
use crate::lesson::{From, Lesson, left};
use crate::practice;
use crate::routine::{Line, Routine, blanks_in, fill, turned};

const MAIL: &str = "com.apple.mail";
const FUSION: &str = "local.pytts.desktop";

fn target(role: Role, name: &str) -> Target {
    Target {
        app: MAIL.into(),
        window: "New Message".into(),
        role,
        name: name.into(),
        inside: Vec::new(),
        nth: 0,
    }
}
fn front(id: &str, name: &str) -> Heard {
    Heard::Front {
        id: id.into(),
        name: name.into(),
    }
}
fn press(on: Target) -> Heard {
    Heard::Press {
        on,
        button: Side::Left,
        times: 1,
        secret: false,
    }
}
fn key(k: Key, on: &Target) -> Heard {
    Heard::Key {
        key: k,
        into: Some(on.clone()),
    }
}
fn typed(text: &str, on: &Target) -> Vec<Heard> {
    text.chars()
        .map(|c| key(Key::Wrote(c.to_string()), on))
        .collect()
}
fn pressed(k: &str, on: &Target) -> Heard {
    key(Key::Pressed(k.into()), on)
}
fn holds(on: &Target, value: &str) -> Heard {
    Heard::Holds {
        on: on.clone(),
        value: value.into(),
    }
}
fn said(heard: &[Heard]) -> Vec<String> {
    steps(heard, &[FUSION])
        .iter()
        .map(|n| n.step.said())
        .collect()
}

#[test]
fn an_email_written_and_sent() {
    let (to, subject, body) = (
        target(Role::Field, "To"),
        target(Role::Field, "Subject"),
        target(Role::Field, "Message"),
    );
    let mut h = vec![
        front(FUSION, "Fusion"),
        press(target(Role::Button, "Record")),
        front(MAIL, "Mail"),
        press(target(Role::Button, "New Message")),
        press(to.clone()),
    ];
    h.extend(typed("dan", &to));
    // (the app completed the address)
    h.push(pressed("tab", &to));
    h.push(holds(&to, "dana@example.com"));
    h.extend(typed("Reprot", &subject));
    h.extend([pressed("left", &subject), pressed("delete", &subject)]);
    h.push(holds(&subject, "Report"));
    h.push(press(body.clone()));
    h.extend(typed("Hi", &body));
    h.push(pressed("return", &body));
    h.extend(typed("Here", &body));
    h.push(holds(&body, "Hi\nHere"));
    h.push(press(target(Role::Button, "Send")));
    h.push(front(FUSION, "Fusion"));
    h.push(press(target(Role::Button, "Stop")));
    assert_eq!(
        said(&h),
        [
            "Open Mail",
            "Press “New Message”",
            "Type “dana@example.com” in “To”",
            "Type “Report” in “Subject”",
            "Type “Hi Here” in “Message”",
            "Press “Send”",
        ]
    );
    // a step typed into a field begins with the click on it
    let to = steps(&h, &[FUSION])
        .into_iter()
        .nth(2)
        .map(|n| n.from)
        .unwrap();
    assert_eq!(h[to], press(target(Role::Field, "To")));
}

/// Nothing of a password is in what's kept: not which keys, not how many.
#[test]
fn a_code_an_app_shows_plainly_is_still_private() {
    let hidden = |role, name: &str| crate::listen::hidden(&target(role, name));
    assert!(hidden(Role::Field, "Security code") && hidden(Role::Field, "One-time code"));
    assert!(!hidden(Role::Field, "Subject") && !hidden(Role::Button, "Reset password"));
}

#[test]
fn a_password_leaves_nothing() {
    let p = target(Role::Field, "Password");
    let mut h = vec![
        front(MAIL, "Mail"),
        Heard::Press {
            on: p.clone(),
            button: Side::Left,
            times: 1,
            secret: true,
        },
    ];
    h.extend((0..9).map(|_| key(Key::Secret, &p)));
    h.push(pressed("return", &p));
    let got = steps(&h, &[]);
    assert_eq!(
        got.iter().map(|n| n.step.said()).collect::<Vec<_>>(),
        [
            "Open Mail",
            "Let you type a password",
            "Press the keys return"
        ]
    );
    // the keys go nowhere known: still one step
    let blind: Vec<Heard> = (0..3)
        .map(|_| Heard::Key {
            key: Key::Secret,
            into: None,
        })
        .collect();
    assert_eq!(steps(&blind, &[]).len(), 1);
}

#[test]
fn a_message_sent_with_return_stays_one_line() {
    let m = target(Role::Field, "Message");
    let mut h = vec![front("net.whatsapp.WhatsApp", "WhatsApp")];
    h.extend(typed("On my way", &m));
    h.push(pressed("return", &m));
    h.push(holds(&m, ""));
    h.extend(typed("5 min", &m));
    h.push(pressed("return", &m));
    assert_eq!(
        said(&h),
        [
            "Open WhatsApp",
            "Type “On my way” in “Message”",
            "Press the keys return",
            "Type “5 min” in “Message”",
            "Press the keys return",
        ]
    );
}

#[test]
fn menus_double_clicks_and_what_was_undone() {
    let (row, to) = (
        target(Role::Row, "Invoice March"),
        target(Role::Field, "To"),
    );
    let item = |name: &str, inside: &[&str]| Target {
        inside: inside.iter().map(|s| s.to_string()).collect(),
        ..target(Role::MenuItem, name)
    };
    let mut h = vec![
        front("com.apple.finder", "Finder"),
        front(MAIL, "Mail"),
        press(row.clone()),
        Heard::Press {
            on: row,
            button: Side::Left,
            times: 2,
            secret: false,
        },
        press(item("File", &[])),
        press(item("Save as PDF", &["File", "Export"])),
    ];
    h.extend([
        Heard::Scroll { way: Way::Down },
        Heard::Scroll { way: Way::Down },
    ]);
    h.extend(typed("x", &to));
    h.push(pressed("delete", &to));
    assert_eq!(
        said(&h),
        [
            "Open Mail",
            "Double-click “Invoice March”",
            "Choose File › Export › Save as PDF",
            "Scroll down",
        ]
    );
}

fn routine() -> Routine {
    let on = |n| target(Role::Field, n);
    let ty = |n, text: &str| Step::Type {
        on: Some(on(n)),
        text: text.into(),
        secret: false,
        from: None,
    };
    let all = [
        Step::Open { app: "Mail".into() },
        ty("To", "dana@example.com"),
        ty("Subject", "Report"),
        Step::press(target(Role::Button, "Send")),
    ];
    Routine {
        id: "weekly-report".into(),
        title: "Weekly report".into(),
        goal: "Email the report to dana@example.com".into(),
        steps: all
            .into_iter()
            .enumerate()
            .map(|(n, step)| Line {
                n: n + 1,
                step,
                turned: None,
            })
            .collect(),
        ..Routine::default()
    }
}

#[test]
fn what_changes_each_time_is_a_blank() {
    let mut r = routine();
    assert!(r.make_blank(1, "x").is_err() && r.make_blank(2, "{{").is_err());
    r.make_blank(2, "to").unwrap();
    assert_eq!(r.blanks(), ["to"]);
    assert_eq!(r.goal, "Email the report to {{to}}");
    assert_eq!(r.last["to"], "dana@example.com");
    let with = BTreeMap::from([("to".to_string(), "sam@example.com".to_string())]);
    assert_eq!(
        r.goal(&with).unwrap(),
        "Email the report to sam@example.com"
    );
    assert_eq!(
        r.filled(&with).unwrap()[1].step.said(),
        "Type “sam@example.com” in “To”"
    );
    assert_eq!(
        r.filled(&BTreeMap::new()).unwrap_err(),
        "Say what goes in “to”."
    );
}

/// Braces that aren't a blank are left as they are, and what fills one isn't read for more of them.
#[test]
fn blanks_in_a_text() {
    assert_eq!(blanks_in("{{ to }} and {{to}} {{a/b}} {{"), ["to"]);
    let with = BTreeMap::from([("to".to_string(), "{{to}}".to_string())]);
    assert_eq!(
        fill("a {{to}} {{a/b}} {{", &with).unwrap(),
        "a {{to}} {{a/b}} {{"
    );
}

#[test]
fn every_step_is_the_same_after_the_canvas() {
    let mut r = routine();
    r.steps[1].step.clone_from(&Step::Type {
        on: Some(target(Role::Field, "Password")),
        text: String::new(),
        secret: true,
        from: None,
    });
    let more = [
        Step::Keys {
            keys: "cmd+s".into(),
        },
        Step::Menu {
            path: vec!["File".into(), "Export".into()],
        },
        Step::Scroll {
            on: None,
            way: Way::Up,
        },
        Step::Wait { seconds: 2.0 },
        Step::Press {
            on: Target {
                inside: vec!["toolbar".into()],
                nth: 2,
                ..target(Role::Button, "More")
            },
            button: Side::Right,
            times: 2,
        },
    ];
    for s in r.steps.iter().map(|l| &l.step).chain(&more) {
        assert_eq!(
            blocks::step(&blocks::params(s)).as_ref(),
            Ok(s),
            "{}",
            s.said()
        );
    }
    assert!(blocks::step(&json!({"do": "press", "name": "Send"})).is_err());
    let flow = blocks::workflow("weekly-report", &r, true);
    assert_eq!(flow["nodes"].as_array().unwrap().len(), 4);
    assert_eq!(
        flow["edges"][0],
        json!({"from": "step-1.done", "to": "step-2.go"})
    );
    let one = blocks::workflow("weekly-report", &r, false);
    assert_eq!(one["nodes"][0]["params"]["routine"], "weekly-report");
}

#[test]
fn a_lesson_asks_and_marks() {
    let screen = Screen {
        app: "Mail".into(),
        id: MAIL.into(),
        window: "New Message".into(),
        elements: vec![
            Element::new(Role::Button, "Send"),
            Element::new(Role::Field, "To"),
            Element::new(Role::Field, "Subject"),
        ],
        ..Screen::default()
    };
    let r = routine();
    let lesson = |step| Lesson {
        task: r.goal.clone(),
        did: Vec::new(),
        changed: Vec::new(),
        effects: Vec::new(),
        screen: screen.clone(),
        step,
        left: String::new(),
        answer: String::new(),
        from: From::Shown,
        routine: r.id.clone(),
        at: 0,
    };
    let to = lesson(Some(r.steps[1].step.clone()));
    let m = to.messages(&["Mail".into()]).unwrap();
    assert_eq!(m[2]["content"], "Next: type \"dana@example.com\" in \"To\"");
    let steps: Vec<Step> = r.steps.iter().map(|l| l.step.clone()).collect();
    let mut planned = to.clone();
    planned.left = left(&steps[1..]);
    let m = planned.messages(&["Mail".into()]).unwrap();
    let said = m[2]["content"].as_str().unwrap().to_string();
    assert!(said.starts_with("Left: fill in To, "), "{said}");
    assert!(!said.lines().next().unwrap().contains("dana"), "{said}");
    assert!(planned.right(&said));
    assert!(to.right("type 2 dana@example.com") && to.right("type 2 \"Dana@example.com\""));
    assert!(!to.right("type 3 dana@example.com") && !to.right("press 2") && !to.right("done"));
    let end = lesson(None);
    assert_eq!(
        end.messages(&[]).unwrap()[2]["content"],
        "Left: nothing\nNext: done"
    );
    assert!(end.right("done") && !end.right("press 1"));
    // what isn't on the screen can't be taught
    let gone = lesson(Some(Step::press(target(Role::Button, "Archive"))));
    assert!(gone.messages(&[]).is_none());
    // kept and read back
    let kept: Lesson = serde_json::from_value(json!(to)).unwrap();
    assert_eq!(kept, to);
}

// ---------------------------------------------------------------------------------- recording and doing it again

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use fusion_pilot::Desk;
use fusion_pilot::desk::fake::Fake;

use crate::ears::{self, Ears, Shared, invented};
use crate::listen::{Came, Listener, Raw};
use crate::play::{self, Answer, Around, Playing, State};

fn on(app: &str, role: Role, name: &str) -> Target {
    Target {
        app: format!("com.apple.{app}"),
        window: String::new(),
        role,
        name: name.into(),
        inside: Vec::new(),
        nth: 0,
    }
}

fn desk() -> Shared {
    Shared(Arc::new(Mutex::new(Fake::default())))
}

/// An invented person does the task, and what comes of listening to them.
fn recorded(desk: &Shared, does: Vec<Step>) -> (Listener, Vec<Line>) {
    let (to, from) = mpsc::channel();
    let mut l = Listener::new(&[FUSION]);
    let mut e = invented::person(desk.clone(), does, Duration::from_millis(5), to);
    let mut reading = desk.clone();
    let count = Arc::new(AtomicUsize::new(0));
    let counted = count.clone();
    std::thread::spawn(move || {
        // (stopped once nothing new has come for a while)
        let mut last = usize::MAX;
        loop {
            std::thread::sleep(Duration::from_millis(700));
            let n = counted.load(Ordering::Relaxed);
            if n == last {
                break;
            }
            last = n;
        }
        e.stop();
    });
    l.listen(&mut reading, &from, &mut |l| {
        count.store(l.heard.len(), Ordering::Relaxed);
    });
    let lines = steps(&l.heard, &[FUSION])
        .into_iter()
        .enumerate()
        .map(|(n, s)| Line {
            n: n + 1,
            turned: l
                .screens
                .range(..=s.from)
                .next_back()
                .and_then(|x| turned(&s.step, x.1)),
            step: s.step,
        })
        .collect();
    (l, lines)
}

fn email() -> Vec<Step> {
    let ty = |n, text: &str| Step::Type {
        on: Some(on("Mail", Role::Field, n)),
        text: text.into(),
        secret: false,
        from: None,
    };
    vec![
        Step::Open { app: "Mail".into() },
        Step::press(on("Mail", Role::Button, "New Message")),
        ty("To", "dana@example.com"),
        ty("Subject", "Report"),
        ty("Message", "Here it is"),
        Step::press(on("Mail", Role::Button, "Send")),
    ]
}

/// Answers by itself, and keeps what it was asked.
struct Says(Vec<String>);
impl Around for Says {
    fn needs(&mut self, _: &State, question: &str) {
        self.0.push(question.to_string());
    }
}

fn done_again(
    d: &Shared,
    lines: &[Line],
    says: Vec<Answer>,
) -> (play::Went, play::Now, Vec<String>) {
    let p = Playing::new(lines.len());
    let task = play::Task {
        goal: "Email the report to dana@example.com",
        lines,
        routine: "weekly-report",
        now: 0,
        own: &[FUSION],
        patience: 1,
    };
    let answers = p.clone();
    let mut around = Says(Vec::new());
    let helper = std::thread::spawn(move || {
        for a in says {
            while !answers.answer(a.clone()) {
                if answers.now().state.over() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    });
    let went = play::play(&task, &mut d.clone(), &p, &mut around);
    helper.join().unwrap();
    let asked = around.0;
    (went, p.now(), asked)
}

#[test]
fn recorded_once_and_done_again() {
    let (l, lines) = recorded(&desk(), email());
    let said: Vec<String> = lines.iter().map(|l| l.step.said()).collect();
    assert_eq!(
        said,
        [
            "Open Mail",
            "Press “New Message”",
            "Type “dana@example.com” in “To”",
            "Type “Report” in “Subject”",
            "Type “Here it is” in “Message”",
            "Press “Send”"
        ]
    );
    assert!(!l.full && l.screens.len() < 20);
    // each step has the screen it was picked on, though this person is quicker than the looks
    for s in steps(&l.heard, &[FUSION]) {
        let (_, screen) = l.screens.range(..=s.from).next_back().unwrap();
        if let Step::Press { on, .. } | Step::Type { on: Some(on), .. } = &s.step {
            assert!(screen.find(on).is_some(), "{:?}", s.step);
        }
    }

    let again = desk();
    let (went, now, asked) = done_again(&again, &lines, vec![Answer::Yes]);
    assert_eq!(now.state, State::Done);
    assert_eq!(asked.len(), 1, "{asked:?}"); // (sending is asked about)
    let sent = again.with(|f| f.sent.clone());
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0][0], "dana@example.com");
    // a lesson for each step, and one for being finished
    assert_eq!(went.lessons.len(), 7);
    assert!(went.lessons.last().unwrap().step.is_none());
    for l in &went.lessons {
        assert!(l.messages(&[]).is_some(), "{:?}", l.step);
    }
}

#[test]
fn no_means_no_and_nothing_is_learned() {
    let (_, lines) = recorded(&desk(), email());
    let again = desk();
    let (went, now, _) = done_again(&again, &lines, vec![Answer::No]);
    assert_eq!(now.state, State::Stopped);
    assert!(again.with(|f| f.sent.is_empty()));
    assert!(!went.whole && went.lessons.is_empty());
}

#[test]
fn a_thing_that_is_called_otherwise_is_shown_once() {
    let mut lines: Vec<Line> = email()
        .into_iter()
        .enumerate()
        .map(|(n, step)| Line {
            n: n + 1,
            step,
            turned: None,
        })
        .collect();
    if let Step::Press { on, .. } = &mut lines[1].step {
        on.name = "Compose".into(); // (what it was called before an update)
    }
    let d = desk();
    d.with(|f| f.act(&Step::Open { app: "Mail".into() }))
        .unwrap();
    let s = d.with(|f| f.look()).unwrap();
    let there: Vec<Target> = (0..s.elements.len())
        .filter(|i| s.elements[*i].role.acts() && s.elements[*i].enabled)
        .filter_map(|i| s.target_of(i))
        .collect();
    let which = there.iter().position(|t| t.name == "New Message").unwrap();
    let (went, now, asked) = done_again(&d, &lines, vec![Answer::This(which), Answer::Yes]);
    assert_eq!(now.state, State::Done, "{asked:?}");
    assert_eq!(went.put_right[&2].name, "New Message");
    assert_eq!(
        went.lessons
            .iter()
            .filter(|l| l.from == From::Corrected)
            .count(),
        1
    );
}

/// Keys that are private, and keys that go nobody knows where, leave no words.
#[test]
fn private_keys_are_never_kept() {
    let mut d = desk();
    d.act(&Step::Open { app: "Mail".into() }).unwrap();
    let mut l = Listener::new(&[FUSION]);
    l.look(&mut d);
    for _ in 0..5 {
        l.take(&mut d, &Came::now(Raw::Private));
    }
    for c in ["h", "u", "n", "t", "e", "r", "2"] {
        l.take(&mut d, &Came::now(Raw::Wrote(c.into())));
    }
    let kept = format!("{:?}", l.heard);
    assert!(
        !kept.contains("Wrote") && !kept.contains("hunter"),
        "{kept}"
    );
    let got = steps(&l.heard, &[FUSION]);
    assert_eq!(got.last().unwrap().step.said(), "Let you type a password");
}

#[test]
fn a_macs_keys() {
    let none = [false; 4];
    let p = |s: &str| Some(Raw::Pressed(s.into()));
    assert_eq!(ears::key(0, "a", none), Some(Raw::Wrote("a".into())));
    assert_eq!(
        ears::key(0, "Å", [false, false, true, true]),
        Some(Raw::Wrote("Å".into()))
    );
    assert_eq!(ears::key(36, "\r", none), p("return"));
    assert_eq!(
        ears::key(1, "S", [true, false, false, true]),
        p("cmd+shift+s")
    );
    assert_eq!(
        ears::key(0, "\u{1}", [false, true, false, false]),
        p("ctrl+a")
    );
    assert_eq!(ears::key(122, "\u{f704}", none), None); // (F1)
    // each is one a step can press again
    for k in ["cmd+shift+s", "ctrl+a", "return"] {
        assert_eq!(fusion_pilot::step::keys(k).as_deref(), Some(k));
    }
}

/// Every made-up task goes through on the invented Mac to its end, and each step is one a model could write.
#[test]
fn practice_is_right() {
    let n = practice::KINDS;
    let (learn, held) = (practice::to_learn(1, 700), practice::held_out(60));
    assert!((700..712).contains(&learn.len()), "{}", learn.len());
    let ends = |l: &[Lesson]| l.iter().filter(|x| x.step.is_none()).count();
    let begins = |l: &[Lesson]| l.iter().filter(|x| x.did.is_empty()).count();
    assert_eq!(ends(&learn), begins(&learn));
    assert_eq!(ends(&held), begins(&held));
    assert!(begins(&learn) > n.0 * 3 && begins(&held) > n.1);
    for l in learn.iter().chain(&held) {
        let m = l.messages(&["Mail".into()]);
        let line = m.as_ref().and_then(|m| m.last()?["content"].as_str());
        assert!(
            line.is_some_and(|r| l.right(r)),
            "{}: {:?} {line:?}",
            l.task,
            l.step
        );
        let cut = l.clone().trimmed();
        let m = cut.messages(&[]);
        let line = m.as_ref().and_then(|m| m.last()?["content"].as_str());
        assert!(line.is_some_and(|r| cut.right(r)), "{}", cut.task);
    }
    let tasks: Vec<&str> = learn.iter().map(|l| l.task.as_str()).collect();
    assert!(held.iter().all(|l| !tasks.contains(&l.task.as_str())));
    assert_eq!(learn, practice::to_learn(1, 700), "the same each time");
}

#[test]
fn a_switch_is_left_as_it_was_shown() {
    let d = desk();
    let settings = |role, name| on("SystemSettings", role, name);
    let app = d.0.lock().unwrap().is_on("Night Shift");
    assert!(!app);
    let (_, lines) = recorded(
        &d,
        vec![
            Step::Open {
                app: "System Settings".into(),
            },
            Step::press(settings(Role::Row, "Displays")),
            Step::press(settings(Role::Switch, "Night Shift")),
        ],
    );
    assert_eq!(lines.last().and_then(|l| l.turned), Some(true), "{lines:?}");
    // (it's on now: doing the task again leaves it on, and turns it on when it's off)
    for _ in 0..2 {
        let (_, now, _) = done_again(&d, &lines, vec![]);
        assert_eq!(now.state, State::Done);
        assert!(d.0.lock().unwrap().is_on("Night Shift"));
    }
    let last = lines.last().map(|l| l.step.clone()).unwrap();
    d.clone().act(&last).unwrap();
    assert!(!d.0.lock().unwrap().is_on("Night Shift"));
    let (_, now, _) = done_again(&d, &lines, vec![]);
    assert_eq!(now.state, State::Done);
    assert!(d.0.lock().unwrap().is_on("Night Shift"));
}

/// An app that takes no notice of what's pressed or typed.
struct Deaf(Shared);
impl Desk for Deaf {
    fn look(&mut self) -> Result<Screen, String> {
        self.0.look()
    }
    fn act(&mut self, step: &Step) -> Result<(), String> {
        match step {
            Step::Open { .. } => self.0.act(step),
            _ => Ok(()),
        }
    }
    fn type_secret(&mut self, _: &Target, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn place(&mut self, on: &Target) -> fusion_pilot::desk::Place {
        self.0.place(on)
    }
    fn apps(&mut self) -> Vec<String> {
        self.0.apps()
    }
}

#[test]
fn a_press_that_did_nothing_isnt_called_done() {
    let lines: Vec<Line> = [
        Step::Open { app: "Mail".into() },
        Step::press(on("Mail", Role::Button, "New Message")),
    ]
    .into_iter()
    .enumerate()
    .map(|(n, step)| Line {
        n: n + 1,
        step,
        turned: None,
    })
    .collect();
    let task = play::Task {
        goal: "Start an email",
        lines: &lines,
        routine: "",
        now: 0,
        own: &[FUSION],
        patience: 1,
    };
    let p = Playing::new(lines.len());
    let went = play::play(&task, &mut Deaf(desk()), &p, &mut Says(Vec::new()));
    assert!(
        matches!(p.now().state, State::Unsure { .. }),
        "{:?}",
        p.now()
    );
    assert!(!went.whole && went.lessons.is_empty());
}
