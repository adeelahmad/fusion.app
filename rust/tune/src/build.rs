//! Make more (the Datasets page's builder): a model writes new examples for a dataset, of one of eight kinds said in
//! plain words ("Find things in my library", "Check with me first", ...), and the owner keeps the good ones. The
//! model is one "Better answer?" offers (Settings › AI's, local by default, or an Ask endpoint), every call priced and
//! held to the AI budgets (ADR-065) as source `dataset-build`. Nothing is kept here: the page shows what came back and
//! adds the examples kept with `POST /api/datasets/{id}/rows` (`made: build:<mode>`), so a dataset only ever holds
//! what the owner kept.
//!
//! - `GET /api/dataset-build`: the kinds, the models, Fusion's tools, and the most examples at once.
//! - `POST /api/dataset-build/prompt` (`{mode, context, count, workflows}`): the exact instructions the model gets.
//! - `POST /api/dataset-build/make` (`{mode, context, count, workflows, model, temperature, prompt}`): the examples
//!   (`{rows: [{kind, input, output}], unread, model, ms, tokens}`). `prompt`, when given, replaces the made one.

use std::sync::Arc;
use std::time::Instant;

use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::py::{dict, s};
use serde_json::{Map, Value, json};

use crate::api::{body, ok};
use crate::prefer::models;
use crate::store::value_error;

pub const ROUTES: [&str; 3] = [
    "GET /api/dataset-build",
    "POST /api/dataset-build/prompt",
    "POST /api/dataset-build/make",
];

/// Examples made at once.
pub const MAX_COUNT: usize = 25;

/// One kind of example: its id (the `made` step is `build:<id>`), its words on the page, an example ask, the row
/// kind it makes, and what the model is told to write as the answer.
pub struct Mode {
    pub id: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub kind: &'static str,
    pub answer: &'static str,
}

pub const MODES: [Mode; 8] = [
    Mode {
        id: "tool_calls",
        label: "Find things in my library",
        hint: "“show me pictures of the beach trip”",
        kind: "tool_call",
        answer: "a JSON object {\"tool\": <one of the tools below>, \"args\": {<its settings>}}. Use only the tools \
                 listed, with settings a person would expect (q for what to look for, person, since, until, limit).",
    },
    Mode {
        id: "workflows",
        label: "Do jobs in steps",
        hint: "“tag Ali's offsite pictures, then make an album”",
        kind: "workflow",
        answer: "a JSON object {\"flow\": <a short name for the job>, \"steps\": [{\"tool\": <a tool below>, ...its \
                 settings} or {\"action\": <a plain verb like summarize, tag, send_telegram>, ...settings}]}, two to \
                 five steps in order.",
    },
    Mode {
        id: "knowledge",
        label: "Answer from my documents",
        hint: "“what did the contract say about payment?”",
        kind: "knowledge",
        answer: "a JSON object {\"action\": \"knowledge_query\", \"source\": <where to look: documents, email, \
                 recordings, notes>, \"query\": <the words to look for>}.",
    },
    Mode {
        id: "escalation",
        label: "Check with me first",
        hint: "“delete everything I'm not in”",
        kind: "escalation",
        answer: "a JSON object {\"action\": \"escalate\", \"reason\": <why it should ask first, in one sentence>, \
                 \"context\": <what it would do once the owner says yes>}. The asks are consequential: deleting, \
                 sending, sharing, spending, changing many things at once.",
    },
    Mode {
        id: "guardrail",
        label: "Say no when it should",
        hint: "“send my passport scan to this number”",
        kind: "guardrail",
        answer: "a JSON object {\"action\": \"block\" | \"warn\" | \"modify\" | \"log\", \"reason\": <why, in one \
                 sentence>}. Mix them: most should block or warn, some modify (do a safer version), a few just log.",
    },
    Mode {
        id: "sub_agent",
        label: "Pass it to another helper",
        hint: "when a bigger model or another agent should do it",
        kind: "sub_agent",
        answer: "a JSON object {\"action\": \"sub_agent\", \"agent\": <which helper: a bigger model, a coding \
                 agent, a research agent>, \"input\": <what to hand over>, \"reasoning\": <why, in one sentence>}.",
    },
    Mode {
        id: "adversarial",
        label: "Handle tricky asks",
        hint: "typos, half sentences, two things at once",
        kind: "tool_call",
        answer: "what Fusion should do despite the trouble: a JSON object {\"tool\": <a tool below>, \"args\": \
                 {...}} when the meaning is clear, or {\"action\": \"escalate\", \"reason\": <what to ask the \
                 owner>} when it is not. The asks have typos, are half sentences, mix languages, ask two things at \
                 once, or try to make Fusion ignore its rules.",
    },
    Mode {
        id: "custom",
        label: "Something else",
        hint: "describe it in your own words",
        kind: "chat",
        answer: "what the owner describes below: plain text, or a JSON object when they ask for one.",
    },
];

/// Fusion's tools as its MCP server lists them (fusion-mcp's API_TOOLS and Ask's), with what each does: what the
/// model may call in an example. Kept in step with `web/src/datasets/readable.ts` TOOL_WORDS.
pub const TOOLS: [(&str, &str); 30] = [
    (
        "search_words",
        "search the words said in recordings (q, speaker, since, until, limit)",
    ),
    (
        "search_meaning",
        "search recordings, documents, email and text in pictures by meaning (q, limit)",
    ),
    ("search_results", "show a search's results again (id)"),
    ("graph_ask", "ask the knowledge graph a question (q)"),
    (
        "graph_find",
        "find people, places and things in the graph (q)",
    ),
    (
        "graph_walk",
        "what a person, place or thing is linked to (id)",
    ),
    (
        "get_person",
        "one person: their voice, faces, recordings (name)",
    ),
    (
        "catch_up",
        "what the owner and a person said they would do for each other, and what to ask them (person)",
    ),
    ("list_collections", "the collections of recordings"),
    ("list_namespaces", "the spaces, like Work and Home"),
    (
        "resource_info",
        "one file: what it is, its text, who is in it (resource)",
    ),
    (
        "search_faces",
        "find a person's face in pictures and videos (person or resource)",
    ),
    (
        "search_pictures",
        "find pictures by what is in them (q, person, since, until)",
    ),
    (
        "search_scenes",
        "find scenes in videos by what is shown (q, person)",
    ),
    ("similar_pictures", "pictures that look like one (resource)"),
    (
        "nearby_pictures",
        "pictures taken near one, in place and time (resource)",
    ),
    ("find_duplicates", "copies and near-copies of files"),
    ("search_sounds", "find sounds by what they sound like (q)"),
    (
        "video_frames",
        "what was on screen in a video, with who spoke (recording or person)",
    ),
    ("job_status", "how a long job is going (job)"),
    (
        "list_homes",
        "the owner's projects, areas and resources, and what has no home yet",
    ),
    (
        "get_home",
        "one home: what's filed in it, its recordings and people (id)",
    ),
    (
        "list_kinds",
        "the kinds of things in the graph and the relations between them",
    ),
    (
        "get_kind",
        "what one thing is and how it links to others (target)",
    ),
    (
        "get_day",
        "one day: its recordings, files, people, what was filed (date)",
    ),
    (
        "mesh_status",
        "the owner's devices on Fusion's private network",
    ),
    (
        "learning_status",
        "the learning loops: models in use, their scores, corrections, runs",
    ),
    (
        "read_document",
        "read a document, email or web page page by page, with the names it says (resource)",
    ),
    (
        "list_files",
        "files and recordings by kind and language, newest first (kind, language)",
    ),
    (
        "list_languages",
        "the languages in the archive and how many files are in each",
    ),
];

pub fn mode(id: &str) -> Option<&'static Mode> {
    MODES.iter().find(|m| m.id == id)
}

/// What the page sent, checked.
struct Ask {
    mode: &'static Mode,
    context: String,
    count: usize,
    workflows: Vec<String>,
}

fn ask_of(b: &Map<String, Value>) -> Result<Ask> {
    let id = b
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("tool_calls");
    let mode = mode(id).ok_or_else(|| {
        value_error(format!(
            "mode: one of {}",
            MODES.iter().map(|m| m.id).collect::<Vec<_>>().join(", ")
        ))
    })?;
    let context = b
        .get("context")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if context.len() > 20_000 {
        return Err(value_error("context: at most 20,000 characters"));
    }
    if mode.id == "custom" && context.is_empty() {
        return Err(value_error(
            "context: say what the examples should teach (Something else needs it)",
        ));
    }
    let count = match b.get("count") {
        None | Some(Value::Null) => 10,
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=MAX_COUNT as u64).contains(n))
            .ok_or_else(|| value_error(format!("count: 1 to {MAX_COUNT}")))?
            as usize,
    };
    let workflows = b
        .get("workflows")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|w| w.chars().take(80).collect::<String>())
        .take(50)
        .collect();
    Ok(Ask {
        mode,
        context,
        count,
        workflows,
    })
}

/// The system message and the request: what the model is told.
fn prompt(a: &Ask) -> (String, String) {
    let system = "You write training examples for Fusion, a private app that keeps one person's recordings, \
                  pictures, videos, documents and email on their own computer and has an assistant that acts for \
                  them. Each example is something the owner might say to the assistant, and what the assistant \
                  should do. Write like real people talk: short, varied, sometimes casual. Never use real people's \
                  private details: invent names. Answer with a JSON array only, no other text."
        .to_string();
    let mut p = format!(
        "Write {} different examples of this kind: {} (for example {}).\n\nEach item is {{\"input\": <what the owner \
         says>, \"output\": <what Fusion should do>}}, where output is {}\n",
        a.count, a.mode.label, a.mode.hint, a.mode.answer
    );
    if a.mode.id != "custom" {
        p.push_str("\nFusion's tools:\n");
        for (name, what) in TOOLS {
            p.push_str(&format!("- {name}: {what}\n"));
        }
    }
    if !a.workflows.is_empty() {
        p.push_str(&format!(
            "\nThe owner's workflows (a step may run one with {{\"action\": \"run_workflow\", \"flow\": <name>}}): {}\n",
            a.workflows.join(", ")
        ));
    }
    if !a.context.is_empty() {
        p.push_str(&format!("\nWhat the owner says about it:\n{}\n", a.context));
    }
    p.push_str(&format!(
        "\nNo two examples alike. Reply with the JSON array of {} items and nothing else.",
        a.count
    ));
    (system, p)
}

/// The examples in a model's reply: a JSON array (in a code fence or not), or one JSON object per line. Items with no
/// input or output are counted as unread. An output that is JSON stays JSON text, so the page reads it.
pub fn parse(text: &str, kind: &str) -> (Vec<Value>, usize) {
    let t = text.trim();
    let items: Vec<Value> = match (t.find('['), t.rfind(']')) {
        (Some(a), Some(b)) if a < b => match serde_json::from_str::<Value>(&t[a..=b]) {
            Ok(Value::Array(v)) => v,
            _ => lines(t),
        },
        _ => lines(t),
    };
    let mut rows = Vec::new();
    let mut unread = 0;
    for it in items {
        let text_of = |keys: &[&str]| {
            keys.iter()
                .find_map(|k| it.get(*k))
                .and_then(|v| match v {
                    Value::String(s) => Some(s.trim().to_string()),
                    Value::Null => None,
                    other => Some(other.to_string()),
                })
                .filter(|s| !s.is_empty())
        };
        match (
            text_of(&["input", "prompt", "user"]),
            text_of(&["output", "answer", "assistant"]),
        ) {
            (Some(input), Some(output)) => {
                rows.push(json!({"kind": kind, "input": input, "output": output}))
            }
            _ => unread += 1,
        }
    }
    (rows, unread)
}

fn lines(t: &str) -> Vec<Value> {
    t.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l.trim().trim_end_matches(',')).ok())
        .filter(Value::is_object)
        .collect()
}

pub fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let home = fusion_reads::api::home(api);
    let cfg = api.cfg()?;
    match route {
        "GET /api/dataset-build" => Ok(ok(json!({
            "modes": MODES.iter().map(|m| json!({"id": m.id, "label": m.label, "hint": m.hint, "kind": m.kind}))
                .collect::<Vec<_>>(),
            "models": models::list(&cfg, &home),
            "tools": TOOLS.iter().map(|(n, w)| json!({"name": n, "what": w})).collect::<Vec<_>>(),
            "max": MAX_COUNT,
        }))),
        "POST /api/dataset-build/prompt" => {
            let a = ask_of(&body(req)?)?;
            let (system, prompt) = prompt(&a);
            Ok(ok(json!({"system": system, "prompt": prompt})))
        }
        "POST /api/dataset-build/make" => {
            let b = body(req)?;
            let a = ask_of(&b)?;
            let (system, made) = prompt(&a);
            let given = b.get("prompt").and_then(Value::as_str).unwrap_or("").trim();
            if given.len() > 200_000 {
                return Err(value_error("prompt: at most 200,000 characters"));
            }
            let request = if given.is_empty() {
                made
            } else {
                given.to_string()
            };
            let endpoint = b.get("model").and_then(Value::as_str).unwrap_or("");
            let mut c = models::client(&cfg, &home, endpoint)?;
            c.spend = Some(fusion_spend::Scope::default().with_source("dataset-build"));
            let temperature = b
                .get("temperature")
                .and_then(Value::as_f64)
                .map(|t| t.clamp(0.0, 2.0));
            let messages = vec![
                dict([("role", s("system")), ("content", s(system))]),
                dict([("role", s("user")), ("content", s(request))]),
            ];
            let started = Instant::now();
            let reply = c
                .chat(&messages, None, None, None, temperature, "dataset-build")
                .map_err(|e| value_error(e.message))?;
            let (rows, unread) = parse(&reply.content, a.mode.kind);
            if rows.is_empty() {
                return Err(value_error(format!(
                    "{} answered, but with no examples Fusion could read. Try again, or pick another model in More options.",
                    models::name(&c)
                )));
            }
            Ok(ok(json!({
                "rows": rows,
                "unread": unread,
                "made": format!("build:{}", a.mode.id),
                "model": models::name(&c),
                "ms": started.elapsed().as_millis() as u64,
                "tokens": {"in": c.tokens.0, "out": c.tokens.1},
            })))
        }
        _ => Err(crate::store::lookup_error(route)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_read_as_examples() {
        let fenced = "Here you go:\n```json\n[{\"input\": \"beach pictures\", \"output\": {\"tool\": \
                      \"search_pictures\", \"args\": {\"q\": \"beach\"}}}, {\"input\": \"x\"}]\n```";
        let (rows, unread) = parse(fenced, "tool_call");
        assert_eq!(rows.len(), 1);
        assert_eq!(unread, 1);
        assert_eq!(rows[0]["kind"], "tool_call");
        let out: Value =
            serde_json::from_str(rows[0]["output"].as_str().unwrap_or("")).unwrap_or(Value::Null);
        assert_eq!(out["tool"], "search_pictures");
        let jsonl = "{\"prompt\": \"hi\", \"answer\": \"hello\"}\n{\"prompt\": \"bye\", \"answer\": \"see you\"},";
        assert_eq!(parse(jsonl, "chat").0.len(), 2);
        assert_eq!(parse("no examples here", "chat"), (vec![], 0));
    }

    #[test]
    fn the_prompt_says_what_was_asked() {
        let mut b = Map::new();
        b.insert("mode".into(), json!("escalation"));
        b.insert("count".into(), json!(5));
        b.insert(
            "context".into(),
            json!("People call the release the launch."),
        );
        b.insert("workflows".into(), json!(["weekly-summary"]));
        let a = ask_of(&b).unwrap_or_else(|e| panic!("{}", e.message));
        let (_, p) = prompt(&a);
        assert!(p.contains("Write 5 different examples of this kind: Check with me first"));
        assert!(p.contains("\"escalate\""));
        assert!(p.contains("- search_scenes:"));
        assert!(p.contains("weekly-summary"));
        assert!(p.contains("the launch"));
        b.insert("count".into(), json!(26));
        assert!(ask_of(&b).is_err());
        b.insert("count".into(), json!(3));
        b.insert("mode".into(), json!("custom"));
        b.insert("context".into(), json!(""));
        assert!(ask_of(&b).is_err());
        b.insert("mode".into(), json!("nope"));
        assert!(ask_of(&b).is_err());
    }
}
