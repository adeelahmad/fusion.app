//! Agents (`/api/agents…`, ADR-205): a day-to-day job someone hands to Fusion in their own words. An agent is an
//! ordinary workflow, `agent-<name>`, so it runs, waits, asks and shows its history like any other and opens on the
//! canvas; what's its own is three nodes and a plainer page.
//!
//! `agent.look` gathers what's new by rules, the model node says what's worth doing, `agent.plan` checks that by rules,
//! and `agent.do` does it through the app's own routes, so there's nothing an agent can do that a person can't, and
//! each thing it did can be taken back. It never sends anything to anyone: an email it writes stays a draft.
//!
//! What it looks at and how its answer is read are the crate fusion-agents'.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, Method};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use fusion_agents::answer::{self, Act, Plan};
use fusion_agents::gather::{self, Asked, Thing};
use fusion_agents::kept::{self, Did, Kept, Time};
use fusion_agents::one;
use fusion_agents::settings::{self, Agent, first_line};
use fusion_agents::words;
use fusion_calendar::zone;
use fusion_flow::step::{
    Class, Inputs, Readiness, Role, Step, StepCtx, StepEnv, StepOutputs, StepSpec, Values,
};
use fusion_flow::{Flow, Port, PortType, ResourceView, RunId, RunOptions, Scope, StepError};
use fusion_reads::api::Api;
use fusion_steps::decide;
use fusion_steps::files::FlowFiles;
use serde_json::{Value, json};

use crate::added;
use crate::ask::AskState;
use crate::assistant::send;
use crate::calendar::{aside, mine};
use crate::original::Original;

pub const ROUTES: [&str; 10] = [
    "GET /api/agents",
    "POST /api/agents",
    "POST /api/agents/read",
    "GET /api/agents/{id}",
    "PUT /api/agents/{id}",
    "PATCH /api/agents/{id}",
    "DELETE /api/agents/{id}",
    "POST /api/agents/{id}/run",
    "POST /api/agents/{id}/stop",
    "POST /api/agents/{id}/undo",
];

/// How far back a try looks, so there's something to try on.
const TRY_DAYS: f64 = 3.0;
/// How many of the things it said last it's reminded of.
const BEFORE: usize = 5;

const NOT_RUNNING: &str = "Fusion's workflows aren't running yet. Try again in a minute.";

fn now() -> f64 {
    fusion_catalogue::clock::time()
}

fn home() -> PathBuf {
    fusion_reads::api::home(&added::api())
}

// ------------------------------------------------------------------------------------------- looking

/// What a look step's settings say.
struct Look {
    looks: Vec<String>,
    search: String,
    /// It's only worth it when something new came in.
    wait: bool,
    trying: bool,
}

impl Look {
    fn of(p: &Value) -> Look {
        Look {
            looks: list(&p["looks"]),
            search: p["search"].as_str().unwrap_or("").trim().to_string(),
            wait: p["wait"] == json!(true),
            trying: p["try"] == json!(true),
        }
    }

    /// The new things, and since when.
    fn fresh(&self, api: &Arc<Api>, home: &Path, k: &Kept) -> Result<Vec<Thing>, String> {
        let t = now();
        let st = api.store().map_err(|e| e.message)?;
        Ok(gather::fresh(
            &st,
            home,
            &Asked {
                looks: &self.looks,
                from: if self.trying {
                    t - TRY_DAYS * 86_400.0
                } else {
                    k.from(t)
                },
                seen: if self.trying { &[] } else { &k.seen },
                me: &mine(home),
                made: &kept::notes(home),
                orders,
            },
        ))
    }

    /// Whether there's something to look at with nothing new: how things stand, or a search.
    fn stands(&self) -> bool {
        !self.wait
            && (!self.search.is_empty()
                || self
                    .looks
                    .iter()
                    .any(|l| !settings::BRINGS.contains(&l.as_str())))
    }
}

fn list(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_string))
        .collect()
}

/// Whether a workflow whose schedule is due has anything to do: one that waits for something new makes no run until
/// there is some, and one whose AI didn't answer rests before it asks again.
pub fn worth_starting(api: &Arc<Api>, flow: &Flow) -> bool {
    let Some(n) = flow.nodes.iter().find(|n| n.step == "agent.look") else {
        return true;
    };
    let look = Look::of(&n.params);
    if !look.wait {
        return true;
    }
    let home = fusion_reads::api::home(api);
    let k = kept::load(&home, &flow.id);
    if k.since == 0.0 && k.looked == 0.0 {
        // (turned on from the workflows' page: what's there already isn't new)
        if let Err(e) = kept::change(&home, &flow.id, |k| k.since = now()) {
            fusion_reads::logs::warning(&format!("agents: {}: {e}", flow.id));
        }
        return false;
    }
    if k.resting(now()) {
        return false;
    }
    match look.fresh(api, &home, &k) {
        Ok(new) => !new.is_empty(),
        Err(e) => {
            fusion_reads::logs::warning(&format!("agents: {}: {e}", flow.id));
            false
        }
    }
}

/// What agents have to do with one of the app's places (ADR-205), for the mark on its button.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct Area {
    /// New things an agent that's on hasn't looked at yet, each counted once however many agents will.
    pub waiting: u64,
    /// The names of the agents at work there now.
    pub working: Vec<String>,
}

/// The place, by its id in `web/src/shell/places.ts`, of something an agent looks at.
fn place_of(look: &str) -> &'static str {
    match look {
        "email" | "mailings" => "email",
        "calendar" => "calendar",
        "todos" => "todos",
        "dates" => "people",
        "notes" | "documents" | "recordings" | "news" => "docs",
        _ => "automate",
    }
}

/// Whether a text gives an AI orders: by the agents' own rule or by Ask's (ADR-214).
fn orders(text: &str) -> bool {
    gather::gives_orders(text) || fusion_ask::outside::orders(text).is_some()
}

/// The places an agent looks at, each once.
fn places(look: &Look) -> Vec<&'static str> {
    let mut at: Vec<&'static str> = look.looks.iter().map(|l| place_of(l)).collect();
    if at.is_empty() {
        at.push("automate");
    }
    at.sort_unstable();
    at.dedup();
    at
}

/// An agent's name, as the person gave it.
fn named(flow: &str) -> String {
    fusion_flow::runner()
        .and_then(|r| r.flow(flow))
        .map_or_else(|| "An agent".to_string(), |f| f.title)
}

/// How long one answer of [`areas`] is good for: it's asked by every open window.
const AREAS_FOR: Duration = Duration::from_secs(3);

/// What waits for agents and where they're at work, by place. No model is asked; asked again within three seconds it
/// gives the same answer. One that waits for the person's yes is in the approvals, not here.
pub fn areas(api: &Arc<Api>, home: &Path) -> BTreeMap<&'static str, Area> {
    type Last = Option<(Instant, PathBuf, BTreeMap<&'static str, Area>)>;
    static LAST: Mutex<Last> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, of, had)) = last.as_ref()
        && at.elapsed() < AREAS_FOR
        && of == home
    {
        return had.clone();
    }
    let runs = runs();
    let mut out: BTreeMap<&'static str, Area> = BTreeMap::new();
    let mut counted: HashSet<String> = HashSet::new();
    let waits: HashSet<String> = pending(home).into_iter().map(|a| a.flow).collect();
    for f in flows(home) {
        let Some(n) = f.nodes.iter().find(|n| n.step == "agent.look") else {
            continue;
        };
        let look = Look::of(&n.params);
        let going = runs.iter().any(|r| r.flow == f.id && r.finished.is_none());
        if going && !waits.contains(&f.id) {
            for p in places(&look) {
                out.entry(p).or_default().working.push(f.title.clone());
            }
        }
        if !f.enabled {
            continue;
        }
        let k = kept::load(home, &f.id);
        for t in look.fresh(api, home, &k).unwrap_or_default() {
            if counted.insert(t.key.clone()) {
                let of = match t.kind {
                    "email" => "email",
                    _ => "docs",
                };
                out.entry(of).or_default().waiting += 1;
            }
        }
    }
    *last = Some((Instant::now(), home.to_path_buf(), out.clone()));
    out
}

/// The workflow a run is of: what's kept goes by it.
fn flow_of(run: &RunId) -> Result<String, StepError> {
    let r =
        fusion_flow::runner().ok_or_else(|| StepError::transient(NOT_RUNNING).with_kind("host"))?;
    r.run_info(run)
        .map(|i| i.flow)
        .map_err(|e| StepError::transient(e.to_string()).with_kind("host"))
}

fn host(ctx: &StepCtx<'_>) -> Result<(Arc<Api>, PathBuf), StepError> {
    let app = fusion_steps::app_of(ctx.env)
        .ok_or_else(|| StepError::permanent("an agent works in the app").with_kind("host"))?;
    let api = app.api.clone();
    let home = fusion_reads::api::home(&api);
    Ok((api, home))
}

async fn work<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, StepError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| StepError::crash(format!("the step's work stopped: {e}")))?
        .map_err(|e| StepError::transient(e).with_kind("agent"))
}

async fn call(method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
    send(&fusion_actions::Call {
        method: method.into(),
        path: path.into(),
        query: Vec::new(),
        body,
    })
    .await
}

/// What a search of the library brings for its words.
async fn found(words: &str) -> Vec<(String, String)> {
    let got = send(&fusion_actions::Call {
        method: "GET".into(),
        path: "/api/search/all".into(),
        query: vec![("q".into(), words.into()), ("per".into(), "8".into())],
        body: None,
    })
    .await;
    let v = match got {
        Ok(v) => v,
        Err(e) => {
            fusion_reads::logs::warning(&format!("agents: the search was left out: {e}"));
            return Vec::new();
        }
    };
    v["results"]
        .as_array()
        .into_iter()
        .flatten()
        .take(8)
        .map(|r| {
            let words: Vec<String> = r["snippets"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|s| {
                    s["parts"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|p| p["t"].as_str())
                        .collect::<String>()
                })
                .collect();
            (
                r["title"].as_str().unwrap_or("").to_string(),
                words.join(" … "),
            )
        })
        .collect()
}

/// How long what an agent looks at may be, for the AI it asks: what its prompt says around it left out.
fn room(app: &fusion_steps::App, home: &Path, id: &str) -> Option<usize> {
    let f = flow(home, id).ok()?;
    let think = &f.nodes.iter().find(|n| n.step == "llm.prompt")?.params;
    let around = think["prompt"].as_str().unwrap_or_default().chars().count()
        + think["schema"].to_string().chars().count()
        + 200;
    Some(fusion_steps::llm::room(app, think)?.saturating_sub(around))
}

pub struct AgentLook {
    spec: StepSpec,
}

#[async_trait::async_trait]
impl Step for AgentLook {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let (api, home) = host(&ctx)?;
        let flow = flow_of(ctx.run)?;
        let look = Look::of(ctx.params);
        // (the bar shows it at once; while the model thinks, `areas` says where it is)
        let who = named(&flow);
        let _at: Vec<crate::marks::Working> = places(&look)
            .into_iter()
            .map(|p| crate::marks::working(p, &who))
            .collect();
        let most = ctx.params["most"]
            .as_u64()
            .map_or(gather::LONG, |n| n as usize)
            .clamp(2000, 200_000);
        let hits = if look.search.is_empty() {
            Vec::new()
        } else {
            found(&look.search).await
        };
        let app = fusion_steps::app_of(ctx.env).cloned();
        // (Fusion's own AI is asked about each thing by itself, so what it reads at once doesn't matter)
        let singly = !look.stands() && one_at_a_time(&home, &flow).is_some();
        let got = work(move || {
            // (more than its AI can read at once would stop it; what's left out comes the next time)
            let most = app
                .filter(|_| !singly)
                .and_then(|app| room(&app, &home, &flow))
                .map_or(most, |r| most.min(r.max(2000)));
            let k = kept::load(&home, &flow);
            let new = look.fresh(&api, &home, &k)?;
            if new.is_empty() && !look.stands() && !look.trying {
                kept::change(&home, &flow, |k| k.looked = now())?;
                return Ok(None);
            }
            if !look.trying {
                kept::change(&home, &flow, |k| {
                    k.tries += 1;
                    k.tried = now();
                })?;
            }
            let before: Vec<String> = k
                .times
                .iter()
                .rev()
                .filter(|t| !t.trial && !t.title.is_empty())
                .take(BEFORE)
                .map(|t| t.title.clone())
                .collect();
            let (me, made) = (mine(&home), kept::notes(&home));
            let asked = Asked {
                looks: &look.looks,
                from: 0.0,
                seen: &[],
                me: &me,
                made: &made,
                orders,
            };
            gather::look(&api, &home, &asked, &new, &hits, &before, most)
                .map(|mut l| {
                    // (what would pass for the end of a message, or for the model's own words, is broken up)
                    l.text = fusion_ask::outside::neutral(&l.text).into_owned();
                    Some(l)
                })
                .map_err(|e| e.message)
        })
        .await?;
        Ok(match got {
            // nothing new: the nodes after it are left out
            None => StepOutputs::default()
                .value("text", Value::Null)
                .value("seen", Value::Null),
            Some(l) => StepOutputs::default().value("text", json!(l.text)).value(
                "seen",
                json!({"things": l.things, "left": l.left, "held": l.held}),
            ),
        })
    }
}

// ------------------------------------------------------------------------------------------- deciding

pub struct AgentPlan {
    spec: StepSpec,
}

/// The agent, when its AI is one of Fusion's own and it only looks at things that come in: it's asked about one at a
/// time then (`fusion_agents::one`). None: its AI answers over everything at once, or it was changed on the canvas.
fn one_at_a_time(home: &Path, id: &str) -> Option<Agent> {
    let f = serde_json::to_value(flow(home, id).ok()?).ok()?;
    let a = Agent::of(&f)?.ok()?;
    if !a.singly() {
        return None;
    }
    let cfg = added::api().cfg().ok()?;
    let c = fusion_steps::llm::choose(&cfg, home, &json!({"endpoint": a.endpoint})).ok()?;
    (c.provider == fusion_reads::llm::BUILTIN).then_some(a)
}

/// The most a few words take, in tokens.
const FEW: i64 = 80;
/// How sure the deciding model is of a letter that's what the job is about.
const SURE: f64 = 0.47;

/// Fusion's own models, asked one small thing at a time.
struct OwnModels {
    model: Arc<Mutex<fusion_steps::llm::Model>>,
    cache: PathBuf,
    stop: tokio_util::sync::CancellationToken,
    rt: tokio::runtime::Handle,
}

fn few_words(
    model: &Mutex<fusion_steps::llm::Model>,
    said: &[(&str, String)],
) -> Result<String, StepError> {
    let messages: Vec<_> = said
        .iter()
        .map(|(who, what)| {
            let what = fusion_ask::outside::neutral(what).into_owned();
            fusion_steps::llm::message(who, what)
        })
        .collect();
    let mut m = model.lock().unwrap_or_else(PoisonError::into_inner);
    m.chat_up_to(&messages, FEW, "an agent").map(|r| r.0)
}

impl OwnModels {
    /// How likely a letter is `this`, and each of the `others`.
    fn likely(&self, letter: &str, this: &str, others: &[String]) -> Result<Vec<f64>, StepError> {
        if self.stop.is_cancelled() {
            return Err(StepError::cancelled());
        }
        let mut kinds = serde_json::Map::new();
        let named = std::iter::once(this).chain(others.iter().map(String::as_str));
        for k in std::iter::once("something else").chain(named) {
            kinds.insert(k.to_string(), json!(""));
        }
        let wrong = |e: String| StepError::transient(e).with_kind("agent");
        let q = decide::question_of(
            "The job",
            &json!({"type": "choice", "instructions": "What is this email about?", "criteria": kinds}),
        )
        .map_err(wrong)?;
        let d = decide::decide(
            &self.cache,
            &decide::About::Text(letter.to_string()),
            std::slice::from_ref(&q),
            decide::By::Gliner,
        )
        .map_err(|e| wrong(e.0))?;
        Ok(d.into_iter()
            .next()
            .map(|d| d.p.into_iter().skip(1).collect())
            .unwrap_or_default())
    }
}

impl one::Reader for OwnModels {
    type Error = StepError;

    fn ask(&mut self, said: &[(&'static str, String)]) -> Result<String, StepError> {
        if self.stop.is_cancelled() {
            return Err(StepError::cancelled());
        }
        few_words(&self.model, said)
    }

    fn is(&mut self, letter: &str, this: &str, others: &[String]) -> Result<bool, StepError> {
        let p = self.likely(letter, this, &[])?;
        if p.first().is_none_or(|p| *p < SURE) {
            return Ok(false);
        }
        if others.is_empty() {
            return Ok(true);
        }
        // (what the job says to skip only takes away: beside it, a letter that's right is a little less so)
        let p = self.likely(letter, this, others)?;
        let first = p.first().copied().unwrap_or(0.0);
        Ok(p.iter().all(|x| *x <= first))
    }

    fn draft(&mut self, letter: i64) -> Result<one::Draft, StepError> {
        let (model, stop) = (self.model.clone(), self.stop.clone());
        // (why it stopped, as the engine takes it: whether to try again is in it)
        let why: Arc<Mutex<Option<StepError>>> = Arc::default();
        let kept = why.clone();
        let few = move |how: String,
                        over: String|
              -> std::pin::Pin<
            Box<dyn Future<Output = Result<String, Value>> + Send>,
        > {
            let (model, stop, kept) = (model.clone(), stop.clone(), kept.clone());
            Box::pin(async move {
                let said = if stop.is_cancelled() {
                    Err(StepError::cancelled())
                } else {
                    few_words(&model, &[("system", how), ("user", over)])
                };
                said.map_err(|e| {
                    let v = json!({"status": "failed", "message": e.message});
                    *kept.lock().unwrap_or_else(PoisonError::into_inner) = Some(e);
                    v
                })
            })
        };
        match self
            .rt
            .block_on(crate::mail_answer::for_agent(letter, &few))
        {
            Ok(None) => Ok(one::Draft::Nobody),
            Ok(Some((text, false))) => Ok(one::Draft::Written(text)),
            Ok(Some((hello, true))) => Ok(one::Draft::Open(hello)),
            Err(v) => Err(why
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
                .unwrap_or_else(|| {
                    StepError::transient(v["message"].as_str().unwrap_or("It stopped part way."))
                        .with_kind("agent")
                })),
        }
    }
}

/// "Ask a model" (`llm.prompt`), which asks for an agent one thing at a time when its AI is Fusion's own.
struct Think {
    inner: Arc<dyn Step>,
}

/// Counts up when what's asked one at a time changes, so an answer kept from before isn't taken.
const ASKED: u32 = 1;

#[async_trait::async_trait]
impl Step for Think {
    fn spec(&self) -> &StepSpec {
        self.inner.spec()
    }

    fn fitted(&self, params: &Value) -> Option<Arc<dyn Step>> {
        self.inner.fitted(params)
    }

    fn ready(&self, env: &StepEnv) -> Readiness {
        self.inner.ready(env)
    }

    fn memory_mb(&self, params: &Value) -> Option<u64> {
        self.inner.memory_mb(params)
    }

    fn lane(&self, params: &Value) -> String {
        self.inner.lane(params)
    }

    fn memo_extra(
        &self,
        params: &Value,
        resource: &ResourceView,
        inputs: &Values,
        env: &StepEnv,
    ) -> Option<Value> {
        let more = self.inner.memo_extra(params, resource, inputs, env);
        if params["system"] == settings::SYSTEM {
            return Some(json!({"model": more, "asked": ASKED}));
        }
        more
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        if ctx.params["system"] == settings::SYSTEM {
            // (nothing new: nothing to ask, and the nodes after it are left out)
            if inputs.get("text").is_none_or(Value::is_null) {
                return Ok(StepOutputs::default().value("json", Value::Null));
            }
            let (_, home) = host(&ctx)?;
            let flow = flow_of(ctx.run)?;
            if let Some(agent) = one_at_a_time(&home, &flow) {
                return singly(&ctx, agent).await;
            }
        }
        self.inner.run(ctx, inputs).await
    }
}

/// What "Look at your things" put out in this run: the things it's about.
fn looked_at(run: &RunId) -> Option<Value> {
    let runner = fusion_flow::runner()?;
    let of = fusion_flow::ItemFilter {
        node: Some("look".into()),
        ..Default::default()
    };
    let item = runner.items(run, &of, None, 1).ok()?.first()?.id;
    let v = runner.item_values(run, item).ok()?;
    Some(v["outputs"]["seen"].clone()).filter(Value::is_object)
}

/// An answer in the shape a model gives over everything, made one thing and one question at a time.
async fn singly(ctx: &StepCtx<'_>, agent: Agent) -> Result<StepOutputs, StepError> {
    let (api, home) = host(ctx)?;
    let seen = looked_at(ctx.run).ok_or_else(|| {
        StepError::permanent("What it looked at isn't kept with this run any more. Run it again.")
            .with_kind("agent")
    })?;
    let app = fusion_steps::app_of(ctx.env)
        .cloned()
        .ok_or_else(|| StepError::permanent("an agent works in the app").with_kind("host"))?;
    let (stop, rt) = (ctx.cancel.clone(), tokio::runtime::Handle::current());
    let (things, _) = kept::shown(&seen);
    tokio::task::spawn_blocking(move || {
        let params = json!({"endpoint": agent.endpoint, "temperature": 0});
        let model = fusion_steps::llm::Model::for_node(&app, &params)?;
        let mut r = OwnModels {
            model: Arc::new(Mutex::new(model)),
            cache: decide::cache_of(&api),
            stop,
            rt,
        };
        let me = fusion_mail::settings::load(&home)
            .accounts
            .iter()
            .find_map(|a| a.from_name.split_whitespace().next().map(str::to_string))
            .unwrap_or_default();
        let job = one::Job {
            about: &agent.about,
            may: &agent.may,
            me: &me,
            today: zone::today(zone::here()),
        };
        let mut words = |t: &Value| {
            let kind = t["kind"].as_str().unwrap_or_default();
            let said = api
                .store()
                .and_then(|st| gather::said(&st, &home, kind, t["id"].as_i64().unwrap_or(0)));
            match said {
                Ok(w) if !orders(&w) => w,
                Ok(_) => String::new(),
                Err(e) => {
                    fusion_reads::logs::warning(&format!("agents: left out: {}", e.message));
                    String::new()
                }
            }
        };
        let v = one::go(&job, &things, &mut words, &mut r)?;
        let m = r.model.lock().unwrap_or_else(PoisonError::into_inner);
        let mut out = StepOutputs::default()
            .value("text", json!(v.to_string()))
            .value("model", m.about())
            .value("json", v);
        out.cost = m.cost();
        Ok(out)
    })
    .await
    .map_err(|e| StepError::crash(format!("the step's work stopped: {e}")))?
}

fn tell(home: &Path, flow: &str, run: &str, title: &str, body: &str) {
    let data = json!({"title": title, "body": body, "link": format!("/agents/{flow}"), "key": format!("agent:{run}")});
    fusion_reads::notify::post(home, "agent", &data.to_string());
}

#[async_trait::async_trait]
impl Step for AgentPlan {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let (_, home) = host(&ctx)?;
        let flow = flow_of(ctx.run)?;
        let run = ctx.run.0.clone();
        let may = list(&ctx.params["may"]);
        let asks = ctx.params["asks"] == json!(true);
        let trying = ctx.params["try"] == json!(true);
        let seen = inputs.get("seen").cloned().unwrap_or(Value::Null);
        let answer = inputs.get("answer").cloned().unwrap_or(Value::Null);
        let (plan, words) = work(move || {
            let (things, keys) = kept::shown(&seen);
            let held: Vec<String> = seen["held"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|h| h[1].as_str().map(str::to_string))
                .collect();
            let today = zone::today(zone::here());
            let plan = answer::read(&answer, &may, &things, today);
            let count = things.len();
            kept::change(&home, &flow, |k| {
                if !trying {
                    k.see(keys);
                    (k.looked, k.tries, k.tried) = (now(), 0, 0.0);
                }
                let t = k.time(&run, now());
                t.title = plan.title.clone();
                t.message = plan.message.clone();
                t.things = count;
                t.held = held;
                t.trial = trying;
                t.asked = asks && !trying && !plan.acts.is_empty();
                t.would = if trying {
                    plan.acts.iter().map(|a| a.whole(today)).collect()
                } else {
                    Vec::new()
                };
            })?;
            if trying || plan.nothing() {
                return Ok((Value::Null, Value::Null));
            }
            if asks && plan.acts.is_empty() {
                // (only something to say: nothing to ask about)
                if may.iter().any(|m| m == "tell") {
                    tell(&home, &flow, &run, &plan.title, &plan.message);
                }
                return Ok((Value::Null, Value::Null));
            }
            Ok((json!(plan), json!(plan.text(today))))
        })
        .await?;
        Ok(StepOutputs::default()
            .value("plan", plan)
            .value("text", words))
    }
}

// ------------------------------------------------------------------------------------------- doing

pub struct AgentDo {
    spec: StepSpec,
}

fn html(text: &str) -> String {
    text.split("\n\n")
        .map(|p| {
            let p = p
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('\n', "<br>");
            format!("<div>{p}</div>")
        })
        .collect::<Vec<_>>()
        .join("<div><br></div>")
}

/// The note its notes go in, made when there's none.
async fn new_parent(home: &Path, flow: &str, title: &str) -> Result<String, String> {
    let v = call("POST", "/api/my-notes", Some(json!({"title": title}))).await?;
    let r = v["ref"]
        .as_str()
        .ok_or("The note wasn't made.")?
        .to_string();
    let keep = r.clone();
    kept::change(home, flow, move |k| k.note = keep)?;
    Ok(r)
}

async fn write_note(
    home: &Path,
    flow: &str,
    name: &str,
    plan: &Plan,
    text: &str,
) -> Result<(String, String), String> {
    let day = zone::local(zone::here(), zone::now())
        .format("%-d %B %Y")
        .to_string();
    let title = if plan.title.is_empty() {
        day
    } else {
        format!("{}, {day}", plan.title)
    };
    let within = |p: String| json!({"title": title, "text": text, "parent": p});
    let had = kept::load(home, flow).note;
    let mut made = Err(String::new());
    if !had.is_empty() {
        made = call("POST", "/api/my-notes", Some(within(had))).await;
    }
    if made.is_err() {
        // (the first time, or the note was thrown away)
        let p = new_parent(home, flow, name).await?;
        made = call("POST", "/api/my-notes", Some(within(p))).await;
    }
    let r = made?["ref"]
        .as_str()
        .ok_or("The note wasn't made.")?
        .to_string();
    Ok((r, title))
}

/// One thing done: its id there and where it is. None: it was there already.
async fn done(
    home: &Path,
    flow: &str,
    name: &str,
    plan: &Plan,
    a: &Act,
    words: String,
) -> Result<Option<Did>, String> {
    let text = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    };
    let did = |what: &str, id: String, href: String| {
        Some(Did {
            what: what.into(),
            id,
            words: words.clone(),
            href,
            ..Did::default()
        })
    };
    Ok(match a {
        Act::Todo { text: t, due } => {
            let there = call("GET", "/api/todos", None).await?;
            let rows = there["todos"].as_array().or(there.as_array());
            let same = |x: &Value| {
                x["done"].as_f64().is_none()
                    && x["done"] != json!(true)
                    && x["text"]
                        .as_str()
                        .is_some_and(|x| x.eq_ignore_ascii_case(t))
            };
            if rows.is_some_and(|r| r.iter().any(same)) {
                return Ok(None);
            }
            let v = call(
                "POST",
                "/api/todos",
                Some(json!({"text": t, "due": (!due.is_empty()).then_some(due), "by": name})),
            )
            .await?;
            {
                let id = text(&v["id"]);
                let href = format!("/todos/{id}");
                did("todo", id, href)
            }
        }
        Act::Note { text: t } => {
            let (r, _) = write_note(home, flow, name, plan, t).await?;
            let href = format!("/notes/{r}");
            did("note", r, href)
        }
        Act::Draft {
            about,
            to,
            subject,
            text: t,
            ..
        } => {
            let body = match about {
                Some(id) => json!({"mode": "reply", "about": id, "html": html(t)}),
                None => json!({"mode": "new", "to": to, "subject": subject, "html": html(t)}),
            };
            let v = call("POST", "/api/mail/drafts", Some(body)).await?;
            did("draft", text(&v["id"]), "/inbox?view=drafts".into())
        }
        Act::Event {
            title,
            start,
            end,
            place,
        } => {
            let day = start.get(..10).unwrap_or("");
            let v = call(
                "POST",
                "/api/calendar/events",
                Some(
                    json!({"title": title, "start": start, "end": end, "place": place,
                            "notes": format!("Added by {name}")}),
                ),
            )
            .await?;
            did(
                "event",
                text(&v["event"]["id"]),
                format!("/calendar?day={day}"),
            )
        }
        Act::Tag { resource, tag, .. } => {
            call(
                "POST",
                &format!("/api/resources/x{resource}/tags"),
                Some(json!({"add": [tag]})),
            )
            .await?;
            did(
                "tag",
                format!("x{resource} {tag}"),
                format!("/resource/x{resource}"),
            )
        }
    })
}

#[async_trait::async_trait]
impl Step for AgentDo {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let (_, home) = host(&ctx)?;
        let flow = flow_of(ctx.run)?;
        let run = ctx.run.0.clone();
        let plan: Plan = inputs
            .get("plan")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|e| {
                StepError::permanent(format!("plan: what Check its answer puts out ({e})"))
                    .with_kind("plan")
            })?
            .unwrap_or_default();
        let name = named(&flow);
        let today = zone::today(zone::here());
        // what an earlier try of this run did isn't done again
        let mut all: Vec<Option<Did>> = ctx
            .checkpoint
            .load()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        for a in plan.acts.iter().skip(all.len()) {
            if ctx.cancel.is_cancelled() {
                break;
            }
            let words = a.words(today);
            let _at = crate::marks::working(
                match a.kind() {
                    "todo" => "todos",
                    "draft" => "email",
                    "event" => "calendar",
                    _ => "docs",
                },
                &name,
            );
            let d = match done(&home, &flow, &name, &plan, a, words.clone()).await {
                Ok(d) => d,
                Err(e) => Some(Did {
                    what: a.kind().into(),
                    words,
                    error: Some(e),
                    ..Did::default()
                }),
            };
            all.push(d);
            ctx.checkpoint.save(&json!(all))?;
        }
        let went: Vec<Act> = plan
            .acts
            .iter()
            .zip(&all)
            .filter(|(_, d)| d.as_ref().is_some_and(|d| d.error.is_none()))
            .map(|(a, _)| a.clone())
            .collect();
        let did: Vec<Did> = all.into_iter().flatten().collect();
        let failed = did.iter().filter(|d| d.error.is_some()).count();
        let keep = did.clone();
        let (h, f, r) = (home.clone(), flow.clone(), run.clone());
        let asked = work(move || {
            kept::change(&h, &f, |k| {
                let t = k.time(&r, now());
                t.did = keep;
                t.asked
            })
        })
        .await?;
        let tells = ctx.params["tell"] != json!(false);
        // (after a yes, the person knows)
        if tells && !asked {
            let title = if plan.title.is_empty() {
                name.clone()
            } else {
                plan.title.clone()
            };
            let mut body = plan.message.clone();
            if !went.is_empty() {
                let sep = if body.is_empty() { "" } else { "\n" };
                body.push_str(&format!("{sep}Added: {}.", answer::count(&went)));
            }
            tell(&home, &flow, &run, &title, &body);
        }
        let out = json!({"title": plan.title, "message": plan.message, "did": did});
        if failed > 0 {
            ctx.log(
                "warn",
                "some of it couldn't be done",
                json!({"failed": failed}),
            );
        }
        Ok(StepOutputs::default()
            .value("message", json!(plan.message))
            .value("did", out))
    }
}

/// The nodes, for the app's catalogue.
pub fn steps() -> Vec<Arc<dyn Step>> {
    let think = fusion_steps::llm::steps()
        .into_iter()
        .find(|s| s.spec().kind == "llm.prompt")
        .map(|inner| Arc::new(Think { inner }) as Arc<dyn Step>);
    let names = |all: &[(&str, &str, &str)]| -> Value {
        all.iter()
            .map(|(id, name, _)| ((*id).to_string(), json!(name)))
            .collect::<serde_json::Map<String, Value>>()
            .into()
    };
    let ids = |all: &[(&str, &str, &str)]| -> Vec<String> {
        all.iter().map(|x| x.0.to_string()).collect()
    };
    let tries = json!({"type": "boolean", "default": false, "title": "Try it out",
                       "description": "Nothing is done and nothing is remembered; its page says what it would have done"});
    let mut all: Vec<Arc<dyn Step>> = vec![
        Arc::new(AgentLook {
            spec: StepSpec::new("agent.look", 1, Class::Io)
                .title("Look at your things")
                .doc(
                    "What's new in your email, documents, recordings and notes since the last time, and what's on your \
                     calendar and to-do list, in words for a model to read. No AI is used. With nothing new, the nodes \
                     after it are left out.",
                )
                .group("ai")
                .role(Role::Query)
                .output(Port::new("text", PortType::Text).doc("all of it in words, each thing with a mark like [e1]"))
                .output(Port::new("seen", PortType::Json).doc("what each mark is, for Check the answer"))
                .params(json!({"type": "object", "properties": {
                    "looks": {"type": "array", "items": {"type": "string", "enum": ids(&settings::LOOKS), "x-names": names(&settings::LOOKS)},
                              "default": ["email", "calendar", "todos"], "title": "What it looks at"},
                    "search": {"type": "string", "default": "", "title": "Also search for",
                               "description": "Words it looks up in your library each time"},
                    "wait": {"type": "boolean", "default": false, "title": "Only when something new came in",
                             "description": "On a schedule, no run is made until there is something new"},
                    "most": {"type": "integer", "default": gather::LONG, "minimum": 2000, "maximum": 200_000, "title": "Most characters",
                             "description": "How much a model is given at a time; the rest waits for the next time"},
                    "try": tries.clone()
                }}))
                .memo(false),
        }),
        Arc::new(AgentPlan {
            spec: StepSpec::new("agent.plan", 1, Class::Io)
                .title("Check the answer")
                .doc(
                    "Reads what a model answered and keeps only what the agent may do, about things it was shown, with \
                     days that make sense. With nothing left to do, the nodes after it are left out.",
                )
                .group("ai")
                .role(Role::Control)
                .input(Port::new("answer", PortType::Json).doc("the model's answer"))
                .input(Port::new("seen", PortType::Json).doc("from Look at your things"))
                .output(Port::new("plan", PortType::Json).doc("what to do, for Do it"))
                .output(Port::new("text", PortType::Text).doc("the same in words, to say yes or no to"))
                .params(json!({"type": "object", "properties": {
                    "may": {"type": "array", "items": {"type": "string", "enum": ids(&settings::POWERS), "x-names": names(&settings::POWERS)},
                            "default": ["tell"], "title": "What it may do"},
                    "asks": {"type": "boolean", "default": false, "title": "It asks first",
                             "description": "An approval comes after this: something it only wants to say is said without one"},
                    "try": tries
                }}))
                .memo(false),
        }),
        Arc::new(AgentDo {
            spec: StepSpec::new("agent.do", 1, Class::Io)
                .title("Do it")
                .doc(
                    "Adds the to-dos, notes, events and tags, and writes the draft emails. Nothing is sent to anyone, and \
                     everything can be undone on the agent's page.",
                )
                .group("ai")
                .role(Role::Output)
                .input(Port::new("plan", PortType::Json).doc("from Check the answer"))
                .output(Port::new("message", PortType::Text).doc("what it had to say"))
                .output(Port::new("did", PortType::Json).doc("what it did: {title, message, did}"))
                .params(json!({"type": "object", "properties": {
                    "tell": {"type": "boolean", "default": true, "title": "Tell me",
                             "description": "In the bell and, if you chose that, on your phone"}
                }}))
                .memo(false),
        }),
    ];
    all.extend(think);
    all
}

// ------------------------------------------------------------------------------------------- the routes

pub fn router(state: AskState) -> Router<Original> {
    Router::new()
        .route("/api/agents", get(all).post(create))
        .route("/api/agents/read", post(read))
        .route(
            "/api/agents/{id}",
            get(one).put(edit).patch(turn).delete(remove),
        )
        .route("/api/agents/{id}/run", post(run))
        .route("/api/agents/{id}/stop", post(stop))
        .route("/api/agents/{id}/undo", post(undo))
        .with_state(state)
}

fn problems(p: &[fusion_flow::Problem]) -> String {
    p.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

/// Saved as any workflow is: checked, a file, and loaded.
fn save(home: &Path, v: &Value) -> Result<Flow, String> {
    let f = Flow::from_json(&v.to_string()).map_err(|p| problems(&p))?;
    let r = fusion_flow::runner().ok_or(NOT_RUNNING)?;
    let bad = r.validate(&f);
    if !bad.is_empty() {
        return Err(problems(&bad));
    }
    let f = FlowFiles::for_home(home).save(&f)?;
    r.put_flow(f.clone()).map_err(|p| problems(&p))?;
    Ok(f)
}

fn flow(home: &Path, id: &str) -> Result<Flow, String> {
    let gone = "That agent isn't there any more.";
    if !id.starts_with(settings::PREFIX) {
        return Err(gone.into());
    }
    match FlowFiles::for_home(home).read(id) {
        Some(Ok(f)) => Ok(f),
        Some(Err(p)) => Err(problems(&p)),
        None => Err(gone.into()),
    }
}

/// Why the AI it would ask can't be asked, in words; empty when it can.
fn no_ai(home: &Path, endpoint: &str) -> String {
    let api = added::api();
    let Ok(cfg) = api.cfg() else {
        return String::new();
    };
    let p = if endpoint.is_empty() {
        json!({})
    } else {
        json!({"endpoint": endpoint})
    };
    match fusion_steps::llm::choose(&cfg, home, &p).and_then(|c| c.client()) {
        Ok(_) => String::new(),
        Err(e) => e.message,
    }
}

/// The runs of each agent, the newest first.
/// The agents' workflows.
fn flows(home: &Path) -> Vec<Flow> {
    FlowFiles::for_home(home)
        .list()
        .into_iter()
        .filter_map(|l| l.flow.ok())
        .filter(|f| f.id.starts_with(settings::PREFIX))
        .collect()
}

fn runs() -> Vec<fusion_flow::RunInfo> {
    fusion_flow::runner()
        .and_then(|r| r.runs(400).ok())
        .unwrap_or_default()
}

/// Whether a run failed, or a node of it did: the rest of it is done then, and nothing came of it.
fn went_wrong(r: &fusion_flow::RunInfo) -> bool {
    r.state == "failed"
        || r.finished.is_some()
            && r.counts.as_object().is_some_and(|nodes| {
                nodes
                    .values()
                    .any(|n| n["failed"].as_i64().is_some_and(|n| n > 0))
            })
}

/// What the node that failed said.
fn why(r: &fusion_flow::RunInfo) -> Option<String> {
    let of = fusion_flow::ItemFilter {
        states: vec![fusion_flow::ItemState::Failed],
        ..Default::default()
    };
    let run = fusion_flow::RunId(r.id.clone());
    let items = fusion_flow::runner()?.items(&run, &of, None, 1).ok()?;
    items.into_iter().next()?.error
}

/// How it stands: `off`, `on`, `working`, `waiting` (for a yes) or `stuck`.
fn standing(f: &Flow, runs: &[fusion_flow::RunInfo], waits: Option<i64>) -> (String, Value) {
    let mut own = runs.iter().filter(|r| r.flow == f.id);
    let last = own.next();
    let going = last.is_some_and(|r| r.finished.is_none());
    let error = last.filter(|r| went_wrong(r)).map(
        |r| json!({"run": r.id, "at": r.finished, "error": r.error.clone().or_else(|| why(r))}),
    );
    let state = if waits.is_some() {
        "waiting"
    } else if going {
        "working"
    } else if error.is_some() {
        "stuck"
    } else if f.enabled {
        "on"
    } else {
        "off"
    };
    (state.into(), error.unwrap_or(Value::Null))
}

fn pending(home: &Path) -> Vec<fusion_steps::approve::Approval> {
    fusion_steps::approve::list(home, Some(fusion_steps::approve::State::Pending), 500)
        .unwrap_or_default()
}

fn time_json(t: &Time, answers: &[fusion_steps::approve::Approval]) -> Value {
    let mut v = json!(t);
    if let Some(a) = answers.iter().find(|a| a.run == t.run) {
        v["approval"] = json!({"id": a.id, "state": a.state.as_str(), "href": a.link()});
    }
    v
}

fn agent_json(home: &Path, f: &Flow, runs: &[fusion_flow::RunInfo], whole: bool) -> Option<Value> {
    let (agent, changed) = match Agent::of(&json!(f))? {
        Ok(a) => (json!(a), Value::Null),
        Err(why) => (Value::Null, json!(why)),
    };
    let about = first_line(agent["about"].as_str().unwrap_or(""));
    let k = kept::load(home, &f.id);
    let waits = pending(home).iter().find(|a| a.flow == f.id).map(|a| a.id);
    let (state, error) = standing(f, runs, waits);
    let mut v = json!({
        "id": f.id, "title": f.title, "about": about,
        "on": f.enabled, "agent": agent, "changed": changed, "state": state, "error": error,
        "waits": waits.map(|id| format!("/approvals?id={id}")),
        "looked": (k.looked > 0.0).then_some(k.looked),
        "last": k.times.iter().rev().find(|t| !t.trial),
    });
    if whole {
        let answers = fusion_steps::approve::list(home, None, 500).unwrap_or_default();
        v["times"] = k
            .times
            .iter()
            .rev()
            .map(|t| time_json(t, &answers))
            .collect();
        v["note"] = json!(k.note);
        let endpoint = v["agent"]["endpoint"].as_str().unwrap_or("").to_string();
        v["no_ai"] = json!(no_ai(home, &endpoint));
        // (its job needs the larger one, and it asks the small one)
        let whole = Agent::of(&serde_json::to_value(f).unwrap_or_default())
            .and_then(Result::ok)
            .is_some_and(|a| a.endpoint.is_empty() && !a.singly());
        v["better"] = if whole { ais(home).1 } else { Value::Null };
    }
    Some(v)
}

fn kinds() -> Value {
    let rows = |all: &[(&str, &str, &str)]| -> Vec<Value> {
        all.iter()
            .map(|(id, name, about)| json!({"id": id, "name": name, "about": about}))
            .collect()
    };
    json!({"looks": rows(&settings::LOOKS), "may": rows(&settings::POWERS), "brings": settings::BRINGS,
           "singly": settings::SINGLY})
}

/// The AIs of Fusion's own an agent can be given beside the one in Settings, and which of them to take when that one
/// is the small one and the job is read as a whole: it mixes things up then.
fn ais(home: &Path) -> (Value, Value) {
    let own: Vec<Value> = crate::mine::own_models()
        .into_iter()
        .map(|(id, title, _)| json!({"id": id, "label": title}))
        .collect();
    let small = added::api()
        .cfg()
        .ok()
        .and_then(|cfg| fusion_steps::llm::choose(&cfg, home, &json!({})).ok())
        .is_some_and(|c| {
            c.provider == fusion_reads::llm::BUILTIN
                && ["", fusion_reads::llm::BUILTIN_MODEL].contains(&c.model.as_str())
        });
    let better = crate::ask_model::larger()
        .filter(|_| small)
        .map(|(id, _, _)| id);
    (json!(own), json!(better))
}

/// `GET /api/agents`: `{agents, starters, looks, may, brings, no_ai, ais, better}`.
async fn all(State(s): State<AskState>, m: Method, h: HeaderMap) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(|| {
        let home = home();
        let runs = runs();
        let mut agents: Vec<Value> = flows(&home)
            .iter()
            .filter_map(|f| agent_json(&home, f, &runs, false))
            .collect();
        agents.sort_by_key(|a| a["title"].as_str().unwrap_or("").to_lowercase());
        let mut v = kinds();
        v["agents"] = json!(agents);
        v["starters"] = settings::starters()
            .into_iter()
            .map(|(id, about, a)| json!({"id": id, "about": about, "agent": a}))
            .collect();
        v["no_ai"] = json!(no_ai(&home, ""));
        (v["ais"], v["better"]) = ais(&home);
        v["areas"] = json!(areas(&added::api(), &home));
        Ok(v)
    })
    .await
}

/// `GET /api/agents/{id}`.
async fn one(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let home = home();
        shown(&home, &flow(&home, &id)?)
    })
    .await
}

fn shown(home: &Path, f: &Flow) -> Result<Value, String> {
    agent_json(home, f, &runs(), true).ok_or_else(|| "That workflow isn't an agent.".into())
}

fn asked(body: &Value) -> Result<Agent, String> {
    serde_json::from_value::<Agent>(body.clone())
        .map_err(|e| format!("That isn't an agent: {e}"))?
        .checked()
}

/// `POST /api/agents/read` `{text}`: the agent a sentence asks for, to look over; nothing is saved.
async fn read(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let text = body["text"].as_str().unwrap_or("").trim();
        if text.is_empty() {
            return Err("text: what it should look after".into());
        }
        Ok(json!({"agent": words::read(text).checked()?}))
    })
    .await
}

/// `POST /api/agents` `{title, about, starts, looks, search, may, check, endpoint}`, or `{text}` alone: made, and off.
async fn create(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let home = home();
        let a = match body["text"].as_str().filter(|_| body["about"].is_null()) {
            // (nobody looks this one over first: with the AI that does it well, where there's one)
            Some(t) => {
                let mut a = words::read(t).checked()?;
                if !a.singly() {
                    a.endpoint = ais(&home).1.as_str().unwrap_or_default().to_string();
                }
                a
            }
            None => asked(&body)?,
        };
        let files = FlowFiles::for_home(&home);
        let id = settings::id_for(&a.title, &|id| {
            files.read(id).is_some() || home.join(kept::FOLDER).join(format!("{id}.json")).exists()
        });
        let f = save(&home, &a.flow(&id))?;
        shown(&home, &f)
    })
    .await
}

/// `PUT /api/agents/{id}`: the whole agent again; whether it's on stays.
async fn edit(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let home = home();
        let was = flow(&home, &id)?;
        let before = match Agent::of(&json!(was)) {
            Some(Ok(a)) => a,
            Some(Err(why)) => return Err(why),
            None => return Err("That workflow isn't an agent.".into()),
        };
        let a = asked(&body)?;
        if a.starts.when == "new" && before.starts.when != "new" {
            kept::change(&home, &id, |k| k.since = now())?;
        }
        let mut v = a.flow(&id);
        v["enabled"] = json!(was.enabled);
        let f = save(&home, &v)?;
        shown(&home, &f)
    })
    .await
}

/// `PATCH /api/agents/{id}` `{on}`.
async fn turn(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let home = home();
        let on = body["on"].as_bool().ok_or("on: true or false")?;
        let mut f = flow(&home, &id)?;
        if on && !f.enabled {
            let waits = f
                .nodes
                .iter()
                .any(|n| n.step == "agent.look" && Look::of(&n.params).wait);
            kept::change(&home, &id, |k| {
                // (what came while it was off isn't news to one that waits for news)
                if waits {
                    k.since = now();
                }
                (k.tries, k.tried) = (0, 0.0);
            })?;
        }
        f.enabled = on;
        let f = save(&home, &json!(f))?;
        shown(&home, &f)
    })
    .await
}

/// `DELETE /api/agents/{id}`: it and its history; what it made stays.
async fn remove(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let home = home();
        if !id.starts_with(settings::PREFIX) || !FlowFiles::for_home(&home).remove(&id)? {
            return Err("That agent isn't there any more.".into());
        }
        if let Some(r) = fusion_flow::runner() {
            r.remove_flow(&id);
        }
        kept::forget(&home, &id);
        Ok(json!({"deleted": id}))
    })
    .await
}

/// `POST /api/agents/{id}/run` `{try}`: now, or with `try` only to see what it would do.
async fn run(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        let home = home();
        let f = flow(&home, &id)?;
        let trying = body["try"] == json!(true);
        let mut opts = RunOptions::default();
        for n in &f.nodes {
            let over = match n.step.as_str() {
                "agent.look" | "agent.plan" if trying => json!({"try": true}),
                // (asked for by hand: it says how things are though nothing new came in)
                "agent.look" => json!({"wait": false}),
                _ => continue,
            };
            opts.params.insert(n.id.clone(), over);
        }
        let r = fusion_flow::runner().ok_or(NOT_RUNNING)?;
        let run = r
            .start_run(&id, Scope::None, opts)
            .map_err(|p| problems(&p))?;
        Ok(json!({"run": run.0, "try": trying}))
    })
    .await
}

/// `POST /api/agents/{id}/stop`: stops what it's doing now. It stays on, and works again when it's next due.
async fn stop(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    aside(move || {
        flow(&home(), &id)?;
        let r = fusion_flow::runner().ok_or(NOT_RUNNING)?;
        let mut stopped = 0;
        for x in runs() {
            if x.flow == id && x.finished.is_none() {
                r.cancel(&RunId(x.id)).map_err(|e| e.to_string())?;
                stopped += 1;
            }
        }
        if stopped == 0 {
            return Err("It isn't working now, so there's nothing to stop.".into());
        }
        Ok(json!({"stopped": stopped}))
    })
    .await
}

async fn take_back(d: &Did) -> Result<(), String> {
    let (method, path, body) = match d.what.as_str() {
        "todo" => ("DELETE", format!("/api/todos/{}", d.id), None),
        "note" => ("DELETE", format!("/api/my-notes/{}", d.id), None),
        "draft" => ("DELETE", format!("/api/mail/drafts/{}", d.id), None),
        "event" => ("DELETE", format!("/api/calendar/events/{}", d.id), None),
        "tag" => {
            let (x, tag) = d.id.split_once(' ').ok_or("That tag isn't there.")?;
            (
                "POST",
                format!("/api/resources/{x}/tags"),
                Some(json!({"remove": [tag]})),
            )
        }
        _ => return Err("There's nothing to undo.".into()),
    };
    call(method, &path, body).await.map(|_| ())
}

/// `POST /api/agents/{id}/undo` `{run, n}`: takes back what it did that time; `n`: only that one.
async fn undo(
    State(s): State<AskState>,
    m: Method,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Err(r) = s.guard.check(&m, &h) {
        return r.into_response();
    }
    let home = home();
    let run = body["run"].as_str().unwrap_or("").to_string();
    let only = body["n"].as_u64().map(|n| n as usize);
    let did: Vec<(usize, Did)> = kept::load(&home, &id)
        .times
        .into_iter()
        .find(|t| t.run == run)
        .map(|t| t.did)
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .filter(|(n, d)| only.is_none_or(|o| o == *n) && !d.undone && d.error.is_none())
        .collect();
    let mut back = Vec::new();
    let mut failed = Vec::new();
    for (n, d) in did {
        match take_back(&d).await {
            Ok(()) => back.push(n),
            Err(e) => failed.push(format!("{}: {e}", d.words)),
        }
    }
    aside(move || {
        let undone = back.len();
        kept::change(&home, &id, |k| {
            if let Some(t) = k.times.iter_mut().find(|t| t.run == run) {
                for n in back {
                    if let Some(d) = t.did.get_mut(n) {
                        d.undone = true;
                    }
                }
            }
        })?;
        if undone == 0 {
            return Err(if failed.is_empty() {
                "There's nothing left to undo.".into()
            } else {
                failed.join("\n")
            });
        }
        Ok(json!({"undone": undone, "failed": failed}))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_is_a_workflow_that_reads() {
        let mut cat = fusion_steps::catalog().unwrap();
        for s in steps() {
            cat.register(s).unwrap();
        }
        for (id, _, a) in settings::starters() {
            for check in [false, true] {
                let mut a = a.clone().checked().unwrap();
                a.check = check;
                let v = a.flow(&format!("agent-{id}"));
                let f = Flow::from_json(&v.to_string()).unwrap();
                let bad = f.validate(&cat);
                assert!(bad.is_empty(), "{id}: {bad:?}");
                // (and back, from the file as the engine writes it)
                assert_eq!(Agent::of(&json!(f)).unwrap().unwrap(), a, "{id}");
            }
        }
    }

    #[test]
    fn a_letters_words_are_safe_in_a_page() {
        assert_eq!(
            html("Hi <b>Ann</b>,\nyes\n\nBye & thanks"),
            "<div>Hi &lt;b&gt;Ann&lt;/b&gt;,<br>yes</div><div><br></div><div>Bye &amp; thanks</div>"
        );
    }
}
