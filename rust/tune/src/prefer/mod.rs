//! "Better answer?" (ADR-084): chat-model training data from the owner's own archive, picked hot-or-not style.
//!
//! 1. **Topics** come from the graph ([`crate::sources::topics`]: its things, the ontology's topics, its groups), or
//!    words the owner types (`w:<words>`).
//! 2. **Prompts**: each model picked (Settings › AI's, local by default, and any of Settings › Ask › Models'
//!    endpoints: [`models`]) reads the topic's passages ([`passages`]) and writes questions they answer, citing them.
//! 3. **Answers**: each model picked answers each prompt from the same passages only, citing them as `[n]`.
//! 4. **Picks**: the owner sees a prompt's answers side by side, blind (who wrote each shows after), and picks the
//!    best and the worst; they may edit the best before it counts (the edit is the chosen answer, the original kept
//!    as a rejected one), and may say what's wrong with the worst, which sends it back to its model to be written
//!    again ([`rewrite`]): the new answer comes up against the best next time.
//! 5. **Rows**, at once: the prompt and the chosen answer in `prefer-sft` (kind `chat_sft`: input the prompt,
//!    output the answer, as the chat fine-tune reads rows), and the prompt with chosen and rejected in `prefer-dpo`
//!    (kind `chat_dpo`: output the chosen, `data.rejected` the rejected), kept rows of each draft. A later pick that
//!    finds a better answer replaces the prompt's SFT row; undo takes a pick's rows back out.
//!
//! Every model call goes through `fusion_reads::llm::Client::chat` (AI spend, budgets, ADR-065), counted as `prefer`.

pub mod api;
pub mod models;
pub mod passages;

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use fusion_catalogue::Store;
use fusion_config::{Result, Settings};
use fusion_reads::llm::Client;
use fusion_reads::py::{dict, s};
use pycompat::Py;
use serde_json::{Map, Value, json};

use crate::schema;
use crate::store::{Obj, in_txn, lookup_error, now, objs, value_error};

/// The datasets the picks go in.
pub const SFT: &str = "prefer-sft";
pub const DPO: &str = "prefer-dpo";
/// The flow name rows carry as their origin.
pub const FLOW: &str = "better-answer";

/// Prompts a model writes for a topic, and passages read, unless asked otherwise.
pub const PROMPTS_EACH: usize = 3;
pub const PASSAGES: usize = 5;

const PROMPT_SYSTEM: &str = "You write questions for training a small assistant on its owner's own archive \
(recordings, documents, email). Every question must be answerable from the numbered passages alone, be specific \
(names, places, numbers, what was decided), and sound like something the owner would ask. Reply with JSON only.";

const ANSWER_SYSTEM: &str = "You answer the owner's question from the numbered passages of their own archive only. \
Cite the passages you use as [1], [2]. If the passages don't say, say so plainly. Be direct and complete; no preamble.";

fn i(v: i64) -> Py {
    Py::Int(v.into())
}

fn t(v: &str) -> Py {
    Py::Str(v.to_string())
}

fn q(st: &Store, sql: &str, args: &[Py]) -> Result<Vec<Obj>> {
    st.with(|db| objs(db, sql, args))
}

fn int(o: &Obj, k: &str) -> Option<i64> {
    o.get(k).and_then(Value::as_i64)
}

fn text(o: &Obj, k: &str) -> String {
    o.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn parsed(o: &Obj, k: &str) -> Value {
    o.get(k)
        .and_then(Value::as_str)
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null)
}

// ------------------------------------------------------------------------------------------------ model calls

/// What talks to a model: the real client, or a test's stand-in.
pub trait Chat: Send {
    /// Who it is, as answers and prompts keep it (`<endpoint>/<model>`).
    fn name(&self) -> String;
    /// The endpoint it is (`main` or an Ask endpoint's id).
    fn endpoint(&self) -> String;
    /// One completion of these messages (`[(role, content)]`), at this temperature (None: the endpoint's): the
    /// answer's text.
    fn chat(
        &mut self,
        messages: &[(&str, String)],
        temperature: Option<f64>,
        what: &str,
    ) -> Result<String>;
}

impl Chat for Client {
    fn name(&self) -> String {
        models::name(self)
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
        let msgs: Vec<Py> = messages
            .iter()
            .map(|(role, content)| dict([("role", s(*role)), ("content", s(content.as_str()))]))
            .collect();
        let reply =
            Client::chat(self, &msgs, None, None, None, temperature, what).map_err(|e| e.py())?;
        Ok(fusion_reads::llm::strip_think(&reply.content)
            .trim()
            .to_string())
    }
}

/// How chats are made for an endpoint: Settings' clients, unless a test set its own.
type Maker = fn(&Settings, &std::path::Path, &str) -> Result<Box<dyn Chat>>;

static MAKER: Mutex<Option<Maker>> = Mutex::new(None);

/// A test's stand-in for the models (None: the real ones).
pub fn set_maker(f: Option<Maker>) {
    *MAKER.lock().unwrap_or_else(PoisonError::into_inner) = f;
}

pub(crate) fn chat_for(
    cfg: &Settings,
    home: &std::path::Path,
    endpoint: &str,
) -> Result<Box<dyn Chat>> {
    let maker = *MAKER.lock().unwrap_or_else(PoisonError::into_inner);
    match maker {
        Some(f) => f(cfg, home, endpoint),
        None => Ok(Box::new(models::client(cfg, home, endpoint)?)),
    }
}

// ------------------------------------------------------------------------------------------------ fill

/// The models set up and usable (no problem reported), for writing and answering when none are named.
pub fn usable(cfg: &Settings, home: &std::path::Path) -> Vec<String> {
    models::list(cfg, home)
        .iter()
        .filter(|m| m["problem"].as_str().is_none_or(str::is_empty))
        .filter_map(|m| m["id"].as_str().map(str::to_string))
        .collect()
}

/// What [`fill`] does: keep `keep` prompts waiting for a pick, writing `n` prompts a model about `topic` (or the
/// next topic with the fewest prompts so far) from `passages` passages, each answered `each` times by each model.
#[derive(Debug, Clone)]
pub struct Fill {
    pub topic: Option<String>,
    pub keep: usize,
    pub writers: Vec<String>,
    pub answerers: Vec<String>,
    pub n: usize,
    pub passages: usize,
    pub each: usize,
}

impl Default for Fill {
    fn default() -> Fill {
        Fill {
            topic: None,
            keep: 20,
            writers: Vec::new(),
            answerers: Vec::new(),
            n: PROMPTS_EACH,
            passages: PASSAGES,
            each: 1,
        }
    }
}

/// The topic a fill writes about when none is named: of the graph's topics with the most evidence, the first with
/// the fewest prompts so far (so a schedule goes round them). None when there are no topics.
pub fn next_topic(st: &Store) -> Result<Option<String>> {
    let all = topics(st, "", 200)?;
    Ok(all
        .iter()
        .enumerate()
        .min_by_key(|(k, v)| (v["prompts"].as_i64().unwrap_or(0), *k))
        .and_then(|(_, v)| v["ref"].as_str().map(str::to_string)))
}

/// Fills the queue of Better answer?: nothing when `keep` prompts already wait for a pick; otherwise prompts
/// written about a topic and answered, as the page's Write about it does. What it did, as JSON (`skipped` says why
/// when it did nothing).
pub fn fill(
    st: &Store,
    cfg: &Settings,
    home: &std::path::Path,
    f: &Fill,
    progress: &dyn Fn(usize, usize),
) -> Result<Value> {
    let keep = f.keep.max(1);
    let waiting_now = waiting(st, None, keep)?.len();
    if waiting_now >= keep {
        return Ok(
            json!({"skipped": format!("{waiting_now} prompts already wait for your picks"),
                         "waiting": waiting_now}),
        );
    }
    let topic = match f.topic.as_deref().map(str::trim).filter(|x| !x.is_empty()) {
        Some(t) => t.to_string(),
        None => match next_topic(st)? {
            Some(t) => t,
            None => {
                return Ok(
                    json!({"skipped": "no topics yet: the graph has none, so name one (or words as w:<words>)",
                                 "waiting": waiting_now}),
                );
            }
        },
    };
    let all = usable(cfg, home);
    let writers = if f.writers.is_empty() {
        all.clone()
    } else {
        f.writers.clone()
    };
    let answerers = if f.answerers.is_empty() {
        all
    } else {
        f.answerers.clone()
    };
    if writers.is_empty() || answerers.is_empty() {
        return Err(value_error(
            "no model can be used yet: set one up in Settings › AI (or add endpoints in Settings › Ask › Models)",
        ));
    }
    let each = if answerers.len() < 2 {
        f.each.max(2)
    } else {
        f.each.max(1)
    };
    let written = write_prompts(
        st,
        cfg,
        home,
        &topic,
        &writers,
        f.n.max(1),
        f.passages.max(1),
    )?;
    let ids: Vec<i64> = written["prompts"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default();
    let answered = write_answers(st, cfg, home, &ids, &answerers, each, progress)?;
    Ok(
        json!({"topic": topic, "prompts": written, "answers": answered,
              "waiting": waiting(st, None, 1000)?.len()}),
    )
}

// ------------------------------------------------------------------------------------------------ topics

/// Topics to pick from (graph things with the most evidence first, the ontology's topics, the graph's groups),
/// those whose text has `filter` in it, with how many prompts each has, how many wait for a pick and how many are
/// picked.
pub fn topics(st: &Store, filter: &str, limit: usize) -> Result<Vec<Value>> {
    let f = filter.trim().to_lowercase();
    let all = crate::sources::topics(st, 2000)?;
    let mut counts: HashMap<String, (i64, i64)> = HashMap::new();
    if schema::here(st)? {
        for r in q(
            st,
            "SELECT p.topic_ref AS r, COUNT(*) AS n, SUM(CASE WHEN EXISTS (SELECT 1 FROM prefer_picks k WHERE \
             k.prompt_id = p.id) THEN 1 ELSE 0 END) AS picked FROM prefer_prompts p GROUP BY p.topic_ref",
            &[],
        )? {
            counts.insert(
                text(&r, "r"),
                (int(&r, "n").unwrap_or(0), int(&r, "picked").unwrap_or(0)),
            );
        }
    }
    Ok(all
        .into_iter()
        .filter(|(_, tx)| f.is_empty() || tx.to_lowercase().contains(&f))
        .take(limit)
        .map(|(r, tx)| {
            let (n, picked) = counts.get(&r).copied().unwrap_or((0, 0));
            json!({"ref": r, "topic": tx, "kind": kind_of_ref(&r), "prompts": n, "picked": picked})
        })
        .collect())
}

fn kind_of_ref(r: &str) -> &'static str {
    match r.chars().next() {
        Some('e') => "thing",
        Some('t') => "topic",
        Some('g') => "group",
        _ => "words",
    }
}

/// A topic's text from its key: the graph's, or the words after `w:`.
pub fn topic_text(st: &Store, topic_ref: &str) -> Result<String> {
    if let Some(words) = topic_ref.strip_prefix("w:") {
        let w = words.trim();
        if w.is_empty() {
            return Err(value_error("topic: some words after w:"));
        }
        return Ok(w.to_string());
    }
    crate::sources::topics(st, 100_000)?
        .into_iter()
        .find(|(r, _)| r == topic_ref)
        .map(|(_, tx)| tx)
        .ok_or_else(|| lookup_error(format!("there's no topic {topic_ref}")))
}

// ------------------------------------------------------------------------------------------------ prompts

/// The prompts a model wrote, from its reply: a JSON list of `{prompt, cites}` objects or of strings (in a code
/// fence or not); else one question per line.
pub fn parse_prompts(reply: &str) -> Vec<(String, Vec<i64>)> {
    let body = reply.trim();
    let list = match (body.find('['), body.rfind(']')) {
        (Some(a), Some(b)) if b > a => serde_json::from_str::<Value>(&body[a..=b]).ok(),
        _ => None,
    };
    let mut out = Vec::new();
    if let Some(Value::Array(xs)) = list {
        for x in xs {
            match x {
                Value::String(p) => out.push((p, Vec::new())),
                Value::Object(o) => {
                    let p = ["prompt", "question", "q"]
                        .iter()
                        .find_map(|k| o.get(*k).and_then(Value::as_str))
                        .unwrap_or("")
                        .to_string();
                    let cites = o
                        .get("cites")
                        .or_else(|| o.get("passages"))
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(Value::as_i64).collect())
                        .unwrap_or_default();
                    out.push((p, cites));
                }
                _ => {}
            }
        }
    } else {
        for line in body.lines() {
            let l = line
                .trim()
                .trim_start_matches(|c: char| {
                    c.is_ascii_digit() || matches!(c, '.' | ')' | '-' | '*' | ' ')
                })
                .trim();
            if l.ends_with('?') && l.chars().count() > 8 {
                out.push((l.to_string(), Vec::new()));
            }
        }
    }
    out.into_iter()
        .map(|(p, c)| (p.trim().to_string(), c))
        .filter(|(p, _)| p.chars().count() >= 8)
        .collect()
}

/// Prompts written about a topic by each model: `n` each, from up to `k` passages. A model that fails is reported,
/// and the others go on. The prompts' ids (new ones only) and each model's outcome.
pub fn write_prompts(
    st: &Store,
    cfg: &Settings,
    home: &std::path::Path,
    topic_ref: &str,
    endpoints: &[String],
    n: usize,
    k: usize,
) -> Result<Value> {
    let topic = topic_text(st, topic_ref)?;
    let passages = passages::for_topic(st, topic_ref, &topic, k)?;
    if passages.is_empty() {
        return Err(value_error(format!(
            "nothing in your archive mentions \"{topic}\" yet: pick another topic, or transcribe or add files about it"
        )));
    }
    schema::ensure(st)?;
    let user = format!(
        "Topic: {topic}\n\nPassages:\n{}\n\nWrite {n} different questions about this topic that these passages \
         answer. Reply with a JSON list only: [{{\"prompt\": \"...\", \"cites\": [1, 2]}}]",
        passages::numbered(&passages)
    );
    let mut made = Vec::new();
    let mut outcome = Vec::new();
    for ep in endpoints {
        let mut c = match chat_for(cfg, home, ep) {
            Ok(c) => c,
            Err(e) => {
                outcome.push(json!({"model": ep, "error": e.message}));
                continue;
            }
        };
        let reply = match c.chat(
            &[
                ("system", PROMPT_SYSTEM.to_string()),
                ("user", user.clone()),
            ],
            None,
            "better answer: prompts",
        ) {
            Ok(r) => r,
            Err(e) => {
                outcome.push(json!({"model": c.name(), "error": e.message}));
                continue;
            }
        };
        let got = parse_prompts(&reply);
        let mut added = 0;
        for (p, cites) in got.into_iter().take(n.max(1)) {
            let done = in_txn(st, |db| {
                db.execute(
                    "INSERT OR IGNORE INTO prefer_prompts(topic_ref, topic, prompt, passages, cites, model, created) \
                     VALUES (?, ?, ?, ?, ?, ?, ?)",
                    &[
                        t(topic_ref),
                        t(&topic),
                        t(&p),
                        t(&Value::Array(passages.clone()).to_string()),
                        t(&json!(cites).to_string()),
                        t(&c.name()),
                        Py::Float(now()),
                    ],
                )
            })?;
            if done.rowcount > 0 {
                made.push(done.lastrowid);
                added += 1;
            }
        }
        outcome.push(if added == 0 {
            json!({"model": c.name(), "prompts": 0, "error": "it wrote no questions Fusion could read"})
        } else {
            json!({"model": c.name(), "prompts": added})
        });
    }
    Ok(json!({"topic": topic, "passages": passages.len(), "prompts": made, "models": outcome}))
}

fn prompt_row(st: &Store, id: i64) -> Result<Obj> {
    if !schema::here(st)? {
        return Err(lookup_error(format!("there's no prompt {id}")));
    }
    q(st, "SELECT * FROM prefer_prompts WHERE id = ?", &[i(id)])?
        .into_iter()
        .next()
        .ok_or_else(|| lookup_error(format!("there's no prompt {id}")))
}

fn answer_row(st: &Store, id: i64) -> Result<Obj> {
    if !schema::here(st)? {
        return Err(lookup_error(format!("there's no answer {id}")));
    }
    q(st, "SELECT * FROM prefer_answers WHERE id = ?", &[i(id)])?
        .into_iter()
        .next()
        .ok_or_else(|| lookup_error(format!("there's no answer {id}")))
}

fn answer_messages(p: &Obj) -> Vec<(&'static str, String)> {
    let passages: Vec<Value> = parsed(p, "passages")
        .as_array()
        .cloned()
        .unwrap_or_default();
    vec![
        ("system", ANSWER_SYSTEM.to_string()),
        (
            "user",
            format!(
                "Passages:\n{}\n\nQuestion: {}",
                passages::numbered(&passages),
                text(p, "prompt")
            ),
        ),
    ]
}

fn put_answer(
    st: &Store,
    prompt: i64,
    body: &str,
    model: &str,
    endpoint: &str,
    parent: Option<i64>,
    how: &str,
) -> Result<i64> {
    let done = in_txn(st, |db| {
        db.execute(
            "INSERT INTO prefer_answers(prompt_id, text, model, endpoint, parent_id, how, created) VALUES (?, ?, ?, \
             ?, ?, ?, ?)",
            &[
                i(prompt),
                t(body),
                t(model),
                t(endpoint),
                parent.map_or(Py::None, i),
                t(how),
                Py::Float(now()),
            ],
        )
    })?;
    Ok(done.lastrowid)
}

/// Each prompt answered `each` times by each model (answers it already gave count; the second and later at a
/// higher temperature, so they differ). New answers' ids and each call's failure.
pub fn write_answers(
    st: &Store,
    cfg: &Settings,
    home: &std::path::Path,
    prompts: &[i64],
    endpoints: &[String],
    each: usize,
    progress: &dyn Fn(usize, usize),
) -> Result<Value> {
    let each = each.max(1);
    let mut made = Vec::new();
    let mut failed = Vec::new();
    let mut chats: Vec<Box<dyn Chat>> = Vec::new();
    for ep in endpoints {
        match chat_for(cfg, home, ep) {
            Ok(c) => chats.push(c),
            Err(e) => failed.push(json!({"model": ep, "error": e.message})),
        }
    }
    let total = prompts.len() * chats.len() * each;
    let mut done = 0;
    for pid in prompts {
        let p = prompt_row(st, *pid)?;
        let mut had: HashMap<String, usize> = HashMap::new();
        for o in q(
            st,
            "SELECT model FROM prefer_answers WHERE prompt_id = ? AND how = 'written'",
            &[i(*pid)],
        )? {
            *had.entry(text(&o, "model")).or_default() += 1;
        }
        let msgs = answer_messages(&p);
        for c in &mut chats {
            for nth in 0..each {
                done += 1;
                progress(done, total);
                if had.get(&c.name()).copied().unwrap_or(0) > nth {
                    continue;
                }
                let temperature = (nth > 0).then_some(0.9);
                match c.chat(&msgs, temperature, "better answer: answers") {
                    Ok(a) if !a.trim().is_empty() => {
                        made.push(put_answer(
                            st,
                            *pid,
                            &a,
                            &c.name(),
                            &c.endpoint(),
                            None,
                            "written",
                        )?);
                    }
                    Ok(_) => failed.push(
                        json!({"model": c.name(), "prompt": pid, "error": "an empty answer"}),
                    ),
                    Err(e) => {
                        failed.push(json!({"model": c.name(), "prompt": pid, "error": e.message}))
                    }
                }
            }
        }
    }
    Ok(json!({"answers": made, "failed": failed}))
}

/// An answer written again by its model (or `endpoint`), told what the owner said was wrong with it. The new
/// answer's id; it comes up against the prompt's best next.
pub fn rewrite(
    st: &Store,
    cfg: &Settings,
    home: &std::path::Path,
    answer: i64,
    feedback: &str,
    endpoint: Option<&str>,
) -> Result<i64> {
    let a = answer_row(st, answer)?;
    let p = prompt_row(st, int(&a, "prompt_id").unwrap_or(0))?;
    let ep = match endpoint {
        Some(e) if !e.trim().is_empty() => e.to_string(),
        _ => match text(&a, "endpoint") {
            e if e.is_empty() => "main".to_string(), // the owner's own edit: Settings › AI rewrites it
            e => e,
        },
    };
    let mut msgs = answer_messages(&p);
    msgs.push(("assistant", text(&a, "text")));
    msgs.push((
        "user",
        format!(
            "That answer isn't good enough. What's wrong with it: {}\n\nWrite a better answer to the same question, \
             from the passages only, citing them as [n].",
            feedback.trim()
        ),
    ));
    let mut c = chat_for(cfg, home, &ep)?;
    let body = c.chat(&msgs, None, "better answer: rewrite")?;
    if body.trim().is_empty() {
        return Err(value_error(format!("{} wrote an empty answer", c.name())));
    }
    put_answer(
        st,
        int(&p, "id").unwrap_or(0),
        &body,
        &c.name(),
        &c.endpoint(),
        Some(answer),
        "rewritten",
    )
}

// ------------------------------------------------------------------------------------------------ what to pick

/// Answers already on the page in a pick of this prompt.
fn judged(st: &Store, prompt: i64) -> Result<BTreeSet<i64>> {
    let mut out = BTreeSet::new();
    for r in q(
        st,
        "SELECT shown, chosen_id FROM prefer_picks WHERE prompt_id = ?",
        &[i(prompt)],
    )? {
        if let Some(xs) = parsed(&r, "shown").as_array() {
            out.extend(xs.iter().filter_map(Value::as_i64));
        }
        out.extend(int(&r, "chosen_id"));
    }
    Ok(out)
}

/// The answer the owner picked last for a prompt (its best so far).
fn best(st: &Store, prompt: i64) -> Result<Option<i64>> {
    Ok(q(
        st,
        "SELECT chosen_id FROM prefer_picks WHERE prompt_id = ? ORDER BY id DESC LIMIT 1",
        &[i(prompt)],
    )?
    .first()
    .and_then(|r| int(r, "chosen_id")))
}

/// What a prompt shows now: every answer before its first pick; after, its best against the answers it hasn't
/// been judged with (a rewrite). Empty when there are fewer than two.
fn showing(st: &Store, prompt: i64) -> Result<Vec<Obj>> {
    let answers = q(
        st,
        "SELECT * FROM prefer_answers WHERE prompt_id = ? AND how != 'edited' ORDER BY id",
        &[i(prompt)],
    )?;
    let out: Vec<Obj> = match best(st, prompt)? {
        None => answers,
        Some(b) => {
            let seen = judged(st, prompt)?;
            let fresh: Vec<Obj> = answers
                .into_iter()
                .filter(|a| int(a, "id").is_some_and(|id| !seen.contains(&id)))
                .collect();
            if fresh.is_empty() {
                return Ok(Vec::new());
            }
            let mut v = vec![answer_row(st, b)?];
            v.extend(fresh);
            v
        }
    };
    Ok(if out.len() >= 2 { out } else { Vec::new() })
}

/// A stable shuffle of a prompt's answers (the same order on every load, never the order they were written in).
fn shuffled(prompt: i64, mut xs: Vec<Obj>) -> Vec<Obj> {
    let mut rng = fastrand::Rng::with_seed(prompt as u64 ^ 0x9e37_79b9_7f4a_7c15);
    rng.shuffle(&mut xs);
    xs
}

fn answer_json(a: &Obj) -> Value {
    json!({
        "id": int(a, "id"),
        "text": text(a, "text"),
        "model": text(a, "model"),
        "how": text(a, "how"),
        "parent": int(a, "parent_id"),
        "feedback": a.get("feedback").cloned().unwrap_or(Value::Null),
    })
}

fn prompt_json(st: &Store, p: &Obj, answers: Vec<Value>) -> Result<Value> {
    let id = int(p, "id").unwrap_or(0);
    let picks = q(
        st,
        "SELECT COUNT(*) AS n FROM prefer_picks WHERE prompt_id = ?",
        &[i(id)],
    )?
    .first()
    .and_then(|r| int(r, "n"))
    .unwrap_or(0);
    Ok(json!({
        "id": id,
        "topic": {"ref": text(p, "topic_ref"), "text": text(p, "topic")},
        "prompt": text(p, "prompt"),
        "passages": parsed(p, "passages"),
        "cites": parsed(p, "cites"),
        "model": text(p, "model"),
        "state": text(p, "state"),
        "picks": picks,
        "best": best(st, id)?,
        "answers": answers,
    }))
}

/// Prompts waiting for a pick (of a topic, or any), oldest first, each with the answers to show, shuffled.
pub fn waiting(st: &Store, topic: Option<&str>, limit: usize) -> Result<Vec<Value>> {
    if !schema::here(st)? {
        return Ok(Vec::new());
    }
    let (cond, args) = match topic {
        Some(r) if !r.is_empty() => (" AND topic_ref = ?", vec![t(r)]),
        _ => ("", vec![]),
    };
    let mut out = Vec::new();
    for p in q(
        st,
        &format!("SELECT * FROM prefer_prompts WHERE state = 'open'{cond} ORDER BY id"),
        &args,
    )? {
        if out.len() >= limit {
            break;
        }
        let id = int(&p, "id").unwrap_or(0);
        let show = showing(st, id)?;
        if show.is_empty() {
            continue;
        }
        let answers = shuffled(id, show).iter().map(answer_json).collect();
        out.push(prompt_json(st, &p, answers)?);
    }
    Ok(out)
}

/// A prompt with every answer it has and its picks.
pub fn prompt(st: &Store, id: i64) -> Result<Value> {
    let p = prompt_row(st, id)?;
    let answers = q(
        st,
        "SELECT * FROM prefer_answers WHERE prompt_id = ? ORDER BY id",
        &[i(id)],
    )?
    .iter()
    .map(answer_json)
    .collect();
    let mut v = prompt_json(st, &p, answers)?;
    v["history"] = Value::Array(
        q(
            st,
            "SELECT id, chosen_id, rejected_id, edited_from, via, at FROM prefer_picks WHERE prompt_id = ? ORDER BY id",
            &[i(id)],
        )?
        .into_iter()
        .map(Value::Object)
        .collect(),
    );
    Ok(v)
}

/// How far things are: prompts, those waiting, picked, skipped; answers; picks; rows in each dataset's draft.
pub fn counts(st: &Store) -> Result<Value> {
    if !schema::here(st)? {
        return Ok(
            json!({"prompts": 0, "waiting": 0, "picked": 0, "skipped": 0, "answers": 0, "picks": 0}),
        );
    }
    let n = |sql: &str| -> Result<i64> {
        Ok(q(st, sql, &[])?
            .first()
            .and_then(|r| int(r, "n"))
            .unwrap_or(0))
    };
    Ok(json!({
        "prompts": n("SELECT COUNT(*) AS n FROM prefer_prompts")?,
        "waiting": waiting(st, None, 100_000)?.len(),
        "picked": n("SELECT COUNT(DISTINCT prompt_id) AS n FROM prefer_picks")?,
        "skipped": n("SELECT COUNT(*) AS n FROM prefer_prompts WHERE state = 'skipped'")?,
        "answers": n("SELECT COUNT(*) AS n FROM prefer_answers")?,
        "picks": n("SELECT COUNT(*) AS n FROM prefer_picks")?,
    }))
}

// ------------------------------------------------------------------------------------------------ the arena

/// The models ranked by the owner's blind picks (ADR-090, the arena): each pick is a win for the chosen answer's
/// model (the edited one's original, when the owner edited it) over the rejected one's; wins, losses, win rate and an
/// Elo rating (K 32, from 1000, in the order the picks were made). Answers the owner wrote count for no model.
pub fn leaderboard(st: &Store) -> Result<Value> {
    if !schema::here(st)? {
        return Ok(json!({"models": [], "picks": 0}));
    }
    let rows = q(
        st,
        "SELECT p.id, COALESCE(e.model, c.model) AS winner, r.model AS loser FROM prefer_picks p \
         JOIN prefer_answers c ON c.id = p.chosen_id \
         LEFT JOIN prefer_answers e ON e.id = p.edited_from \
         LEFT JOIN prefer_answers r ON r.id = p.rejected_id \
         ORDER BY p.at, p.id",
        &[],
    )?;
    Ok(rank(
        &rows
            .iter()
            .map(|r| (text(r, "winner"), text(r, "loser")))
            .collect::<Vec<_>>(),
    ))
}

/// The ranking from (winner, loser) pairs in order; `owner` and empty names count for no model.
pub fn rank(pairs: &[(String, String)]) -> Value {
    #[derive(Default)]
    struct Score {
        wins: u64,
        losses: u64,
        elo: f64,
    }
    let mut by: HashMap<String, Score> = HashMap::new();
    let real = |m: &str| !m.is_empty() && m != "owner";
    let mut picks = 0;
    for (w, l) in pairs {
        if !real(w) || !real(l) || w == l {
            continue;
        }
        picks += 1;
        let rw = by.get(w).map_or(1000.0, |s| s.elo);
        let rl = by.get(l).map_or(1000.0, |s| s.elo);
        let expected = 1.0 / (1.0 + 10f64.powf((rl - rw) / 400.0));
        let delta = 32.0 * (1.0 - expected);
        let sw = by.entry(w.clone()).or_insert(Score {
            elo: 1000.0,
            ..Score::default()
        });
        sw.wins += 1;
        sw.elo += delta;
        let sl = by.entry(l.clone()).or_insert(Score {
            elo: 1000.0,
            ..Score::default()
        });
        sl.losses += 1;
        sl.elo -= delta;
    }
    let mut models: Vec<Value> = by
        .into_iter()
        .map(|(m, sc)| {
            let n = sc.wins + sc.losses;
            json!({"model": m, "wins": sc.wins, "losses": sc.losses,
                   "win_rate": if n > 0 { (sc.wins as f64 / n as f64 * 1000.0).round() / 1000.0 } else { 0.0 },
                   "elo": sc.elo.round()})
        })
        .collect();
    models.sort_by(|a, b| {
        b["elo"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&a["elo"].as_f64().unwrap_or(0.0))
            .then_with(|| a["model"].as_str().cmp(&b["model"].as_str()))
    });
    json!({"models": models, "picks": picks})
}

// ------------------------------------------------------------------------------------------------ picking

/// What the owner said about a prompt's answers.
#[derive(Debug, Clone, Default)]
pub struct Pick {
    pub chosen: i64,
    /// The worst; None only when the owner edited the best (the original is the rejected one then).
    pub rejected: Option<i64>,
    /// The best answer as the owner rewrote it.
    pub edited: Option<String>,
    /// What's wrong with the worst: kept on it, and (with `rewrite`) it goes back to its model.
    pub feedback: Option<String>,
    pub via: String,
}

/// A pick put in: the owner's edit kept as an answer, the pick kept, the rows put in both datasets. The pick's
/// id, the rows, and the answer to send back for a rewrite (the rejected one, when there was feedback).
pub fn pick(st: &Store, prompt: i64, p: &Pick) -> Result<Value> {
    let pr = prompt_row(st, prompt)?;
    let shown: Vec<i64> = showing(st, prompt)?
        .iter()
        .filter_map(|a| int(a, "id"))
        .collect();
    if shown.is_empty() {
        return Err(value_error(format!(
            "prompt {prompt} has nothing to pick between now"
        )));
    }
    if !shown.contains(&p.chosen) {
        return Err(value_error(format!(
            "answer {} isn't one of prompt {prompt}'s answers on the page",
            p.chosen
        )));
    }
    if let Some(r) = p.rejected {
        if r == p.chosen {
            return Err(value_error("the best and the worst are one answer"));
        }
        if !shown.contains(&r) {
            return Err(value_error(format!(
                "answer {r} isn't one of prompt {prompt}'s answers on the page"
            )));
        }
    }
    let edited = p.edited.as_deref().map(str::trim).filter(|e| !e.is_empty());
    let original = answer_row(st, p.chosen)?;
    let edited = edited.filter(|e| *e != text(&original, "text").trim());
    // two answers on the page: the other one is the worst unless the owner said otherwise
    let rejected = p.rejected.or_else(|| {
        (shown.len() == 2)
            .then(|| shown.iter().copied().find(|x| *x != p.chosen))
            .flatten()
    });
    if rejected.is_none() && edited.is_none() {
        return Err(value_error(
            "pick the worst answer too (or edit the best one)",
        ));
    }
    let chosen = match edited {
        Some(e) => put_answer(st, prompt, e, "owner", "", Some(p.chosen), "edited")?,
        None => p.chosen,
    };
    if let (Some(r), Some(f)) = (rejected, p.feedback.as_deref().map(str::trim))
        && !f.is_empty()
    {
        in_txn(st, |db| {
            db.execute(
                "UPDATE prefer_answers SET feedback = ? WHERE id = ?",
                &[t(f), i(r)],
            )
        })?;
    }
    let via = if p.via == "page" { "page" } else { "api" };
    let pick_id = in_txn(st, |db| {
        db.execute(
            "INSERT INTO prefer_picks(prompt_id, chosen_id, rejected_id, edited_from, shown, via, at) VALUES (?, ?, \
             ?, ?, ?, ?, ?)",
            &[
                i(prompt),
                i(chosen),
                rejected.map_or(Py::None, i),
                edited.map_or(Py::None, |_| i(p.chosen)),
                t(&json!(shown).to_string()),
                t(via),
                Py::Float(now()),
            ],
        )
    })?
    .lastrowid;
    let rows = to_datasets(st, &pr, pick_id)?;
    Ok(json!({
        "pick": pick_id,
        "prompt": prompt,
        "chosen": chosen,
        "rejected": rejected,
        "edited": edited.is_some(),
        "rows": rows,
        "rewrite": rejected.filter(|_| p.feedback.as_deref().is_some_and(|f| !f.trim().is_empty())),
    }))
}

/// A prompt set aside (no rows), or back.
pub fn skip(st: &Store, prompt: i64, skipped: bool) -> Result<()> {
    prompt_row(st, prompt)?;
    in_txn(st, |db| {
        db.execute(
            "UPDATE prefer_prompts SET state = ? WHERE id = ?",
            &[t(if skipped { "skipped" } else { "open" }), i(prompt)],
        )
    })?;
    Ok(())
}

/// A pick taken back: its rows out of the drafts (the pick before it, if any, counts again), the owner's edit it
/// made forgotten.
pub fn undo(st: &Store, pick_id: i64) -> Result<Value> {
    if !schema::here(st)? {
        return Err(lookup_error(format!("there's no pick {pick_id}")));
    }
    let k = q(st, "SELECT * FROM prefer_picks WHERE id = ?", &[i(pick_id)])?
        .into_iter()
        .next()
        .ok_or_else(|| lookup_error(format!("there's no pick {pick_id}")))?;
    let prompt = int(&k, "prompt_id").unwrap_or(0);
    let rows = parsed(&k, "rows");
    let digests = |which: &str| -> Vec<String> {
        rows[which]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut dropped = decide(st, SFT, &digests("sft"), false, "the pick was taken back")?;
    dropped += decide(st, DPO, &digests("dpo"), false, "the pick was taken back")?;
    in_txn(st, |db| {
        db.execute("DELETE FROM prefer_picks WHERE id = ?", &[i(pick_id)])?;
        if int(&k, "edited_from").is_some() {
            db.execute(
                "DELETE FROM prefer_answers WHERE id = ? AND how = 'edited'",
                &[k.get("chosen_id")
                    .and_then(Value::as_i64)
                    .map_or(Py::None, i)],
            )?;
        }
        Ok(())
    })?;
    // the pick before (the best it chose) counts again
    if let Some(prev) = q(
        st,
        "SELECT rows FROM prefer_picks WHERE prompt_id = ? ORDER BY id DESC LIMIT 1",
        &[i(prompt)],
    )?
    .first()
    {
        let r = parsed(prev, "rows");
        let back: Vec<String> = r["sft"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        decide(st, SFT, &back, true, "a later pick was taken back")?;
    }
    Ok(json!({"undone": pick_id, "prompt": prompt, "dropped": dropped}))
}

/// Rows of a dataset's draft kept or dropped by digest; how many changed (none when it has no draft).
fn decide(st: &Store, slug: &str, digests: &[String], keep: bool, note: &str) -> Result<usize> {
    use fusion_datasets::store as ds;
    if digests.is_empty() {
        return Ok(0);
    }
    let Some(d) = ds::find(st, slug)? else {
        return Ok(0);
    };
    let Some(v) = ds::versions(st, d.id)?.into_iter().find(|v| !v.frozen()) else {
        return Ok(0);
    };
    let decisions: Vec<ds::Decision> = digests
        .iter()
        .map(|dg| ds::Decision {
            row: dg.clone(),
            keep,
            note: Some(note.to_string()),
        })
        .collect();
    Ok(ds::decide(st, &v, &decisions, None, "owner")?.changed)
}

/// The rows a pick makes, put in the drafts of `prefer-sft` and `prefer-dpo` as kept rows (the prompt's earlier
/// SFT row dropped: the pick's best replaces it), and their digests kept on the pick.
fn to_datasets(st: &Store, pr: &Obj, pick_id: i64) -> Result<Value> {
    use fusion_datasets::rows::{At, Example, Row, Trace};
    use fusion_datasets::store as ds;
    let k = q(st, "SELECT * FROM prefer_picks WHERE id = ?", &[i(pick_id)])?
        .into_iter()
        .next()
        .ok_or_else(|| lookup_error(format!("there's no pick {pick_id}")))?;
    let prompt_id = int(pr, "id").unwrap_or(0);
    let passages = parsed(pr, "passages");
    let Some(resource) = passages
        .as_array()
        .and_then(|a| a.iter().find_map(|p| p["resource"].as_i64()))
    else {
        // a row needs a resource it came from: these passages are of recordings catalogued before resources
        in_txn(st, |db| {
            db.execute(
                "UPDATE prefer_picks SET rows = ? WHERE id = ?",
                &[
                    t(&json!({"sft": [], "dpo": [], "left_out": true}).to_string()),
                    i(pick_id),
                ],
            )
        })?;
        return Ok(json!({"sft": 0, "dpo": 0, "left_out": true}));
    };
    let chosen = answer_row(st, int(&k, "chosen_id").unwrap_or(0))?;
    let mut against: Vec<Obj> = Vec::new();
    if let Some(r) = int(&k, "rejected_id") {
        against.push(answer_row(st, r)?);
    }
    if let Some(o) = int(&k, "edited_from")
        && Some(o) != int(&k, "rejected_id")
    {
        against.push(answer_row(st, o)?);
    }
    let split = match crate::store::split_of(&format!("prefer:{}", text(pr, "topic_ref"))) {
        "test" => "test",
        "val" => "validation",
        _ => "train",
    };
    let base = json!({
        "prompt_id": prompt_id, "pick": pick_id,
        "topic": {"ref": text(pr, "topic_ref"), "text": text(pr, "topic")},
        "prompt_model": text(pr, "model"), "passages": passages, "cites": parsed(pr, "cites"),
    });
    let example = |row: Row, models: &[(&str, String)], dataset: &str| -> Example {
        let mut trace = Trace::default();
        trace.step("prefer.pick@1");
        for (k, m) in models {
            trace.models.insert((*k).to_string(), m.clone());
        }
        let mut e = Example::new(row, At::default(), trace, Some(dataset.to_string()));
        e.split = Some(split.to_string());
        e
    };
    let mut sft_row = Row::new("chat_sft", text(pr, "prompt"), text(&chosen, "text"));
    let mut data = base.clone();
    data["chosen_model"] = json!(text(&chosen, "model"));
    data["chosen_how"] = json!(text(&chosen, "how"));
    sft_row.data = data;
    let sft = vec![example(sft_row, &[("chosen", text(&chosen, "model"))], SFT)];
    let dpo: Vec<Example> = against
        .iter()
        .map(|r| {
            let mut row = Row::new("chat_dpo", text(pr, "prompt"), text(&chosen, "text"));
            let mut data = base.clone();
            data["rejected"] = json!(text(r, "text"));
            data["chosen_model"] = json!(text(&chosen, "model"));
            data["rejected_model"] = json!(text(r, "model"));
            data["chosen_how"] = json!(text(&chosen, "how"));
            data["feedback"] = r.get("feedback").cloned().unwrap_or(Value::Null);
            row.data = data;
            example(
                row,
                &[
                    ("chosen", text(&chosen, "model")),
                    ("rejected", text(r, "model")),
                ],
                DPO,
            )
        })
        .collect();
    let origin = ds::Origin {
        resource_id: resource,
        media_id: None,
        run: None,
        flow: Some(FLOW.into()),
    };
    let fresh_sft = ds::find(st, SFT)?.is_none();
    let fresh_dpo = ds::find(st, DPO)?.is_none();
    let s1 = ds::stage(st, SFT, &sft, &origin, ds::KEPT)?;
    let s2 = if dpo.is_empty() {
        None
    } else {
        Some(ds::stage(st, DPO, &dpo, &origin, ds::KEPT)?)
    };
    describe(
        st,
        SFT,
        fresh_sft,
        "Better answer: chosen answers",
        "Questions about your own archive with the \
        answer you picked as best (or edited) on the Better answer page: the input is the question, the output the \
        answer. For supervised fine-tuning of a chat model.",
        "chat",
    )?;
    describe(
        st,
        DPO,
        fresh_dpo,
        "Better answer: preferred and rejected",
        "Questions about your own archive with \
        the answer you picked as best (output) and one you rejected (data.rejected), from the Better answer page. For \
        preference tuning (DPO).",
        "preference",
    )?;
    let sft_digests: Vec<String> = sft.iter().map(|e| e.digest.clone()).collect();
    let dpo_digests: Vec<String> = dpo.iter().map(|e| e.digest.clone()).collect();
    // the prompt's earlier picks' SFT rows: this pick's best replaces them
    let mut earlier: Vec<String> = Vec::new();
    for r in q(
        st,
        "SELECT rows FROM prefer_picks WHERE prompt_id = ? AND id != ?",
        &[i(prompt_id), i(pick_id)],
    )? {
        if let Some(a) = parsed(&r, "rows")["sft"].as_array() {
            earlier.extend(
                a.iter()
                    .filter_map(Value::as_str)
                    .filter(|d| !sft_digests.iter().any(|x| x == d))
                    .map(str::to_string),
            );
        }
    }
    let replaced = decide(st, SFT, &earlier, false, "a better answer was picked")?;
    // a row already in the draft but dropped (an undone pick picked again) is kept again
    decide(st, SFT, &sft_digests, true, "picked")?;
    decide(st, DPO, &dpo_digests, true, "picked")?;
    in_txn(st, |db| {
        db.execute(
            "UPDATE prefer_picks SET rows = ? WHERE id = ?",
            &[
                t(&json!({"sft": sft_digests, "dpo": dpo_digests}).to_string()),
                i(pick_id),
            ],
        )
    })?;
    Ok(json!({
        "sft": {"dataset": SFT, "version": s1.version, "added": s1.added, "replaced": replaced},
        "dpo": s2.map(|s| json!({"dataset": DPO, "version": s.version, "added": s.added})),
    }))
}

fn describe(
    st: &Store,
    slug: &str,
    fresh: bool,
    title: &str,
    about: &str,
    task: &str,
) -> Result<()> {
    use fusion_datasets::store as ds;
    if !fresh {
        return Ok(());
    }
    if let Some(d) = ds::find(st, slug)? {
        let mut changes = Map::new();
        changes.insert("title".into(), json!(title));
        changes.insert("description".into(), json!(about));
        changes.insert("task".into(), json!(task));
        ds::update(st, d.id, &changes)?;
    }
    Ok(())
}

/// A `prefer-dpo` export row as the preference trainers read it: TRL's `{prompt, chosen, rejected}`, and OpenAI's
/// preference fine-tuning `{input: {messages}, preferred_output, non_preferred_output}`.
pub fn dpo_lines(row: &Value, system: &str) -> Option<(Value, Value)> {
    let prompt = row["input"].as_str().filter(|s| !s.trim().is_empty())?;
    let chosen = row["output"].as_str().filter(|s| !s.trim().is_empty())?;
    let rejected = row["data"]["rejected"]
        .as_str()
        .filter(|s| !s.trim().is_empty())?;
    let mut messages = Vec::new();
    if !system.trim().is_empty() {
        messages.push(json!({"role": "system", "content": system}));
    }
    messages.push(json!({"role": "user", "content": prompt}));
    Some((
        json!({"prompt": prompt, "chosen": chosen, "rejected": rejected}),
        json!({
            "input": {"messages": messages},
            "preferred_output": [{"role": "assistant", "content": chosen}],
            "non_preferred_output": [{"role": "assistant", "content": rejected}],
        }),
    ))
}

// ------------------------------------------------------------------------------------------------ jobs

/// Writing prompts and answers takes a while (a local model, several of them): it runs on a thread of its own, and
/// the page follows it here. Its results are in the catalogue as they come.
#[derive(Clone, Debug)]
pub struct Job {
    pub id: u64,
    pub what: String,
    pub state: String,
    pub done: usize,
    pub total: usize,
    pub result: Value,
    pub error: String,
    pub started: f64,
}

static JOBS: Mutex<Vec<Job>> = Mutex::new(Vec::new());

fn jobs() -> std::sync::MutexGuard<'static, Vec<Job>> {
    JOBS.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn job_list() -> Vec<Value> {
    jobs()
        .iter()
        .rev()
        .take(20)
        .map(|j| {
            json!({"id": j.id, "what": j.what, "state": j.state, "done": j.done, "total": j.total,
                   "result": j.result, "error": j.error, "started": j.started})
        })
        .collect()
}

pub fn running() -> bool {
    jobs().iter().any(|j| j.state == "running")
}

fn update(id: u64, f: impl FnOnce(&mut Job)) {
    if let Some(j) = jobs().iter_mut().find(|j| j.id == id) {
        f(j);
    }
}

/// `work` started on a thread as a job; its id. `notify` hears when it ends.
pub fn start(
    what: &str,
    work: impl FnOnce(&dyn Fn(usize, usize)) -> Result<Value> + Send + 'static,
    notify: Arc<dyn Fn(&Value) + Send + Sync>,
) -> u64 {
    let id = {
        let mut js = jobs();
        let id = js.last().map_or(1, |j| j.id + 1);
        js.push(Job {
            id,
            what: what.to_string(),
            state: "running".into(),
            done: 0,
            total: 0,
            result: Value::Null,
            error: String::new(),
            started: now(),
        });
        let n = js.len();
        if n > 50 {
            js.drain(..n - 50);
        }
        id
    };
    std::thread::spawn(move || {
        let progress = move |d: usize, t: usize| {
            update(id, |j| {
                j.done = d;
                j.total = t;
            });
        };
        let out = work(&progress);
        let ev = match &out {
            Ok(v) => json!({"job": id, "state": "done", "result": v}),
            Err(e) => json!({"job": id, "state": "failed", "error": e.message}),
        };
        update(id, |j| match out {
            Ok(v) => {
                j.state = "done".into();
                j.result = v;
            }
            Err(e) => {
                j.state = "failed".into();
                j.error = e.message;
            }
        });
        notify(&ev);
    });
    id
}
