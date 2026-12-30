//! Anonymous usage statistics (ADR-107): opt-in, off until the user says yes, and nothing personal.
//!
//! - The first-run screen asks once; Settings › Privacy changes the answer; `fusion usage-stats on|off|status|preview`
//!   does the same from a terminal. Until someone says yes nothing is sent, and a computer that never opens the web
//!   app is never asked, so it stays off.
//! - `FUSION_NO_USAGE_STATS=1` (or the common `DO_NOT_TRACK=1`) forces it off whatever was chosen.
//! - What is sent, at most once a day: a random install id (made when the user says yes, thrown away when they say
//!   no), Fusion's version, the operating system and the processor kind, whether this is a new install or an update,
//!   and how many times each part of the app was used (a fixed list of names, see [`FEATURES`]). Never file names,
//!   paths, text, people, faces, voices, settings, addresses or anything from the library.
//! - It goes to Google Analytics 4 through its Measurement Protocol. The measurement id and API secret come from
//!   the build (`FUSION_GA_MEASUREMENT_ID`, `FUSION_GA_API_SECRET`, read at compile time; the same names at run time
//!   win). A build without them can't send anything and never asks.
//! - Offline, blocked or failing: nothing is said and nothing is retried more than once an hour; the counts wait.
//!
//! The choice lives in `<install home>/usage-stats.json`, beside the namespaces, so it holds for every namespace.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fusion_config::Env;
use fusion_reads::api::{Api, Reply, Request};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const ROUTES: [&str; 2] = ["GET /api/usage-stats", "PUT /api/usage-stats"];

/// The file the choice and the waiting counts are kept in, in the install's home.
const FILE: &str = "usage-stats.json";
/// Google Analytics 4's Measurement Protocol.
const ENDPOINT: &str = "https://www.google-analytics.com/mp/collect";
/// The variables that force it off.
const OFF_VARS: [&str; 2] = ["FUSION_NO_USAGE_STATS", "DO_NOT_TRACK"];
/// At most this many parts of the app are counted in one send (Measurement Protocol takes 25 events a request).
const MAX_FEATURES: usize = 20;

/// The parts of the app that are counted: the first word after `/api/` of a change made through the app (anything
/// but a GET), when it is one of these; else the name its feature has in `uses.json` (`sent`, one of these too, which
/// `rust/tools/feature_use.py --check` sees to); else `other`. Only these names ever leave the computer.
pub const FEATURES: &[&str] = &[
    // Settings › AI's own routes: the cheap model (ADR-123), AI tests and runs
    "ai",
    "approvals",
    "ask",
    // the assistant docked on every page (ADR-129)
    "assistant",
    "backup",
    "bench",
    // people's birthdays and other days (ADR-193)
    "birthdays",
    // morning and evening briefings, and the calendar (ADR-200, ADR-201)
    "briefing",
    // small agents for day-to-day jobs (ADR-205)
    "agents",
    "budget",
    "calendar",
    "capture",
    // what you owe people, and what to ask them (ADR-144)
    "catch-up",
    "chunks",
    // the clipboard history, and your words and snippets (ADR-138)
    "clips",
    "collections",
    // how to reach people (ADR-203)
    "contacts",
    "dataset-build",
    "datasets",
    "demo",
    "dictionary",
    "duplicates",
    "evals",
    "events",
    "faces",
    "facts",
    // websites and podcasts followed (ADR-160)
    "feeds",
    // how people are related (ADR-148)
    "family",
    "fields",
    "files",
    "flows",
    "functions",
    "graph",
    "homes",
    "hooks",
    "kinds",
    "languages",
    "learn",
    // logins from a password manager, used where they belong (ADR-217)
    "logins",
    // who may have a file, and packages of only that (ADR-172)
    "share",
    // the Make page and what it made (ADR-167)
    "made",
    "mail",
    "marketplace",
    "makedata",
    "mcp",
    "memory",
    // channels read in, and Fusion answering there (ADR-207)
    "mattermost",
    "mesh",
    // your own AI models (ADR-146)
    "mine",
    // the Monitor page's limits
    "monitor",
    "namespaces",
    "nodes",
    // what files say together (ADR-153)
    "noticed",
    "notes",
    "notifications",
    "ontology",
    // documents filed under people (ADR-148)
    "papers",
    "people",
    // the iPhone and iPad app's pairing (ADR-139)
    "phones",
    // a photo library out of iCloud Photos (ADR-151)
    "photos",
    "pictures",
    // finding and masking personal details and secrets (ADR-129)
    "pii",
    // using the Mac's apps (ADR-218)
    "pilot",
    "playground",
    "plugins",
    "prefer",
    "prompts",
    "python",
    // cameras, microphones and screens recorded at once (ADR-158)
    "recorder",
    "refine",
    "resources",
    // tasks shown once and done again (ADR-216)
    "routines",
    "same",
    "sandboxes",
    "scenes",
    "search",
    // sent from other apps (ADR-152)
    "sent",
    "settings",
    "speakers",
    "spend",
    "storage",
    // your devices' shared folder (ADR-143)
    "sync",
    "system",
    "tags",
    "telegram",
    "todos",
    "topics",
    "transcribe",
    // the guided session on an invented family (ADR-153)
    "try",
    "tune",
    // voice chat: what's said heard, answers spoken, its settings (ADR-131)
    "voice",
    "voices",
    "watch",
];

/// What is kept on disk.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
struct State {
    /// `None` until asked; then the answer.
    #[serde(default)]
    choice: Option<bool>,
    /// When it was answered (seconds since 1970).
    #[serde(default)]
    answered_at: Option<u64>,
    /// The random install id, only while the answer is yes.
    #[serde(default)]
    id: Option<String>,
    /// The version last reported (an update is reported when it changes); `None` until the first send.
    #[serde(default)]
    version: Option<String>,
    /// The day (days since 1970, UTC) of the last send.
    #[serde(default)]
    last_day: Option<u64>,
    /// When the last send went through (seconds since 1970).
    #[serde(default)]
    last_sent: Option<u64>,
    /// Counts waiting to be sent.
    #[serde(default)]
    counts: BTreeMap<String, u64>,
}

/// Whether it is on in this process (answered yes, a key in the build, nothing forcing it off).
static ON: AtomicBool = AtomicBool::new(false);
/// Counts since they were last written to the file.
static PENDING: Mutex<BTreeMap<&'static str, u64>> = Mutex::new(BTreeMap::new());
/// One reader-writer of the file at a time.
static FILE_LOCK: Mutex<()> = Mutex::new(());

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn path(env: &Env) -> PathBuf {
    crate::namespaces::root(env).join(FILE)
}

fn load(at: &Path) -> State {
    std::fs::read(at)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save(at: &Path, st: &State) -> Result<(), String> {
    if let Some(dir) = at.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let text = serde_json::to_vec_pretty(st).map_err(|e| e.to_string())?;
    let part = at.with_extension("json.part");
    std::fs::write(&part, text).map_err(|e| format!("{}: {e}", part.display()))?;
    std::fs::rename(&part, at).map_err(|e| format!("{}: {e}", at.display()))
}

/// The Measurement Protocol's measurement id and API secret: the run-time variables, else the ones built in.
fn keys(env: &Env) -> Option<(String, String)> {
    let id = env
        .non_empty("FUSION_GA_MEASUREMENT_ID")
        .map(str::to_string)
        .or_else(|| option_env!("FUSION_GA_MEASUREMENT_ID").map(str::to_string))
        .filter(|s| !s.trim().is_empty())?;
    let secret = env
        .non_empty("FUSION_GA_API_SECRET")
        .map(str::to_string)
        .or_else(|| option_env!("FUSION_GA_API_SECRET").map(str::to_string))
        .filter(|s| !s.trim().is_empty())?;
    Some((id, secret))
}

/// The variable forcing it off, when one does.
pub fn forced_off(env: &Env) -> Option<&'static str> {
    OFF_VARS.into_iter().find(|name| {
        env.non_empty(name).is_some_and(|v| {
            !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no")
        })
    })
}

fn on_for(env: &Env, st: &State) -> bool {
    st.choice == Some(true) && st.id.is_some() && keys(env).is_some() && forced_off(env).is_none()
}

/// A new random install id, from the operating system's randomness (std's hasher keys), as 32 hex digits.
fn new_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::with_capacity(32);
    for salt in 0..2u64 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(salt);
        h.write_u128(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        );
        h.write_u32(std::process::id());
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

/// The part of the app a request is, when it is counted: changes only (not GETs), under `/api/`.
pub fn feature_of(method: &str, path: &str) -> Option<&'static str> {
    if method.eq_ignore_ascii_case("GET")
        || method.eq_ignore_ascii_case("HEAD")
        || method.eq_ignore_ascii_case("OPTIONS")
    {
        return None;
    }
    let rest = path.strip_prefix("/api/")?;
    let word = rest.split(['/', '?']).next().unwrap_or_default();
    // every route has its feature in uses.json (ADR-165): what pages send by themselves isn't a use, and a route
    // whose own word isn't one of the fixed names is counted under its feature's
    let feature = crate::feature_use::sent(method, path);
    if feature == Some(None) {
        return None;
    }
    let known = |name: &str| FEATURES.iter().copied().find(|f| *f == name);
    known(word)
        .or_else(|| feature.flatten().and_then(known))
        .or(Some("other"))
}

/// Counts one use of a part of the app (nothing when it's off).
pub fn count(feature: &'static str) {
    if !ON.load(Ordering::Relaxed) {
        return;
    }
    let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
    *pending.entry(feature).or_default() += 1;
}

/// The server's middleware: counts what the app is used for, by part, when it's on.
pub async fn layer(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if ON.load(Ordering::Relaxed)
        && let Some(f) = feature_of(req.method().as_str(), req.uri().path())
    {
        count(f);
    }
    next.run(req).await
}

/// The operating system's name as reported.
fn os() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macos",
        "linux" => "linux",
        "windows" => "windows",
        _ => "other",
    }
}

/// What a send would be: the Measurement Protocol's body. `id` is the install id; `today` the day (days since
/// 1970); `counts` what's waiting.
fn payload(st: &State, id: &str, now: u64, counts: &BTreeMap<String, u64>) -> Value {
    let base = || {
        json!({
            "app_version": fusion_config::VERSION,
            "os": os(),
            "arch": std::env::consts::ARCH,
            // a session a day, so the day's events read as one visit; engagement is required for reports
            "session_id": (now / 86_400).max(1).to_string(),
            "engagement_time_msec": 1,
        })
    };
    let mut events = Vec::new();
    match &st.version {
        None => events.push(json!({"name": "fusion_install", "params": base()})),
        Some(v) if v != fusion_config::VERSION => {
            let mut p = base();
            p["from_version"] = json!(v.chars().take(40).collect::<String>());
            events.push(json!({"name": "fusion_update", "params": p}));
        }
        Some(_) => {}
    }
    events.push(json!({"name": "fusion_active", "params": base()}));
    let mut used: Vec<(&String, &u64)> = counts.iter().filter(|(_, n)| **n > 0).collect();
    used.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    for (feature, n) in used.into_iter().take(MAX_FEATURES) {
        let mut p = base();
        p["feature"] = json!(feature);
        p["uses"] = json!(n);
        events.push(json!({"name": "fusion_feature", "params": p}));
    }
    json!({
        "client_id": id,
        "non_personalized_ads": true,
        "user_properties": {
            "app_version": {"value": fusion_config::VERSION},
            "os": {"value": os()},
            "arch": {"value": std::env::consts::ARCH},
        },
        "events": events,
    })
}

/// The counts in memory moved into the file's (so a restart loses at most an hour's).
fn drain_into(st: &mut State) {
    let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
    for (f, n) in std::mem::take(&mut *pending) {
        *st.counts.entry(f.to_string()).or_default() += n;
    }
}

/// Whether a send is due: on, and not sent today (or a new version since).
fn due(st: &State, today: u64) -> bool {
    st.last_day != Some(today) || st.version.as_deref() != Some(fusion_config::VERSION)
}

/// One look: the counts written down and, when due, today's send. Quiet on every failure.
async fn tick(env: &Env, client: &reqwest::Client) {
    let at = path(env);
    let (body, url) = {
        let _held = FILE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let mut st = load(&at);
        let on = on_for(env, &st);
        ON.store(on, Ordering::Relaxed);
        if !on {
            PENDING
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
            return;
        }
        drain_into(&mut st);
        let _ = save(&at, &st);
        let now = now_secs();
        let (Some(id), Some((mid, secret))) = (st.id.clone(), keys(env)) else {
            return;
        };
        if !due(&st, now / 86_400) {
            return;
        }
        (
            payload(&st, &id, now, &st.counts),
            format!("{ENDPOINT}?measurement_id={mid}&api_secret={secret}"),
        )
    };
    let sent = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .is_ok_and(|r| r.status().is_success());
    if !sent {
        return; // offline or refused: the counts wait for the next hour
    }
    let _held = FILE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut st = load(&at);
    if st.choice != Some(true) {
        return; // turned off while it was sending
    }
    let now = now_secs();
    // what was sent comes off; anything counted since stays
    if let Some(events) = body["events"].as_array() {
        for e in events {
            if let (Some(f), Some(n)) = (
                e["params"]["feature"].as_str(),
                e["params"]["uses"].as_u64(),
            ) && let Some(left) = st.counts.get_mut(f)
            {
                *left = left.saturating_sub(n);
            }
        }
    }
    st.counts.retain(|_, n| *n > 0);
    st.version = Some(fusion_config::VERSION.to_string());
    st.last_day = Some(now / 86_400);
    st.last_sent = Some(now);
    let _ = save(&at, &st);
}

/// Starts the hourly look (the server, when it runs alone). The first comes a minute after start.
pub fn start(env: Env) {
    {
        let _held = FILE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        ON.store(on_for(&env, &load(&path(&env))), Ordering::Relaxed);
    }
    let _ = std::thread::Builder::new()
        .name("usage-stats".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            let Ok(client) = reqwest::Client::builder()
                .timeout(Duration::from_secs(15))
                .user_agent(concat!("fusion/", env!("CARGO_PKG_VERSION")))
                .build()
            else {
                return;
            };
            std::thread::sleep(Duration::from_secs(60));
            loop {
                rt.block_on(tick(&env, &client));
                std::thread::sleep(Duration::from_secs(3600));
            }
        });
}

/// What the Settings card and the first-run question show: the answer, whether this build can send, what forces it
/// off, and exactly what the next send would be.
fn status(env: &Env) -> Value {
    let _held = FILE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut st = load(&path(env));
    drain_into(&mut st);
    let available = keys(env).is_some();
    let forced = forced_off(env);
    let on = on_for(env, &st);
    let preview = payload(
        &st,
        st.id.as_deref().unwrap_or("(made when you say yes)"),
        now_secs(),
        &st.counts,
    );
    json!({
        "choice": st.choice,
        "on": on,
        "available": available,
        "forced_off": forced,
        "ask": st.choice.is_none() && available && forced.is_none(),
        "install_id": st.id,
        "last_sent": st.last_sent,
        "endpoint": ENDPOINT,
        "features": FEATURES,
        "preview": preview,
    })
}

/// Records the answer. Yes makes an install id; no throws the id and the waiting counts away.
fn choose(env: &Env, yes: bool) -> Result<Value, String> {
    {
        let _held = FILE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let at = path(env);
        let mut st = load(&at);
        st.choice = Some(yes);
        st.answered_at = Some(now_secs());
        if yes {
            if st.id.is_none() {
                st.id = Some(new_id());
            }
        } else {
            st = State {
                choice: Some(false),
                answered_at: st.answered_at,
                ..State::default()
            };
            PENDING
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
        }
        save(&at, &st)?;
        ON.store(on_for(env, &st), Ordering::Relaxed);
    }
    Ok(status(env))
}

fn reply(v: Value) -> Reply {
    Reply::Json {
        status: 200,
        body: fusion_resources::model::py_of_json(&v),
    }
}

/// `/api/usage-stats` (`fusion_reads::api::Extra`): `GET` the status, `PUT {choice: true|false}`.
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let env = api.env.clone();
    if route == "GET /api/usage-stats" {
        return Some(Ok(reply(status(&env))));
    }
    let choice = serde_json::from_slice::<Value>(&req.body)
        .ok()
        .and_then(|v| v.get("choice").and_then(Value::as_bool));
    Some(Ok(match choice {
        Some(yes) => match choose(&env, yes) {
            Ok(v) => reply(v),
            Err(e) => fusion_reads::api::fail(&format!("The choice wasn't saved: {e}"), 500),
        },
        None => fusion_reads::api::fail("Send {\"choice\": true} or {\"choice\": false}.", 400),
    }))
}

const USAGE: &str = "fusion usage-stats: anonymous usage statistics (off unless you turn them on)
  fusion usage-stats status    whether they're on, and why not when they aren't
  fusion usage-stats preview   exactly what the next daily send would be
  fusion usage-stats on        turn them on (makes a random install id)
  fusion usage-stats off       turn them off (throws the id and the waiting counts away)
FUSION_NO_USAGE_STATS=1 or DO_NOT_TRACK=1 forces them off. What is sent: docs/usage-stats.md";

/// `fusion usage-stats …`.
pub fn command(words: &[String]) -> std::process::ExitCode {
    let env = Env::process();
    let said = |v: &Value| {
        let why = if v["on"] == true {
            "on: once a day, Fusion sends its version, the system, and how often each part was used"
                .to_string()
        } else if let Some(var) = v["forced_off"].as_str() {
            format!("off: {var} forces them off")
        } else if v["available"] != true {
            "off: this build has no analytics key, so it can't send anything".to_string()
        } else if v["choice"] == false {
            "off: you said no".to_string()
        } else {
            "off: not asked yet (the web app asks on first run)".to_string()
        };
        println!("Usage statistics are {why}.");
    };
    match words.first().map(String::as_str) {
        Some("status") | None => {
            said(&status(&env));
            std::process::ExitCode::SUCCESS
        }
        Some("preview") => {
            let v = status(&env);
            println!(
                "{}",
                serde_json::to_string_pretty(&v["preview"]).unwrap_or_default()
            );
            std::process::ExitCode::SUCCESS
        }
        Some(w @ ("on" | "off")) => match choose(&env, w == "on") {
            Ok(v) => {
                said(&v);
                std::process::ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("fusion usage-stats: the choice wasn't saved: {e}");
                std::process::ExitCode::FAILURE
            }
        },
        _ => {
            println!("{USAGE}");
            std::process::ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_at(name: &str) -> (Env, PathBuf) {
        let home = PathBuf::from(std::env::var_os("TMPDIR").unwrap_or_default())
            .join(format!("usage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let mut env = Env::default();
        env.set("FUSION_HOME", &home.to_string_lossy());
        env.set("PYTTS_HOME", &home.to_string_lossy());
        (env, home)
    }

    #[test]
    fn only_changes_under_the_api_are_counted_and_only_by_known_names() {
        assert_eq!(feature_of("GET", "/api/search"), None);
        assert_eq!(feature_of("POST", "/api/flows/abc/run"), Some("flows"));
        assert_eq!(feature_of("PUT", "/api/faces?x=1"), Some("faces"));
        assert_eq!(
            feature_of("POST", "/api/dataset-build/make"),
            Some("dataset-build")
        );
        assert_eq!(
            feature_of("POST", "/api/My%20secret%20file.mp3"),
            Some("other")
        );
        assert_eq!(feature_of("POST", "/hooks/abc"), None);
        assert_eq!(feature_of("PUT", "/api/usage-stats"), None);
    }

    #[test]
    fn a_first_send_is_an_install_then_daily_then_an_update_on_a_new_version() {
        let mut st = State::default();
        let counts = BTreeMap::from([("flows".to_string(), 3), ("search".to_string(), 0)]);
        let p = payload(&st, "abc", 86_400 * 20_000, &counts);
        let names: Vec<&str> = p["events"]
            .as_array()
            .map(|e| e.iter().filter_map(|e| e["name"].as_str()).collect())
            .unwrap_or_default();
        assert_eq!(names, ["fusion_install", "fusion_active", "fusion_feature"]);
        assert_eq!(p["client_id"], "abc");
        assert_eq!(p["events"][2]["params"]["uses"], 3);
        assert_eq!(p["events"][0]["params"]["session_id"], "20000");
        st.version = Some(fusion_config::VERSION.to_string());
        let p = payload(&st, "abc", 0, &BTreeMap::new());
        assert_eq!(p["events"].as_array().map(Vec::len), Some(1));
        st.version = Some("0.0.1".to_string());
        let p = payload(&st, "abc", 0, &BTreeMap::new());
        assert_eq!(p["events"][0]["name"], "fusion_update");
        assert_eq!(p["events"][0]["params"]["from_version"], "0.0.1");
    }

    #[test]
    fn the_payload_holds_nothing_but_its_fixed_fields() {
        let st = State::default();
        let counts = BTreeMap::from([("flows".to_string(), 1)]);
        let p = payload(&st, "id", 1, &counts);
        let allowed = [
            "app_version",
            "os",
            "arch",
            "session_id",
            "engagement_time_msec",
            "from_version",
            "feature",
            "uses",
        ];
        for e in p["events"].as_array().into_iter().flatten() {
            for k in e["params"].as_object().into_iter().flat_map(|o| o.keys()) {
                assert!(allowed.contains(&k.as_str()), "unexpected parameter {k}");
            }
        }
        let keys: Vec<&String> = p
            .as_object()
            .map(|o| o.keys().collect())
            .unwrap_or_default();
        assert_eq!(
            keys,
            [
                "client_id",
                "non_personalized_ads",
                "user_properties",
                "events"
            ]
        );
    }

    #[test]
    fn off_by_default_yes_makes_an_id_and_no_throws_it_away() {
        let (mut env, home) = env_at("choice");
        let v = status(&env);
        assert_eq!(v["choice"], Value::Null);
        assert_eq!(v["on"], false);
        env.set("FUSION_GA_MEASUREMENT_ID", "G-TEST");
        env.set("FUSION_GA_API_SECRET", "test");
        assert_eq!(status(&env)["ask"], true);
        let v = choose(&env, true).unwrap_or_default();
        assert_eq!(v["on"], true);
        let id = v["install_id"].as_str().unwrap_or_default().to_string();
        assert_eq!(id.len(), 32);
        // forced off by the environment, whatever was chosen
        env.set("DO_NOT_TRACK", "1");
        assert_eq!(status(&env)["on"], false);
        assert_eq!(status(&env)["forced_off"], "DO_NOT_TRACK");
        env.set("DO_NOT_TRACK", "0");
        assert_eq!(status(&env)["on"], true);
        let v = choose(&env, false).unwrap_or_default();
        assert_eq!(v["install_id"], Value::Null);
        assert_eq!(v["on"], false);
        assert_eq!(v["ask"], false);
        let v = choose(&env, true).unwrap_or_default();
        assert_ne!(v["install_id"].as_str().unwrap_or_default(), id);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_send_is_due_once_a_day_or_on_a_new_version() {
        let mut st = State {
            version: Some(fusion_config::VERSION.to_string()),
            last_day: Some(10),
            ..State::default()
        };
        assert!(!due(&st, 10));
        assert!(due(&st, 11));
        st.version = Some("old".to_string());
        assert!(due(&st, 10));
    }
}
