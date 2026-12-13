//! Datasets made about topics (ADR-092) end to end in a copy of the fixture's catalogue, with invented models: the
//! topics weighed for the word cloud, a run's passages put in a dataset of their own, one left out, samples
//! generated grounded (in what's left) and about a general topic, the datasets on each topic's page; and the prompt's
//! filling and the replies' parsing on their own.

use fusion_config::{Result, Settings};
use pycompat::Py;
use serde_json::{Value, json};

use super::prefer::{SERIAL, resources};
use super::{call, fixture};
use crate::prefer::{self, Chat};
use crate::topicdata;

struct Fake {
    endpoint: String,
}

impl Chat for Fake {
    fn name(&self) -> String {
        format!("{}/fake", self.endpoint)
    }

    fn endpoint(&self) -> String {
        self.endpoint.clone()
    }

    fn chat(&mut self, messages: &[(&str, String)], _: Option<f64>, what: &str) -> Result<String> {
        assert_eq!(what, "topics", "calls are counted as topics in AI spend");
        let prompt = messages.last().map(|m| m.1.clone()).unwrap_or_default();
        let n: usize = prompt
            .strip_prefix("Write ")
            .and_then(|r| r.split(' ').next())
            .and_then(|x| x.parse().ok())
            .unwrap_or(1);
        let grounded = prompt.contains("[1] ");
        // a later call is told what's written already: it writes different ones
        let offset = prompt
            .lines()
            .filter(|l| l.starts_with("- Question"))
            .count();
        assert!(
            !prompt.contains("LEFT-OUT-MARK"),
            "a passage left out never reaches a model"
        );
        let pairs: Vec<Value> = (0..n)
            .map(|k| {
                let k = k + offset;
                json!({"question": format!("Question {k} from {}?", self.endpoint),
                       "answer": format!("Answer {k}{}", if grounded { " [1]" } else { " (general)" })})
            })
            .collect();
        Ok(format!(
            "Here you go:\n```json\n{}\n```",
            Value::Array(pairs)
        ))
    }
}

fn fake_maker(_: &Settings, _: &std::path::Path, endpoint: &str) -> Result<Box<dyn Chat>> {
    if endpoint == "broken" {
        return Err(crate::store::value_error("no such endpoint"));
    }
    Ok(Box::new(Fake {
        endpoint: endpoint.to_string(),
    }))
}

fn rows(h: &super::Home, slug: &str) -> Vec<(String, String, String, Value)> {
    let st = h.api.store().unwrap();
    fusion_reads::db::rows(
        &st,
        "SELECT r.kind, r.input, m.state, r.data FROM dataset_members m JOIN dataset_rows r ON r.id = m.row_id \
         JOIN dataset_versions v ON v.id = m.version_id JOIN datasets d ON d.id = v.dataset_id WHERE d.slug = ? \
         ORDER BY m.seq",
        &[Py::Str(slug.into())],
    )
    .unwrap()
    .into_iter()
    .map(|r| {
        let s = |i: usize| match &r[i] {
            Py::Str(x) => x.clone(),
            _ => String::new(),
        };
        (s(0), s(1), s(2), serde_json::from_str(&s(3)).unwrap_or(Value::Null))
    })
    .collect()
}

#[test]
fn topics_runs_and_generated_datasets() {
    let _one = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let h = fixture("topicdata").unwrap();
    resources(&h);
    prefer::set_maker(Some(fake_maker));

    // the cloud: every topic weighed, the heaviest first, people left out; nothing made yet
    let (code, v) = call(&h.api, "GET /api/topic-data/topics", &[], &[], "");
    assert_eq!(code, 200, "{v}");
    let ts = v["topics"].as_array().unwrap().clone();
    let refs: Vec<&str> = ts.iter().filter_map(|t| t["ref"].as_str()).collect();
    assert!(refs.contains(&"e6") && !refs.contains(&"e1"), "{refs:?}");
    let weights: Vec<i64> = ts.iter().map(|t| t["weight"].as_i64().unwrap()).collect();
    assert!(weights.windows(2).all(|w| w[0] >= w[1]), "{weights:?}");
    assert!(weights[0] > 0, "{weights:?}");
    let e6 = ts.iter().find(|t| t["ref"] == "e6").unwrap();
    assert_eq!(e6["kind"], "thing");
    assert_eq!(e6["runs"], 0);
    assert!(
        !e6["name"].as_str().unwrap().contains('('),
        "the name alone: {e6}"
    );

    // a run: the topics' passages, masked, in a dataset of their own, all kept
    let (code, v) = call(
        &h.api,
        "POST /api/topic-data/runs",
        &[],
        &[],
        &json!({"topics": ["e6", "e7", "e6"], "passages": 3}).to_string(),
    );
    assert_eq!(code, 200, "{v}");
    let run = v["run"]["id"].as_i64().unwrap();
    let rs = run.to_string();
    assert_eq!(v["run"]["state"], "review");
    assert_eq!(
        v["run"]["topics"].as_array().unwrap().len(),
        2,
        "picked once each"
    );
    let sources = format!("topic-sources-{run}");
    assert_eq!(v["run"]["sources"]["slug"], sources.as_str());
    let src = rows(&h, &sources);
    assert!(!src.is_empty());
    assert!(
        src.iter().all(|r| r.0 == "passage" && r.2 == "kept"),
        "{src:?}"
    );
    assert!(src.iter().any(|r| r.3["topic"] == "e6"));
    // a passage is the lines the evidence points at (idx), never the thing's bare name (its a and b are character
    // offsets inside the line, once taken for lines)
    assert!(
        src.iter().all(|r| r.1.split_whitespace().count() >= 4),
        "{src:?}"
    );
    let e6p: Vec<_> = src.iter().filter(|r| r.3["topic"] == "e6").collect();
    assert!(
        e6p.iter().all(|r| r.1.to_lowercase().contains("party")),
        "{e6p:?}"
    );
    assert_eq!(
        e6p[0].3["ref"], "m1:1-3",
        "the line the first evidence names, with one either side"
    );
    let st = h.api.store().unwrap();
    let at = fusion_reads::db::rows(
        &st,
        "SELECT p.media_id, p.idx0, p.idx1, p.t0 FROM dataset_provenance p JOIN dataset_rows r ON r.id = p.row_id \
         WHERE r.input = ?",
        &[Py::Str(e6p[0].1.clone())],
    )
    .unwrap();
    assert!(
        matches!(
            at[0].as_slice(),
            [Py::Int(_), Py::Int(_), Py::Int(_), Py::Float(_)]
        ),
        "where it is in the recording: {at:?}"
    );

    // a passage made before the fix (only the name): found again, it's dropped and nothing new is added
    {
        use fusion_datasets::rows::{At, Example, Row, Trace};
        use fusion_datasets::store as ds;
        let mut row = Row::new("passage", "Party".into(), String::new());
        row.data =
            json!({"topic": "e6", "topic_name": "Party", "ref": "m1:28-36", "resource": null});
        let e = Example::new(row, At::default(), Trace::default(), Some(sources.clone()));
        let origin = ds::Origin {
            resource_id: 0,
            media_id: None,
            run: None,
            flow: None,
        };
        ds::stage(&st, &sources, &[e], &origin, ds::KEPT).unwrap();
        fusion_reads::db::commit(&st).unwrap();
    }
    let (code, v) = call(
        &h.api,
        "POST /api/topic-data/runs/{id}/sources",
        &[("id", &rs)],
        &[],
        &json!({"passages": 3}).to_string(),
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(
        (v["added"].as_i64(), v["dropped"].as_i64()),
        (Some(0), Some(1)),
        "{v}"
    );
    let again = rows(&h, &sources);
    assert!(
        again.iter().any(|r| r.1 == "Party" && r.2 == "dropped"),
        "{again:?}"
    );
    assert_eq!(
        again.iter().filter(|r| r.2 == "kept").count(),
        src.len(),
        "{again:?}"
    );

    // looked over: the grounding by topic, numbered from 1
    let (code, v) = call(
        &h.api,
        "GET /api/topic-data/runs/{id}",
        &[("id", &rs)],
        &[],
        "",
    );
    assert_eq!(code, 200, "{v}");
    let g = &v["run"]["grounding"]["e6"];
    assert_eq!(g[0]["n"], 1, "{v}");
    assert!(g[0]["row"].is_string());

    // one passage left out (as the review page does): it's dropped, and no model sees it
    let st = h.api.store().unwrap();
    fusion_reads::db::exec(
        &st,
        "UPDATE dataset_rows SET input = input || ' LEFT-OUT-MARK' WHERE digest = ?",
        &[Py::Str(g[0]["row"].as_str().unwrap().into())],
    )
    .unwrap();
    fusion_reads::db::exec(
        &st,
        "UPDATE dataset_members SET state = 'dropped' WHERE row_id = (SELECT id FROM dataset_rows WHERE digest = ?)",
        &[Py::Str(g[0]["row"].as_str().unwrap().into())],
    )
    .unwrap();
    fusion_reads::db::commit(&st).unwrap();
    let left = topicdata::grounding(&st, run).unwrap();
    assert_eq!(
        left.get("e6").map_or(0, Vec::len),
        g.as_array().unwrap().len() - 1
    );

    // generate, grounded: 3 samples about each topic from each model (in calls of at most 5), "broken" reported
    let (code, v) = call(
        &h.api,
        "POST /api/topic-data/runs/{id}/generate",
        &[("id", &rs)],
        &[],
        &json!({"models": ["main", "local2", "broken"], "samples": 7, "grounded": true, "wait": true,
                "prompt": "Write {n} pairs about {topic}."})
        .to_string(),
    );
    assert_eq!(code, 200, "{v}");
    let made = v["run"]["made"].as_i64().unwrap();
    let topics_with = left.values().filter(|p| !p.is_empty()).count() as i64;
    assert_eq!(made, 2 * 7 * topics_with, "{v}");
    assert_eq!(v["run"]["state"], "made");
    assert!(
        v["run"]["error"].as_str().unwrap().contains("broken"),
        "{v}"
    );
    let data = format!("topic-data-{run}");
    let out = rows(&h, &data);
    assert_eq!(out.len() as i64, made);
    assert!(out.iter().all(|r| r.0 == "chat_sft" && r.2 == "review"));
    let one = &out[0].3;
    assert_eq!(one["grounded"], true);
    assert_eq!(one["run"], run);
    assert_eq!(one["cites"][0]["n"], 1, "{one}");
    assert!(one["topics"][0].is_string());

    // each chosen topic's page shows the dataset
    for t in ["e6", "e7"] {
        let (code, v) = call(&h.api, "GET /api/topic-data/topic", &[], &[("ref", t)], "");
        assert_eq!(code, 200, "{v}");
        assert_eq!(v["runs"][0]["dataset"]["slug"], data.as_str(), "{v}");
        assert_eq!(v["runs"][0]["settings"]["samples"], 7);
    }
    let (_, v) = call(&h.api, "GET /api/topic-data/topics", &[], &[("q", "")], "");
    let e6 = v["topics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["ref"] == "e6")
        .unwrap()
        .clone();
    assert_eq!(e6["runs"], 1);

    // a topic nothing in the library is about: grounded can't, general can
    let (_, v) = call(
        &h.api,
        "POST /api/topic-data/runs",
        &[],
        &[],
        &json!({"topics": ["w:zzzqqq"]}).to_string(),
    );
    let run2 = v["run"]["id"].as_i64().unwrap().to_string();
    let (code, v) = call(
        &h.api,
        "POST /api/topic-data/runs/{id}/generate",
        &[("id", &run2)],
        &[],
        &json!({"models": ["main"], "samples": 2, "grounded": true, "wait": true}).to_string(),
    );
    assert_eq!(code, 400, "{v}");
    let (code, v) = call(
        &h.api,
        "POST /api/topic-data/runs/{id}/generate",
        &[("id", &run2)],
        &[],
        &json!({"models": ["main"], "samples": 2, "grounded": false, "wait": true}).to_string(),
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["run"]["made"], 2);
    let general = rows(&h, &format!("topic-data-{run2}"));
    assert!(
        general
            .iter()
            .all(|r| r.3["grounded"] == false && r.3["cites"] == json!([]))
    );

    // the runs, newest first; a run that isn't there
    let (_, v) = call(&h.api, "GET /api/topic-data/runs", &[], &[], "");
    assert_eq!(v["runs"][0]["id"].to_string(), run2);
    let (code, _) = call(
        &h.api,
        "GET /api/topic-data/runs/{id}",
        &[("id", "999")],
        &[],
        "",
    );
    assert_eq!(code, 404);
    let (code, _) = call(
        &h.api,
        "POST /api/topic-data/runs",
        &[],
        &[],
        &json!({"topics": []}).to_string(),
    );
    assert_eq!(code, 400);

    prefer::set_maker(None);
}

#[test]
fn the_prompt_is_filled_and_replies_parsed() {
    // grounded: the passages go where {grounding} is; a prompt without it gets them at its end
    let p = topicdata::fill("", 3, "Tea", true, "[1] chai");
    assert!(p.starts_with("Write 3 question-and-answer pairs"));
    assert!(
        p.contains("[1] chai") && p.to_lowercase().contains("cite"),
        "{p}"
    );
    let p = topicdata::fill("About {topic}, {n} please.", 2, "Tea", true, "[1] chai");
    assert!(
        p.starts_with("About Tea, 2 please.") && p.ends_with("[1] chai"),
        "{p}"
    );
    let p = topicdata::fill("{passages} only, {n}", 2, "Tea", true, "[1] chai");
    assert_eq!(p.matches("[1] chai").count(), 1, "{p}");
    // general: no passages, what's generally known
    let p = topicdata::fill("", 1, "Tea", false, "[1] chai");
    assert!(!p.contains("chai") && p.contains("generally known"), "{p}");

    // replies: a bare list, a fenced block, an object holding the list, other key names; junk left out
    assert_eq!(
        topicdata::parse_pairs(r#"[{"question": "Q?", "answer": "A."}]"#),
        vec![("Q?".to_string(), "A.".to_string())]
    );
    assert_eq!(
        topicdata::parse_pairs(
            "Sure!\n```json\n[{\"prompt\": \"Q\", \"response\": \"A\"}, {\"x\": 1}]\n```"
        )
        .len(),
        1
    );
    assert_eq!(
        topicdata::parse_pairs(r#"{"pairs": [{"instruction": "Q", "output": "A"}]}"#).len(),
        1
    );
    assert!(topicdata::parse_pairs("no json here").is_empty());
}
