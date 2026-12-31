use fusion_routines::lesson::Lesson;
use fusion_routines::{Role, Target, practice};
use serde_json::json;

use super::*;

fn mine(n: usize, id: &str) -> Vec<Lesson> {
    practice::to_learn(9, n)
        .into_iter()
        .map(|mut l| {
            l.routine = id.into();
            l
        })
        .collect()
}

/// A folder of its own, gone when it's dropped.
struct Folder(std::path::PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let at =
            std::env::temp_dir().join(format!("fusion-routines-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(&at).unwrap();
        Folder(at)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_task_on_disk() {
    let dir = Folder::new("disk");
    let home = dir.0.as_path();
    let steps = lines(&json!([
        {"do": "open", "app": "Mail"},
        {"n": 7, "step": {"do": "keys", "keys": "cmd+n"}}
    ]))
    .unwrap();
    assert_eq!(steps.iter().map(|l| l.n).collect::<Vec<_>>(), [1, 7]);
    let r = Routine {
        id: named("Weekly report!", &|n| n == "weekly-report"),
        title: "Weekly report!".into(),
        steps,
        ..Routine::default()
    };
    assert_eq!(r.id, "weekly-report-2");
    write(home, &r).unwrap();
    assert_eq!(read(home, "weekly-report-2").unwrap(), r);
    change(home, "weekly-report-2", |r| {
        r.runs = 3;
        Ok(())
    })
    .unwrap();
    assert_eq!(all(home)[0].runs, 3);
    for bad in ["../weekly-report-2", "record", "", "A", "nothing"] {
        assert!(read(home, bad).is_err(), "{bad}");
    }
    assert_eq!(named("你好", &|_| false), "task");
    assert!(lines(&json!([{"do": "fly"}])).is_err());
}

#[test]
fn lessons_are_kept_once_and_really_forgotten() {
    let dir = Folder::new("lessons");
    let st = fusion_catalogue::Store::new(&dir.0.join("catalogue.db").to_string_lossy())
        .and_then(fusion_catalogue::Store::open)
        .unwrap();
    let a = mine(12, "report");
    let n = agent::keep_these(&st, &a);
    assert!(n > 8);
    assert_eq!(agent::keep_these(&st, &a), 0, "the same ones aren't new");
    let b = mine(8, "letters");
    let m = agent::keep_these(&st, &b);
    assert_eq!(agent::rows(&st).len(), n + m);
    let (learn, check, own) = agent::to_teach(&agent::rows(&st));
    assert!(own > 0 && learn.len() > 400 && check.len() >= 40);
    assert!(learn.iter().all(|e| !e.answer.is_empty()));
    assert_eq!(agent::drop_these(&st, Some("report")), n);
    let left = agent::rows(&st);
    assert_eq!(left.len(), m);
    assert!(
        left.iter()
            .all(|r| r["data"]["lesson"]["routine"] == "letters")
    );
    agent::drop_these(&st, None);
    assert!(agent::rows(&st).is_empty());
}

#[test]
fn a_guess_is_the_one_thing_called_nearly_the_same() {
    let t = |role, name: &str| Target {
        app: "com.apple.mail".into(),
        window: String::new(),
        role,
        name: name.into(),
        inside: Vec::new(),
        nth: 0,
    };
    let send = t(Role::Button, "Send");
    let there = [
        t(Role::Row, "Send"),
        t(Role::Button, "Cancel"),
        t(Role::Button, "Send Message"),
    ];
    assert_eq!(agent::near(&send, &there), Some(2));
    assert_eq!(agent::near(&send, &there[..2]), None);
    let two = [t(Role::Button, "Send Now"), t(Role::Button, "Send Later")];
    assert_eq!(
        agent::near(&send, &two),
        None,
        "it doesn't pick between two"
    );
}

/// Which held-out steps a taught agent gets right, one by one, and which it did before. `FUSION_TAUGHT` is its folder's
/// name in `PYTTS_HOME`'s `tune/agent`; what comes out goes to `FUSION_TAUGHT_OUT`.
#[test]
#[ignore = "asks a real model, for minutes"]
fn each_held_out_step() {
    let of = |k: &str| std::env::var(k).unwrap();
    let home = std::path::PathBuf::from(of("PYTTS_HOME"));
    let before = agent::each(&home, None).unwrap();
    let after = agent::each(&home, Some(&of("FUSION_TAUGHT"))).unwrap();
    let right = |all: &[serde_json::Value]| all.iter().filter(|x| x["right"] == true).count();
    println!(
        "before {} after {} of {}",
        right(&before),
        right(&after),
        after.len()
    );
    let out = json!({"before": before, "after": after});
    std::fs::write(
        of("FUSION_TAUGHT_OUT"),
        serde_json::to_vec_pretty(&out).unwrap(),
    )
    .unwrap();
}
