//! The whole loop in a copy of the fixture's catalogue: the meaning index built with an invented model, pairs picked
//! and answered through the API, the graph's free labels, an adapter trained and judged, search by meaning switched
//! to it and back, and the adapter deleted.

use fusion_reads::rag;
use serde_json::{Value, json};

use super::{call, fixture, tables};
use crate::pick::{Item, Picked, Why};
use crate::store::{self, Label};

const BASE: &str = "fastembed:sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2";

pub fn index(h: &super::Home) {
    let st = h.api.store().unwrap();
    let cfg = h.api.cfg().unwrap();
    let emb = rag::Embedder::base(&cfg, &h.home()).unwrap();
    assert_eq!(emb.id, BASE);
    let ids: Vec<i64> = fusion_reads::db::all(&st, "SELECT id FROM media ORDER BY id", &[])
        .unwrap()
        .iter()
        .filter_map(|r| fusion_reads::db::i(fusion_reads::db::at(r, "id")))
        .collect();
    rag::build_ids(&st, &ids, &cfg, &emb, None, true).unwrap();
}

fn vec_of(text: &str) -> Vec<f32> {
    let v = super::fake_embed(
        "sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2",
        std::path::Path::new("."),
        &[text.to_string()],
    )
    .unwrap()
    .unwrap()
    .remove(0);
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    v.into_iter().map(|x| x / n).collect()
}

/// `n` invented answered pairs: passages about one of four things, similar when they share it.
pub(super) fn answers(st: &fusion_catalogue::Store, n: usize) {
    let things = [
        ["cricket", "match", "wicket", "bowler"],
        ["invoice", "payment", "bank", "transfer"],
        ["launch", "party", "stage", "guests"],
        ["server", "deploy", "rust", "binary"],
    ];
    let filler = [
        "today", "maybe", "really", "perhaps", "later", "people", "thing", "stuff",
    ];
    let mut rng = fastrand::Rng::with_seed(11);
    let mut picked = Vec::new();
    let mut labels = Vec::new();
    for k in 0..n {
        let ta = rng.usize(..4);
        let similar = k % 2 == 0;
        let tb = if similar {
            ta
        } else {
            (ta + 1 + rng.usize(..3)) % 4
        };
        let say = |t: usize, rng: &mut fastrand::Rng| {
            format!(
                "{} {} {} {} {}",
                things[t][rng.usize(..4)],
                filler[rng.usize(..8)],
                filler[rng.usize(..8)],
                things[t][rng.usize(..4)],
                filler[rng.usize(..8)]
            )
        };
        let (a, b) = (say(ta, &mut rng), say(tb, &mut rng));
        picked.push(Picked {
            a: Item {
                key: format!("m900:{k}-{k}"),
                vec: vec_of(&a),
                text: a,
                group: "m900".into(),
            },
            b: Item {
                key: format!("m901:{k}-{k}"),
                vec: vec_of(&b),
                text: b,
                group: "m901".into(),
            },
            topic: false,
            why: Why::Random,
            score: 0.0,
        });
        labels.push(similar);
    }
    let ids = store::put_picked(st, &picked, BASE, "").unwrap();
    for (id, similar) in ids.iter().zip(labels) {
        let l = if similar {
            Label::Similar
        } else {
            Label::NotSimilar
        };
        store::label(st, *id, l, "owner", "api").unwrap();
    }
}

#[test]
fn reading_makes_no_table_and_says_what_is_there() {
    let h = fixture("read").unwrap();
    let before = tables(&h.api).unwrap();
    let (s, v) = call(&h.api, "GET /api/tune", &[], &[], "");
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["model"], BASE);
    assert_eq!(v["adapter"], Value::Null);
    assert_eq!(v["answers"]["pairs"], 0);
    let (s, v) = call(&h.api, "GET /api/tune/pairs", &[], &[], "");
    assert_eq!((s, v["pairs"].clone()), (200, json!([])));
    let (s, v) = call(&h.api, "GET /api/tune/adapters", &[], &[], "");
    assert_eq!((s, v["adapters"].clone()), (200, json!([])));
    assert_eq!(tables(&h.api).unwrap(), before);
    // nothing indexed yet: picking says what to do first
    let (s, v) = call(&h.api, "POST /api/tune/pairs", &[], &[], "{}");
    assert_eq!(s, 400, "{v}");
    assert!(v.to_string().contains("build the index first"), "{v}");
}

#[test]
fn pairs_are_picked_answered_trained_on_and_search_switches_and_back() {
    let h = fixture("loop").unwrap();
    index(&h);
    let st = h.api.store().unwrap();

    // pairs picked from the index, none twice
    let (s, v) = call(&h.api, "POST /api/tune/pairs", &[], &[], r#"{"n": 10}"#);
    assert_eq!(s, 200, "{v}");
    let got = v["pairs"].as_array().unwrap().clone();
    assert!(!got.is_empty() && got.len() <= 10, "{v}");
    let keys: std::collections::HashSet<String> = got
        .iter()
        .map(|p| format!("{}|{}", p["a"]["ref"], p["b"]["ref"]))
        .collect();
    assert_eq!(keys.len(), got.len());
    for p in &got {
        assert!(p["a"]["ref"].as_str().unwrap().starts_with('m'), "{p}");
        assert_ne!(p["a"]["text"], "");
        assert_eq!(p["label"], Value::Null);
        // passages of one recording aren't paired
        if p["b"]["kind"] == "passage" {
            let rec = |r: &Value| r.as_str().unwrap().split(':').next().unwrap().to_string();
            assert_ne!(rec(&p["a"]["ref"]), rec(&p["b"]["ref"]), "{p}");
        }
    }
    let (_, again) = call(&h.api, "POST /api/tune/pairs", &[], &[], r#"{"n": 10}"#);
    for p in again["pairs"].as_array().unwrap() {
        assert!(
            !keys.contains(&format!("{}|{}", p["a"]["ref"], p["b"]["ref"])),
            "asked twice: {p}"
        );
    }

    // answered through the API
    let first = got[0]["id"].as_i64().unwrap().to_string();
    let (s, v) = call(
        &h.api,
        "POST /api/tune/pairs/{id}/label",
        &[("id", &first)],
        &[],
        r#"{"label": "similar"}"#,
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["pair"]["label"], "similar");
    let second = got[1]["id"].as_i64().unwrap().to_string();
    let (s, _) = call(
        &h.api,
        "POST /api/tune/pairs/{id}/label",
        &[("id", &second)],
        &[],
        r#"{"label": "skip"}"#,
    );
    assert_eq!(s, 200);
    let (s, _) = call(
        &h.api,
        "POST /api/tune/pairs/{id}/label",
        &[("id", "99999")],
        &[],
        r#"{"label": "similar"}"#,
    );
    assert_eq!(s, 404);
    let (s, _) = call(
        &h.api,
        "POST /api/tune/pairs/{id}/label",
        &[("id", &first)],
        &[],
        r#"{"label": "maybe"}"#,
    );
    assert_eq!(s, 400);
    let (_, v) = call(
        &h.api,
        "GET /api/tune/pairs",
        &[],
        &[("state", "answered")],
        "",
    );
    assert_eq!(v["pairs"].as_array().unwrap().len(), 2);

    // the graph's free labels: things the graph found in a passage's lines
    let (s, v) = call(&h.api, "POST /api/tune/graph", &[], &[], "{}");
    assert_eq!(s, 200, "{v}");
    assert!(v["added"].as_i64().unwrap() > 0, "{v}");
    assert_eq!(v["answers"]["graph"], v["added"]);

    // too few answers: it says how many more
    let (s, v) = call(&h.api, "POST /api/tune/train", &[], &[], "{}");
    assert_eq!(s, 400, "{v}");
    assert!(v.to_string().contains("not enough answers"), "{v}");

    answers(&st, 120);
    let (s, v) = call(&h.api, "POST /api/tune/train", &[], &[], r#"{"steps": 60}"#);
    assert_eq!(s, 200, "{v}");
    let a = &v["adapter"];
    assert_eq!(a["name"], "similar-1");
    assert_eq!(a["base"], BASE);
    assert_eq!(a["dim"], 64);
    assert!(a["answers"]["test"].as_i64().unwrap() > 0, "{a}");
    assert!(
        a["report"]["before"]["retrieval"]["queries"]
            .as_i64()
            .unwrap()
            > 0
    );
    let folder = h.home().join("tune/adapters/similar-1");
    assert!(folder.join("adapter.safetensors").is_file());
    let about: Value = serde_json::from_str(
        &fusion_crypt::door::read_to_string(folder.join("adapter.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(about["format"], "fusion-embed-adapter/1");
    // training changes nothing until the owner switches
    let (_, v) = call(&h.api, "GET /api/tune", &[], &[], "");
    assert_eq!(v["adapter"], Value::Null);
    assert_eq!(v["adapters"][0]["name"], "similar-1");
    let (s, _) = call(
        &h.api,
        "POST /api/tune/train",
        &[],
        &[],
        r#"{"name": "similar-1"}"#,
    );
    assert_eq!(s, 409);
    let (s, _) = call(
        &h.api,
        "POST /api/tune/train",
        &[],
        &[],
        r#"{"name": "Bad Name"}"#,
    );
    assert_eq!(s, 400);

    // switched: the index's vectors copied through it, search by meaning uses it
    let base_rows = rag::indexed_media(&h.home(), BASE).unwrap();
    let (s, v) = call(
        &h.api,
        "POST /api/tune/adapters/{name}/use",
        &[("name", "similar-1")],
        &[],
        "",
    );
    assert_eq!(s, 200, "{v}");
    let model = format!("{BASE}+similar-1");
    assert_eq!(v["switched"]["model"], model.as_str());
    assert!(v["switched"]["passages"].as_i64().unwrap() > 0);
    assert_eq!(rag::indexed_media(&h.home(), &model).unwrap(), base_rows);
    let (_, v) = call(&h.api, "GET /api/tune", &[], &[], "");
    assert_eq!(v["adapter"], "similar-1");
    let cfg = h.api.cfg().unwrap();
    assert_eq!(rag::current_id(&cfg, &h.home()).unwrap(), model);
    let emb = rag::Embedder::new(&cfg, &h.home()).unwrap();
    assert_eq!(emb.id, model);
    assert_eq!(emb.base_id, BASE);
    let hits = rag::search_ids(&st, None, &emb, "party lahore", 3, 2).unwrap();
    assert!(hits.truthy(), "nothing found through the adapter");
    // a query's vector through the adapter matches the stored ones' space: unit length
    let q = emb.embed(&["party".to_string()]).unwrap().remove(0);
    let n: f32 = q.iter().map(|x| x * x).sum::<f32>().sqrt();
    assert!((n - 1.0).abs() < 1e-4);
    // recordings indexed while it's in use are kept under its id and don't need building again
    let ids: Vec<i64> = base_rows.iter().copied().collect();
    let r = rag::build_ids(&st, &ids, &cfg, &emb, None, false).unwrap();
    assert_eq!(fusion_reads::py::get_or_none(&r, "indexed").to_str(), "0");

    // and back: the copies gone, the model's own vectors untouched
    let (s, v) = call(
        &h.api,
        "POST /api/tune/adapters/{name}/use",
        &[("name", "none")],
        &[],
        "",
    );
    assert_eq!(s, 200, "{v}");
    assert!(rag::indexed_media(&h.home(), &model).unwrap().is_empty());
    assert_eq!(rag::indexed_media(&h.home(), BASE).unwrap(), base_rows);
    assert_eq!(rag::current_id(&cfg, &h.home()).unwrap(), BASE);
    assert_eq!(rag::Embedder::new(&cfg, &h.home()).unwrap().id, BASE);

    // deleted while in use: search goes back to the model first
    call(
        &h.api,
        "POST /api/tune/adapters/{name}/use",
        &[("name", "similar-1")],
        &[],
        "",
    );
    let (s, _) = call(
        &h.api,
        "DELETE /api/tune/adapters/{name}",
        &[("name", "similar-1")],
        &[],
        "",
    );
    assert_eq!(s, 200);
    assert!(!folder.exists());
    assert_eq!(rag::current_id(&cfg, &h.home()).unwrap(), BASE);
    let (s, _) = call(
        &h.api,
        "POST /api/tune/adapters/{name}/use",
        &[("name", "similar-1")],
        &[],
        "",
    );
    assert_eq!(s, 404);
}

#[test]
fn splits_are_stable_and_roughly_as_meant() {
    let mut n = [0usize; 3];
    for k in 0..2000 {
        match store::split_of(&format!("m{k}:0-9")) {
            "test" => n[0] += 1,
            "val" => n[1] += 1,
            _ => n[2] += 1,
        }
    }
    assert!((340..460).contains(&n[0]), "{n:?}");
    assert!((140..260).contains(&n[1]), "{n:?}");
    assert_eq!(store::split_of("m1:0-9"), store::split_of("m1:0-9"));
}
