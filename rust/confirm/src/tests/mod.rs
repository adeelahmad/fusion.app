//! Finds from several nodes in a copy of the fixture's catalogue: gathered, asked about the most common first, and
//! settled across files and kinds of media by one answer; undone, put off, corrected, and kept when a node looks again.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Once};

use fusion_catalogue::Store;
use fusion_reads::api::{Api, Reply, Request};
use pycompat::Py;
use serde_json::{Value, json};

mod days;
mod graph;

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

static N: AtomicU32 = AtomicU32::new(0);
static SET_UP: Once = Once::new();

struct Home {
    _dir: Dir,
    api: Arc<Api>,
    st: Arc<Store>,
}

fn home(name: &str) -> Home {
    SET_UP.call_once(|| {
        fusion_reads::api::add_handler(crate::api::route);
        crate::register();
    });
    let d = std::env::temp_dir().join(format!(
        "fusion-confirm-{name}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let home = d.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let fx = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home"));
    std::fs::copy(fx.join("pytts.db"), home.join("pytts.db")).unwrap();
    std::fs::copy(fx.join("config.yml"), home.join("config.yml")).unwrap();
    let mut env = fusion_config::Env::default();
    env.set("HOME", &d.to_string_lossy());
    env.set("PYTTS_HOME", &home.to_string_lossy());
    env.set("PYTTS_CACHE", &d.join("cache").to_string_lossy());
    env.set("PYTTS_PYTHON", "/nonexistent/python");
    let api = Arc::new(Api::new(env, None, None));
    let st = api.store().unwrap();
    crate::schema::ensure(&st).unwrap();
    Home {
        _dir: Dir(d),
        api,
        st,
    }
}

fn int(v: i64) -> Py {
    Py::Int(v.into())
}

fn text(s: &str) -> Py {
    Py::Str(s.into())
}

impl Home {
    fn sql(&self, sql: &str, args: &[Py]) -> i64 {
        crate::store::in_txn(&self.st, |db| {
            db.execute(sql, args)?;
            crate::store::count(db, "SELECT last_insert_rowid()", &[])
        })
        .unwrap()
    }

    fn file(&self, name: &str, kind: &str) -> i64 {
        self.sql(
            "INSERT INTO resources(uid, kind, name, path, first_seen, updated) VALUES (?, ?, ?, ?, 1.0, 1.0)",
            &[text(name), text(kind), text(name), text(&format!("/pictures/{name}"))],
        )
    }

    fn recording(&self, media: i64) -> i64 {
        self.sql(
            "INSERT INTO resources(uid, kind, media_id, first_seen, updated) VALUES (?, 'audio', ?, 1.0, 1.0)",
            &[text(&format!("m{media}")), int(media)],
        )
    }

    fn found(&self, file: i64, kind: &str, producer: &str, at: f64, items: &Value) -> i64 {
        self.sql(
            "INSERT INTO derivatives(resource_id, kind, key, producer, data, created) VALUES (?, ?, '', ?, ?, ?) \
             ON CONFLICT(resource_id, kind, key, producer) DO UPDATE SET data = excluded.data, created = excluded.created",
            &[int(file), text(kind), text(producer), text(&items.to_string()), Py::Float(at)],
        )
    }

    fn call(
        &self,
        route: &str,
        params: &[(&str, &str)],
        q: &[(&str, &str)],
        body: &Value,
    ) -> (u16, Value) {
        let req = Request {
            method: route.split(' ').next().unwrap_or("GET").to_string(),
            params: params
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
            query: q
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
            body: body.to_string().into_bytes(),
            ..Request::default()
        };
        let reply = fusion_reads::api::handle(&self.api, route, &req)
            .unwrap_or_else(|e| fusion_reads::api::failure(&e, ""));
        let json = match &reply {
            Reply::Json { body, .. } => pycompat::to_json(body),
            _ => Value::Null,
        };
        (reply.status(), json)
    }

    /// The questions about finds; `ask` in `q`: other kinds (the fixture's graph has names of its own).
    fn ask(&self, q: &[(&str, &str)]) -> Value {
        let mut q = q.to_vec();
        if !q.iter().any(|x| x.0 == "ask") {
            q.push(("ask", "is"));
        }
        let (s, v) = self.call("GET /api/questions", &[], &q, &Value::Null);
        assert_eq!(s, 200, "{v}");
        v
    }

    fn say(&self, id: &Value, body: &Value) -> Value {
        let (s, v) = self.call(
            "POST /api/questions/{id}/answer",
            &[("id", id.as_str().unwrap())],
            &[],
            body,
        );
        assert_eq!(s, 200, "{v}");
        v
    }

    fn undo(&self, v: &Value) {
        let (s, v) = self.call(
            "POST /api/questions/undo",
            &[],
            &[],
            &json!({"undo": v["undo"]}),
        );
        assert_eq!(s, 200, "{v}");
    }

    fn about(&self, target: &str) -> Value {
        let (s, v) = self.call(
            "GET /api/questions/about/{target}",
            &[("target", target)],
            &[],
            &Value::Null,
        );
        assert_eq!(s, 200, "{v}");
        v
    }
}

fn asked(v: &Value) -> Vec<String> {
    v["questions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| q["question"].as_str().unwrap().to_string())
        .collect()
}

/// A file's group: (its state, how many finds).
fn state(about: &Value, topic: &str, label: &str) -> Option<(String, i64)> {
    about["found"]
        .as_array()?
        .iter()
        .find(|t| t["topic"] == topic)?["items"]
        .as_array()?
        .iter()
        .find(|i| i["label"] == label)
        .map(|i| {
            (
                i["state"].as_str().unwrap().to_string(),
                i["finds"].as_i64().unwrap(),
            )
        })
}

/// A photo, a video and a recording with a dog, and a cat in the photo only.
fn dogs(h: &Home) -> (i64, i64, i64) {
    let photo = h.file("park.jpg", "image");
    let video = h.file("walk.mp4", "video");
    let sound = h.recording(1);
    h.found(
        photo,
        "objects",
        "image.detect@2",
        10.0,
        &json!([{"label": "dog", "confidence": 0.9, "box": [0.1, 0.2, 0.3, 0.4]}, {"label": "cat", "confidence": 0.8}]),
    );
    h.found(
        video,
        "objects",
        "image.detect@2",
        11.0,
        &json!([{"label": "dog", "confidence": 0.7, "t0": 3.0}, {"label": "Dog", "confidence": 0.6, "t0": 9.0}]),
    );
    h.found(
        sound,
        "sound_classes",
        "sound.classify@1",
        12.0,
        &json!([{"label": "Bow-wow", "confidence": 0.88, "t0": 4.0, "t1": 5.0}, {"label": "Silence", "confidence": 0.99}]),
    );
    (photo, video, sound)
}

#[test]
fn one_answer_settles_the_same_find_everywhere() {
    let h = home("everywhere");
    let (photo, video, _) = dogs(&h);
    let v = h.ask(&[]);
    // the most common first; what nobody needs asking about (silence) isn't there
    assert_eq!(asked(&v), ["Is this a dog?", "Is this a cat?"], "{v}");
    assert_eq!(
        (v["total"].clone(), v["finds"].clone(), v["reading"].clone()),
        (json!(2), json!(5), json!(false))
    );
    let q = &v["questions"][0];
    // the least sure clip asks, and a yes covers every kind of media
    assert_eq!(q["clip"]["ref"], format!("x{video}"));
    assert_eq!(q["clip"]["t0"], 9.0);
    assert_eq!(
        q["covers"],
        json!({"finds": 4, "files": 3, "kinds": {"picture": 1, "video": 2, "sound": 1}})
    );
    assert_eq!(q["why"], "A model saw it in the picture, 60% sure.");
    assert_eq!(q["others"], json!(["cat"]));

    let done = h.say(
        &q["id"],
        &json!({"answer": "yes", "find": q["clip"]["find"]}),
    );
    assert_eq!(
        (done["settled"].clone(), done["files"].clone()),
        (json!(4), json!(3))
    );
    assert_eq!(asked(&h.ask(&[])), ["Is this a cat?"]);
    assert_eq!(
        state(&h.about(&format!("x{photo}")), "things", "dog"),
        Some(("yes".into(), 1))
    );
    assert_eq!(
        state(&h.about("m1"), "things", "dog"),
        Some(("yes".into(), 1))
    );

    // one found later, as sure, needs no asking; one less sure does
    let late = h.file("late.jpg", "image");
    h.found(
        late,
        "objects",
        "image.detect@2",
        13.0,
        &json!([{"label": "dog", "confidence": 0.95}]),
    );
    assert_eq!(asked(&h.ask(&[])), ["Is this a cat?"]);
    assert_eq!(
        state(&h.about(&format!("x{late}")), "things", "dog"),
        Some(("yes".into(), 1))
    );
    let blurry = h.file("blurry.jpg", "image");
    h.found(
        blurry,
        "objects",
        "image.detect@2",
        14.0,
        &json!([{"label": "dog", "confidence": 0.52}]),
    );
    assert!(asked(&h.ask(&[])).contains(&"Is this a dog?".to_string()));

    // taken back: everything waits again, once
    h.undo(&done);
    let v = h.ask(&[]);
    assert_eq!(v["questions"][0]["covers"]["finds"], 6, "{v}");
    let (s, _) = h.call(
        "POST /api/questions/undo",
        &[],
        &[],
        &json!({"undo": done["undo"]}),
    );
    assert_eq!(s, 400);
}

#[test]
fn a_no_settles_the_less_sure_and_asks_about_the_middle() {
    let h = home("no");
    let f = h.file("a.mp4", "video");
    let items: Vec<Value> = [0.55, 0.6, 0.7, 0.8, 0.9]
        .iter()
        .enumerate()
        .map(|(n, c)| json!({"label": "dog", "confidence": c, "t0": n as f64}))
        .collect();
    h.found(f, "objects", "image.detect@2", 10.0, &json!(items));
    let q = h.ask(&[])["questions"][0].clone();
    assert_eq!(q["clip"]["t0"], 0.0);
    h.say(&q["id"], &json!({"answer": "no"}));
    let q = h.ask(&[])["questions"][0].clone();
    assert_eq!(q["clip"]["t0"], 3.0, "{q}");
    let done = h.say(
        &q["id"],
        &json!({"answer": "yes", "find": q["clip"]["find"]}),
    );
    assert_eq!(done["settled"], 2);
    assert_eq!(h.ask(&[])["finds"], 2);
    // (how often it was right: one of two)
    let (_, v) = h.call("GET /api/questions/answers", &[], &[], &Value::Null);
    assert_eq!(
        v["right"],
        json!([{"topic": "things", "right": 1, "answered": 2}])
    );
    assert_eq!(v["answers"][0]["answer"], "yes");
    let guess: Value = serde_json::from_str(v["answers"][0]["guess"].as_str().unwrap()).unwrap();
    assert_eq!(
        (guess["value"].clone(), guess["confidence"].clone()),
        (json!("dog"), json!(0.8))
    );
}

#[test]
fn the_last_answer_given_here_is_taken_back() {
    let h = home("last");
    let (_, video, _) = dogs(&h);
    let q = h.ask(&[])["questions"][0].clone();
    let last = |via: &str| {
        h.call(
            "POST /api/questions/undo",
            &[],
            &[],
            &json!({"undo": "last", "via": via}),
        )
    };
    h.say(&q["id"], &json!({"answer": "yes", "via": "watch"}));
    // the phone gave none, so nothing of the Watch's is touched
    assert_ne!(last("phone").0, 200);
    let about = h.about(&format!("x{video}"));
    assert!(matches!(state(&about, "things", "dog"), Some((s, _)) if s == "yes"));
    assert_eq!(last("watch").0, 200);
    let about = h.about(&format!("x{video}"));
    assert_eq!(state(&about, "things", "dog"), Some(("waiting".into(), 2)));
}

#[test]
fn something_else_said_and_not_sure() {
    let h = home("else");
    let (_, video, _) = dogs(&h);
    let q = h.ask(&[])["questions"][0].clone();
    let done = h.say(
        &q["id"],
        &json!({"answer": "other", "value": "Fox", "find": q["clip"]["find"]}),
    );
    let about = h.about(&format!("x{video}"));
    assert_eq!(state(&about, "things", "fox"), Some(("yes".into(), 1)));
    // (the other dogs still wait)
    assert_eq!(state(&about, "things", "dog"), Some(("waiting".into(), 1)));
    h.undo(&done);
    let about = h.about(&format!("x{video}"));
    assert_eq!(state(&about, "things", "fox"), None);
    assert_eq!(state(&about, "things", "dog"), Some(("waiting".into(), 2)));

    // not sure: asked after the others, and nothing settled
    let done = h.say(&q["id"], &json!({"answer": "unsure"}));
    assert_eq!(done["settled"], 0);
    assert_eq!(asked(&h.ask(&[])), ["Is this a cat?", "Is this a dog?"]);
}

#[test]
fn a_node_that_looks_again_doesnt_ask_again() {
    let h = home("again");
    let (photo, ..) = dogs(&h);
    let q = h.ask(&[("topic", "things"), ("clip", "picture")]);
    assert_eq!(q["total"], 2, "{q}");
    let dog = q["questions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["guess"] == "dog")
        .unwrap()
        .clone();
    // said of this picture alone, though the group waits
    let (s, v) = h.call(
        "POST /api/questions/about/{target}",
        &[("target", &format!("x{photo}"))],
        &[],
        &json!({"group": dog["id"].as_str().unwrap().trim_start_matches("is-").parse::<i64>().unwrap(), "answer": "no"}),
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        state(&h.about(&format!("x{photo}")), "things", "dog"),
        Some(("no".into(), 1))
    );
    h.found(
        photo,
        "objects",
        "image.detect@2",
        20.0,
        &json!([{"label": "dog", "confidence": 0.93}]),
    );
    let about = h.about(&format!("x{photo}"));
    assert_eq!(
        state(&about, "things", "dog"),
        Some(("no".into(), 1)),
        "{about}"
    );
    assert_eq!(state(&about, "things", "cat"), None);
    // added by hand
    let (s, _) = h.call(
        "POST /api/questions/about/{target}",
        &[("target", &format!("x{photo}"))],
        &[],
        &json!({"answer": "add", "topic": "things", "value": "Kite"}),
    );
    assert_eq!(s, 200);
    assert_eq!(
        state(&h.about(&format!("x{photo}")), "things", "kite"),
        Some(("yes".into(), 1))
    );
}

#[test]
fn a_person_is_asked_about_once_by_name() {
    let h = home("person");
    let (a, b) = (h.recording(1), h.recording(4));
    // (the fixture's S1 of both recordings is voice 1, Hina)
    let told = |l: &str, c: f64| json!([{"label": l, "confidence": c, "topic": "gender", "speaker": "S1", "t0": 1.0, "t1": 4.0}]);
    h.found(
        a,
        "voices-told",
        "people.sound@1",
        10.0,
        &told("woman", 0.9),
    );
    h.found(b, "voices-told", "people.sound@1", 11.0, &told("man", 0.6));
    let c = h.recording(2);
    h.found(
        c,
        "voices-told",
        "people.sound@1",
        12.0,
        &json!([{"label": "man", "confidence": 0.7, "topic": "gender", "speaker": "S9"}]),
    );
    let v = h.ask(&[]);
    assert_eq!(v["total"], 2, "{v}");
    let q = v["questions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| !q["person"].is_null())
        .unwrap();
    assert!(
        q["question"] == "Is Hina a woman?" || q["question"] == "Is Hina a man?",
        "{q}"
    );
    // whichever was asked, the right answer settles both guesses
    let woman = q["guess"] == "woman";
    let done = h.say(
        &q["id"],
        &if woman {
            json!({"answer": "yes"})
        } else {
            json!({"answer": "other", "value": "woman"})
        },
    );
    assert_eq!(done["settled"], 2, "{done}");
    assert_eq!(h.ask(&[])["total"], 1);
    assert_eq!(
        state(&h.about("m1"), "gender", "woman"),
        Some(("yes".into(), 1))
    );
    assert_eq!(
        state(&h.about("m4"), "gender", "man"),
        Some(("no".into(), 1))
    );

    // the unnamed voice answered, then named: the answer goes with it
    let q = h.ask(&[])["questions"][0].clone();
    assert_eq!(q["question"], "Is this a man's voice?");
    h.say(&q["id"], &json!({"answer": "yes"}));
    h.sql(
        "INSERT INTO speakers(media_id, label, voice_id) VALUES (2, 'S9', 2)",
        &[],
    );
    assert_eq!(h.ask(&[])["total"], 0);
    assert_eq!(
        state(&h.about("m2"), "gender", "man"),
        Some(("yes".into(), 1))
    );
}

#[test]
fn what_cant_be_answered_says_why() {
    let h = home("wrong");
    dogs(&h);
    let id = h.ask(&[])["questions"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let bad = |id: &str, body: &Value| {
        h.call("POST /api/questions/{id}/answer", &[("id", id)], &[], body)
    };
    assert_eq!(bad(&id, &json!({"answer": "maybe"})).0, 400);
    assert_eq!(bad(&id, &json!({"answer": "other"})).0, 400);
    assert_eq!(bad(&id, &json!({"answer": "other", "value": "Dog"})).0, 400);
    assert_eq!(bad("is-9999", &json!({"answer": "yes"})).0, 404);
    assert_eq!(bad("what-1", &json!({"answer": "yes"})).0, 400);
    let (s, _) = h.call(
        "GET /api/questions",
        &[],
        &[("topic", "x'; DROP TABLE media")],
        &Value::Null,
    );
    assert_eq!(s, 400);
    // (nothing changed by any of it)
    assert_eq!(h.ask(&[])["finds"], 5);
}

#[test]
fn a_large_library_is_gathered_over_several_looks() {
    let h = home("large");
    let f = h.file("long.mp4", "video");
    crate::store::in_txn(&h.st, |db| {
        for n in 0..5000 {
            db.execute(
                "INSERT INTO derivatives(resource_id, kind, key, producer, data, created) VALUES (?, 'objects', ?, 'image.detect@2', \
                 '[{\"label\": \"car\", \"confidence\": 0.7}, {\"label\": \"tree\", \"confidence\": 0.6}]', ?)",
                &[int(f), text(&n.to_string()), Py::Float(10.0 + f64::from(n / 700))],
            )?;
        }
        Ok(())
    })
    .unwrap();
    let mut looks = 1;
    while !crate::gather::catch_up(&h.st, std::time::Duration::from_millis(1)).unwrap() {
        looks += 1;
    }
    assert!(looks > 5, "{looks}");
    let v = h.ask(&[]);
    assert_eq!(
        (v["total"].clone(), v["finds"].clone()),
        (json!(2), json!(10_000))
    );
}

#[test]
fn several_clips_are_shown_to_pick_out_the_ones_that_arent() {
    let h = home("members");
    let mut made = Vec::new();
    for (n, c) in [0.6, 0.7, 0.8, 0.9].iter().enumerate() {
        let f = h.file(&format!("{n}.jpg"), "image");
        h.found(
            f,
            "objects",
            "image.detect@2",
            10.0 + n as f64,
            &json!([{"label": "mug", "confidence": c}, {"label": "cat", "confidence": 0.95}]),
        );
        made.push(f);
    }
    let v = h.ask(&[("members", "3"), ("topic", "things")]);
    let q = v["questions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["guess"] == "mug")
        .unwrap()
        .clone();
    let refs: Vec<&str> = q["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["ref"].as_str().unwrap())
        .collect();
    assert_eq!(
        refs,
        [
            format!("x{}", made[0]),
            format!("x{}", made[1]),
            format!("x{}", made[2])
        ]
    );
    assert_eq!(q["clip"], q["members"][0]);
    let done = h.say(
        &q["id"],
        &json!({"answer": "yes", "find": q["clip"]["find"], "leave_out": [q["members"][1]["find"]]}),
    );
    assert_eq!(done["settled"], 4);
    let of = |n: usize| {
        state(&h.about(&format!("x{}", made[n])), "things", "mug")
            .unwrap()
            .0
    };
    assert_eq!([of(0), of(1), of(2), of(3)], ["yes", "no", "yes", "yes"]);
    h.undo(&done);
    assert_eq!([of(0), of(1)], ["waiting", "waiting"]);
    // (the surest first, when asked for: what the AI would say by itself)
    let v = h.ask(&[("by", "sure"), ("n", "1"), ("topic", "things")]);
    assert_eq!(asked(&v), ["Is this a cat?"], "{v}");
}
