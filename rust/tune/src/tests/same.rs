//! "Same or not?" end to end in a copy of the fixture's catalogue: invented face prints of four people (and the
//! fixture's own speakers), pairs picked through the API, answered as the truth says (with an undo), an adapter
//! trained and judged, the answers in the `same-faces` dataset, faces switched to it and back, and it deleted.

use pycompat::Py;
use serde_json::json;

use super::{call, fixture};
use crate::same::{self, Item, Kind};

const MODEL: &str = "test-sface";
const DIM: usize = 32;

/// Four people, six faces each (one picture each), around a centre of their own, with a shared nuisance direction
/// (the light) that makes some faces of different people look alike.
fn faces(h: &super::Home) -> Vec<(i64, usize)> {
    let st = h.api.store().unwrap();
    fusion_resources::schema::ensure(&st).unwrap();
    let mut rng = fastrand::Rng::with_seed(7);
    let centres: Vec<Vec<f32>> = (0..4)
        .map(|_| (0..DIM).map(|_| rng.f32() - 0.5).collect())
        .collect();
    let light: Vec<f32> = (0..DIM).map(|_| rng.f32() - 0.5).collect();
    let people: Vec<i64> =
        fusion_reads::db::all(&st, "SELECT id FROM voices ORDER BY id LIMIT 2", &[])
            .unwrap()
            .iter()
            .filter_map(|r| fusion_reads::db::i(fusion_reads::db::at(r, "id")))
            .collect();
    assert_eq!(people.len(), 2, "the fixture has people");
    let mut out = Vec::new();
    fusion_reads::db::exec(
        &st,
        "CREATE TABLE face_prints (id INTEGER PRIMARY KEY, resource_id INTEGER, face TEXT, derivative_id INTEGER, \
         model TEXT, emb BLOB, voice_id INTEGER, how TEXT, grp INTEGER)",
        &[],
    )
    .unwrap();
    for p in 0..4 {
        for k in 0..6 {
            let lit = if k % 2 == 0 { 1.5 } else { -1.5 };
            let v: Vec<f32> = (0..DIM)
                .map(|d| centres[p][d] + lit * light[d] + 0.25 * (rng.f32() - 0.5))
                .collect();
            fusion_reads::db::exec(
                &st,
                "INSERT INTO resources(uid, kind, name, first_seen, updated) VALUES (?, 'image', ?, 0, 0)",
                &[
                    Py::Str(format!("{:016x}", rng.u64(..))),
                    Py::Str(format!("person{p}-{k}.jpg")),
                ],
            )
            .unwrap();
            let rid = fusion_reads::db::i(
                &fusion_reads::db::scalar(&st, "SELECT MAX(id) FROM resources", &[]).unwrap(),
            )
            .unwrap();
            // the first two people named by the owner on two faces each (free labels)
            let (voice, how) = match (p, k) {
                (0 | 1, 0 | 1) => (Py::Int(people[p].into()), Py::Str("named".into())),
                _ => (Py::None, Py::None),
            };
            fusion_reads::db::exec(
                &st,
                "INSERT INTO face_prints(resource_id, face, model, emb, voice_id, how) VALUES (?, 'face=000', ?, ?, ?, ?)",
                &[
                    Py::Int(rid.into()),
                    Py::Str(MODEL.into()),
                    Py::Bytes(crate::store::blob(&v)),
                    voice,
                    how,
                ],
            )
            .unwrap();
            let id = fusion_reads::db::i(
                &fusion_reads::db::scalar(&st, "SELECT MAX(id) FROM face_prints", &[]).unwrap(),
            )
            .unwrap();
            out.push((id, p));
        }
    }
    fusion_reads::db::commit(&st).unwrap();
    out
}

fn person_of(truth: &[(i64, usize)], r: &str) -> usize {
    let id: i64 = r[1..].parse().unwrap();
    truth.iter().find(|(i, _)| *i == id).unwrap().1
}

#[test]
fn faces_judged_trained_used_and_put_in_a_dataset() {
    let h = fixture("same-faces").unwrap();
    let truth = faces(&h);
    let api = &h.api;

    let (s, v) = call(api, "GET /api/same", &[], &[], "");
    assert_eq!(s, 200, "{v}");
    let face = v["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["kind"] == "face")
        .unwrap();
    assert_eq!(face["prints"], 24);
    assert_eq!(face["answers"]["pairs"], 0);
    assert!(face["adapter"].is_null());

    // too few answers: training says what's missing
    let (s, v) = call(api, "POST /api/same/train", &[], &[], r#"{"kind": "face"}"#);
    assert_eq!(s, 400, "{v}");
    assert!(v.to_string().contains("not enough answers"), "{v}");

    // pairs picked; no two sides of one picture, each pair once
    let (s, v) = call(
        api,
        "POST /api/same/pairs",
        &[],
        &[],
        r#"{"kind": "face", "n": 150}"#,
    );
    assert_eq!(s, 200, "{v}");
    let picked = v["picked"].as_u64().unwrap();
    assert!(picked >= 100, "{v}");
    let (s, v) = call(
        api,
        "GET /api/same/pairs",
        &[],
        &[("kind", "face"), ("limit", "500")],
        "",
    );
    assert_eq!(s, 200, "{v}");
    let pairs = v["pairs"].as_array().unwrap().clone();
    assert_eq!(pairs.len() as u64, picked);
    let mut keys = std::collections::HashSet::new();
    for p in &pairs {
        let (a, b) = (
            p["a"]["ref"].as_str().unwrap(),
            p["b"]["ref"].as_str().unwrap(),
        );
        assert_ne!(p["a"]["resource"], p["b"]["resource"]);
        assert!(keys.insert(same::pair_key(Kind::Face, a, b)));
        assert!(p["a"]["title"].as_str().unwrap().starts_with("person"));
        // judged blind: no names
        assert!(p["a"].get("person").is_none());
        assert!(same::WHYS.contains(&p["why"].as_str().unwrap()));
    }
    assert!(
        pairs.iter().any(|p| p["why"] == "hard"),
        "a hard negative among them"
    );

    // answered as the truth says; one taken back, then answered again
    for p in &pairs {
        let same_person = person_of(&truth, p["a"]["ref"].as_str().unwrap())
            == person_of(&truth, p["b"]["ref"].as_str().unwrap());
        let id = p["id"].to_string();
        let body = json!({"answer": if same_person { "same" } else { "not_same" }, "via": "page"})
            .to_string();
        let (s, v) = call(
            api,
            "POST /api/same/pairs/{id}/answer",
            &[("id", &id)],
            &[],
            &body,
        );
        assert_eq!(s, 200, "{v}");
    }
    let first = pairs[0]["id"].to_string();
    let (s, v) = call(
        api,
        "POST /api/same/pairs/{id}/answer",
        &[("id", &first)],
        &[],
        r#"{"answer": "undo"}"#,
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["answers"]["waiting"], 1);
    let (s, v) = call(
        api,
        "POST /api/same/pairs/{id}/answer",
        &[("id", &first)],
        &[],
        r#"{"answer": "skip"}"#,
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["answers"]["skipped"], 1);
    let (s, v) = call(
        api,
        "POST /api/same/pairs/{id}/answer",
        &[("id", "999999")],
        &[],
        r#"{"answer": "same"}"#,
    );
    assert_eq!(s, 404, "{v}");
    let (s, _) = call(
        api,
        "POST /api/same/pairs/{id}/answer",
        &[("id", &first)],
        &[],
        r#"{"answer": "pretty"}"#,
    );
    assert_eq!(s, 400);

    // trained and judged on answers it never saw; nothing switched yet
    let (s, v) = call(
        api,
        "POST /api/same/train",
        &[],
        &[],
        r#"{"kind": "face", "steps": 200}"#,
    );
    assert_eq!(s, 200, "{v}");
    let a = &v["adapter"];
    assert_eq!(a["name"], "faces-1");
    assert_eq!(a["base"], MODEL);
    assert_eq!(a["dim"], DIM);
    assert!(
        a["answers"]["free"].as_u64().unwrap() > 0,
        "names given are free labels: {a}"
    );
    let before = a["report"]["before"]["pairs"]["auc"].as_f64().unwrap();
    let after = a["report"]["after"]["pairs"]["auc"].as_f64().unwrap();
    eprintln!(
        "held-out AUC before {before}, after {after}: {}",
        a["report"]
    );
    assert!(
        after > before,
        "the light learned away: before {before}, after {after}"
    );
    assert_eq!(a["report"]["better"], true);
    assert!(fusion_reads::rag::view(MODEL).is_none());

    // the answers are kept rows of the same-faces dataset, the skip left out
    let ds = &a["dataset"];
    assert_eq!(ds["dataset"], "same-faces");
    let st = api.store().unwrap();
    let kept = fusion_reads::db::scalar(
        &st,
        "SELECT COUNT(*) FROM dataset_members m JOIN dataset_rows r ON r.id = m.row_id \
         JOIN dataset_versions dv ON dv.id = m.version_id JOIN datasets d ON d.id = dv.dataset_id \
         WHERE d.slug = 'same-faces' AND m.state = 'kept' AND r.kind = 'same_pair'",
        &[],
    )
    .unwrap();
    assert_eq!(fusion_reads::db::i(&kept), Some(picked as i64 - 1));
    let title = fusion_reads::db::scalar(
        &st,
        "SELECT title FROM datasets WHERE slug = 'same-faces'",
        &[],
    )
    .unwrap();
    assert_eq!(title.to_str(), "Same or not: faces");

    // an answer changed: the dataset follows
    let second = pairs[1]["id"].to_string();
    let (s, _) = call(
        api,
        "POST /api/same/pairs/{id}/answer",
        &[("id", &second)],
        &[],
        r#"{"answer": "undo"}"#,
    );
    assert_eq!(s, 200);
    let (s, v) = call(
        api,
        "POST /api/same/dataset",
        &[],
        &[],
        r#"{"kind": "face"}"#,
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["dataset"]["dropped"], 1, "{v}");

    // switched: faces compare through it; back to the model as it is
    let (s, v) = call(
        api,
        "POST /api/same/adapters/{name}/use",
        &[("name", "faces-1")],
        &[],
        "",
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["next"], "POST /api/faces/regroup");
    let w = fusion_reads::rag::view(MODEL).expect("in use");
    assert_eq!(w.name, "faces-1");
    let raw = vec![1.0f32; DIM];
    assert_ne!(fusion_reads::rag::viewed(MODEL, raw.clone()), raw);
    let (s, v) = call(api, "GET /api/same", &[], &[], "");
    assert_eq!(s, 200);
    let face = v["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["kind"] == "face")
        .unwrap()
        .clone();
    assert_eq!(face["adapter"], "faces-1");
    assert_eq!(face["adapters"].as_array().unwrap().len(), 1);
    // as Fusion starts again: same.json read back
    fusion_reads::rag::set_view(MODEL, None);
    crate::same::view::load(&h.home());
    assert!(fusion_reads::rag::view(MODEL).is_some());
    // an adapter for faces isn't one for voices
    let (s, _) = call(
        api,
        "POST /api/same/adapters/{name}/use",
        &[("name", "faces-1")],
        &[],
        r#"{"kind": "voice"}"#,
    );
    assert_eq!(s, 400);
    let (s, v) = call(
        api,
        "POST /api/same/adapters/{name}/use",
        &[("name", "none")],
        &[],
        r#"{"kind": "face"}"#,
    );
    assert_eq!(s, 200, "{v}");
    assert!(fusion_reads::rag::view(MODEL).is_none());

    // more pairs come scored through what's in use, never one asked before
    let (s, v) = call(
        api,
        "POST /api/same/pairs",
        &[],
        &[],
        r#"{"kind": "face", "n": 10}"#,
    );
    assert_eq!(s, 200, "{v}");

    // deleted while in use: back to the model as it is, its files gone
    let (s, _) = call(
        api,
        "POST /api/same/adapters/{name}/use",
        &[("name", "faces-1")],
        &[],
        "",
    );
    assert_eq!(s, 200);
    let (s, v) = call(
        api,
        "DELETE /api/same/adapters/{name}",
        &[("name", "faces-1")],
        &[],
        "",
    );
    assert_eq!(s, 200, "{v}");
    assert!(fusion_reads::rag::view(MODEL).is_none());
    assert!(!crate::adapter::folder(&h.home(), "faces-1").exists());
    let (s, _) = call(
        api,
        "DELETE /api/same/adapters/{name}",
        &[("name", "faces-1")],
        &[],
        "",
    );
    assert_eq!(s, 404);
}

#[test]
fn voices_come_from_the_recordings_with_a_clip_each() {
    let h = fixture("same-voices").unwrap();
    let api = &h.api;
    let (s, v) = call(api, "GET /api/same", &[], &[], "");
    assert_eq!(s, 200, "{v}");
    let voice = v["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["kind"] == "voice")
        .unwrap();
    assert!(voice["prints"].as_i64().unwrap() >= 2, "{voice}");
    let (s, v) = call(
        api,
        "POST /api/same/pairs",
        &[],
        &[],
        r#"{"kind": "voices", "n": 5}"#,
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["picked"], 5);
    let p = &v["pairs"][0];
    assert_eq!(p["question"], "Same voice?");
    let a = &p["a"];
    assert!(a["audio"].as_str().unwrap().starts_with("/media/"), "{a}");
    let (t0, t1) = (a["t0"].as_f64().unwrap(), a["t1"].as_f64().unwrap());
    assert!(t1 > t0 && t1 - t0 <= 8.0, "{a}");
    // nothing to compare: said plainly
    let (s, v) = call(
        api,
        "POST /api/same/pairs",
        &[],
        &[],
        r#"{"kind": "picture"}"#,
    );
    assert_eq!(s, 400, "{v}");
    assert!(v.to_string().contains("pictures workflow"), "{v}");
    let (s, _) = call(api, "GET /api/same/pairs", &[], &[("kind", "smell")], "");
    assert_eq!(s, 400);
}

#[test]
fn picking_asks_near_the_line_and_never_twice() {
    let mut rng = fastrand::Rng::with_seed(3);
    let items: Vec<Item> = (0..30)
        .map(|k| {
            let mut v = [0f32; 4];
            v[k % 3] = 1.0;
            v[3] = (k as f32) / 30.0;
            let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            Item {
                key: format!("f{k}"),
                vec: v.iter().map(|x| x / n).collect(),
                person: Some((k % 3) as i64),
                named: k < 6,
                group: k as i64,
            }
        })
        .collect();
    let seen: Vec<Vec<f32>> = items.iter().map(|x| x.vec.clone()).collect();
    let first = same::pick(
        Kind::Face,
        &items,
        &seen,
        &Default::default(),
        20,
        0.5,
        &mut rng,
    );
    assert_eq!(first.len(), 20);
    let asked: std::collections::HashSet<String> = first
        .iter()
        .map(|p| same::pair_key(Kind::Face, &items[p.a].key, &items[p.b].key))
        .collect();
    assert_eq!(asked.len(), 20, "no pair twice");
    let again = same::pick(Kind::Face, &items, &seen, &asked, 20, 0.5, &mut rng);
    assert!(again.iter().all(|p| !asked.contains(&same::pair_key(
        Kind::Face,
        &items[p.a].key,
        &items[p.b].key
    ))));
    // four in ten near the line
    let uncertain: Vec<&same::Picked> = first.iter().filter(|p| p.why == "uncertain").collect();
    assert_eq!(uncertain.len(), 8);
    assert!(uncertain.iter().all(|p| (p.score - 0.5).abs() < 0.5));
    // free labels: names the owner gave
    let free = same::free(Kind::Face, &items, 100, &mut rng);
    assert!(free.iter().any(|e| e.similar) && free.iter().any(|e| !e.similar));
    assert!(
        free.iter()
            .all(|e| (e.weight - same::FREE_WEIGHT).abs() < 1e-6)
    );
    assert!(same::free(Kind::Picture, &items, 100, &mut rng).is_empty());
    assert_eq!(same::Answer::parse("Not same"), Some(same::Answer::NotSame));
    assert_eq!(Kind::parse("Pictures"), Some(Kind::Picture));
}

/// v1 catalogues come up to v2 (tables added), and running it again changes nothing.
#[test]
fn the_upgrade_is_safe_twice() {
    let h = fixture("same-upgrade").unwrap();
    let st = h.api.store().unwrap();
    fusion_catalogue::extend::Schema {
        key: crate::schema::KEY,
        steps: &crate::schema::STEPS[..1],
        columns: &[],
    }
    .ensure(&st)
    .unwrap();
    assert_eq!(crate::schema::version(&st).unwrap(), 1);
    assert!(!same::has_table(&st, "same_pairs").unwrap());
    // (ensure remembers a connection's version: a binary that starts on a v1 catalogue upgrades it as this does)
    assert_eq!(crate::schema::SCHEMA.upgrade(&st, 2).unwrap().version, 2);
    assert_eq!(crate::schema::SCHEMA.upgrade(&st, 2).unwrap().version, 2);
    assert_eq!(crate::schema::version(&st).unwrap(), 2);
    for t in ["same_pairs", "same_labels", "same_adapters"] {
        assert!(same::has_table(&st, t).unwrap(), "{t}");
    }
}

/// What's said about faces on Review and in the games counts as an answer here: the clip that was shown beside the
/// person's own examples, never the ones settled with it, and an answer taken back takes its pair with it.
#[test]
fn answers_on_review_teach_faces() {
    let h = fixture("same-found").unwrap();
    let truth = faces(&h);
    let st = h.api.store().unwrap();
    let sql = |q: &str| fusion_reads::db::exec(&st, q, &[]).unwrap();
    let anna = fusion_reads::db::scalar(&st, "SELECT name FROM voices ORDER BY id LIMIT 1", &[])
        .unwrap()
        .to_str();
    // (as rust/confirm keeps them)
    sql(
        "CREATE TABLE confirm_answers (id INTEGER PRIMARY KEY AUTOINCREMENT, ask TEXT, answer TEXT, value TEXT, guess TEXT, \
         before TEXT, undone REAL)",
    );
    sql(
        "CREATE TABLE confirm_marks (k TEXT PRIMARY KEY, a REAL NOT NULL, b INTEGER NOT NULL, note TEXT)",
    );
    let of = |p: usize, k: usize| truth.iter().filter(|t| t.1 == p).nth(k).unwrap().0;
    let say = |answer: &str, shown: i64, left: &[i64], settled: &[i64]| {
        let left: Vec<String> = left.iter().map(|i| format!("f{i}")).collect();
        let was: Vec<_> = settled.iter().map(|i| json!({"id": i})).collect();
        fusion_reads::db::exec(
            &st,
            "INSERT INTO confirm_answers(ask, answer, guess, before) VALUES ('person', ?, ?, ?)",
            &[
                Py::Str(answer.into()),
                Py::Str(
                    json!({"value": anna, "shown": format!("f{shown}"), "left_out": left})
                        .to_string(),
                ),
                Py::Str(json!({"was": {"faces": was}}).to_string()),
            ],
        )
        .unwrap();
    };
    let n = |v: &serde_json::Value| (v["same"].as_i64(), v["not_same"].as_i64());
    assert_eq!(
        n(&same::counts(&st, Kind::Face).unwrap()),
        (Some(0), Some(0))
    );
    // yes to one of theirs, with a second settled beside it and somebody else's picked out; no to a third person's
    say(
        "yes",
        of(0, 2),
        &[of(1, 2)],
        &[of(0, 2), of(0, 3), of(1, 2)],
    );
    say("no", of(2, 0), &[], &[]);
    fusion_reads::db::commit(&st).unwrap();
    assert_eq!(
        n(&same::counts(&st, Kind::Face).unwrap()),
        (Some(1), Some(2))
    );
    assert_eq!(
        crate::learn::corrections(&st, Kind::Face, None).unwrap(),
        (3, 3)
    );
    let said = same::answered(&st, Kind::Face).unwrap();
    let settled = format!("f{}", of(0, 3));
    for a in &said {
        assert!(a.a_ref != settled && a.b_ref != settled, "{a:?}");
        assert_eq!(
            a.same,
            person_of(&truth, &a.a_ref) == person_of(&truth, &a.b_ref),
            "{a:?}"
        );
        assert_eq!(a.why, "found");
    }
    // read once; taken back: gone
    assert_eq!(same::answered(&st, Kind::Face).unwrap().len(), 3);
    sql("UPDATE confirm_answers SET undone = 1 WHERE answer = 'yes'");
    fusion_reads::db::commit(&st).unwrap();
    assert_eq!(
        n(&same::counts(&st, Kind::Face).unwrap()),
        (Some(0), Some(1))
    );
    assert_eq!(
        n(&same::counts(&st, Kind::Voice).unwrap()),
        (Some(0), Some(0))
    );
}
