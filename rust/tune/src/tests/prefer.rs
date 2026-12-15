//! "Better answer?" end to end in a copy of the fixture's catalogue, with two invented models standing in for
//! Settings › AI and an Ask endpoint: topics from the fixture's graph, prompts grounded in its lines, answers from
//! both, a pick (SFT and DPO rows at once), an edited pick, feedback that sends an answer back to be written again,
//! the rewrite judged against the best, an undo, a skip, and the preference lines the trainers read.

use std::sync::Mutex;

use fusion_config::{Result, Settings};
use pycompat::Py;
use serde_json::{Value, json};

use super::{call, fixture};
use crate::prefer::{self, Chat};

/// The tests that swap the models in run one at a time.
pub(crate) static SERIAL: Mutex<()> = Mutex::new(());

struct Fake {
    endpoint: String,
}

impl Chat for Fake {
    fn name(&self) -> String {
        format!("{}/fake-{}", self.endpoint, self.endpoint)
    }

    fn endpoint(&self) -> String {
        self.endpoint.clone()
    }

    fn chat(
        &mut self,
        messages: &[(&str, String)],
        temperature: Option<f64>,
        what: &str,
    ) -> Result<String> {
        let last = messages.last().map(|m| m.1.clone()).unwrap_or_default();
        assert!(
            messages.iter().any(|m| m.1.contains("[1] ")),
            "every call is grounded in numbered passages"
        );
        Ok(match what {
            "better answer: prompts" => json!([
                {"prompt": format!("Where is the launch, says {}?", self.endpoint), "cites": [1]},
                {"prompt": "Who is bringing the milk and eggs?", "cites": [1, 2]},
                "Not a question but long enough?",
            ])
            .to_string(),
            "better answer: rewrite" => {
                assert!(
                    last.contains("too short"),
                    "the owner's feedback reaches the model"
                );
                format!("A better answer from {} [1].", self.endpoint)
            }
            _ => format!(
                "Answer by {}{} [1].",
                self.endpoint,
                if temperature.is_some() {
                    " (again)"
                } else {
                    ""
                }
            ),
        })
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

/// The fixture's recordings as resources (rows need the resource they came from).
pub(crate) fn resources(h: &super::Home) {
    let st = h.api.store().unwrap();
    fusion_resources::schema::ensure(&st).unwrap();
    for m in 1..=5 {
        fusion_reads::db::exec(
            &st,
            "INSERT INTO resources(uid, kind, name, media_id, first_seen, updated) VALUES (?, 'audio', ?, ?, 0, 0)",
            &[
                Py::Str(format!("{m:016x}")),
                Py::Str(format!("rec{m}.m4a")),
                Py::Int(m.into()),
            ],
        )
        .unwrap();
    }
    fusion_reads::db::commit(&st).unwrap();
}

fn rows(h: &super::Home, slug: &str) -> Vec<(String, String, String, Value)> {
    let st = h.api.store().unwrap();
    fusion_reads::db::rows(
        &st,
        "SELECT r.kind, r.output, m.state, r.data FROM dataset_members m JOIN dataset_rows r ON r.id = m.row_id \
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

fn kept(h: &super::Home, slug: &str) -> Vec<(String, String, Value)> {
    rows(h, slug)
        .into_iter()
        .filter(|r| r.2 == "kept")
        .map(|r| (r.0, r.1, r.3))
        .collect()
}

#[test]
fn prompts_answers_picks_make_sft_and_dpo_rows() {
    let _one = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let h = fixture("prefer").unwrap();
    resources(&h);
    prefer::set_maker(Some(fake_maker));

    // the status before anything: nothing made, the GET makes no tables
    let (code, v) = call(&h.api, "GET /api/prefer", &[], &[], "");
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["counts"]["prompts"], 0);
    assert_eq!(v["datasets"]["sft"], "prefer-sft");

    // topics: the graph's things that aren't people or dates, and its groups; filtered by words
    let (code, v) = call(&h.api, "GET /api/prefer/topics", &[], &[], "");
    assert_eq!(code, 200, "{v}");
    let refs: Vec<&str> = v["topics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["ref"].as_str())
        .collect();
    assert!(refs.contains(&"e6") && refs.contains(&"e7"), "{refs:?}");
    assert!(!refs.contains(&"e1"), "people aren't topics: {refs:?}");
    assert!(refs.iter().any(|r| r.starts_with('g')), "{refs:?}");
    let (_, v) = call(
        &h.api,
        "GET /api/prefer/topics",
        &[],
        &[("q", "lahore")],
        "",
    );
    assert!(v["topics"].as_array().unwrap().iter().all(|t| {
        t["topic"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("lahore")
    }));

    // prompts about "Party" from two models, grounded in its evidence; answers from both
    let (code, v) = call(
        &h.api,
        "POST /api/prefer/generate",
        &[],
        &[],
        &json!({"topic": "e6", "writers": ["main", "local2", "broken"], "answerers": ["main", "local2"], "n": 2,
                "passages": 3, "wait": true})
        .to_string(),
    );
    assert_eq!(code, 200, "{v}");
    let done = &v["done"];
    assert_eq!(done["prompts"]["passages"], 3, "{done}");
    // the shared question is kept once; "broken" is reported, not fatal
    assert_eq!(
        done["prompts"]["prompts"].as_array().unwrap().len(),
        3,
        "{done}"
    );
    assert!(
        done["prompts"]["models"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["model"] == "broken" && m["error"].is_string())
    );
    assert_eq!(
        done["answers"]["answers"].as_array().unwrap().len(),
        6,
        "{done}"
    );

    // a topic nothing mentions
    let (code, v) = call(
        &h.api,
        "POST /api/prefer/generate",
        &[],
        &[],
        &json!({"topic": "w:zzzqqq", "wait": true, "writers": ["main"], "answerers": ["main"]})
            .to_string(),
    );
    assert_eq!(code, 400, "{v}");

    // waiting: three prompts, two answers each, passages with the evidence's lines
    let (code, v) = call(&h.api, "GET /api/prefer/next", &[], &[], "");
    assert_eq!(code, 200, "{v}");
    let ps = v["prompts"].as_array().unwrap().clone();
    assert_eq!(ps.len(), 3, "{v}");
    let p0 = &ps[0];
    assert_eq!(p0["answers"].as_array().unwrap().len(), 2);
    assert!(
        p0["passages"][0]["ref"].as_str().unwrap().starts_with('m'),
        "{p0}"
    );
    assert!(p0["passages"][0]["resource"].is_i64(), "{p0}");

    // pick 1: two answers, the best picked (the other is the worst)
    let pid = p0["id"].as_i64().unwrap();
    let a: Vec<i64> = p0["answers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_i64().unwrap())
        .collect();
    let (code, v) = call(
        &h.api,
        "POST /api/prefer/prompts/{id}/pick",
        &[("id", &pid.to_string())],
        &[],
        &json!({"chosen": a[0], "via": "page"}).to_string(),
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["rejected"], a[1]);
    assert_eq!(v["rows"]["sft"]["added"], 1);
    assert_eq!(v["rows"]["dpo"]["added"], 1);
    let sft = kept(&h, "prefer-sft");
    assert_eq!(sft.len(), 1);
    assert_eq!(sft[0].0, "chat_sft");
    let dpo = kept(&h, "prefer-dpo");
    assert_eq!(dpo.len(), 1);
    assert_eq!(dpo[0].0, "chat_dpo");
    assert_ne!(
        dpo[0].2["rejected"],
        Value::String(dpo[0].1.clone()),
        "rejected differs from chosen"
    );
    // the prompt has nothing more to pick
    let (_, v) = call(&h.api, "GET /api/prefer/next", &[], &[], "");
    assert_eq!(v["prompts"].as_array().unwrap().len(), 2);

    // pick 2: the best edited inline; feedback on the worst sends it back (rewrite done by hand here)
    let p1 = &ps[1];
    let pid1 = p1["id"].as_i64().unwrap();
    let b: Vec<i64> = p1["answers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_i64().unwrap())
        .collect();
    let (code, v) = call(
        &h.api,
        "POST /api/prefer/prompts/{id}/pick",
        &[("id", &pid1.to_string())],
        &[],
        &json!({"chosen": b[0], "rejected": b[1], "edited": "The owner's own answer [1].",
                "feedback": "too short", "rewrite": false})
        .to_string(),
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["edited"], true);
    assert_eq!(v["rewrite"], b[1]);
    assert!(v.get("job").is_none());
    let edited_id = v["chosen"].as_i64().unwrap();
    assert_ne!(edited_id, b[0]);
    // SFT: the edit; DPO: the edit against the worst and against its original
    let sft = kept(&h, "prefer-sft");
    assert!(
        sft.iter()
            .any(|r| r.1 == "The owner's own answer [1]." && r.2["chosen_how"] == "edited")
    );
    let dpo = kept(&h, "prefer-dpo");
    assert_eq!(dpo.len(), 3, "{dpo:?}");
    assert!(dpo.iter().any(|r| r.2["feedback"] == "too short"));

    // the worst written again with the feedback: it comes up against the best
    let pick2 = v["pick"].as_i64().unwrap();
    let (code, v) = call(
        &h.api,
        "POST /api/prefer/answers/{id}/rewrite",
        &[("id", &b[1].to_string())],
        &[],
        &json!({"feedback": "too short"}).to_string(),
    );
    assert_eq!(code, 200, "{v}");
    let fresh = v["answer"].as_i64().unwrap();
    let (_, v) = call(&h.api, "GET /api/prefer/next", &[], &[], "");
    let again = v["prompts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == pid1)
        .cloned()
        .unwrap();
    let shown: Vec<i64> = again["answers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_i64().unwrap())
        .collect();
    assert!(
        shown.contains(&edited_id) && shown.contains(&fresh) && shown.len() == 2,
        "{again}"
    );

    // the rewrite wins: the prompt's SFT row is replaced
    let (code, v) = call(
        &h.api,
        "POST /api/prefer/prompts/{id}/pick",
        &[("id", &pid1.to_string())],
        &[],
        &json!({"chosen": fresh}).to_string(),
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["rows"]["sft"]["replaced"], 1, "{v}");
    let pick3 = v["pick"].as_i64().unwrap();
    let sft = kept(&h, "prefer-sft");
    assert_eq!(sft.len(), 2, "{sft:?}");
    assert!(sft.iter().any(|r| r.1.starts_with("A better answer from")));
    assert!(!sft.iter().any(|r| r.1 == "The owner's own answer [1]."));

    // undo that: the edit's SFT row counts again, the rewrite's goes
    let (code, v) = call(
        &h.api,
        "POST /api/prefer/picks/{id}/undo",
        &[("id", &pick3.to_string())],
        &[],
        "",
    );
    assert_eq!(code, 200, "{v}");
    let sft = kept(&h, "prefer-sft");
    assert!(
        sft.iter().any(|r| r.1 == "The owner's own answer [1]."),
        "{sft:?}"
    );
    assert!(
        !sft.iter().any(|r| r.1.starts_with("A better answer from")),
        "{sft:?}"
    );
    // undo the edited pick: its edit is forgotten, its rows dropped
    let (code, v) = call(
        &h.api,
        "POST /api/prefer/picks/{id}/undo",
        &[("id", &pick2.to_string())],
        &[],
        "",
    );
    assert_eq!(code, 200, "{v}");
    let (_, v) = call(
        &h.api,
        "GET /api/prefer/prompts/{id}",
        &[("id", &pid1.to_string())],
        &[],
        "",
    );
    assert!(
        !v["answers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["how"] == "edited"),
        "{v}"
    );
    assert_eq!(kept(&h, "prefer-dpo").len(), 1);

    // a wrong pick is refused
    let (code, _) = call(
        &h.api,
        "POST /api/prefer/prompts/{id}/pick",
        &[("id", &pid.to_string())],
        &[],
        &json!({"chosen": a[0]}).to_string(),
    );
    assert_eq!(code, 400, "nothing to pick between any more");

    // skip one
    let p2 = ps[2]["id"].as_i64().unwrap();
    let (code, _) = call(
        &h.api,
        "POST /api/prefer/prompts/{id}/skip",
        &[("id", &p2.to_string())],
        &[],
        "{}",
    );
    assert_eq!(code, 200);
    let (_, v) = call(&h.api, "GET /api/prefer/next", &[], &[], "");
    assert!(
        !v["prompts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == p2)
    );
    assert_eq!(v["counts"]["skipped"], 1);

    // one model only: it answers twice (the second differently)
    let (code, v) = call(
        &h.api,
        "POST /api/prefer/generate",
        &[],
        &[],
        &json!({"topic": "g2", "writers": ["main"], "answerers": ["main"], "n": 1, "wait": true})
            .to_string(),
    );
    assert_eq!(code, 200, "{v}");
    let new_prompt = v["done"]["prompts"]["prompts"][0].as_i64().unwrap();
    let (_, v) = call(
        &h.api,
        "GET /api/prefer/prompts/{id}",
        &[("id", &new_prompt.to_string())],
        &[],
        "",
    );
    let texts: Vec<&str> = v["answers"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a["text"].as_str())
        .collect();
    assert_eq!(texts.len(), 2, "{v}");
    assert!(texts.iter().any(|t| t.contains("(again)")));

    prefer::set_maker(None);
}

#[test]
fn prompts_are_read_from_what_models_write() {
    let p = prefer::parse_prompts(
        "```json\n[{\"question\": \"What did Sara say about the card?\", \"cites\": [2]}]\n```",
    );
    assert_eq!(
        p,
        vec![("What did Sara say about the card?".to_string(), vec![2])]
    );
    let p = prefer::parse_prompts(
        "Here you go:\n1. Who is coming tonight?\n2) Where is the launch?\nThanks",
    );
    assert_eq!(p.len(), 2);
    assert!(prefer::parse_prompts("nothing useful").is_empty());
    let q = crate::prefer::passages::fts_query("Lahore (Location): a city").unwrap();
    assert_eq!(q, "\"lahore\"");
    assert_eq!(
        crate::prefer::passages::fts_query("Party card in Lahore").unwrap(),
        "\"party\" OR \"card\" OR \"lahore\""
    );
}

#[test]
fn preference_lines_for_trainers() {
    let row = json!({"input": "Q?", "output": "good", "data": {"rejected": "bad"}});
    let (trl, oai) = prefer::dpo_lines(&row, "Be brief.").unwrap();
    assert_eq!(
        trl,
        json!({"prompt": "Q?", "chosen": "good", "rejected": "bad"})
    );
    assert_eq!(oai["input"]["messages"][0]["role"], "system");
    assert_eq!(oai["preferred_output"][0]["content"], "good");
    assert_eq!(oai["non_preferred_output"][0]["content"], "bad");
    assert!(prefer::dpo_lines(&json!({"input": "Q?", "output": "x", "data": {}}), "").is_none());
}

/// A stand-in OpenAI-compatible server on 127.0.0.1: every chat gets `reply` (JSON, not streamed); what it was
/// sent is kept.
fn server(reply: &'static str) -> (String, std::sync::Arc<Mutex<Vec<String>>>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}/v1", l.local_addr().unwrap().port());
    let got = std::sync::Arc::new(Mutex::new(Vec::new()));
    let g = got.clone();
    std::thread::spawn(move || {
        for conn in l.incoming() {
            let Ok(mut s) = conn else { continue };
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; len];
            let _ = r.read_exact(&mut body);
            g.lock()
                .unwrap()
                .push(String::from_utf8_lossy(&body).to_string());
            let out = json!({"choices": [{"message": {"role": "assistant", "content": reply}}],
                             "usage": {"prompt_tokens": 10, "completion_tokens": 5}})
            .to_string();
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
                out.len()
            );
        }
    });
    (url, got)
}

#[test]
fn a_real_client_reaches_an_ask_endpoint() {
    let _one = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    prefer::set_maker(None);
    let h = fixture("prefer-client").unwrap();
    resources(&h);
    let (url, got) = server("Answer from the local server [1].");
    std::fs::write(
        h.home().join("ask.json"),
        json!({"models": {"endpoints": [{"id": "lan", "label": "LAN box", "provider": "custom", "base_url": url,
                                          "model": "tiny-1"}]}})
        .to_string(),
    )
    .unwrap();
    let (_, v) = call(&h.api, "GET /api/prefer", &[], &[], "");
    let lan = v["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "lan")
        .cloned()
        .unwrap();
    assert_eq!(lan["local"], true, "{lan}");
    assert_eq!(lan["problem"], "", "{lan}");
    let st = h.api.store().unwrap();
    let cfg = h.api.cfg().unwrap();
    crate::schema::ensure(&st).unwrap();
    fusion_reads::db::exec(
        &st,
        "INSERT INTO prefer_prompts(topic_ref, topic, prompt, passages, model, created) VALUES ('w:x', 'x', 'Q?', \
         '[{\"n\": 1, \"ref\": \"m1:0-1\", \"resource\": 1, \"text\": \"Tariq sahab aaj shaam\"}]', 'test', 0)",
        &[],
    )
    .unwrap();
    fusion_reads::db::commit(&st).unwrap();
    let out = prefer::write_answers(
        &st,
        &cfg,
        &h.home(),
        &[1],
        &["lan".to_string()],
        1,
        &|_, _| {},
    )
    .unwrap();
    assert_eq!(out["answers"].as_array().unwrap().len(), 1, "{out}");
    let sent = got.lock().unwrap().clone();
    assert!(
        sent[0].contains("Tariq sahab aaj shaam") && sent[0].contains("tiny-1"),
        "{sent:?}"
    );
    let (_, v) = call(
        &h.api,
        "GET /api/prefer/prompts/{id}",
        &[("id", "1")],
        &[],
        "",
    );
    assert_eq!(v["answers"][0]["model"], "lan/tiny-1");
    assert_eq!(v["answers"][0]["text"], "Answer from the local server [1].");
}

/// The arena (ADR-090): blind picks rank the models; the playground asks a model and says how long it took.
#[test]
fn the_arena_ranks_models_and_the_playground_asks_one() {
    let _one = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let pairs: Vec<(String, String)> = [
        ("a/x", "b/y"),
        ("a/x", "b/y"),
        ("b/y", "a/x"),
        ("owner", "b/y"),
        ("c/z", ""),
    ]
    .iter()
    .map(|(w, l)| (w.to_string(), l.to_string()))
    .collect();
    let r = prefer::rank(&pairs);
    assert_eq!(r["picks"], 3);
    assert_eq!(r["models"][0]["model"], "a/x");
    assert_eq!(
        (
            r["models"][0]["wins"].as_u64(),
            r["models"][0]["losses"].as_u64()
        ),
        (Some(2), Some(1))
    );
    assert!(r["models"][0]["elo"].as_f64().unwrap() > 1000.0);
    assert!((r["models"][0]["win_rate"].as_f64().unwrap() - 0.667).abs() < 1e-9);

    prefer::set_maker(None);
    let h = fixture("playground").unwrap();
    let (_, v) = call(&h.api, "GET /api/prefer/leaderboard", &[], &[], "");
    assert_eq!(v["picks"], 0, "{v}");
    let (url, got) = server("Hello from tiny.");
    std::fs::write(
        h.home().join("ask.json"),
        json!({"models": {"endpoints": [{"id": "lan", "label": "LAN box", "provider": "custom", "base_url": url,
                                          "model": "tiny-1"}]}})
        .to_string(),
    )
    .unwrap();
    let (_, v) = call(&h.api, "GET /api/playground", &[], &[], "");
    assert_eq!(v["max"], 3);
    assert!(
        v["models"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == "lan")
    );
    let (status, v) = call(
        &h.api,
        "POST /api/playground/ask",
        &[],
        &[],
        &json!({"model": "lan", "prompt": "Say hi", "system": "Be brief.",
                "history": [{"role": "user", "content": "earlier"}, {"role": "assistant", "content": "ok"}]})
        .to_string(),
    );
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["text"], "Hello from tiny.");
    assert_eq!(v["model"], "lan/tiny-1");
    assert_eq!(v["tokens"]["in"], 10);
    let sent = got.lock().unwrap().clone();
    assert!(
        sent[0].contains("Be brief.") && sent[0].contains("earlier") && sent[0].contains("Say hi"),
        "{sent:?}"
    );
    let (status, _) = call(
        &h.api,
        "POST /api/playground/ask",
        &[],
        &[],
        &json!({"model": "lan"}).to_string(),
    );
    assert_eq!(status, 400);
}

/// A conversation row exports as its whole chat; a plain row as one exchange.
#[test]
fn conversation_rows_export_as_whole_chats() {
    let conv = json!({"input": "q1", "output": "a2", "data": {"messages": [
        {"role": "user", "content": "q1"}, {"role": "assistant", "content": "a1"},
        {"role": "user", "content": "q2"}, {"role": "assistant", "content": "a2"}]}});
    let line = crate::chat::chat_line(&conv, "sys").unwrap();
    assert_eq!(line["messages"].as_array().unwrap().len(), 5);
    assert_eq!(line["messages"][4]["content"], "a2");
    let plain =
        crate::chat::chat_line(&json!({"input": "q", "output": "a", "data": {}}), "").unwrap();
    assert_eq!(plain["messages"].as_array().unwrap().len(), 2);
}

/// The scheduled node's work: the queue topped up with prompts about the next topic, nothing more while enough wait.
#[test]
fn a_fill_keeps_the_queue_topped_up() {
    let _one = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let h = fixture("prefer-fill").unwrap();
    resources(&h);
    prefer::set_maker(Some(fake_maker));
    let st = h.api.store().unwrap();
    let cfg = h.api.cfg().unwrap();
    let home = fusion_reads::api::home(&h.api);
    let f = prefer::Fill {
        keep: 3,
        writers: vec!["main".into(), "local2".into()],
        answerers: vec!["main".into(), "local2".into()],
        n: 2,
        ..prefer::Fill::default()
    };
    let first = prefer::next_topic(&st).unwrap();
    assert!(first.is_some(), "the fixture's graph has topics");
    let v = prefer::fill(&st, &cfg, &home, &f, &|_, _| {}).unwrap();
    assert!(v.get("skipped").is_none(), "{v}");
    assert_eq!(v["topic"].as_str(), first.as_deref(), "{v}");
    assert!(v["waiting"].as_i64().unwrap_or(0) >= 3, "{v}");
    // the topic just written about isn't the next one
    assert_ne!(prefer::next_topic(&st).unwrap(), first);
    // enough wait now: nothing written, no model asked
    let before = prefer::counts(&st).unwrap();
    let v = prefer::fill(&st, &cfg, &home, &f, &|_, _| {}).unwrap();
    assert!(
        v["skipped"]
            .as_str()
            .is_some_and(|s| s.contains("already wait")),
        "{v}"
    );
    assert_eq!(prefer::counts(&st).unwrap(), before);
    prefer::set_maker(None);
}
