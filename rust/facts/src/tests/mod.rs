//! Facts and questions (ADR-118) in a copy of the fixture's catalogue, with stand-in models: a recording read, every
//! question checked by the reader (one it can't find again left out), read again only when its text changed, the
//! owner's edits, additions and removals kept across reads, and every change in the audit trail.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Once};

use fusion_config::{PyError, Result};
use fusion_reads::api::{Api, Reply, Request};
use serde_json::Value;

use crate::make::{Found, Models};

fn os(e: std::io::Error) -> PyError {
    PyError::new("OSError", e.to_string())
}

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

static N: AtomicU32 = AtomicU32::new(0);

/// Stand-ins: the answers in a sentence are its numbers and its capitalised words after the first; the question
/// about one is "What is said about <answer>?"; the reader finds the answer named in the question, except Lahore,
/// which it can never find (so that question is left out).
struct Stand;

impl Models for Stand {
    fn id(&self) -> String {
        "stand-in".into()
    }

    fn answers(&mut self, passage: &str, start: usize, end: usize) -> Result<Vec<String>> {
        Ok(passage[start..end]
            .split_whitespace()
            .skip(1)
            .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
            .filter(|w| {
                w.chars().any(|c| c.is_ascii_digit())
                    || w.chars().next().is_some_and(char::is_uppercase)
            })
            .map(str::to_string)
            .collect())
    }

    fn question(&mut self, _passage: &str, answer: &str, _at: usize) -> Result<String> {
        Ok(format!("What is said about {answer}?"))
    }

    fn read(&mut self, question: &str, passage: &str) -> Result<Option<Found>> {
        let a = question
            .trim_start_matches("What is said about ")
            .trim_end_matches('?');
        if a == "Lahore" {
            return Ok(None);
        }
        Ok(passage.find(a).map(|k| Found {
            start: k,
            end: k + a.len(),
            text: a.to_string(),
            score: 0.875,
        }))
    }
}

/// The many-languages stand-in: the same answers, the question in Urdu's way of asking ("… کے بارے میں کیا کہا
/// گیا؟" for a word in Arabic script), and the language it was told kept in its id's lineage.
struct StandMany(String);

impl Models for StandMany {
    fn id(&self) -> String {
        "stand-in-many".into()
    }

    fn set_language(&mut self, tag: &str) {
        self.0 = tag.to_string();
    }

    fn answers(&mut self, passage: &str, start: usize, end: usize) -> Result<Vec<String>> {
        let sentence = &passage[start..end];
        if sentence
            .chars()
            .any(|c| ('\u{0600}'..='\u{06ff}').contains(&c))
        {
            // the numbers, and the word before "نے" (the doer)
            let words: Vec<&str> = sentence.split_whitespace().collect();
            let mut out: Vec<String> = words
                .iter()
                .filter(|w| w.chars().any(|c| c.is_ascii_digit()))
                .map(|w| (*w).to_string())
                .collect();
            if let Some(k) = words.iter().position(|w| *w == "نے")
                && k > 0
            {
                out.push(words[k - 1].to_string());
            }
            return Ok(out);
        }
        Stand.answers(passage, start, end)
    }

    fn question(&mut self, passage: &str, answer: &str, at: usize) -> Result<String> {
        if self.0.starts_with("ur") && !self.0.contains("Latn") {
            return Ok(format!("{answer} کے بارے میں کیا کہا گیا؟"));
        }
        Stand.question(passage, answer, at)
    }

    fn read(&mut self, question: &str, passage: &str) -> Result<Option<Found>> {
        let a = question.trim_end_matches(" کے بارے میں کیا کہا گیا؟");
        if a != question {
            return Ok(passage.find(a).map(|k| Found {
                start: k,
                end: k + a.len(),
                text: a.to_string(),
                score: 0.75,
            }));
        }
        Stand.read(question, passage)
    }
}

fn stand(_home: &Path, family: crate::make::Family) -> Result<Box<dyn Models>> {
    Ok(match family {
        crate::make::Family::English => Box::new(Stand),
        crate::make::Family::Many => Box::new(StandMany(String::new())),
    })
}

static SET_UP: Once = Once::new();

struct Home {
    _dir: Dir,
    home: PathBuf,
    api: Arc<Api>,
}

fn fixture(name: &str) -> Result<Home> {
    SET_UP.call_once(|| {
        fusion_reads::api::add_handler(crate::api::route);
        crate::make::set_models(stand);
        crate::register();
    });
    let d = std::env::temp_dir().join(format!(
        "fusion-facts-{name}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let home = d.join("home");
    std::fs::create_dir_all(&home).map_err(os)?;
    let dir = Dir(d.clone());
    let fx = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home"));
    std::fs::copy(fx.join("pytts.db"), home.join("pytts.db")).map_err(os)?;
    std::fs::copy(fx.join("config.yml"), home.join("config.yml")).map_err(os)?;
    let mut env = fusion_config::Env::default();
    env.set("HOME", &d.to_string_lossy());
    env.set("PYTTS_HOME", &home.to_string_lossy());
    env.set("PYTTS_CACHE", &d.join("cache").to_string_lossy());
    env.set("PYTTS_PYTHON", "/nonexistent/python");
    Ok(Home {
        _dir: dir,
        home,
        api: Arc::new(Api::new(env, None, None)),
    })
}

fn call(
    api: &Arc<Api>,
    route: &str,
    params: &[(&str, &str)],
    q: &[(&str, &str)],
    body: &str,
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
        body: body.as_bytes().to_vec(),
        ..Request::default()
    };
    let reply = match fusion_reads::api::handle(api, route, &req) {
        Ok(r) => r,
        Err(e) => fusion_reads::api::failure(&e, ""),
    };
    let json = match &reply {
        Reply::Json { body, .. } => pycompat::to_json(body),
        _ => Value::Null,
    };
    (reply.status(), json)
}

/// The fixture's first recording given English translations (its lines are Urdu in Latin letters).
fn translate(h: &Home, text: &[&str]) {
    let st = h.api.store().unwrap();
    st.with(|db| {
        for (k, t) in text.iter().enumerate() {
            db.execute(
                "UPDATE segments SET translation = ? WHERE media_id = 1 AND idx = ?",
                &[
                    pycompat::Py::Str((*t).into()),
                    pycompat::Py::Int((k as i64).into()),
                ],
            )?;
        }
        db.commit()
    })
    .unwrap();
}

const ENGLISH: [&str; 6] = [
    "Tariq will eat dinner early this evening because Rashid is coming over.",
    "That is fine, I will get milk and eggs from the shop.",
    "Tell Sara that the card for the launch party has come.",
    "The card has the address of the house in Lahore written on it.",
    "The party is on the 15th of next month.",
    "We also have to book the tickets for Lahore.",
];

fn texts(v: &Value, k: &str) -> Vec<String> {
    v[k].as_array()
        .unwrap()
        .iter()
        .map(|x| x["text"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_recording_read_checked_edited_and_audited() {
    let h = fixture("read").unwrap();
    let api = &h.api;
    let _ = &h.home;

    // nothing read yet: nothing there, and no tables made by looking
    let (s, v) = call(api, "GET /api/facts", &[], &[], "");
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["counts"]["facts"], 0);
    let (s, v) = call(api, "GET /api/facts/{ref}", &[("ref", "m1")], &[], "");
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["facts"].as_array().unwrap().len(), 0);
    assert!(v["read"].is_null());

    // Urdu in Latin letters: read by the many-languages models (ADR-132)
    let (s, v) = call(
        api,
        "POST /api/facts/{ref}/find",
        &[("ref", "m1")],
        &[],
        "{}",
    );
    assert_eq!(s, 200, "{v}");
    assert!(
        !v["found"]["note"].as_str().unwrap().contains("English"),
        "{v}"
    );
    assert!(
        v["questions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|q| q["model"] == "stand-in-many"),
        "{v}"
    );

    translate(&h, &ENGLISH);
    let (s, v) = call(
        api,
        "POST /api/facts/{ref}/find",
        &[("ref", "m1")],
        &[],
        "{}",
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["recording"], "m1");
    let facts = texts(&v, "facts");
    let questions = texts(&v, "questions");
    assert!(facts.iter().any(|f| f.contains("15th")), "{facts:?}");
    assert!(
        questions.contains(&"What is said about Rashid?".to_string()),
        "{questions:?}"
    );
    // the reader couldn't find Lahore again: no question about it
    assert!(
        !questions.iter().any(|q| q.contains("Lahore")),
        "{questions:?}"
    );
    let q = v["questions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["text"] == "What is said about Rashid?")
        .unwrap()
        .clone();
    // lineage: the passage, the words quoted, the models, the fact it was asked about, where in the recording
    assert_eq!(q["answer"], "Rashid");
    assert_eq!(q["quote"], "Rashid");
    assert!(q["passage"].as_str().unwrap().starts_with("m1:0-"), "{q}");
    assert_eq!(q["model"], "stand-in");
    assert_eq!(q["score"], 0.875);
    assert!(q["fact"].as_i64().is_some(), "{q}");
    assert_eq!(q["version"], 1);

    // read again with nothing changed: nothing done
    let (_, v2) = call(
        api,
        "POST /api/facts/{ref}/find",
        &[("ref", "m1")],
        &[],
        "{}",
    );
    assert_eq!(v2["found"]["same"], true, "{v2}");

    // the owner edits one, adds one, takes one out
    let qid = q["id"].as_i64().unwrap().to_string();
    let (s, e) = call(
        api,
        "PATCH /api/facts/items/{id}",
        &[("id", &qid)],
        &[],
        r#"{"text": "Who is coming over tonight?"}"#,
    );
    assert_eq!(s, 200, "{e}");
    assert_eq!(e["version"], 2);
    assert_eq!(e["state"], "edited");
    let (s, a) = call(
        api,
        "POST /api/facts/{ref}/items",
        &[("ref", "m1")],
        &[],
        r#"{"kind": "question", "text": "What will Tariq buy?", "answer": "milk and eggs"}"#,
    );
    assert_eq!(s, 200, "{a}");
    assert_eq!(a["source"], "owner");
    let gone = v["facts"][0]["id"].as_i64().unwrap().to_string();
    let gone_text = v["facts"][0]["text"].as_str().unwrap().to_string();
    let (s, _) = call(
        api,
        "DELETE /api/facts/items/{id}",
        &[("id", &gone)],
        &[],
        "",
    );
    assert_eq!(s, 200);
    let (s, e) = call(
        api,
        "PATCH /api/facts/items/{id}",
        &[("id", &gone)],
        &[],
        r#"{"text": "x y z"}"#,
    );
    assert_eq!(s, 400, "a removed one is restored before it's changed: {e}");

    // read again by force: the owner's changes stay, what they took out doesn't come back
    let (_, v3) = call(
        api,
        "POST /api/facts/{ref}/find",
        &[("ref", "m1")],
        &[],
        r#"{"force": true}"#,
    );
    let q3 = texts(&v3, "questions");
    assert!(
        q3.contains(&"Who is coming over tonight?".to_string()),
        "{q3:?}"
    );
    assert!(
        !q3.contains(&"What is said about Rashid?".to_string()),
        "{q3:?}"
    );
    assert!(q3.contains(&"What will Tariq buy?".to_string()), "{q3:?}");
    assert!(!texts(&v3, "facts").contains(&gone_text), "{v3}");
    let (_, all) = call(
        api,
        "GET /api/facts/{ref}",
        &[("ref", "m1")],
        &[("removed", "1")],
        "",
    );
    assert!(texts(&all, "facts").contains(&gone_text));

    // put back, and the whole history
    let (s, r) = call(
        api,
        "POST /api/facts/items/{id}/restore",
        &[("id", &gone)],
        &[],
        "",
    );
    assert_eq!(s, 200, "{r}");
    assert_eq!(r["state"], "auto");
    let (_, hist) = call(
        api,
        "GET /api/facts/items/{id}/history",
        &[("id", &gone)],
        &[],
        "",
    );
    let actions: Vec<&str> = hist["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["action"].as_str().unwrap())
        .collect();
    assert_eq!(actions, ["made", "removed", "restored"]);
    let (_, hist) = call(
        api,
        "GET /api/facts/items/{id}/history",
        &[("id", &qid)],
        &[],
        "",
    );
    let h0 = &hist["history"][1];
    assert_eq!(h0["action"], "edited");
    assert_eq!(h0["before"]["text"], "What is said about Rashid?");
    assert_eq!(h0["after"]["text"], "Who is coming over tonight?");
    assert_eq!(h0["by"], "owner");

    let (_, c) = call(api, "GET /api/facts", &[], &[], "");
    assert_eq!(c["counts"]["resources"], 1, "{c}");
    assert!(c["counts"]["changed"].as_i64().unwrap() >= 3, "{c}");

    // unknown things said plainly
    let (s, _) = call(api, "GET /api/facts/{ref}", &[("ref", "m999")], &[], "");
    assert_eq!(s, 404);
    let (s, _) = call(
        api,
        "GET /api/facts/items/{id}/history",
        &[("id", "999")],
        &[],
        "",
    );
    assert_eq!(s, 404);
}

/// Stand-in search by meaning: three other passages, nearest first.
struct Near;

impl crate::rank::Finder for Near {
    fn model(&self) -> String {
        "stand-in-embed".into()
    }

    fn find(&self, _query: &str, _k: usize) -> Result<Vec<crate::rank::Cand>> {
        Ok((0..3)
            .map(|k| crate::rank::Cand {
                r#ref: format!("m2:{k}-{k}"),
                text: format!("another passage {k} about the shop and the bank"),
                resource: None,
                recording: Some(2),
                score: 0.9 - k as f64 / 10.0,
                own: false,
            })
            .collect())
    }
}

#[test]
fn questions_ranked_picked_and_built_into_datasets() {
    let h = fixture("rank").unwrap();
    let api = &h.api;
    translate(&h, &ENGLISH);
    let (s, v) = call(
        api,
        "POST /api/facts/{ref}/find",
        &[("ref", "m1")],
        &[],
        "{}",
    );
    assert_eq!(s, 200, "{v}");
    let qs: Vec<i64> = v["questions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| q["id"].as_i64().unwrap())
        .collect();
    assert!(qs.len() >= 2, "{v}");

    // put up: each question's own passage among the others
    let st = api.store().unwrap();
    let made = crate::rank::make(
        &st,
        &Near,
        &crate::rank::Ask {
            resources: vec![v["resource"].as_str().unwrap()[1..].parse().unwrap()],
            ..Default::default()
        },
        ("owner", "test"),
    )
    .unwrap();
    assert_eq!(made["made"].as_u64().unwrap() as usize, qs.len(), "{made}");
    // put up again: nothing new
    assert!(
        crate::rank::make(
            &st,
            &Near,
            &crate::rank::Ask {
                questions: qs.clone(),
                ..Default::default()
            },
            ("owner", "test")
        )
        .is_err()
    );

    let (s, next) = call(api, "GET /api/facts/ranks", &[], &[("n", "50")], "");
    assert_eq!(s, 200, "{next}");
    assert_eq!(
        next["counts"]["waiting"].as_u64().unwrap() as usize,
        qs.len()
    );
    let ranks = next["ranks"].as_array().unwrap().clone();
    let r0 = &ranks[0];
    let cands = r0["candidates"].as_array().unwrap();
    assert_eq!(cands.len(), 4, "{r0}");
    assert_eq!(cands.iter().filter(|c| c["own"] == true).count(), 1, "{r0}");
    let own = cands.iter().position(|c| c["own"] == true).unwrap();
    let id = r0["id"].as_i64().unwrap().to_string();

    // a pick, a change of mind, taken back, picked again
    let (s, p) = call(
        api,
        "POST /api/facts/ranks/{id}/pick",
        &[("id", &id)],
        &[],
        &format!(r#"{{"pick": {}}}"#, (own + 1) % 4),
    );
    assert_eq!(s, 200, "{p}");
    let (s, p) = call(
        api,
        "POST /api/facts/ranks/{id}/pick",
        &[("id", &id)],
        &[],
        r#"{"pick": 9}"#,
    );
    assert_eq!(s, 400, "{p}");
    call(
        api,
        "POST /api/facts/ranks/{id}/pick",
        &[("id", &id)],
        &[],
        r#"{"pick": null}"#,
    );
    let (_, p) = call(
        api,
        "POST /api/facts/ranks/{id}/pick",
        &[("id", &id)],
        &[],
        &format!(r#"{{"pick": {own}}}"#),
    );
    assert_eq!(p["state"], "answered");
    assert_eq!(p["version"], 4);
    let (_, hist) = call(
        api,
        "GET /api/facts/ranks/{id}/history",
        &[("id", &id)],
        &[],
        "",
    );
    let actions: Vec<&str> = hist["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["action"].as_str().unwrap())
        .collect();
    assert_eq!(actions, ["asked", "picked", "taken back", "picked"]);
    // another: none of them (left out of the dataset)
    let id1 = ranks[1]["id"].as_i64().unwrap().to_string();
    call(
        api,
        "POST /api/facts/ranks/{id}/pick",
        &[("id", &id1)],
        &[],
        r#"{"pick": -1}"#,
    );

    let (s, d) = call(api, "POST /api/facts/ranks/dataset", &[], &[], "{}");
    assert_eq!(s, 200, "{d}");
    assert_eq!(d["dataset"], "reranking");
    assert_eq!(d["added"], 1, "{d}");
    let (_, c) = call(api, "GET /api/facts/ranks", &[], &[], "");
    assert_eq!(c["counts"]["answered"], 1);
    assert_eq!(c["counts"]["none"], 1);

    // Build Q&A over the recording (read already) and a second time: nothing added twice
    let (s, b) = call(
        api,
        "POST /api/facts/dataset",
        &[],
        &[],
        r#"{"resources": ["m1"], "wait": true}"#,
    );
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["dataset"], "grounded-qa");
    assert_eq!(b["added"].as_u64().unwrap() as usize, qs.len(), "{b}");
    let (_, b2) = call(
        api,
        "POST /api/facts/dataset",
        &[],
        &[],
        r#"{"resources": ["m1"], "wait": true}"#,
    );
    assert_eq!(b2["added"], 0, "{b2}");
    // a question changed: its old row leaves the draft, the new one comes in
    let q = qs[0].to_string();
    call(
        api,
        "PATCH /api/facts/items/{id}",
        &[("id", &q)],
        &[],
        r#"{"text": "Who comes over this evening?"}"#,
    );
    let (_, b3) = call(
        api,
        "POST /api/facts/dataset",
        &[],
        &[],
        r#"{"resources": ["m1"], "wait": true}"#,
    );
    assert_eq!(
        (b3["added"].as_u64(), b3["dropped"].as_u64()),
        (Some(1), Some(1)),
        "{b3}"
    );
    let (s, e) = call(
        api,
        "POST /api/facts/dataset",
        &[],
        &[],
        r#"{"resources": []}"#,
    );
    assert_eq!(s, 400, "{e}");
}

#[test]
fn a_rows_answer_start_is_in_characters() {
    let h = fixture("qa").unwrap();
    let api = &h.api;
    translate(
        &h,
        &["Café owners said the party is on the 15th of next month."],
    );
    let (_, v) = call(
        api,
        "POST /api/facts/{ref}/find",
        &[("ref", "m1")],
        &[],
        "{}",
    );
    assert!(!v["questions"].as_array().unwrap().is_empty(), "{v}");
    let st = api.store().unwrap();
    let t = crate::make::target(&st, "m1").unwrap();
    crate::qa::to_dataset(&st, std::slice::from_ref(&t)).unwrap();
    let ds = fusion_datasets::store::find(&st, "grounded-qa")
        .unwrap()
        .unwrap();
    let v1 = fusion_datasets::store::version(&st, ds.id, 1)
        .unwrap()
        .unwrap();
    let rows = fusion_datasets::store::members(&st, v1.id, None, None, 0, 100).unwrap();
    for r in rows {
        let d = &r["data"];
        let ctx = d["context"].as_str().unwrap();
        let a = d["answer"].as_str().unwrap();
        let k = d["answer_start"].as_i64().unwrap() as usize;
        let got: String = ctx.chars().skip(k).take(a.chars().count()).collect();
        assert_eq!(got, a, "{d}");
    }
}

/// The fixture's first recording's lines all written in Urdu script, with no translation.
fn in_urdu(h: &Home, lines: &[&str]) {
    let st = h.api.store().unwrap();
    st.with(|db| {
        db.execute(
            "UPDATE segments SET text = ?, translation = NULL WHERE media_id = 1",
            &[pycompat::Py::Str("جی ہاں۔".into())],
        )?;
        for (k, t) in lines.iter().enumerate() {
            db.execute(
                "UPDATE segments SET text = ? WHERE media_id = 1 AND idx = ?",
                &[
                    pycompat::Py::Str((*t).into()),
                    pycompat::Py::Int((k as i64).into()),
                ],
            )?;
        }
        db.commit()
    })
    .unwrap();
}

#[test]
fn urdu_is_read_in_urdu() {
    let h = fixture("urdu").unwrap();
    let api = &h.api;
    in_urdu(
        &h,
        &[
            "علی نے بینک کو 400 روپے دیے۔",
            "لاہور میں آج صبح بہت بارش ہوئی۔",
            "سارہ نے شادی کا کارڈ بھیجا ہے۔",
        ],
    );
    let (s, v) = call(
        api,
        "POST /api/facts/{ref}/find",
        &[("ref", "m1")],
        &[],
        "{}",
    );
    assert_eq!(s, 200, "{v}");
    let questions = texts(&v, "questions");
    assert!(
        questions.contains(&"علی کے بارے میں کیا کہا گیا؟".to_string()),
        "{questions:?}"
    );
    assert!(
        questions.contains(&"سارہ کے بارے میں کیا کہا گیا؟".to_string()),
        "{questions:?}"
    );
    let facts = texts(&v, "facts");
    assert!(
        facts.contains(&"علی نے بینک کو 400 روپے دیے۔".to_string()),
        "{facts:?}"
    );
    let q = v["questions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["answer"] == "علی")
        .unwrap()
        .clone();
    assert_eq!(q["model"], "stand-in-many");
    // the Q&A row says where its answer starts in characters, in the Urdu passage
    let st = api.store().unwrap();
    let t = crate::make::target(&st, "m1").unwrap();
    crate::qa::to_dataset(&st, std::slice::from_ref(&t)).unwrap();
    let ds = fusion_datasets::store::find(&st, "grounded-qa")
        .unwrap()
        .unwrap();
    let v1 = fusion_datasets::store::version(&st, ds.id, 1)
        .unwrap()
        .unwrap();
    let rows = fusion_datasets::store::members(&st, v1.id, None, None, 0, 100).unwrap();
    assert!(!rows.is_empty());
    for r in rows {
        let d = &r["data"];
        let ctx = d["context"].as_str().unwrap();
        let a = d["answer"].as_str().unwrap();
        let k = d["answer_start"].as_i64().unwrap() as usize;
        let got: String = ctx.chars().skip(k).take(a.chars().count()).collect();
        assert_eq!(got, a, "{d}");
    }
    // read again with nothing changed: not read again
    let (_, v) = call(
        api,
        "POST /api/facts/{ref}/find",
        &[("ref", "m1")],
        &[],
        "{}",
    );
    assert_eq!(v["found"]["same"], true, "{v}");
}
