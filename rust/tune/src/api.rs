//! `/api/tune…` (ADR-034), behind the API's guard as every route is: listed in rust/app's rust-anything.json and
//! answered by [`route`], which the app adds with `fusion_reads::api::add_handler`. Errors are the API's: ValueError
//! 400, LookupError 404, a name taken 409. GET routes never make the extension's tables.
//!
//! - `GET /api/tune`: the model search by meaning uses, the adapter in use, the answers so far, the adapters.
//! - `GET /api/tune/pairs` (`state` waiting|answered|all, `limit`, `before` an id), `POST /api/tune/pairs` (`{n}`:
//!   pick that many more to ask about, 20 by default).
//! - `POST /api/tune/pairs/{id}/label` (`{label}`: similar, not_similar or skip; undo takes it back).
//! - `/api/same…`: "Same or not?" for faces, voices and pictures ([`crate::same::api`]).
//! - `POST /api/tune/graph` (`{limit}`): the graph's free labels added.
//! - `POST /api/tune/train` (`{name, steps}`): an adapter trained and judged on held-out answers; nothing switches.
//! - `GET /api/tune/adapters`, `POST /api/tune/adapters/{name}/use` (`none`: the model as it is),
//!   `DELETE /api/tune/adapters/{name}`.
//! - `GET /api/tune/labelstudio` (where it is, whether it runs, the login), `PUT /api/tune/labelstudio`
//!   (`{url, token}`: one the owner runs; `{mode: "sandbox"}`: Fusion's own), `POST …/start`, `POST …/stop`,
//!   `POST …/sync` (`{n}`: pairs topped up to `n` waiting, 20 by default, then answers pulled and pairs pushed).
//! - `GET /api/datasets/{id}/versions/{v}/card` (what would go to the Hub: the card, the files, how many rows are
//!   masked), `POST …/publish` (`{repo?, private?}`): a finished version put on the Hub as Parquet.
//! - `GET /api/tune/hub`, `PUT /api/tune/hub` (`{token}`: a Hugging Face write token, checked, kept owner-only),
//!   `POST /api/tune/adapters/{name}/publish` (`{repo, private}`: `<you>/fusion-<name>` and private by default).
//! - `/api/tune/speech…`: the speech model ([`crate::speech::api`]).
//! - `/api/tune/chat…`: a chat model fine-tuned on a dataset version ([`crate::chat`]).
//! - `/api/prefer…`: "Better answer?": prompts and answers from several models, the owner's picks as SFT and DPO
//!   rows ([`crate::prefer::api`]); `GET /api/prefer/leaderboard`, the arena's ranking (ADR-090).
//! - `/api/playground…`: one prompt to up to three models side by side ([`crate::playground`], ADR-090).
//! - `/api/dataset-build…`: Make more on the Datasets page, a model writing new examples ([`crate::build`]).
//! - `/api/learning…`: the learning loop ([`crate::learn::api`], ADR-103).
//! - `/api/topic-data…`: datasets made about topics: the Topics page's word cloud, a topic's page, Generate
//!   ([`crate::topicdata::api`], ADR-092).

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use fusion_config::{PyError, Result};
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::rag;
use serde_json::{Map, Value, json};

use crate::adapter;
use crate::eval;
use crate::fit;
use crate::host;
use crate::labelstudio::{self, Where};
use crate::pick::{self, Ask, Picked, Why};
use crate::sources;
use crate::store::{self, Label, lookup_error, value_error};
use crate::train::{Example, Options};
use crate::{hub, hub_data};

pub const ROUTES: [&str; 19] = [
    "GET /api/tune",
    "GET /api/tune/pairs",
    "POST /api/tune/pairs",
    "POST /api/tune/pairs/{id}/label",
    "POST /api/tune/graph",
    "POST /api/tune/train",
    "GET /api/tune/adapters",
    "POST /api/tune/adapters/{name}/use",
    "DELETE /api/tune/adapters/{name}",
    "GET /api/tune/labelstudio",
    "PUT /api/tune/labelstudio",
    "POST /api/tune/labelstudio/start",
    "POST /api/tune/labelstudio/stop",
    "POST /api/tune/labelstudio/sync",
    "GET /api/tune/hub",
    "PUT /api/tune/hub",
    "POST /api/tune/adapters/{name}/publish",
    "GET /api/datasets/{id}/versions/{v}/card",
    "POST /api/datasets/{id}/versions/{v}/publish",
];

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    let speech = crate::speech::api::ROUTES.contains(&route);
    let same = crate::same::api::ROUTES.contains(&route);
    let chat = crate::chat::ROUTES.contains(&route);
    let prefer = crate::prefer::api::ROUTES.contains(&route);
    let playground = crate::playground::ROUTES.contains(&route);
    let topics = crate::topicdata::api::ROUTES.contains(&route);
    let build = crate::build::ROUTES.contains(&route);
    let learn = crate::learn::api::ROUTES.contains(&route);
    let sets = crate::sets::ROUTES.contains(&route);
    if !ROUTES.contains(&route)
        && !sets
        && !speech
        && !same
        && !chat
        && !prefer
        && !playground
        && !topics
        && !build
        && !learn
    {
        return None;
    }
    // A model, adapter or run about to be used, published or imported: its files moved to the default store (to
    // keep local storage within its limit) come back first.
    if (route.starts_with("POST ") || route.starts_with("PUT ")) && route.contains("{name}") {
        let name = req.param("name");
        if !name.is_empty() && !name.contains(['/', '\\']) && name != ".." {
            let tune = adapter::dir(&fusion_reads::api::home(api));
            for d in [
                tune.join("adapters").join(name),
                tune.join("speech").join("models").join(name),
                tune.join("speech").join("runs").join(name),
            ] {
                if d.is_dir()
                    && let Err(e) = fusion_reads::budget::ensure_api(api, &d)
                {
                    return Some(Err(e));
                }
            }
        }
    }
    let answered = if speech {
        crate::speech::api::answer(api, route, req)
    } else if same {
        crate::same::api::answer(api, route, req)
    } else if chat {
        crate::chat::answer(api, route, req)
    } else if prefer {
        crate::prefer::api::answer(api, route, req)
    } else if playground {
        crate::playground::answer(api, route, req)
    } else if topics {
        crate::topicdata::api::answer(api, route, req)
    } else if build {
        crate::build::answer(api, route, req)
    } else if learn {
        crate::learn::api::answer(api, route, req)
    } else if sets {
        crate::sets::answer(api, route, req)
    } else {
        answer(api, route, req)
    };
    Some(match answered {
        Err(e) if e.kind == "FileExistsError" => Ok(fusion_reads::api::fail(&e.message, 409)),
        other => other,
    })
}

pub(crate) fn ok(v: Value) -> Reply {
    Reply::ok(fusion_resources::model::py_of_json(&v))
}

pub(crate) fn body(req: &Request) -> Result<Map<String, Value>> {
    if req.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Map::new());
    }
    match serde_json::from_slice(&req.body) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err(value_error("the body is a JSON object")),
        Err(e) => Err(value_error(format!("the body isn't JSON: {e}"))),
    }
}

pub(crate) fn number(
    b: &Map<String, Value>,
    k: &str,
    default: i64,
    lo: i64,
    hi: i64,
) -> Result<i64> {
    match b.get(k) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_i64()
            .map(|n| n.clamp(lo, hi))
            .ok_or_else(|| value_error(format!("{k}: a whole number"))),
    }
}

/// The base model a pair's vectors are from.
fn pair_model(st: &fusion_catalogue::Store, id: i64) -> Result<String> {
    Ok(st
        .with(|db| {
            db.first(
                "SELECT model FROM tune_pairs WHERE id = ?",
                &[pycompat::Py::Int(id.into())],
            )
        })?
        .and_then(|r| match r.values.into_iter().next() {
            Some(pycompat::Py::Str(s)) => Some(s),
            _ => None,
        })
        .unwrap_or_default())
}

fn home(api: &Api) -> PathBuf {
    fusion_reads::api::home(api)
}

/// The model as it is (what adapters are trained on and pairs are scored by).
fn base(api: &Api) -> Result<rag::Embedder> {
    rag::Embedder::base(&*api.cfg()?, &home(api))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    match route {
        "GET /api/tune" => {
            let h = home(api);
            let (model, problem) = match base(api) {
                Ok(e) => (e.id, String::new()),
                Err(e) => (String::new(), e.message),
            };
            let using = if model.is_empty() {
                None
            } else {
                rag::active_adapter(&h, &model).map(|a| a.name.clone())
            };
            Ok(ok(json!({
                "model": model,
                "problem": problem,
                "adapter": using,
                "answers": store::counts(&st)?,
                "least": {"each": fit::MIN_EACH, "held_out": fit::MIN_HELD},
                "adapters": adapters_json(&st)?,
            })))
        }
        "GET /api/tune/pairs" => {
            let state = req
                .query
                .iter()
                .find(|(k, _)| k == "state")
                .map_or("waiting", |(_, v)| v.as_str());
            let limit = req.int_query("limit", 50)?;
            let before = match req.int_query("before", 0)? {
                0 => None,
                n => Some(n),
            };
            let rows = store::pairs(&st, state, limit, before)?;
            Ok(ok(json!({
                "pairs": rows.iter().map(store::pair_json).collect::<Vec<_>>(),
            })))
        }
        "POST /api/tune/pairs" => {
            let b = body(req)?;
            let n = number(&b, "n", 20, 1, 200)? as usize;
            let picked = pick_more(api, n)?;
            let rows: Vec<Value> = picked
                .iter()
                .filter_map(|id| store::pair(&st, *id).ok().flatten())
                .map(|o| store::pair_json(&o))
                .collect();
            Ok(ok(json!({"picked": rows.len(), "pairs": rows})))
        }
        "POST /api/tune/pairs/{id}/label" => {
            let id = req
                .param("id")
                .parse::<i64>()
                .map_err(|_| value_error("a pair is its number"))?;
            let b = body(req)?;
            // taken back: the pair waits again
            if matches!(
                b.get("label").and_then(Value::as_str),
                Some("undo" | "clear")
            ) {
                store::unlabel(&st, id)?;
                crate::sets::after(&st, &home(api), &pair_model(&st, id)?, id, None)?;
                let row = store::pair(&st, id)?
                    .ok_or_else(|| lookup_error(format!("there's no pair {id}")))?;
                return Ok(ok(
                    json!({"pair": store::pair_json(&row), "answers": store::counts(&st)?}),
                ));
            }
            let label = b
                .get("label")
                .and_then(|v| match v {
                    Value::String(s) => Label::parse(s),
                    Value::Bool(true) => Some(Label::Similar),
                    Value::Bool(false) => Some(Label::NotSimilar),
                    _ => None,
                })
                .ok_or_else(|| value_error("label: similar, not_similar or skip"))?;
            store::label(&st, id, label, "owner", "api")?;
            crate::sets::after(&st, &home(api), &pair_model(&st, id)?, id, Some(label))?;
            let row = store::pair(&st, id)?
                .ok_or_else(|| lookup_error(format!("there's no pair {id}")))?;
            Ok(ok(
                json!({"pair": store::pair_json(&row), "answers": store::counts(&st)?}),
            ))
        }
        "POST /api/tune/graph" => {
            let b = body(req)?;
            let limit = number(&b, "limit", 200, 1, 5000)? as usize;
            let added = graph_more(api, limit)?;
            Ok(ok(json!({"added": added, "answers": store::counts(&st)?})))
        }
        "POST /api/tune/train" => {
            let b = body(req)?;
            let name = match b.get("name") {
                None | Some(Value::Null) => store::next_name(&st)?,
                Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_string(),
                Some(_) => return Err(value_error("name: text")),
            };
            let opts = Options {
                steps: number(&b, "steps", Options::default().steps as i64, 10, 5000)? as usize,
                ..Options::default()
            };
            let emb = base(api)?;
            let embed = |texts: &[String]| emb.embed(texts);
            let fitted = fit::fit(&st, &home(api), &emb.id, &embed, &name, &opts)?;
            api.publish(&fusion_resources::model::py_of_json(
                &json!({"type": "tune", "what": "trained", "adapter": fitted.name}),
            ));
            Ok(ok(json!({"adapter": fitted})))
        }
        "GET /api/tune/adapters" => Ok(ok(json!({"adapters": adapters_json(&st)?}))),
        "POST /api/tune/adapters/{name}/use" => {
            let name = req.param("name");
            let emb = base(api)?;
            let which = if name == "none" {
                None
            } else {
                store::adapter(&st, name)?
                    .ok_or_else(|| lookup_error(format!("there's no adapter {name}")))?;
                Some(name)
            };
            let done = adapter::switch(&st, &home(api), &emb.id, which)?;
            api.publish(&fusion_resources::model::py_of_json(
                &json!({"type": "tune", "what": "switched", "adapter": done.adapter}),
            ));
            Ok(ok(json!({"switched": done})))
        }
        "DELETE /api/tune/adapters/{name}" => {
            let name = req.param("name");
            store::adapter(&st, name)?
                .ok_or_else(|| lookup_error(format!("there's no adapter {name}")))?;
            let h = home(api);
            // in use: search by meaning goes back to the model as it is first
            if let Some((b, using)) = adapter::active(&h)
                && using == name
            {
                adapter::switch(&st, &h, &b, None)?;
            }
            store::forget_adapter(&st, name)?;
            let f = adapter::folder(&h, name);
            if f.exists() {
                std::fs::remove_dir_all(&f)
                    .map_err(|e| fusion_config::path::os_error(&e, &f.to_string_lossy()))?;
            }
            Ok(ok(json!({"deleted": name})))
        }
        "GET /api/tune/labelstudio" => Ok(ok(labelstudio_json(&home(api)))),
        "PUT /api/tune/labelstudio" => {
            let b = body(req)?;
            let h = home(api);
            let mut s = labelstudio::setup(&h);
            if b.get("mode").and_then(Value::as_str) == Some("sandbox") {
                if s.mode != Where::Sandbox {
                    s.mode = Where::Sandbox;
                    s.url.clear();
                    s.token.clear();
                    s.project = None;
                }
                // where its VM runs (ADR-100); it moves there the next time it starts
                if let Some(on) = b.get("run_on").and_then(Value::as_str) {
                    s.run_on = fusion_sandbox::Place::parse(on).text();
                }
            } else if b.get("run_on").is_some() && b.get("url").is_none() {
                s.run_on = fusion_sandbox::Place::parse(b["run_on"].as_str().unwrap_or("")).text();
            } else {
                let url = b
                    .get("url")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
                    .ok_or_else(|| {
                        value_error("url: Label Studio's address, http://... or https://...")
                    })?;
                let token = b
                    .get("token")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .ok_or_else(|| {
                        value_error(
                            "token: Label Studio's access token (Account & Settings, Legacy token)",
                        )
                    })?;
                s = labelstudio::Setup {
                    mode: Where::Address,
                    url: url.trim_end_matches('/').to_string(),
                    token: token.to_string(),
                    ..labelstudio::Setup::default()
                };
            }
            labelstudio::save(&h, &s)?;
            Ok(ok(labelstudio_json(&h)))
        }
        "POST /api/tune/labelstudio/start" => {
            let h = home(api);
            if labelstudio::setup(&h).mode == Where::Address {
                return Err(value_error(
                    "Label Studio is at an address you gave: Fusion doesn't start that one (switch to Fusion's own first)",
                ));
            }
            host::start(&h)?;
            Ok(ok(labelstudio_json(&h)))
        }
        "POST /api/tune/labelstudio/stop" => {
            host::stop();
            Ok(ok(labelstudio_json(&home(api))))
        }
        "POST /api/tune/labelstudio/sync" => {
            let b = body(req)?;
            let n = number(&b, "n", 20, 0, 500)? as usize;
            let h = home(api);
            let s = labelstudio::setup(&h);
            if s.url.is_empty() || s.token.is_empty() {
                return Err(value_error(
                    "Label Studio isn't set up: start Fusion's own, or give the address and token of yours",
                ));
            }
            let waiting = store::pairs(&st, "waiting", 1000, None)?.len();
            let mut picked = 0;
            if waiting < n {
                match pick_more(api, n - waiting) {
                    Ok(ids) => picked = ids.len(),
                    // (nothing indexed: still pull what's answered)
                    Err(e) if e.kind == "ValueError" => {}
                    Err(e) => return Err(e),
                }
            }
            let done = labelstudio::sync(&st, &h, &labelstudio::Client::new(&s.url, &s.token))?;
            if done.pulled > 0 {
                api.publish(&fusion_resources::model::py_of_json(
                    &json!({"type": "tune", "what": "answers", "pulled": done.pulled}),
                ));
            }
            Ok(ok(
                json!({"picked": picked, "synced": done, "answers": store::counts(&st)?}),
            ))
        }
        "GET /api/tune/hub" => {
            let s = hub::setup(&home(api));
            Ok(ok(
                json!({"token_set": !s.token.is_empty(), "user": s.user}),
            ))
        }
        "PUT /api/tune/hub" => {
            let b = body(req)?;
            let h = home(api);
            let token = b
                .get("token")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .ok_or_else(|| value_error("token: a Hugging Face write token (huggingface.co › Settings › Access Tokens)"))?;
            let mut s = hub::setup(&h);
            s.token = token.to_string();
            s.user = hub::Hub::new(&s)?.whoami()?;
            hub::save(&h, &s)?;
            Ok(ok(json!({"token_set": true, "user": s.user})))
        }
        "POST /api/tune/adapters/{name}/publish" => {
            let name = req.param("name");
            store::adapter(&st, name)?
                .ok_or_else(|| lookup_error(format!("there's no adapter {name}")))?;
            let b = body(req)?;
            let h = home(api);
            let repo = match b.get("repo").and_then(Value::as_str).map(str::trim) {
                Some(r) if !r.is_empty() => r.to_string(),
                _ => {
                    let s = hub::setup(&h);
                    let user = if s.user.is_empty() {
                        hub::Hub::new(&s)?.whoami()?
                    } else {
                        s.user
                    };
                    format!("{user}/fusion-{name}")
                }
            };
            // private unless the owner says otherwise
            let private = b.get("private").and_then(Value::as_bool).unwrap_or(true);
            let (url, commit) = hub::publish(&h, name, &repo, private)?;
            Ok(ok(
                json!({"repo": repo, "url": url, "commit": commit, "private": private}),
            ))
        }
        "GET /api/datasets/{id}/versions/{v}/card" => {
            let (d, v) = version_of(&st, req)?;
            let h = home(api);
            let repo = match req.q("repo").map(str::trim) {
                Some(r) if !r.is_empty() => r.to_string(),
                _ => format!("you/{}", d.slug),
            };
            Ok(ok(hub_data::preview(&st, &h, &d, &v, &repo)?))
        }
        "POST /api/datasets/{id}/versions/{v}/publish" => {
            let (d, v) = version_of(&st, req)?;
            let b = body(req)?;
            let h = home(api);
            let repo = match b.get("repo").and_then(Value::as_str).map(str::trim) {
                Some(r) if !r.is_empty() => r.to_string(),
                _ => {
                    let s = hub::setup(&h);
                    let user = if s.user.is_empty() {
                        hub::Hub::new(&s)?.whoami()?
                    } else {
                        s.user
                    };
                    format!("{user}/{}", d.slug)
                }
            };
            let private = b.get("private").and_then(Value::as_bool).unwrap_or(true);
            let (url, commit) = hub_data::publish(&st, &h, &d, &v, &repo, private)?;
            Ok(ok(
                json!({"repo": repo, "url": url, "commit": commit, "private": private}),
            ))
        }
        _ => Err(lookup_error(route)),
    }
}

/// The dataset and version a route names.
fn version_of(
    st: &fusion_catalogue::Store,
    req: &Request,
) -> Result<(
    fusion_datasets::store::Dataset,
    fusion_datasets::store::Version,
)> {
    let which = req.param("id");
    let d = fusion_datasets::store::find(st, which)?
        .ok_or_else(|| lookup_error(format!("there's no dataset {which}")))?;
    let v = fusion_datasets::store::version(st, d.id, req.int_param("v")?)?
        .ok_or_else(|| lookup_error(format!("{} has no version {}", d.slug, req.param("v"))))?;
    Ok((d, v))
}

/// Where Label Studio is, whether it runs, and (Fusion's own) the login to sign in with.
fn labelstudio_json(h: &std::path::Path) -> Value {
    let s = labelstudio::setup(h);
    let running = host::state();
    let own = s.mode == Where::Sandbox;
    json!({
        "mode": if own { "sandbox" } else { "address" },
        "url": s.url,
        "can_run": host::available(),
        "state": if own { running.state.clone() } else { String::new() },
        "message": if own { running.message } else { String::new() },
        "login": if own && !s.email.is_empty() { json!({"email": s.email, "password": s.password}) } else { Value::Null },
        "token_set": !s.token.is_empty(),
        "project": s.project,
        "run_on": s.run_on,
    })
}

fn adapters_json(st: &fusion_catalogue::Store) -> Result<Vec<Value>> {
    Ok(store::adapters(st)?
        .into_iter()
        .map(|o| {
            let parse = |k: &str| {
                o.get(k)
                    .and_then(Value::as_str)
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .unwrap_or(Value::Null)
            };
            json!({
                "name": o.get("name"),
                "base": o.get("base"),
                "dim": o.get("dim"),
                "answers": parse("answers"),
                "report": parse("report"),
                "created": o.get("created"),
            })
        })
        .collect())
}

fn seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| d.as_nanos() as u64)
}

fn no_index() -> PyError {
    value_error(
        "nothing is indexed by meaning yet: build the index first (Settings › Ask, Search by meaning), then pairs can \
         be picked from it",
    )
}

/// `n` more pairs picked and put in: their ids.
pub fn pick_more(api: &Api, n: usize) -> Result<Vec<i64>> {
    let st = api.store()?;
    let h = home(api);
    let emb = base(api)?;
    let passages = sources::passages(&st, &h, &emb.id, 2000, seed(), &HashSet::new())?;
    if passages.is_empty() {
        return Err(no_index());
    }
    let embed = |texts: &[String]| emb.embed(texts);
    let topics = sources::topic_items(&st, &emb.id, &sources::topics(&st, 300)?, &embed)?;
    let using = rag::active_adapter(&h, &emb.id);
    let weight = using.as_ref().map(|a| a.weight.as_slice());
    let dim = passages[0].vec.len();
    let threshold = threshold(&st, weight, dim)?;
    let picked = pick::pick(
        &passages,
        &topics,
        &store::seen(&st)?,
        &Ask {
            n,
            threshold,
            seed: seed(),
            weight,
            dim,
        },
    );
    store::put_picked(
        &st,
        &picked,
        &emb.id,
        using.as_ref().map_or("", |a| a.name.as_str()),
    )
}

/// The line between similar and not that the owner's answers give through the adapter in use (0.5 before there
/// are both kinds).
fn threshold(st: &fusion_catalogue::Store, weight: Option<&[f32]>, dim: usize) -> Result<f32> {
    let ex: Vec<Example> = store::answered(st)?
        .into_iter()
        .filter(|a| a.owner && a.a_vec.len() == dim && a.b_vec.len() == dim)
        .map(|a| Example {
            a: a.a_vec,
            b: a.b_vec,
            similar: a.similar,
            weight: 1.0,
            a_key: a.a_ref,
            b_key: a.b_ref,
        })
        .collect();
    if !ex.iter().any(|e| e.similar) || ex.iter().all(|e| e.similar) {
        return Ok(0.5);
    }
    Ok(eval::pairs(weight, dim, &ex).threshold as f32)
}

/// The graph's free labels for up to `limit` passage-and-thing pairs: how many were new.
pub fn graph_more(api: &Api, limit: usize) -> Result<usize> {
    let st = api.store()?;
    let h = home(api);
    let emb = base(api)?;
    let passages = sources::passages(&st, &h, &emb.id, 5000, seed(), &HashSet::new())?;
    if passages.is_empty() {
        return Err(no_index());
    }
    let embed = |texts: &[String]| emb.embed(texts);
    let topics = sources::topic_items(&st, &emb.id, &sources::topics(&st, 2000)?, &embed)?;
    let seen = store::seen(&st)?;
    let picked: Vec<Picked> = sources::graph_labels(&st, &passages, &topics, limit * 2)?
        .into_iter()
        .map(|(p, t)| Picked {
            a: passages[p].clone(),
            b: topics[t].clone(),
            topic: true,
            why: Why::Graph,
            score: eval::dot(&passages[p].vec, &topics[t].vec),
        })
        .filter(|p| !seen.contains(&pick::pair_key(&p.a.key, &p.b.key, true)))
        .take(limit)
        .collect();
    let ids = store::put_picked(&st, &picked, &emb.id, "")?;
    for id in &ids {
        store::label(&st, *id, Label::Similar, "graph", "graph")?;
    }
    Ok(ids.len())
}
