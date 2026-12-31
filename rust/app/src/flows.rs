//! Fusion's flow engine in the API's process (plan P4; ADR-025): the runner started with the API when it runs alone and
//! stopped with it, over the catalogue (fusion-resources' output store and resources, on a connection of their own)
//! and the app's watcher. [`AppHost`] is what the engine asks of the app (the node pause, a transcription going, the
//! worker limit, the event bus, the watcher's queue, triage's look at a file), and what the built-in steps reach
//! through `Host::as_any` (a [`fusion_steps::App`]). The flows: the built-in `transcription` (today's pipeline, shown
//! and run only when asked), then each `<home>/flows/<id>.json`. flows.json can turn the runner off.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fusion_flow::{FileState, Host, Pause, Runner, RunnerConfig};
use fusion_reads::api::Api;
use fusion_resources::DerivedStore;
use fusion_resources::engine::{self, CatalogueOutputs, CatalogueResources};
use pycompat::Py;
use serde_json::{Value, json};

/// The app, for the engine.
pub struct AppHost {
    api: Arc<Api>,
    app: fusion_steps::App,
    /// The watched folders as last read (for their kinds and flows, ADR-060), and when.
    folders: Mutex<Option<(Instant, Arc<Vec<pycompat::Dict>>)>>,
}

/// How long the watched folders' rules are kept before they're read again.
const FOLDERS_FOR: Duration = Duration::from_secs(5);

/// The watcher, when it runs: `$w` bound to it in `$then`.
macro_rules! with_watcher {
    (|$w:ident| $then:expr) => {{
        let rt = fusion_server::runtime::get();
        let found = rt
            .as_ref()
            .and_then(|rt| rt.watcher.lock().unwrap_or_else(|e| e.into_inner()).clone());
        found.map(|$w| $then)
    }};
}

/// The watcher looks at its queue now.
pub fn look_for_recordings() {
    with_watcher!(|w| w.poke());
}

/// The watcher's word on a recording now: queued, running, or None.
fn progress_of(path: &str) -> Option<String> {
    with_watcher!(|w| w
        .in_progress()
        .into_iter()
        .find(|(p, _)| p == path)
        .map(|(_, s)| s.to_string()))
    .flatten()
}

/// The watcher's numbers the built-in flow shows (`GET /api/watch`'s, those the canvas needs).
fn watching() -> Option<Value> {
    let status = with_watcher!(|w| w.status())?;
    let status = pycompat::to_json(&Py::Dict(status));
    let pick = |k: &str| status.get(k).cloned().unwrap_or(Value::Null);
    let recent: Vec<Value> = status
        .get("recent")
        .and_then(Value::as_array)
        .map(|r| r.iter().take(10).cloned().collect())
        .unwrap_or_default();
    Some(json!({
        "paused": pick("paused"), "queued": pick("queued"), "running": pick("running"), "runs": pick("runs"),
        "settling": pick("settling"), "waiting": pick("waiting"), "folders": pick("folders"),
        "last_scan": pick("last_scan"), "recent": recent,
    }))
}

/// triage's look at a file, as its reasons go (`inspect::classify` for a file here).
pub fn file_state(path: &Path) -> FileState {
    let found = fusion_server::triage::inspect::look(path);
    let cant = if found.denied {
        FileState::Permission
    } else {
        FileState::Unreadable
    };
    match found.exists {
        Some(false) if found.placeholder.is_some() => FileState::ICloud,
        Some(false) => FileState::Gone,
        None => cant,
        Some(true) if found.dataless => FileState::ICloud,
        Some(true) if found.readable == Some(false) => cant,
        Some(true) if found.size == Some(0) => FileState::Empty,
        Some(true) => FileState::Ok,
    }
}

impl AppHost {
    pub fn new(api: Arc<Api>) -> AppHost {
        let app = fusion_steps::App {
            api: api.clone(),
            progress: Arc::new(progress_of),
            watching: Arc::new(watching),
            poke: Arc::new(|name: &str| match name {
                "copier" => {
                    if let Some(rt) = fusion_server::runtime::get() {
                        rt.poke_copier();
                    }
                }
                "graph" => fusion_server::runtime::poke_graph(),
                _ => {}
            }),
        };
        AppHost {
            api,
            app,
            folders: Mutex::new(None),
        }
    }

    /// The watched folders (read again every few seconds).
    fn folders(&self) -> Arc<Vec<pycompat::Dict>> {
        let mut slot = self.folders.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, f)) = slot.as_ref()
            && at.elapsed() < FOLDERS_FOR
        {
            return f.clone();
        }
        let f = Arc::new(
            self.api
                .store()
                .and_then(|st| fusion_reads::catalog::watches(&st))
                .unwrap_or_default(),
        );
        *slot = Some((Instant::now(), f.clone()));
        f
    }

    /// The rules of the source a resource came from (ADR-060): the watched folder its file is in (by its path, or a
    /// recording's place on a remote). None: no source with rules (everything runs as before). A new kind of source
    /// (a watched mailbox) adds its own lookup here.
    pub fn source_rules(
        &self,
        r: &fusion_flow::ResourceView,
    ) -> Option<fusion_reads::sources::SourceRules> {
        if let Some(found) = self.mail_rules(r) {
            return Some(found);
        }
        let folders = self.folders();
        if folders.is_empty() {
            return None;
        }
        let rules = |path: &str| {
            fusion_reads::sources::folder_of(&folders, path)
                .map(fusion_reads::sources::rules_of)
                .filter(|r| !r.is_default())
        };
        if let Some(found) = r.path.as_deref().and_then(rules) {
            return Some(found);
        }
        let media = r.media_id?;
        let remote = self.api.store().ok().and_then(|st| {
            fusion_reads::db::one(
                &st,
                "SELECT remote FROM media WHERE id = ?",
                &[Py::Int(media.into())],
            )
            .ok()
            .flatten()
            .map(|row| fusion_reads::db::at(&row, "remote").to_str())
        })?;
        rules(&remote)
    }

    /// An email from a watched email account, or a file attached to one: that account's flows (its kinds are
    /// applied by `email.parse`, which leaves out the attachments it doesn't take).
    fn mail_rules(
        &self,
        r: &fusion_flow::ResourceView,
    ) -> Option<fusion_reads::sources::SourceRules> {
        if r.kind != "email" && r.parent_id.is_none() {
            return None;
        }
        let st = self.api.store().ok()?;
        let row = fusion_reads::db::one(
            &st,
            "SELECT r.watch_path AS own, p.watch_path AS parent FROM resources r \
             LEFT JOIN resources p ON p.id = r.parent_id WHERE r.id = ?",
            &[Py::Int(r.id.into())],
        )
        .ok()
        .flatten()?;
        let wp = ["own", "parent"]
            .into_iter()
            .map(|k| fusion_reads::db::at(&row, k).to_str())
            .find(|w| w.starts_with("imap:"))?;
        let home = fusion_reads::api::home(&self.api);
        let account = fusion_mail::settings::account_of(&home, &wp)?;
        Some(fusion_reads::sources::SourceRules::from_json(
            &serde_json::json!({ "flows": account.flows }),
        ))
        .filter(|r| !r.is_default())
    }
}

impl Host for AppHost {
    fn paused(&self) -> Pause {
        match fusion_server::runtime::pause_state(&self.api)
            .and_then(|d| d.get_str("mode").map(Py::to_str))
            .as_deref()
        {
            Some("now") => Pause::Now,
            Some("finish") => Pause::Finish,
            _ => Pause::None,
        }
    }

    fn utc_offset(&self, at: f64) -> i64 {
        let t = at as i64;
        let wall = fusion_calendar::zone::local(fusion_calendar::zone::here(), t);
        wall.and_utc().timestamp() - t
    }

    fn worth_starting(&self, flow: &fusion_flow::Flow) -> bool {
        crate::agents::worth_starting(&self.api, flow)
    }

    fn transcribing(&self) -> bool {
        with_watcher!(|w| w.run_going()).unwrap_or(false)
    }

    /// The node's processing lanes now (the settings, the schedule, the app's limit; at most the CPU count).
    fn cpu_limit(&self) -> Option<usize> {
        let cfg = self.api.cfg().ok()?;
        let now = fusion_reads::limit::effective(&cfg, &self.api.env, None, None).ok()?;
        fusion_reads::db::i(fusion_reads::db::at(&now, "lanes"))
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n > 0)
    }

    /// What the runs nobody waits for may have on a computer that's busy with something else (ADR-185).
    fn own_limit(&self) -> Option<usize> {
        use fusion_reads::rest::Ease;
        match fusion_reads::rest::ease() {
            Ease::Full => None,
            Ease::Half => {
                Some(usize::try_from(fusion_reads::limit::cpus() / 2).map_or(1, |n| n.max(1)))
            }
            Ease::One => Some(1),
            Ease::Still | Ease::Stop => Some(0),
        }
    }

    fn publish(&self, event: &Value) {
        self.api
            .publish(&fusion_resources::model::py_of_json(event));
    }

    /// A watched folder's `flows: {"<id>": false}` keeps that flow off its files (ADR-060); the face flows run by
    /// themselves only while face recognition is on (the Faces page's switch).
    fn admits(&self, flow: &str, resource: &fusion_flow::ResourceView) -> bool {
        if !fusion_steps::builtin::runs_by_itself(&fusion_reads::api::home(&self.api), flow) {
            return false;
        }
        self.source_rules(resource)
            .and_then(|r| r.runs(flow))
            .unwrap_or(true)
    }

    /// As `POST /api/watch/add` with this one file: the watcher started when it isn't, the file first in its queue.
    fn transcribe(&self, path: &str) -> Result<(), String> {
        let rt = fusion_server::runtime::get().ok_or("the API's services aren't running")?;
        rt.start_watch()
            .map_err(|e| format!("{}: {}", e.kind, e.message))?;
        let n = with_watcher!(|w| w.retry(&[path.to_string()])).ok_or("not watching")?;
        fusion_reads::logs::info(&format!(
            "added {n} recording(s) to the queue (from a flow)"
        ));
        self.api.publish(&fusion_reads::py::dict([
            ("type", Py::Str("watch.queue".into())),
            ("added", Py::Int(n.into())),
        ]));
        Ok(())
    }

    fn unqueue(&self, path: &str) -> bool {
        with_watcher!(|w| w.skip(&[path.to_string()]) > 0).unwrap_or(false)
    }

    fn file_state(&self, path: &Path) -> FileState {
        file_state(path)
    }

    /// A feature turned off under Storage (ADR-213).
    fn off(&self, step: &str) -> Option<String> {
        fusion_reads::budget::features::step_off(&fusion_reads::api::home(&self.api), step)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        &self.app
    }
}

/// Whether an event published on the bus is one the runner looks at (the watcher's, a node sending recordings,
/// resources catalogued, a tag added): the rest (its own `flow.*` among them) aren't handed over.
fn wakes(ev: &Py) -> bool {
    let Py::Dict(d) = ev else { return false };
    matches!(d.get_str("type"), Some(Py::Str(t))
        if t.starts_with("watch.") || t.starts_with("media.") || t == "resource.added" || t == "node.received"
            || t == "tag.added")
}

/// The runner started for this API (alone: the watcher and the catalogue are this process's), its flows taken; a
/// reason in the log when it can't start, and the API goes on without it, trying again in the background: a Fusion
/// opened right after it was closed finds the one before still finishing its steps, and takes over once it's gone.
pub fn start(api: &Arc<Api>) {
    let home = fusion_reads::api::home(api);
    let settings = fusion_steps::settings::load(&home);
    if !settings.enabled {
        eprintln!("fusion: the flow runner is off (flows.json \"enabled\": false)");
        return;
    }
    match runner(api, &home, &settings) {
        Ok(r) => take_flows(&r, &home),
        Err(e) => {
            eprintln!("fusion: the flow runner isn't running yet: {e}. Fusion keeps trying.");
            start_later(api.clone(), home, e);
        }
    }
    backfill_meaning(api.clone());
    backfill_languages(api.clone());
}

/// The runner tried again until it starts: every two seconds for a minute, then twice a minute.
fn start_later(api: Arc<Api>, home: std::path::PathBuf, first: String) {
    let Ok(tokio) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("flows-start".into())
        .spawn(move || {
            let _in = tokio.enter();
            let mut last = first;
            for n in 0u32.. {
                std::thread::sleep(std::time::Duration::from_secs(if n < 30 { 2 } else { 30 }));
                let settings = fusion_steps::settings::load(&home);
                if !settings.enabled {
                    return;
                }
                match runner(&api, &home, &settings) {
                    Ok(r) => {
                        take_flows(&r, &home);
                        fusion_reads::logs::info("flows: the flow runner is running now");
                        return;
                    }
                    Err(e) if e == last => {}
                    Err(e) => {
                        fusion_reads::logs::warning(&format!(
                            "flows: the flow runner isn't running yet: {e}"
                        ));
                        last = e;
                    }
                }
            }
        });
    if let Err(e) = spawned {
        eprintln!("fusion: the flow runner won't be tried again: {e}");
    }
}

/// The workflows' steps at work, for the pause's status.
fn steps_going() -> Vec<String> {
    let Some(r) = fusion_flow::runner() else {
        return Vec::new();
    };
    r.at_work()
        .into_iter()
        .map(|(flow, node, n)| {
            let files = if n == 1 {
                String::new()
            } else {
                format!(" ({n} files)")
            };
            format!("the step {node} of the workflow {flow}{files}")
        })
        .collect()
}

/// A started runner's flows: the built-in ones, the user's files, the plugins' hooks; and the bus's events to it.
fn take_flows(r: &Arc<Runner>, home: &Path) {
    fusion_flow::set_runner(Some(r.clone()));
    static TOLD: std::sync::Once = std::sync::Once::new();
    TOLD.call_once(|| fusion_reads::rest::also(steps_going));
    let mut flows = match fusion_steps::builtin::flows() {
        Ok(f) => f,
        Err(p) => {
            eprintln!("fusion: the built-in flow doesn't read: {p:?}");
            Vec::new()
        }
    };
    // refining datasets (ADR-056): its default flow, beside the built-in ones
    flows.extend(fusion_refine::flows::flows());
    // email (P14): each new email read, its attachments on to their flows
    flows.extend(fusion_mail::flows::flows());
    // documents (P13): each new document read (details, text, OCR of scanned pages, parts); a PDF by hand
    flows.extend(fusion_documents::flows::flows());
    // page layout (ADR-126): reading order, tables and fields of any document, by hand
    flows.extend(fusion_layout::flows::flows());
    // the learning loops (ADR-103): learn, check, ask, use; by hand
    flows.extend(crate::learning::flows());
    // Better answer? on a schedule (ADR-084): off until the owner turns it on
    flows.extend(crate::prefer_fill::flows());
    // morning and evening briefings (ADR-200)
    flows.extend(crate::briefing::flows());
    for listed in fusion_steps::files::FlowFiles::for_home(home).list() {
        match listed.flow {
            Ok(f) => flows.push(f),
            Err(p) => fusion_reads::logs::warning(&format!(
                "flows: {} doesn't read: {}",
                listed.path.display(),
                p.iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ")
            )),
        }
    }
    // the plugins' hooks, as flows (off until their plugin's hooks are turned on)
    if let Some(ps) = crate::plugin::loaded() {
        flows.extend(ps.flows());
    }
    for f in flows {
        let id = f.id.clone();
        if let Err(p) = r.put_flow(f) {
            fusion_reads::logs::warning(&format!(
                "flows: '{id}' isn't taken: {}",
                p.iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ")
            ));
        }
    }
    // the bus's events wake the live feeds sooner (they're lossy: the cursors are the truth)
    fusion_reads::api::add_observer(Box::new(|ev: &Py| {
        if wakes(ev)
            && let Some(r) = fusion_flow::runner()
        {
            r.observe(&pycompat::to_json(ev));
        }
    }));
}

/// Every resource's language and the names documents, mail and web pages say (ADR-121), for files read before the
/// `lang.detect` and `text.names` nodes (and kinds no default flow runs them on): two minutes after the start, then
/// every ten minutes, a few hundred at a time. Both run here and nothing is sent anywhere.
fn backfill_languages(api: Arc<Api>) {
    let spawned = std::thread::Builder::new()
        .name("language-backfill".into())
        .spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(120));
            loop {
                let run = || -> Result<(i64, i64), String> {
                    let st = api.store().map_err(|e| e.to_string())?;
                    let (mut found, mut names) = (0, 0);
                    let work = fusion_reads::rest::begin("finding files' languages");
                    // (a few at a time: somebody may ask something meanwhile)
                    for _ in 0..120 {
                        work.hold();
                        let l = fusion_resources::language::backfill(&st, 50).map_err(|e| e.message)?;
                        let n = fusion_resources::reader::graph_backfill(&st, 8).map_err(|e| e.message)?;
                        let num = |v: &pycompat::Py, k: &str| {
                            fusion_reads::db::i(fusion_reads::py::get_or_none(v, k)).unwrap_or(0)
                        };
                        found += num(&l, "found");
                        names += num(&n, "read");
                        if num(&l, "left") == 0 && num(&n, "left") == 0 {
                            break;
                        }
                    }
                    Ok((found, names))
                };
                match run() {
                    Ok((0, 0)) => {}
                    Ok((found, names)) => fusion_reads::logs::info(&format!(
                        "languages: {found} file(s)' language found; names read in {names} document(s)"
                    )),
                    Err(e) => fusion_reads::logs::warning(&format!(
                        "languages: files' languages weren't looked for: {e}. Fusion tries again in 10 minutes."
                    )),
                }
                std::thread::sleep(std::time::Duration::from_secs(600));
            }
        });
    if let Err(e) = spawned {
        fusion_reads::logs::warning(&format!("languages: the backfill didn't start: {e}"));
    }
}

/// Whether a feature was turned off under Storage (ADR-213).
fn off_here(api: &Api, id: &str) -> bool {
    fusion_reads::budget::features::is_off(&fusion_reads::api::home(api), id)
}

/// Search by meaning (ADR-075), caught up in the background a minute after the app starts and every ten minutes: the
/// recordings and the files with text (documents, emails, OCR) that have no passages for the model Settings › Ask
/// chooses, or whose text changed since, one at a time. Only when that model costs nothing (the built-in local model, Ollama, LM Studio):
/// an AI provider's embeddings are made when the owner builds the index in Settings › Ask. New files are kept up by
/// the `text.embed` node in their flows; this covers the files taken in before it, and a change of model.
fn backfill_meaning(api: Arc<Api>) {
    let spawned = std::thread::Builder::new()
        .name("meaning-backfill".into())
        .spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(60));
            let (mut all, mut said) = (true, String::new());
            loop {
                if off_here(&api, "meaning") {
                    // (all of it is looked at again once it's back on: things came in meanwhile)
                    all = true;
                    std::thread::sleep(std::time::Duration::from_secs(30));
                    continue;
                }
                match meaning_catch_up(&api, all) {
                    Ok(lines) => {
                        for l in lines {
                            fusion_reads::logs::info(&format!("search by meaning: {l}"));
                        }
                        all = false;
                        said.clear();
                    }
                    // the same trouble is said once
                    Err(e) if e == said => {}
                    Err(e) => {
                        fusion_reads::logs::warning(&format!(
                            "search by meaning: recordings and files aren't indexed yet: {e}. Fusion tries again in \
                             10 minutes."
                        ));
                        said = e;
                    }
                }
                std::thread::sleep(std::time::Duration::from_secs(600));
            }
        });
    if let Err(e) = spawned {
        fusion_reads::logs::warning(&format!(
            "search by meaning: the backfill didn't start: {e}"
        ));
    }
}

/// Every index of meanings kept side by side (ADR-125) brought up to date, when its model costs nothing: the index
/// in use first, then the others kept (the model used before EmbeddingGemma 2, say). The index in use gets the
/// recordings too, so a new recording is found by meaning without building anything and a change of model loses
/// none; the older index stays as it is. What was done, a line per index.
fn meaning_catch_up(api: &Arc<Api>, all: bool) -> Result<Vec<String>, String> {
    let cfg = api.cfg().map_err(|e| e.message)?;
    let home = fusion_reads::api::home(api);
    let st = api.store().map_err(|e| e.to_string())?;
    let current = fusion_reads::rag::Embedder::new(&cfg, &home).map_err(|e| e.message)?;
    let kept = fusion_reads::rag_texts::indexes(&home).map_err(|e| e.message)?;
    let mut ids = vec![current.id.clone()];
    ids.extend(
        kept.iter()
            .map(|i| i.model.clone())
            .filter(|m| *m != current.id),
    );
    let mut lines = Vec::new();
    let work = fusion_reads::rest::begin("indexing for search by meaning");
    for (n, id) in ids.iter().enumerate() {
        if !fusion_reads::rag_texts::free(id) {
            continue;
        }
        let emb = match fusion_reads::rag::Embedder::for_index(&cfg, &home, id) {
            Ok(e) => e,
            Err(e) if n > 0 => {
                fusion_reads::logs::warning(&format!(
                    "search by meaning: the index {id} isn't kept up: {}",
                    e.message
                ));
                continue;
            }
            Err(e) => return Err(e.message),
        };
        let (mut files, mut recordings, mut passages) = (0usize, 0usize, 0i64);
        let stale = fusion_reads::rag_texts::stale(&st, &emb).map_err(|e| e.message)?;
        for x in stale {
            work.hold();
            if off_here(api, "meaning") {
                return Ok(lines);
            }
            // (between a long report's passages too: it waits, and stops, like everything else in the background)
            let made = fusion_reads::rag_texts::build_while(&st, &emb, x, false, &mut |_, _| {
                work.hold();
                !off_here(api, "meaning")
            });
            match made {
                Ok(None) => return Ok(lines),
                Ok(Some(o)) => {
                    files += usize::from(o.made);
                    passages += o.passages as i64;
                }
                // one file's failure (a model that won't load stops them all)
                Err(e) if files == 0 && passages == 0 => {
                    if n == 0 {
                        return Err(format!("x{x}: {}", e.message));
                    }
                    fusion_reads::logs::warning(&format!(
                        "search by meaning: {id}: x{x}: {}",
                        e.message
                    ));
                    break;
                }
                Err(e) => {
                    fusion_reads::logs::warning(&format!("search by meaning: x{x}: {}", e.message))
                }
            }
        }
        if n == 0 {
            // every recording with words the index in use hasn't: the ones transcribed since, and the ones an
            // older index has after a change of model. One changed since is looked at again when Fusion starts
            // (`all`): reading every transcript every time would be a waste.
            let have = fusion_reads::rag::indexed_media(&home, id).map_err(|e| e.message)?;
            for m in fusion_ask::meaning::Meaning::candidates(&st, None)? {
                if have.contains(&m) && !all {
                    continue;
                }
                work.hold();
                if off_here(api, "meaning") {
                    return Ok(lines);
                }
                match fusion_reads::rag::build_ids(&st, &[m], &cfg, &emb, None, false) {
                    Ok(r) => {
                        let get = |k: &str| {
                            fusion_reads::db::i(fusion_reads::py::get_or_none(&r, k)).unwrap_or(0)
                        };
                        recordings += usize::from(get("indexed") > 0);
                        passages += get("passages");
                    }
                    // the first one failing means the model won't load: the rest would fail the same way
                    Err(e) if recordings == 0 && files == 0 => {
                        return Err(format!("#{m}: {}", e.message));
                    }
                    Err(e) => fusion_reads::logs::warning(&format!(
                        "search by meaning: #{m}: {}",
                        e.message
                    )),
                }
            }
        }
        if files + recordings > 0 {
            lines.push(format!(
                "{id}: {files} file(s) with text and {recordings} recording(s) indexed ({passages} passages)"
            ));
        }
    }
    Ok(lines)
}

fn runner(
    api: &Arc<Api>,
    home: &Path,
    settings: &fusion_steps::settings::FlowSettings,
) -> Result<Arc<Runner>, String> {
    let st = engine::open(&api.db_path())
        .map_err(|e| format!("the catalogue: {}: {}", e.kind, e.message))?;
    let (room_api, room_home) = (api.clone(), home.to_path_buf());
    let room: fusion_resources::engine::RoomFn = Arc::new(move |need: u64| {
        let cfg = room_api.cfg()?;
        fusion_reads::budget::check(
            &fusion_reads::storage::Ctx {
                cfg: &cfg,
                env: &room_api.env,
                home: &room_home,
            },
            need,
        )
    });
    let store = Arc::new(
        CatalogueOutputs::new(
            st.clone(),
            DerivedStore::for_home(home, &api.env),
            fusion_steps::settings::made_store(home, &api.env),
        )
        .with_room(room)
        .with_events({
            // tags a node or a plugin added: `tag.added` on the bus (ADR-066)
            let bus = api.clone();
            Arc::new(move |ev: &serde_json::Value| {
                bus.publish(&fusion_resources::model::py_of_json(ev))
            })
        }),
    );
    let resources = Arc::new(CatalogueResources::new(st));
    let mut cfg = RunnerConfig::new(
        home.join("flows.db"),
        api.cache_dir().join("flows"),
        store,
        resources,
    );
    cfg.lanes = settings.classes.clone();
    cfg.gpu_with_whisper = settings.gpu_with_whisper;
    // work spread over the owner's machines (ADR-169) leaves this one alone while it transcribes the library
    let beside = settings.gpu_with_whisper;
    fusion_sandbox::spread::set_here_free(Some(Arc::new(move || {
        beside || !with_watcher!(|w| w.run_going()).unwrap_or(false)
    })));
    cfg.keep_done_days = settings.keep_done_days;
    // thousands of notes at once: their text is read (and found by search) while the slow steps, such as facts and
    // questions, still work through the first of them (flow/tests/flow/down.rs holds this many)
    cfg.feed_window = 20_000;
    // the engine's limits (runs at once, tries again, steps a file): `PUT /api/flows/settings` changes them live
    cfg.limits = settings.limits();
    // the memory limit (ADR-053): an item whose step says what it needs waits for room
    cfg.memory = Some(Arc::new(crate::memory::Gate));
    let mut catalog = fusion_steps::catalog().map_err(|p| format!("the built-in steps: {p:?}"))?;
    // the Python node (P6b): `code.python`, run in the binary's WebAssembly sandbox once its code is approved
    if let Err(p) = catalog.register(Arc::new(fusion_plugins::python::PythonStep::new(home))) {
        fusion_reads::logs::warning(&format!(
            "python: the Python node isn't taken: {}",
            fusion_plugins::home::problems_text(&p)
        ));
    }
    // refining datasets (ADR-056): `data.python` (the Python node's sandbox) and `data.openrefine`
    for step in fusion_refine::steps::steps(home) {
        let kind = step.spec().kind.clone();
        if let Err(p) = catalog.register(step) {
            fusion_reads::logs::warning(&format!(
                "refine: {kind} isn't taken: {}",
                fusion_plugins::home::problems_text(&p)
            ));
        }
    }
    // a task done on this computer, and one step of one (ADR-216): `computer.routine`, `computer.step`
    for step in crate::routines::nodes::steps() {
        let kind = step.spec().kind.clone();
        if let Err(p) = catalog.register(step) {
            fusion_reads::logs::warning(&format!(
                "using this computer: {kind} isn't taken: {}",
                fusion_plugins::home::problems_text(&p)
            ));
        }
    }
    // email (P14): `email.parse`, `email.text`, `email.people`
    for step in fusion_mail::steps::steps() {
        let kind = step.spec().kind.clone();
        if let Err(p) = catalog.register(step) {
            fusion_reads::logs::warning(&format!(
                "mail: {kind} isn't taken: {}",
                fusion_plugins::home::problems_text(&p)
            ));
        }
    }
    // documents (P13): `doc.meta`, `doc.text`, `doc.render`, `doc.ocr`, `doc.split`, `doc.to_pdf`
    for step in fusion_documents::steps::steps(
        Some(crate::added::recordings()),
        Some(crate::imports::taker()),
    ) {
        let kind = step.spec().kind.clone();
        if let Err(p) = catalog.register(step) {
            fusion_reads::logs::warning(&format!(
                "documents: {kind} isn't taken: {}",
                fusion_plugins::home::problems_text(&p)
            ));
        }
    }
    // page layout (ADR-126): `doc.layout`, `doc.reading_order`, `doc.tables`, `doc.fields`
    for step in fusion_layout::steps::steps() {
        let kind = step.spec().kind.clone();
        if let Err(p) = catalog.register(step) {
            fusion_reads::logs::warning(&format!(
                "page layout: {kind} isn't taken: {}",
                fusion_plugins::home::problems_text(&p)
            ));
        }
    }
    // Better answer? on a schedule (ADR-084): `prefer.fill`
    for step in crate::prefer_fill::steps() {
        let kind = step.spec().kind.clone();
        if let Err(p) = catalog.register(step) {
            fusion_reads::logs::warning(&format!(
                "better answer: {kind} isn't taken: {}",
                fusion_plugins::home::problems_text(&p)
            ));
        }
    }
    // morning and evening briefings (ADR-200): `make.briefing`
    for step in crate::briefing::steps() {
        let kind = step.spec().kind.clone();
        if let Err(p) = catalog.register(step) {
            fusion_reads::logs::warning(&format!(
                "briefings: {kind} isn't taken: {}",
                fusion_plugins::home::problems_text(&p)
            ));
        }
    }
    // agents (ADR-205): `agent.look`, `agent.plan`, `agent.do`
    for step in crate::agents::steps() {
        let kind = step.spec().kind.clone();
        if let Err(p) = catalog.register(step) {
            fusion_reads::logs::warning(&format!(
                "agents: {kind} isn't taken: {}",
                fusion_plugins::home::problems_text(&p)
            ));
        }
    }
    // the learning loop (ADR-103): `learn.turn`, `learn.switch`
    for step in crate::learning::steps() {
        let kind = step.spec().kind.clone();
        if let Err(p) = catalog.register(step) {
            fusion_reads::logs::warning(&format!(
                "learning: {kind} isn't taken: {}",
                fusion_plugins::home::problems_text(&p)
            ));
        }
    }
    // the plugins' nodes (P6): `plugin.<id>.<node>`, beside the built-in steps
    for step in crate::plugin::load(home).steps() {
        let kind = step.spec().kind.clone();
        if let Err(p) = catalog.register(step) {
            fusion_reads::logs::warning(&format!(
                "plugins: {kind} isn't taken: {}",
                fusion_plugins::home::problems_text(&p)
            ));
        }
    }
    Runner::start(cfg, catalog, Arc::new(AppHost::new(api.clone())))
}

/// The runner stopped (running items get a while to finish, then go back to ready for the next start).
pub async fn stop() {
    if let Some(r) = fusion_flow::runner() {
        fusion_flow::set_runner(None);
        r.stop(Duration::from_secs(10)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// triage's look as the engine's file states: a file, an empty one, one that's gone, a folder, an iCloud
    /// placeholder beside a missing file.
    #[test]
    fn files_as_triage_finds_them() -> Result<(), String> {
        let d = std::env::temp_dir().join(format!("fusion-app-flows-{}", std::process::id()));
        std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
        std::fs::write(d.join("a.wav"), b"RIFF").map_err(|e| e.to_string())?;
        std::fs::write(d.join("empty.wav"), b"").map_err(|e| e.to_string())?;
        std::fs::write(d.join(".far.m4a.icloud"), b"plist").map_err(|e| e.to_string())?;
        assert_eq!(file_state(&d.join("a.wav")), FileState::Ok);
        assert_eq!(file_state(&d.join("empty.wav")), FileState::Empty);
        assert_eq!(file_state(&d.join("gone.wav")), FileState::Gone);
        assert_eq!(file_state(&d), FileState::Unreadable);
        assert_eq!(file_state(&d.join("far.m4a")), FileState::ICloud);
        let _ = std::fs::remove_dir_all(&d);
        Ok(())
    }

    #[test]
    fn what_wakes_the_runner() {
        let ev = |t: &str| fusion_reads::py::dict([("type", Py::Str(t.into()))]);
        for t in [
            "watch.file",
            "watch.done",
            "media.added",
            "resource.added",
            "node.received",
            "tag.added",
        ] {
            assert!(wakes(&ev(t)), "{t}");
        }
        for t in ["flow.progress", "flow.run", "log", "graph"] {
            assert!(!wakes(&ev(t)), "{t}");
        }
        assert!(!wakes(&Py::None));
    }
}
