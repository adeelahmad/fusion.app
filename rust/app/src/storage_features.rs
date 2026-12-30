//! Storage's list of features (`/api/storage/features…`, ADR-213): what each takes, when it was last used, whether it's
//! on, and what of it can go. What a feature is, and which files are its, is `fusion_reads::budget::features`; here
//! are the parts only the app knows: the last use (ADR-165), and the switches Faces and the clipboard already had.
//!
//! - `GET /api/storage/features`: the disk, the limit, the features, and what could be done to make room;
//!   with `?off=1` only the ones that are off, without sizes, for the pages that say so;
//! - `PUT /api/storage/features/{id}` `{"on": false}`: off, or on again;
//! - `DELETE /api/storage/features/{id}/downloads`: its models, fetched again when it's next used;
//! - `DELETE /api/storage/features/{id}/made`: its index or small copies, made again;
//! - `POST /api/storage/asks` `{"feature", "what", "who"}`: an AI app over MCP asks to remove one of those. Nothing goes
//!   until the person says yes on the page: `POST /api/storage/asks/{ask}` `{"yes": true}`. Asks aren't kept over a restart.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request, fail};
use fusion_reads::budget::{self, features as F};
use fusion_reads::storage::Ctx;
use serde_json::{Value, json};

use crate::dictionary::answer;

pub const ROUTES: [&str; 6] = [
    "GET /api/storage/features",
    "PUT /api/storage/features/{id}",
    "DELETE /api/storage/features/{id}/downloads",
    "DELETE /api/storage/features/{id}/made",
    "POST /api/storage/asks",
    "POST /api/storage/asks/{ask}",
];

/// What AI apps asked to remove, until it's answered: the namespace's home, and what's asked.
static ASKS: Mutex<Vec<(PathBuf, Ask)>> = Mutex::new(Vec::new());
/// More than this many at once isn't a question any more.
const MOST_ASKS: usize = 10;

#[derive(Clone)]
struct Ask {
    id: u64,
    feature: &'static F::Feature,
    /// Its downloads, or what it made.
    downloads: bool,
    who: String,
}

impl Ask {
    fn json(&self) -> Value {
        json!({"id": self.id, "feature": self.feature.id, "name": self.feature.name, "who": self.who,
               "what": if self.downloads { "downloads" } else { "made" }})
    }
}

fn asks() -> std::sync::MutexGuard<'static, Vec<(PathBuf, Ask)>> {
    ASKS.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

const DAY: u64 = 86_400;
/// Not used for this many days is long enough to say so.
const UNUSED: u64 = 30;
/// Room worth telling someone about.
const WORTH: u64 = 100 << 20;

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Whether a feature is on; `None`: it can't be turned off.
fn on(home: &Path, f: &F::Feature) -> Option<bool> {
    match (f.switch, f.id) {
        (F::Switch::None, _) => None,
        (F::Switch::Here, id) => Some(!F::is_off(home, id)),
        (F::Switch::Own, "faces") => Some(fusion_steps::faces::load(home).recognize),
        (F::Switch::Own, _) => Some(fusion_clips::Settings::load(home).on),
    }
}

fn turn(api: &Arc<Api>, home: &Path, f: &F::Feature, on: bool) -> Result<()> {
    match (f.switch, f.id) {
        (F::Switch::Own, "faces") => {
            fusion_steps::faces::save(home, &json!({"recognize": on}))
                .map_err(|e| fusion_config::PyError::new("ValueError", e))?;
        }
        (F::Switch::Own, _) => crate::clips::turn(home, on)
            .map_err(|e| fusion_config::PyError::new("ValueError", e))?,
        _ => F::turn(home, f.id, on)?,
    }
    // (what waits for it looks now, not at its next round)
    match f.id {
        "email" => fusion_mail::watch::poke(),
        "recordings" if on => {
            crate::flows::look_for_recordings();
        }
        _ => {}
    }
    api.publish(&fusion_reads::py::dict([(
        "type",
        fusion_reads::py::s("storage.features"),
    )]));
    Ok(())
}

/// Why a feature of the open namespace isn't available now: it was turned off.
pub fn off_now(id: &str) -> Option<String> {
    let home = fusion_reads::api::home(&crate::added::api());
    F::is_off(&home, id)
        .then(|| F::feature(id).map(F::said))
        .flatten()
}

/// The downloads' gate: every place models are fetched asks it (their `ALLOWED`).
pub fn may_download(to: &Path) -> std::result::Result<(), String> {
    let home = fusion_reads::api::home(&crate::added::api());
    match F::download_off(&home, &fusion_pipeline::work::cache_dir(), to) {
        Some(why) => Err(why),
        None => Ok(()),
    }
}

/// The server's middleware: a request that makes something with a feature that's off is answered with why.
pub async fn layer(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if req.method() == axum::http::Method::POST {
        let home = fusion_reads::api::home(&crate::added::api());
        if let Some(why) = F::request_off(&home, "POST", req.uri().path()) {
            return (
                axum::http::StatusCode::CONFLICT,
                axum::Json(json!({"error": why})),
            )
                .into_response();
        }
    }
    next.run(req).await
}

struct Row {
    f: &'static F::Feature,
    on: Option<bool>,
    last: Option<u64>,
    bytes: [u64; 3],
}

impl Row {
    fn total(&self) -> u64 {
        self.bytes.iter().sum()
    }

    fn json(&self) -> Value {
        let [downloads, made, kept] = self.bytes;
        json!({
            "id": self.f.id, "name": self.f.name, "about": self.f.about, "page": self.f.page,
            "on": self.on, "off_says": self.f.off, "made_says": self.f.lost,
            "fetches": self.f.fetches(), "makes": self.f.makes(), "last_used": self.last,
            "bytes": self.total(), "downloads": downloads, "made": made, "kept": kept,
        })
    }
}

/// What could be done to make room, the most first. `counted`: since when uses are counted; what wasn't used is only
/// said once they have been for long enough.
fn tips(rows: &[Row], counted: Option<u64>, at: u64) -> Vec<Value> {
    let long = UNUSED * DAY;
    let mut out: Vec<(u64, Value)> = Vec::new();
    let known = counted.is_some_and(|s| at.saturating_sub(s) >= long);
    let mut say = |bytes: u64, r: &Row, act: &str, title: String, text: String| {
        out.push((
            bytes,
            json!({"id": format!("{}-{act}", r.f.id), "feature": r.f.id, "do": act, "bytes": bytes, "title": title,
                   "text": text}),
        ));
    };
    for r in rows {
        let [downloads, made, kept] = r.bytes;
        let idle = r.last.map_or(known, |l| at.saturating_sub(l) >= long);
        if downloads >= WORTH && r.on == Some(false) {
            say(
                downloads,
                r,
                "downloads",
                format!("Remove {}’s downloads", r.f.name),
                "It’s off, so its models aren’t used. Fusion downloads them again if you turn it on.".into(),
            );
        } else if downloads >= WORTH && idle && r.on.is_some() {
            say(
                downloads,
                r,
                "off",
                format!("Turn off {}", r.f.name),
                match r.last {
                    Some(l) => format!(
                        "You last used it {} days ago. Its downloads can go too.",
                        at.saturating_sub(l) / DAY
                    ),
                    None => "You haven’t used it. Its downloads can go too.".into(),
                },
            );
        }
        if matches!(r.f.id, "working" | "stores") && made >= WORTH {
            say(
                made,
                r,
                "made",
                match r.f.id {
                    "stores" => "Remove files fetched from your stores".into(),
                    _ => "Clear working copies".into(),
                },
                r.f.lost.into(),
            );
        }
        if r.f.id == "copies" && kept >= WORTH {
            say(
                kept,
                r,
                "page",
                "Look at copies from before updates".into(),
                "Delete the ones you won’t go back to.".into(),
            );
        }
    }
    out.sort_by_key(|(b, _)| std::cmp::Reverse(*b));
    out.into_iter().take(4).map(|(_, v)| v).collect()
}

fn list(api: &Arc<Api>, home: &Path) -> Result<Value> {
    let cfg = api.cfg()?;
    let c = Ctx {
        cfg: &cfg,
        env: &api.env,
        home,
    };
    let taken = F::taken(&c);
    let (counted, last) = crate::feature_use::last_used(api);
    let rows: Vec<Row> = F::FEATURES
        .iter()
        .map(|f| Row {
            f,
            on: on(home, f),
            last: f.uses.iter().filter_map(|u| last.get(*u)).max().copied(),
            bytes: taken.get(f.id).copied().unwrap_or_default(),
        })
        .collect();
    let used: u64 = rows.iter().map(Row::total).sum();
    let limit = budget::load(home);
    Ok(json!({
        "disk": F::disk(home).map(|(total, free)| json!({"total": total, "free": free})),
        "used": used,
        "total_gb": limit.total_gb,
        "limit": limit.total(),
        "asks": asks().iter().filter(|(h, _)| h == home).map(|(_, a)| a.json()).collect::<Vec<_>>(),
        "tips": tips(&rows, counted, now()),
        "features": rows.iter().map(Row::json).collect::<Vec<_>>(),
    }))
}

/// An AI app asks to remove something: it's put on the page, and the person is told.
fn asked(api: &Arc<Api>, req: &Request, home: &Path) -> Reply {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
    let id = body["feature"].as_str().unwrap_or_default();
    let Some(feature) = F::feature(id) else {
        return fail(&format!("There's no feature called {id}."), 404);
    };
    let downloads = match body["what"].as_str() {
        Some("downloads") => true,
        Some("made") => false,
        _ => return fail("Say what: \"downloads\" or \"made\".", 400),
    };
    if !(if downloads {
        feature.fetches()
    } else {
        feature.makes()
    }) {
        return fail(
            &format!(
                "{} has nothing like that to remove. What's the person's own is deleted by them, on its page.",
                feature.name
            ),
            409,
        );
    }
    // (Fusion's own token doesn't say which app it is)
    let who: String = body["who"]
        .as_str()
        .filter(|w| !w.trim().is_empty() && *w != "MCP token")
        .unwrap_or("An AI app")
        .chars()
        .take(60)
        .collect();
    let mut all = asks();
    let same =
        |(h, a): &&(PathBuf, Ask)| h == home && a.feature.id == id && a.downloads == downloads;
    let ask = if let Some((_, a)) = all.iter().find(same) {
        a.clone()
    } else {
        if all.len() >= MOST_ASKS {
            return fail(
                "Other requests are waiting for the person's answer under Settings › Storage. Ask again once they're answered.",
                409,
            );
        }
        let ask = Ask {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            feature,
            downloads,
            who,
        };
        all.push((home.to_path_buf(), ask.clone()));
        ask
    };
    drop(all);
    if let Some(n) = fusion_reads::notify::get(api) {
        let title = format!("{} asks to make room", ask.who);
        let text = format!(
            "It wants to remove {} of {}. Say yes or no under Storage.",
            if downloads {
                "the downloads"
            } else {
                "what Fusion made"
            },
            feature.name
        );
        n.add(
            "low_disk",
            &format!("storage-ask-{}", ask.id),
            &|_, _| (title.clone(), text.clone(), Some("/storage".into())),
            pycompat::Dict::new(),
            fusion_reads::notify::More::default(),
        );
    }
    let mut v = ask.json();
    v["waiting"] = true.into();
    v["note"] =
        "Nothing was removed yet: the person has to say yes in Fusion, under Settings › Storage."
            .into();
    answer(&v)
}

/// Remove a feature's downloads, or what it made; the list as it is then, with what went.
fn remove(api: &Arc<Api>, home: &Path, f: &F::Feature, downloads: bool) -> Result<Reply> {
    let cfg = api.cfg()?;
    let c = Ctx {
        cfg: &cfg,
        env: &api.env,
        home,
    };
    let gone = if downloads {
        F::remove_downloads(&c, f.id)?
    } else {
        let st = api.store()?;
        let gone = F::remove_made(&c, &st, f.id)?;
        fusion_reads::db::commit(&st)?;
        gone
    };
    let mut v = list(api, home)?;
    v["gone"] = json!({"files": gone.files, "bytes": gone.bytes, "left": gone.left});
    Ok(answer(&v))
}

/// `/api/storage/features…` (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    ROUTES
        .contains(&route)
        .then(|| handle(api, route, req, &fusion_reads::api::home(api)))
}

fn handle(api: &Arc<Api>, route: &str, req: &Request, home: &Path) -> Result<Reply> {
    if route == "GET /api/storage/features" {
        if req.q("off").is_some() {
            let off: Vec<Value> = F::FEATURES
                .iter()
                .filter(|f| on(home, f) == Some(false))
                .map(|f| json!({"id": f.id, "name": f.name, "off_says": f.off}))
                .collect();
            return Ok(answer(&json!({"off": off})));
        }
        return Ok(answer(&list(api, home)?));
    }
    if route == "POST /api/storage/asks" {
        return Ok(asked(api, req, home));
    }
    if route == "POST /api/storage/asks/{ask}" {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
        let Some(yes) = body["yes"].as_bool() else {
            return Ok(fail("Say yes: true or yes: false.", 400));
        };
        let id = req.param("ask").parse::<u64>().unwrap_or(0);
        let ask = {
            let mut all = asks();
            all.iter()
                .position(|(h, a)| h == home && a.id == id)
                .map(|i| all.remove(i).1)
        };
        return match ask {
            None => Ok(fail("That request isn't waiting any more.", 404)),
            Some(a) if yes => remove(api, home, a.feature, a.downloads),
            Some(_) => Ok(answer(&list(api, home)?)),
        };
    }
    let id = req.param("id");
    let Some(f) = F::feature(id) else {
        return Ok(fail(&format!("There's no feature called {id}."), 404));
    };
    if route == "PUT /api/storage/features/{id}" {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
        let Some(want) = body["on"].as_bool() else {
            return Ok(fail("Say on: true or on: false.", 400));
        };
        if on(home, f).is_none() {
            return Ok(fail(&format!("{} can't be turned off.", f.name), 409));
        }
        turn(api, home, f, want)?;
        return Ok(answer(&list(api, home)?));
    }
    remove(api, home, f, route.ends_with("/downloads"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, bytes: [u64; 3], on: Option<bool>, last: Option<u64>) -> Row {
        let f = F::feature(id).unwrap_or_else(|| panic!("{id}"));
        Row { f, on, last, bytes }
    }

    fn said(rows: &[Row], counted: Option<u64>, at: u64) -> Vec<String> {
        tips(rows, counted, at)
            .iter()
            .map(|t| t["id"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    #[test]
    fn what_is_said_to_make_room() {
        let at = 1_800_000_000;
        let gb = 1 << 30;
        let rows = |last| {
            [
                row("music", [gb, 0, 0], Some(true), last),
                row("speak", [2 * gb, 0, 0], Some(false), Some(at)),
                row("working", [0, 200 << 20, 0], None, None),
                row("email", [0, 0, 9 * gb], Some(true), None),
                row("ocr", [1 << 20, 0, 0], Some(false), None),
            ]
        };
        let old = Some(at - 40 * DAY);
        assert_eq!(
            said(&rows(old), old, at),
            ["speak-downloads", "music-off", "working-made"]
        );
        // used lately, or not counted for long enough to know: nothing is said
        for (last, counted) in [(Some(at - DAY), old), (None, Some(at - DAY)), (None, None)] {
            assert_eq!(
                said(&rows(last), counted, at),
                ["speak-downloads", "working-made"]
            );
        }
        assert_eq!(said(&rows(None), old, at).len(), 3);
    }

    #[test]
    fn every_use_named_is_one_that_is_counted() {
        for f in F::FEATURES {
            for u in f.uses {
                assert!(crate::feature_use::is_counted(u), "{}: {u}", f.id);
            }
        }
    }
}
