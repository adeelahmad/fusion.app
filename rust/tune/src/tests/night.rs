//! The night's learning (ADR-184) on invented data: off until it's turned on, a pass owed once a night, only when the
//! computer is free, stopped when it isn't and carried on after, one night kept with what each model came to; search
//! by meaning taught from written questions and faces from named ones when nobody answered anything.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{NaiveDate, Timelike};
use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::Py;
use serde_json::{Value, json};

use super::{call, fixture};
use crate::learn::night::{self, Connected, Host, Night, Writer, Wrote};
use crate::learn::{self, Loop, demo};

#[derive(Default)]
struct Fake {
    busy: AtomicBool,
    asked_to_write: AtomicUsize,
    connected: Mutex<Option<Connected>>,
    writer: Mutex<Option<Writer>>,
    /// Questions put in when asked to write some.
    questions: AtomicUsize,
}

impl Host for Fake {
    fn free(&self, _: &Path, _: Duration) -> std::result::Result<(), String> {
        if self.busy.load(Ordering::SeqCst) {
            Err("someone is using this computer".into())
        } else {
            Ok(())
        }
    }
    fn connected(&self) -> Option<Connected> {
        self.connected.lock().unwrap().clone()
    }
    fn write_questions(
        &self,
        st: &Store,
        _: &Path,
        writer: Writer,
        _: f64,
        _: usize,
        _: &dyn Fn() -> bool,
    ) -> Result<Wrote> {
        self.asked_to_write.fetch_add(1, Ordering::SeqCst);
        *self.writer.lock().unwrap() = Some(writer);
        let n = self.questions.swap(0, Ordering::SeqCst);
        write(st, n);
        Ok(Wrote {
            files: usize::from(n > 0),
            questions: n,
            note: String::new(),
        })
    }
}

struct Away;

impl Drop for Away {
    fn drop(&mut self) {
        night::set_host(None);
    }
}

fn host(f: &Arc<Fake>) -> Away {
    night::set_host(Some(f.clone()));
    Away
}

/// `n` questions with the passages they are about: what is asked about is said in other words in the passage, which an
/// adapter can learn and the model as it is doesn't know.
fn write(st: &Store, n: usize) {
    const SAID: [[&str; 2]; 8] = [
        ["price", "costs"],
        ["when", "tuesday"],
        ["who", "manager"],
        ["where", "warehouse"],
        ["doctor", "clinic"],
        ["travel", "train"],
        ["dinner", "restaurant"],
        ["repair", "workshop"],
    ];
    st.with(|db| {
        db.executescript(
            "CREATE TABLE IF NOT EXISTS facts_items (id INTEGER PRIMARY KEY AUTOINCREMENT, resource_id INTEGER NOT \
             NULL, kind TEXT NOT NULL, text TEXT NOT NULL, passage TEXT NOT NULL, context TEXT NOT NULL, state TEXT \
             NOT NULL DEFAULT 'auto');",
        )
    })
    .unwrap();
    for k in 0..n {
        let [ask, say] = SAID[k % 8];
        let args = [
            Py::Int((k as i64 / 4 + 1).into()),
            Py::Str(format!("{ask} {ask} question")),
            Py::Str(format!("x{}:{k}", k / 4 + 1)),
            Py::Str(format!("{say} {say} note number{k}")),
        ];
        st.with(|db| {
            db.execute(
                "INSERT INTO facts_items(resource_id, kind, text, passage, context) VALUES (?, 'question', ?, ?, ?)",
                &args,
            )
        })
        .unwrap();
    }
}

fn put(api: &Arc<fusion_reads::api::Api>, body: &Value) -> (u16, Value) {
    call(api, "PUT /api/learning/night", &[], &[], &body.to_string())
}

/// The night around now, so a pass is owed.
fn tonight() -> Value {
    let now = chrono::Local::now();
    let at = |h: u32| format!("{:02}:{:02}", h % 24, now.minute());
    json!({"on": true, "from": at(now.hour() + 23), "to": at(now.hour() + 3), "away": 30})
}

fn did<'a>(k: &'a night::Kept, kind: &str) -> &'a night::Did {
    k.models.iter().find(|d| d.kind == kind).unwrap()
}

#[test]
fn the_night_a_time_is_in() {
    let n = Night {
        from: "23:00".into(),
        to: "05:30".into(),
        ..Night::default()
    };
    let at = |d, h, m| {
        NaiveDate::from_ymd_opt(2026, 3, d)
            .unwrap()
            .and_hms_opt(h, m, 0)
            .unwrap()
    };
    assert_eq!(night::window(&n, at(10, 23, 30)), (at(10, 23, 0), true));
    assert_eq!(night::window(&n, at(11, 2, 0)), (at(10, 23, 0), true));
    assert_eq!(night::window(&n, at(11, 5, 30)), (at(10, 23, 0), false));
    assert_eq!(night::window(&n, at(11, 14, 0)), (at(10, 23, 0), false));
}

#[test]
fn off_until_turned_on_then_once_a_night_when_the_computer_is_free() {
    let _one = super::loops_alone();
    let h = fixture("night").unwrap();
    let (api, home) = (&h.api, h.home());
    super::flow::index(&h);
    let st = api.store().unwrap();
    let f = Arc::new(Fake::default());
    let _away = host(&f);
    f.questions.store(400, Ordering::SeqCst);

    // off: nothing happens
    let (s, v) = call(api, "GET /api/learning/night", &[], &[], "");
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["settings"]["on"], false);
    assert_eq!(v["next"], "Off");
    assert!(night::tick(&st, &home, Some(api)).unwrap().is_none());
    assert_eq!(f.asked_to_write.load(Ordering::SeqCst), 0);

    // on, but someone is using it
    let (s, v) = put(api, &tonight());
    assert_eq!(s, 200, "{v}");
    f.busy.store(true, Ordering::SeqCst);
    assert!(night::tick(&st, &home, Some(api)).unwrap().is_none());
    assert!(night::nights(&st, 5).unwrap().is_empty());

    // free: questions written, search by meaning taught from them and used, the rest with nothing to learn from
    f.busy.store(false, Ordering::SeqCst);
    let k = night::tick(&st, &home, Some(api)).unwrap().unwrap();
    assert_eq!(k.state, "done", "{k:?}");
    assert_eq!(k.wrote.questions, 400);
    let m = did(&k, "meaning");
    assert_eq!(m.state, "switched", "{k:?}");
    assert_eq!(did(&k, "voice").text, "Nothing new to learn from.");
    assert_eq!(did(&k, "cheap").text, "Turned off.");
    assert!(k.headline().starts_with("Better now: "), "{}", k.headline());
    assert!(learn::in_use(&home, Loop::Meaning).is_some());
    let r = learn::run(&st, m.run.unwrap()).unwrap().unwrap();
    assert_eq!(r.why, "night");
    assert_eq!(r.report["from"], "questions");
    assert_eq!(r.report["made"], 400);

    // once a night
    assert!(night::tick(&st, &home, Some(api)).unwrap().is_none());
    let (_, v) = call(api, "GET /api/learning", &[], &[], "");
    assert_eq!(v["night"]["nights"].as_array().unwrap().len(), 1, "{v}");

    // by day nothing starts by itself while nights are on
    super::flow::answers(&st, 120);
    assert!(learn::tick(&st, &home, Some(api)).unwrap().is_empty());

    // asked for: a pass whatever the hour; the answers are what it's judged by now
    let k = night::now_please(&st, &home, Arc::new(|| false), Some(api)).unwrap();
    let r = learn::run(&st, did(&k, "meaning").run.unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(r.dataset.as_deref(), Some("similar-passages"), "{r:?}");
}

#[test]
fn a_night_cut_short_goes_on_when_the_computer_is_free_again() {
    let _one = super::loops_alone();
    let h = fixture("night-cut").unwrap();
    let (api, home) = (&h.api, h.home());
    let st = api.store().unwrap();
    let f = Arc::new(Fake::default());
    let _away = host(&f);
    put(api, &tonight());
    // stopped before it began on the models
    let stop = Arc::new(AtomicBool::new(true));
    let s = stop.clone();
    let k =
        night::now_please(&st, &home, Arc::new(move || s.load(Ordering::SeqCst)), None).unwrap();
    assert_eq!(k.state, "stopped");
    assert_eq!(k.note, "you stopped it");
    assert_eq!(k.headline(), "Didn't get to learn");
    // the same night goes on, in the same row
    let again = night::tick(&st, &home, Some(api)).unwrap().unwrap();
    assert_eq!(again.id, k.id);
    assert_eq!(again.state, "done", "{again:?}");
    assert_eq!(again.headline(), "Nothing new to learn");
}

/// Faces nobody answered about, but named: learnt from the names, judged on named faces in other pictures.
#[test]
fn faces_learn_from_the_names_given() {
    let _one = super::loops_alone();
    let h = fixture("night-faces").unwrap();
    let (api, home) = (&h.api, h.home());
    let st = api.store().unwrap();
    let f = Arc::new(Fake::default());
    let _away = host(&f);
    let truth = demo::invent_faces(&st, 6, 20, 7).unwrap();
    let voices: Vec<i64> = st
        .with(|db| db.all("SELECT id FROM voices ORDER BY id LIMIT 6", &[]))
        .unwrap()
        .iter()
        .filter_map(|r| r.values.first().and_then(fusion_catalogue::store::as_i64))
        .collect();
    let mut people = voices.clone();
    for k in people.len()..6 {
        // (invented people for the ones the fixture hasn't)
        let id = 9000 + k as i64;
        st.with(|db| {
            db.execute(
                "INSERT INTO voices(id, name) VALUES (?, ?)",
                &[Py::Int(id.into()), Py::Str(format!("Person {k}"))],
            )
        })
        .unwrap();
        people.push(id);
    }
    for (print, person) in &truth {
        st.with(|db| {
            db.execute(
                "UPDATE face_prints SET voice_id = ?, how = 'named' WHERE id = ?",
                &[Py::Int(people[*person].into()), Py::Int((*print).into())],
            )
        })
        .unwrap();
    }
    put(api, &json!({"switch": "ask"}));
    let k = night::now_please(&st, &home, Arc::new(|| false), Some(api)).unwrap();
    let face = did(&k, "face");
    assert_eq!(face.state, "waiting", "{k:?}");
    assert!(k.headline().starts_with("Better, if you say so"));
    let r = learn::run(&st, face.run.unwrap()).unwrap().unwrap();
    assert_eq!(r.report["answers"]["from"], "named");
    assert!(r.candidate_score > r.current_score);
    // nothing new since: not again
    let k = night::now_please(&st, &home, Arc::new(|| false), Some(api)).unwrap();
    assert_eq!(did(&k, "face").state, "nothing");
}

#[test]
fn the_connected_ai_writes_only_when_agreed_to_by_name() {
    let _one = super::loops_alone();
    let h = fixture("night-connected").unwrap();
    let (api, home) = (&h.api, h.home());
    let st = api.store().unwrap();
    let f = Arc::new(Fake::default());
    let _away = host(&f);
    let ai = |p: &str| {
        Some(Connected {
            provider: p.into(),
            base_url: String::new(),
            model: "m".into(),
        })
    };
    // none connected: can't agree
    let (s, v) = put(api, &json!({"writer": "connected", "agree": true}));
    assert_eq!(s, 400, "{v}");
    *f.connected.lock().unwrap() = ai("deepseek");
    let (s, v) = put(api, &json!({"writer": "connected"}));
    assert_eq!(s, 400, "not without a yes: {v}");
    let (s, v) = put(api, &json!({"writer": "connected", "agree": true}));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["connected"]["agreed"], true);
    assert_eq!(v["connected"]["terms"]["says"], "allowed", "{v}");
    night::now_please(&st, &home, Arc::new(|| false), None).unwrap();
    assert_eq!(*f.writer.lock().unwrap(), Some(Writer::Connected));
    // another AI is connected since: the yes doesn't carry over
    *f.connected.lock().unwrap() = ai("openai");
    let k = night::now_please(&st, &home, Arc::new(|| false), None).unwrap();
    assert_eq!(*f.writer.lock().unwrap(), Some(Writer::Here));
    assert!(k.wrote.note.contains("openai"), "{k:?}");
    // settings that make no sense are refused
    for bad in [
        json!({"from": "25:00"}),
        json!({"from": "01:00", "to": "01:00"}),
        json!({"away": 1}),
        json!({"budget": -1}),
        json!({"nights": true}),
    ] {
        assert_eq!(put(api, &bad).0, 400, "{bad}");
    }
}
