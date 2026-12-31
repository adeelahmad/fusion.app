//! Train your own agent (`/api/routines…`, ADR-216): show Fusion a task once, have it done again, put it right when
//! something moved, and let a small model on this computer learn from all of it.
//!
//! - A task is `<home>/routines/<id>.json` ([`Routine`]): its named steps, and the blanks that change each time.
//! - Recording ([`record`]) is on between Record and Stop, and only from this computer. What was recorded is shown
//!   first; nothing is kept until it's saved.
//! - One thing uses the computer at a time ([`play`]). It asks before a step that matters, wherever the person is
//!   (the page, a notice, the phone), through the approvals the workflows use.
//! - What the agent learns from is the dataset `your-agent`: the screen as words, and the right next step
//!   ([`agent`]).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use axum::Router;
use axum::extract::{Path as Param, Request as Call};
use axum::routing::{delete, get, post};
use fusion_reads::api::{Api, Reply, Request, fail};
use fusion_routines::routine::{self, Line, MOST_STEPS, Routine};
use fusion_routines::{Step, blocks};
use serde_json::{Value, json};

use crate::dictionary::{answer, now};
use crate::original::Original;
use crate::units::fusion_reads::handle;

pub mod agent;
pub mod nodes;
pub mod play;
pub mod record;
#[cfg(test)]
mod tests;

pub const ROUTES: [&str; 18] = [
    "GET /api/routines",
    "POST /api/routines",
    "GET /api/routines/record",
    "POST /api/routines/record",
    "DELETE /api/routines/record",
    "POST /api/routines/record/stop",
    "GET /api/routines/run",
    "DELETE /api/routines/run",
    "POST /api/routines/run/answer",
    "POST /api/routines/run/stop",
    "POST /api/routines/try",
    "GET /api/routines/{id}",
    "PATCH /api/routines/{id}",
    "DELETE /api/routines/{id}",
    "POST /api/routines/{id}/blank",
    "POST /api/routines/{id}/run",
    "POST /api/routines/{id}/workflow",
    "DELETE /api/routines/lessons",
];

const HERE_TRY: &str = "Letting it try by itself is started at the computer. A task you showed it can be done from here.";

type Answered = std::pin::Pin<Box<dyn Future<Output = axum::response::Response> + Send>>;

fn to(route: &'static str) -> impl Fn(Call) -> Answered + Clone + Send + Sync + 'static {
    move |req| Box::pin(handle(route, HashMap::new(), req))
}

fn of(
    route: &'static str,
) -> impl Fn(Param<String>, Call) -> Answered + Clone + Send + Sync + 'static {
    move |Param(id), req| Box::pin(handle(route, HashMap::from([("id".to_string(), id)]), req))
}

pub fn router() -> Router<Original> {
    Router::new()
        .route(
            "/api/routines",
            get(to("GET /api/routines")).post(to("POST /api/routines")),
        )
        .route(
            "/api/routines/record",
            get(to("GET /api/routines/record"))
                .post(to("POST /api/routines/record"))
                .delete(to("DELETE /api/routines/record")),
        )
        .route(
            "/api/routines/record/stop",
            post(to("POST /api/routines/record/stop")),
        )
        .route(
            "/api/routines/run",
            get(to("GET /api/routines/run")).delete(to("DELETE /api/routines/run")),
        )
        .route(
            "/api/routines/run/answer",
            post(to("POST /api/routines/run/answer")),
        )
        .route(
            "/api/routines/run/stop",
            post(to("POST /api/routines/run/stop")),
        )
        .route("/api/routines/try", post(to("POST /api/routines/try")))
        .route(
            "/api/routines/lessons",
            delete(to("DELETE /api/routines/lessons")),
        )
        .route(
            "/api/routines/{id}",
            get(of("GET /api/routines/{id}"))
                .patch(of("PATCH /api/routines/{id}"))
                .delete(of("DELETE /api/routines/{id}")),
        )
        .route(
            "/api/routines/{id}/blank",
            post(of("POST /api/routines/{id}/blank")),
        )
        .route(
            "/api/routines/{id}/run",
            post(of("POST /api/routines/{id}/run")),
        )
        .route(
            "/api/routines/{id}/workflow",
            post(of("POST /api/routines/{id}/workflow")),
        )
}

/// Fusion's own apps: nothing done in them is part of a task.
pub const OWN: [&str; 2] = ["local.pytts.desktop", "local.pytts.keyboard"];
const HERE: &str = "Recording a task is started at the computer itself.";
const MOST_TITLE: usize = 120;
const MOST_GOAL: usize = 1000;

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---------------------------------------------------------------------------------------------- the computer

/// For tests of the whole app: `FUSION_INVENTED_DESKTOP` names a file with the steps an invented person does on the
/// invented computer ([`fusion_pilot::here`]) once Record is pressed.
pub(crate) fn invented() -> Option<PathBuf> {
    std::env::var_os(fusion_pilot::INVENTED)
        .filter(|f| !f.is_empty())
        .map(PathBuf::from)
}

/// Why tasks can't be recorded or done here, if they can't.
fn cannot() -> Option<String> {
    (invented().is_none() && !cfg!(target_os = "macos"))
        .then(|| fusion_routines::ears::NEEDS_A_MAC.to_string())
}

// ---------------------------------------------------------------------------------------------- on disk

static FILES: Mutex<()> = Mutex::new(());

fn root(home: &Path) -> PathBuf {
    home.join("routines")
}

/// An id is a file's name: letters, digits and dashes, and none of the words in the routes.
fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !matches!(id, "record" | "run" | "try" | "lessons")
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub fn read(home: &Path, id: &str) -> Result<Routine, String> {
    let gone = || "There's no such task. It may have been deleted.".to_string();
    let p = root(home).join(format!("{id}.json"));
    if !id_ok(id) || !p.is_file() {
        return Err(gone());
    }
    let b = fusion_crypt::door::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    let mut r: Routine = serde_json::from_slice(&b).map_err(|e| format!("{}: {e}", p.display()))?;
    r.id = id.to_string();
    Ok(r)
}

fn write(home: &Path, r: &Routine) -> Result<(), String> {
    let dir = root(home);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let b = serde_json::to_vec_pretty(r).map_err(|e| e.to_string())?;
    fusion_tune::adapter::write_atomic(&dir.join(format!("{}.json", r.id)), &b)
        .map_err(|e| e.message)
}

pub fn change<T>(
    home: &Path,
    id: &str,
    f: impl FnOnce(&mut Routine) -> Result<T, String>,
) -> Result<T, String> {
    let _one = held(&FILES);
    let mut r = read(home, id)?;
    let out = f(&mut r)?;
    write(home, &r)?;
    Ok(out)
}

fn all(home: &Path) -> Vec<Routine> {
    let mut out: Vec<Routine> = std::fs::read_dir(root(home))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            read(home, name.strip_suffix(".json")?).ok()
        })
        .collect();
    out.sort_by_key(|r| std::cmp::Reverse(r.at.max(r.ran_at)));
    out
}

/// A name for a file or a workflow, from a title: `Weekly report` is `weekly-report`, and the next one `-2`.
fn named(title: &str, taken: &dyn Fn(&str) -> bool) -> String {
    let mut slug = String::new();
    for c in title.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let slug: String = slug.chars().take(48).collect();
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "task" } else { slug };
    if !taken(slug) {
        return slug.to_string();
    }
    (2..)
        .map(|n| format!("{slug}-{n}"))
        .find(|n| !taken(n))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------- what's shown

fn line_json(l: &Line) -> Value {
    json!({"n": l.n, "step": l.step, "said": l.step.said(), "problem": routine::problem(&l.step), "turned": l.turned})
}

fn full(r: &Routine) -> Value {
    let mut v = summary(r);
    v["lines"] = r.steps.iter().map(line_json).collect();
    v["last"] = json!(r.last);
    v
}

fn summary(r: &Routine) -> Value {
    json!({
        "id": r.id, "title": r.title, "goal": r.goal, "at": r.at, "steps": r.steps.len(), "blanks": r.blanks(),
        "problems": r.problems().len(), "learn": r.learn, "runs": r.runs, "ran_at": r.ran_at, "ran": r.ran,
    })
}

fn text(v: &Value, k: &str, most: usize) -> Option<String> {
    let t = v.get(k)?.as_str()?.trim();
    (!t.is_empty()).then(|| t.chars().take(most).collect())
}

/// The steps in a request: `[{n, step}]`, or the steps by themselves. The error is for the person.
fn lines(v: &Value) -> Result<Vec<Line>, String> {
    let list = v.as_array().ok_or("steps: a list of steps")?;
    if list.len() > MOST_STEPS {
        return Err(format!("A task has up to {MOST_STEPS} steps."));
    }
    let mut used: Vec<usize> = Vec::new();
    let mut out = Vec::new();
    for (i, x) in list.iter().enumerate() {
        let s = if x["step"].is_object() { &x["step"] } else { x };
        let step: Step = serde_json::from_value(s.clone())
            .map_err(|e| format!("Step {} can't be read: {e}.", i + 1))?;
        if let Some(why) = step.wrong() {
            return Err(format!("Step {}: {why}", i + 1));
        }
        if let Step::Type { from: Some(p), .. } = &step
            && fusion_logins::Pointer::read(p).is_none()
        {
            return Err(format!(
                "Step {}: that isn't a login. Pick one again.",
                i + 1
            ));
        }
        let n = x["n"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n > 0 && !used.contains(n))
            .unwrap_or_else(|| used.iter().max().map_or(i + 1, |m| m + 1));
        used.push(n);
        let turned = x["turned"].as_bool();
        out.push(Line { n, step, turned });
    }
    Ok(out)
}

fn words(v: &Value) -> BTreeMap<String, String> {
    v.as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| {
            let v = v.as_str().map_or_else(|| v.to_string(), str::to_string);
            (k.clone(), v)
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------- the routes

pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let home = fusion_reads::api::home(api);
    if route.contains("{id}")
        && let Err(e) = read(&home, req.param("id"))
    {
        return Some(Ok(fail(&e, 404)));
    }
    Some(Ok(
        answered(api, &home, route, req).unwrap_or_else(|e| fail(&e, 400))
    ))
}

fn answered(api: &Arc<Api>, home: &Path, route: &str, req: &Request) -> Result<Reply, String> {
    let id = req.param("id");
    let b = if req.body.is_empty() {
        json!({})
    } else {
        serde_json::from_slice::<Value>(&req.body)
            .ok()
            .filter(Value::is_object)
            .ok_or("Send a JSON object.")?
    };
    // (someone signed in from elsewhere, or a phone: they may look and stop, but not turn it on)
    let here = !req.headers.iter().any(|(k, _)| k == "x-fusion-via");
    match route {
        "GET /api/routines" => {
            return Ok(answer(&json!({
                "routines": all(home).iter().map(summary).collect::<Vec<_>>(),
                "cannot": cannot(), "here": here, "recording": record::state(), "run": play::state(),
                "agent": agent::state(api, home),
            })));
        }
        "GET /api/routines/record" => return Ok(answer(&record::state())),
        "POST /api/routines/record" => {
            if !here {
                return Err(HERE.into());
            }
            if let Some(why) = cannot() {
                return Err(why);
            }
            if play::busy() {
                return Err("Fusion is using the computer. Wait for it, or stop it.".into());
            }
            record::start(&text(&b, "goal", MOST_GOAL).unwrap_or_default())?;
            return Ok(answer(&record::state()));
        }
        "POST /api/routines/record/stop" => {
            record::stop()?;
            return Ok(answer(&record::state()));
        }
        "DELETE /api/routines/record" => {
            record::forget();
            return Ok(answer(&record::state()));
        }
        "POST /api/routines" => {
            let r = save(api, home, &b)?;
            return Ok(answer(&full(&r)));
        }
        "GET /api/routines/run" => return Ok(answer(&play::state())),
        "DELETE /api/routines/run" => {
            play::forget();
            return Ok(answer(&play::state()));
        }
        "POST /api/routines/run/answer" => {
            play::answer(home, &b)?;
            return Ok(answer(&play::state()));
        }
        "POST /api/routines/run/stop" => {
            play::stop();
            return Ok(answer(&play::state()));
        }
        "POST /api/routines/try" => {
            let goal = text(&b, "goal", MOST_GOAL).ok_or("Say what it should do.")?;
            if !here {
                return Err(HERE_TRY.into());
            }
            if !crate::pilot::Settings::load(home).on && invented().is_none() {
                return Err("Using apps by itself is off. Turn it on in Automate › Use my apps. Tasks you showed it work without that.".into());
            }
            free()?;
            play::attempt(api, home, &goal)?;
            return Ok(answer(&play::state()));
        }
        "DELETE /api/routines/lessons" => {
            let n = agent::forget_lessons(api, None)?;
            return Ok(answer(&json!({"forgotten": n})));
        }
        "GET /api/routines/{id}" => {}
        "PATCH /api/routines/{id}" => {
            let steps = b.get("steps").map(lines).transpose()?;
            change(home, id, |r| {
                if let Some(t) = text(&b, "title", MOST_TITLE) {
                    r.title = t;
                }
                if let Some(g) = b.get("goal").and_then(Value::as_str) {
                    r.goal = g.trim().chars().take(MOST_GOAL).collect();
                }
                if let Some(s) = steps {
                    r.steps = s;
                }
                r.last.extend(words(&b["last"]));
                Ok(())
            })?;
        }
        "DELETE /api/routines/{id}" => {
            if play::busy_with(id) {
                return Err("It's being done now. Stop it first.".into());
            }
            let _one = held(&FILES);
            std::fs::remove_file(root(home).join(format!("{id}.json")))
                .map_err(|e| format!("It wasn't deleted: {e}"))?;
            // (what the agent learned from it goes too: it has what was on the screen)
            agent::forget_lessons(api, Some(id))?;
            // (a yes to its logins doesn't wait for another task with this name)
            crate::logins::shared().forget(&play::signs_in(id))?;
            return Ok(answer(&json!({"deleted": id})));
        }
        "POST /api/routines/{id}/blank" => {
            let n = b["n"].as_u64().and_then(|n| usize::try_from(n).ok());
            let n = n.ok_or("n: the number of the step")?;
            let name = text(&b, "name", 40).ok_or("Give it a name.")?;
            change(home, id, |r| r.make_blank(n, &name))?;
        }
        "POST /api/routines/{id}/run" => {
            free()?;
            play::start(api, home, id, &words(&b["with"]))?;
            return Ok(answer(&play::state()));
        }
        "POST /api/routines/{id}/workflow" => {
            let flow = to_canvas(home, &read(home, id)?, b["each"].as_bool().unwrap_or(false))?;
            return Ok(answer(&json!({"flow": flow})));
        }
        _ => return Err("There's nothing here.".into()),
    }
    Ok(answer(&full(&read(home, id)?)))
}

fn free() -> Result<(), String> {
    if let Some(why) = cannot() {
        return Err(why);
    }
    if record::on() {
        return Err("A task is being recorded. Press Stop first.".into());
    }
    if play::busy() {
        return Err("Fusion is using the computer already. Wait for it, or stop it.".into());
    }
    Ok(())
}

/// What was recorded, tried or written out, kept as a task.
fn save(api: &Arc<Api>, home: &Path, b: &Value) -> Result<Routine, String> {
    let title = text(b, "title", MOST_TITLE).ok_or("Give it a name.")?;
    let draft = record::draft();
    let steps = match b.get("steps") {
        Some(s) => lines(s)?,
        None => draft
            .as_ref()
            .map(|d| d.lines.clone())
            .ok_or("Record a task first, or send its steps.")?,
    };
    if steps.is_empty() {
        return Err("There are no steps to keep. Record it again.".into());
    }
    let goal = text(b, "goal", MOST_GOAL)
        .or_else(|| {
            draft
                .as_ref()
                .map(|d| d.goal.clone())
                .filter(|g| !g.is_empty())
        })
        .unwrap_or_else(|| title.clone());
    let learn = draft.is_some() && b["learn"].as_bool().unwrap_or(true);
    let mut r = Routine {
        title,
        goal,
        at: now(),
        steps,
        learn,
        last: words(&b["last"]),
        ..Routine::default()
    };
    {
        let _one = held(&FILES);
        r.id = named(&r.title, &|n| {
            !id_ok(n) || root(home).join(format!("{n}.json")).exists()
        });
        write(home, &r)?;
    }
    if let Some(d) = draft {
        if learn {
            // (kept as a task all the same if this fails: it's told in the log)
            if let Err(e) = agent::learn(api, d.lessons(&r)) {
                fusion_reads::logs::warning(&format!("your agent: {e}"));
            }
        }
        record::forget();
    }
    Ok(r)
}

/// The task as a workflow of the person's own: its id.
fn to_canvas(home: &Path, r: &Routine, each: bool) -> Result<String, String> {
    let runner = fusion_flow::runner()
        .ok_or("Fusion's workflows aren't running yet. Try again in a minute.")?;
    let files = fusion_steps::files::FlowFiles::for_home(home);
    let id = named(&r.title, &|n| {
        files.path(n).exists() || runner.flow(n).is_some()
    });
    let problems = |p: Vec<fusion_flow::Problem>| {
        p.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ")
    };
    let flow = fusion_flow::Flow::from_json(&blocks::workflow(&id, r, each).to_string())
        .map_err(problems)?;
    let saved = files.save(&flow)?;
    runner.put_flow(saved).map_err(problems)?;
    Ok(id)
}
