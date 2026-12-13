//! Deleting failed recordings from their watched folders, in two steps the server holds to (not only the app):
//! `prepare` says what would go (every path, its folder, the sizes) and gives a confirmation id that works once and
//! for a few minutes; `confirm` needs that id and the phrase the second dialog asks for ("delete 42 files"). Only
//! files inside the watched folders are deleted (checked by real paths at both steps), only recordings whose last run
//! still failed, only files unchanged since they were shown, and none being transcribed. When the archive was asked for
//! first, only what it packed in full. Their catalogue entries then go as Forget takes them (POST /api/forget), and the
//! activity log and api.log say what went. Nothing else is touched: the transcripts next to them, the voices, the rest
//! of the catalogue stay.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use fusion_config::Result;
use fusion_reads::activity::Entry;
use fusion_reads::api::Api;
use fusion_reads::db;
use fusion_reads::py::{dict, int, s};
use pycompat::Py;
use serde_json::{Value, json};

use super::inspect::{self, Folder, Item, Reason};
use super::{Pick, files, pick_of, resolve, value_error};

/// How long a confirmation id works (after its archive ends, when one was asked for first).
pub const TTL: Duration = Duration::from_secs(5 * 60);

/// What deleting one recording takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// The file here.
    File(PathBuf),
    /// iCloud's placeholder for it: the file itself isn't on this computer, deleting the placeholder deletes it from
    /// iCloud.
    Placeholder(PathBuf),
    /// The file on a remote (rclone deletefile).
    Remote(String),
    /// Already gone: only its catalogue entry goes.
    Gone,
}

/// One recording to delete, as it was shown.
#[derive(Debug, Clone)]
pub struct Planned {
    pub id: i64,
    pub name: String,
    pub path: String,
    pub remote: String,
    pub target: Target,
    /// The target's size and time when it was shown (it must be the same file at the second step).
    pub size: Option<u64>,
    pub mtime_ns: Option<i64>,
    pub folder: Option<String>,
    pub reason: Reason,
    pub icloud: Option<&'static str>,
}

impl Planned {
    fn view(&self) -> Value {
        let (what, at) = match &self.target {
            Target::File(p) => ("file", Some(p.to_string_lossy().into_owned())),
            Target::Placeholder(p) => {
                ("icloud placeholder", Some(p.to_string_lossy().into_owned()))
            }
            Target::Remote(u) => ("remote", Some(u.clone())),
            Target::Gone => ("gone", None),
        };
        json!({"id": self.id, "name": self.name, "path": self.path, "remote": (!self.remote.is_empty()).then_some(&self.remote),
               "delete": what, "target": at, "size": self.size, "folder": self.folder, "reason": self.reason.id(),
               "icloud": self.icloud})
    }
}

/// An archive asked for before deleting: going, done (the ids it packed in full) or failed.
#[derive(Debug, Clone)]
pub enum Archived {
    Going(String),
    Done {
        job: String,
        dest: String,
        ok: HashSet<i64>,
    },
    Failed {
        job: String,
        why: String,
    },
}

struct Pending {
    made: Instant,
    /// When its archive ended.
    settled: Option<Instant>,
    phrase: String,
    files: Vec<Planned>,
    archive: Option<Archived>,
}

impl Pending {
    fn expired(&self, now: Instant) -> bool {
        if matches!(self.archive, Some(Archived::Going(_))) {
            return false;
        }
        let from = self.settled.unwrap_or(self.made).max(self.made);
        now.saturating_duration_since(from) > TTL
    }
}

fn pending() -> &'static Mutex<HashMap<String, Pending>> {
    static P: OnceLock<Mutex<HashMap<String, Pending>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock() -> std::sync::MutexGuard<'static, HashMap<String, Pending>> {
    pending().lock().unwrap_or_else(|e| e.into_inner())
}

/// "delete 42 files" as typed: case, spaces and quotes aside.
pub fn same_phrase(typed: &str, wanted: &str) -> bool {
    let norm = |t: &str| {
        t.trim()
            .trim_matches(|c| matches!(c, '"' | '\'' | '“' | '”' | '‘' | '’'))
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    !wanted.is_empty() && norm(typed) == norm(wanted)
}

pub fn phrase_for(n: usize) -> String {
    format!("delete {}", files(n))
}

/// Where deleting is allowed: the watched folders, the remotes set up here, and pytts's own folders (never).
pub struct Places {
    pub folders: Vec<Folder>,
    /// The remotes set up here (None: rclone can't say, so no remote file is deleted).
    pub remotes: Option<Vec<String>>,
    /// pytts's home and the remotes' copies here (real paths): never deleted from, but for the inboxes.
    pub own: Vec<PathBuf>,
}

pub fn places(api: &Api, st: &fusion_catalogue::Store, remotes_too: bool) -> Result<Places> {
    let folders = inspect::folders(api, st)?;
    let cfg = api.cfg()?;
    let home = fusion_reads::api::home(api);
    let c = inspect::rclone_ctx(&cfg, api, &home);
    let remotes = if remotes_too && folders.iter().any(|f| f.remote) {
        fusion_reads::storage::remotes(&c).ok().map(|rs| {
            rs.iter()
                .map(|r| fusion_reads::py::get_or_none(r, "name").to_str())
                .collect()
        })
    } else {
        None
    };
    let mut own: Vec<PathBuf> = [home.clone(), fusion_reads::storage::mirror_dir(&c)]
        .iter()
        .filter_map(|p| std::fs::canonicalize(p).ok())
        .collect();
    let db = fusion_reads::py::str_or_empty(cfg.get("db"));
    if let Some(d) = Path::new(&fusion_config::path::expanduser(&db, &api.env)).parent()
        && let Ok(r) = std::fs::canonicalize(d)
    {
        own.push(r);
    }
    Ok(Places {
        folders,
        remotes,
        own,
    })
}

/// The watched folder here a file is in, by real paths (the file itself not followed: a link is deleted, not what it
/// points to); never pytts's own folders (but an inbox, which lives there).
pub fn inside_local<'a>(
    path: &Path,
    places: &'a Places,
) -> std::result::Result<&'a Folder, String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if name.is_empty() || name == "." || name == ".." {
        return Err("not a file's path".into());
    }
    let Some(real) = inspect::real_of(path) else {
        return Err("its folder isn't there (a disk or share not connected?)".into());
    };
    let found = places
        .folders
        .iter()
        .filter(|f| !f.remote)
        .filter(|f| {
            f.real
                .as_ref()
                .is_some_and(|r| real != *r && real.starts_with(r))
        })
        .max_by_key(|f| f.real.as_ref().map_or(0, |r| r.as_os_str().len()));
    let Some(folder) = found else {
        return Err("not in a watched folder".into());
    };
    if !folder.inbox && places.own.iter().any(|o| real.starts_with(o)) {
        return Err("in Fusion's own folder".into());
    }
    Ok(folder)
}

/// The watched folder on a remote a file is in (a remote set up here, no `..` in it).
pub fn inside_remote<'a>(uri: &str, places: &'a Places) -> std::result::Result<&'a Folder, String> {
    let Ok((name, rest)) = fusion_reads::storage::split(uri) else {
        return Err("not remote:path".into());
    };
    if rest.is_empty() || rest.split('/').any(|p| p == ".." || p == ".") {
        return Err("not a file's path".into());
    }
    match &places.remotes {
        None => return Err("rclone can't say which remotes are set up here".into()),
        Some(names) if !names.contains(&name) => {
            return Err(format!("{name}: no such remote set up here"));
        }
        Some(_) => {}
    }
    places
        .folders
        .iter()
        .filter(|f| f.remote && inspect::under_remote(uri, &f.path))
        .max_by_key(|f| f.path.len())
        .ok_or_else(|| "not in a watched folder".to_string())
}

fn stamp(p: &Path) -> (Option<u64>, Option<i64>) {
    match std::fs::symlink_metadata(p) {
        Ok(m) => (Some(m.len()), inspect::mtime_ns(&m)),
        Err(_) => (None, None),
    }
}

/// What deleting this recording would take, or why it can't be deleted.
pub fn plan(item: &Item, places: &Places) -> std::result::Result<Planned, String> {
    if let Some(state) = &item.busy {
        return Err(format!("being transcribed now ({state}): stop it first"));
    }
    let row = &item.row;
    let (target, folder) = if !row.remote.is_empty() {
        let folder = inside_remote(&row.remote, places)?;
        let target = match &item.remote {
            Some(r) if r.exists == Some(false) => Target::Gone,
            _ => Target::Remote(row.remote.clone()),
        };
        (target, Some(folder.path.clone()))
    } else {
        let path = PathBuf::from(&row.path);
        let target = match (item.found.exists, &item.found.placeholder) {
            (Some(true), _) => Target::File(path.clone()),
            (Some(false), Some((ph, _))) => Target::Placeholder(ph.clone()),
            (Some(false), None) => Target::Gone,
            (None, _) => {
                return Err(format!(
                    "it can't be looked at: {}",
                    item.found.error.clone().unwrap_or_default()
                ));
            }
        };
        match &target {
            Target::File(p) | Target::Placeholder(p) => {
                let folder = inside_local(p, places)?;
                let m = std::fs::symlink_metadata(p).map_err(|e| e.to_string())?;
                if m.is_dir() {
                    return Err("a folder, not a file".into());
                }
                (target, Some(folder.path.clone()))
            }
            _ => {
                // nothing on disk is touched; its folder must be there, though (not a disk that isn't connected)
                if inspect::real_of(&path).is_none() {
                    return Err("its folder isn't there (a disk or share not connected?): not taken as gone".into());
                }
                (
                    Target::Gone,
                    inspect::folder_of(&places.folders, &row.path, "").map(|f| f.path.clone()),
                )
            }
        }
    };
    let (size, mtime_ns) = match &target {
        Target::File(p) | Target::Placeholder(p) => stamp(p),
        Target::Remote(_) => (
            item.remote
                .as_ref()
                .and_then(|r| r.size)
                .and_then(|n| u64::try_from(n).ok()),
            None,
        ),
        Target::Gone => (None, None),
    };
    Ok(Planned {
        id: row.id,
        name: row.name.clone(),
        path: row.path.clone(),
        remote: row.remote.clone(),
        target,
        size,
        mtime_ns,
        folder,
        reason: item.reason,
        icloud: item.icloud(),
    })
}

/// For the detail view: can it be deleted here, and if not, why.
pub fn deletable(api: &Api, item: &Item, folders: &[Folder]) -> (bool, Option<String>) {
    let Ok(st) = api.store() else {
        return (false, Some("the catalogue can't be opened".into()));
    };
    let places = match places(api, &st, !item.row.remote.is_empty()) {
        Ok(mut p) => {
            p.folders = folders.to_vec();
            p
        }
        Err(e) => return (false, Some(e.message)),
    };
    match plan(item, &places) {
        Ok(_) => (true, None),
        Err(why) => (false, Some(why)),
    }
}

/// How many remotes' files are asked about afresh at the first step (the rest: what's known, or not known).
const ASK_REMOTE: usize = 200;

/// The first step: what would be deleted, and a confirmation id for the second.
pub fn prepare(api: &Arc<Api>, d: &Value) -> Result<Value> {
    let pick = pick_of(d)?;
    let mut items = resolve(api, &pick)?;
    let mut refused: Vec<Value> = Vec::new();
    if let Pick::Ids(ids) = &pick {
        let found: HashSet<i64> = items.iter().map(|it| it.row.id).collect();
        for id in ids.iter().filter(|i| !found.contains(i)) {
            refused.push(json!({"id": id, "path": null, "why": "its last run didn't fail (or it isn't in the catalogue)"}));
        }
    }
    let st = api.store()?;
    let places = places(api, &st, items.iter().any(|it| !it.row.remote.is_empty()))?;
    let cfg = api.cfg()?;
    let home = fusion_reads::api::home(api);
    let c = inspect::rclone_ctx(&cfg, api, &home);
    for it in items
        .iter_mut()
        .filter(|it| !it.row.remote.is_empty() && it.remote.is_none())
        .take(ASK_REMOTE)
    {
        let r = inspect::remote_stat_now(&c, &it.row.remote);
        inspect::keep_remote(&it.row.remote, &r);
        it.remote = Some(r);
    }
    let mut planned = Vec::new();
    for it in &items {
        match plan(it, &places) {
            Ok(p) => planned.push(p),
            Err(why) => refused.push(
                json!({"id": it.row.id, "path": it.row.path, "name": it.row.name, "why": why}),
            ),
        }
    }
    let bytes: u64 = planned.iter().filter_map(|p| p.size).sum();
    let mut by_folder: Vec<(Option<String>, usize, u64)> = Vec::new();
    for p in &planned {
        match by_folder.iter_mut().find(|f| f.0 == p.folder) {
            Some(f) => {
                f.1 += 1;
                f.2 += p.size.unwrap_or(0);
            }
            None => by_folder.push((p.folder.clone(), 1, p.size.unwrap_or(0))),
        }
    }
    let count = |f: &dyn Fn(&Planned) -> bool| planned.iter().filter(|p| f(p)).count();
    let summary = json!({
        "count": planned.len(),
        "bytes": bytes,
        "files": planned.iter().map(Planned::view).collect::<Vec<_>>(),
        "folders": by_folder.iter().map(|(p, n, b)| json!({"path": p, "count": n, "bytes": b})).collect::<Vec<_>>(),
        "refused": refused,
        "icloud": count(&|p| p.icloud.is_some()),
        "remote": count(&|p| matches!(p.target, Target::Remote(_))),
        "gone": count(&|p| p.target == Target::Gone),
        "ttl": TTL.as_secs(),
    });
    if planned.is_empty() {
        let mut out = summary;
        out["confirm"] = Value::Null;
        out["phrase"] = Value::Null;
        return Ok(out);
    }
    let id = fusion_reads::storage::token_urlsafe(24)?;
    let phrase = phrase_for(planned.len());
    {
        let mut all = lock();
        let now = Instant::now();
        all.retain(|_, p| !p.expired(now));
        all.insert(
            id.clone(),
            Pending {
                made: now,
                settled: None,
                phrase: phrase.clone(),
                files: planned,
                archive: None,
            },
        );
    }
    let mut out = summary;
    out["confirm"] = json!(id);
    out["phrase"] = json!(phrase);
    Ok(out)
}

/// The confirmation, there and still good (not used, not expired).
fn valid<'a>(all: &'a mut HashMap<String, Pending>, id: &str) -> Result<&'a mut Pending> {
    let now = Instant::now();
    // an archive whose job ended without saying so (stopped before it began) is over
    if let Some(p) = all.get_mut(id)
        && let Some(Archived::Going(job)) = &p.archive
        && !job.is_empty()
        && fusion_reads::jobs::get(job).is_none_or(|j| j.status() != "running")
    {
        let job = job.clone();
        p.settled = Some(now);
        p.archive = Some(Archived::Failed {
            job,
            why: "the archive stopped".into(),
        });
    }
    if all.get(id).is_some_and(|p| p.expired(now)) {
        all.remove(id);
        return Err(value_error("that confirmation expired: start again"));
    }
    all.get_mut(id).ok_or_else(|| {
        value_error(
            "that confirmation isn't good any more (used, called off or expired): start again",
        )
    })
}

/// The archive asked for before deleting: the ids to pack (it's now going).
pub fn archive_first(id: &str) -> Result<Vec<i64>> {
    let mut all = lock();
    let p = valid(&mut all, id)?;
    if matches!(p.archive, Some(Archived::Going(_) | Archived::Done { .. })) {
        return Err(value_error("those are being archived already"));
    }
    p.archive = Some(Archived::Going(String::new()));
    Ok(p.files.iter().map(|f| f.id).collect())
}

pub fn archive_started(id: &str, job: &str) {
    // (a quick job may have ended already: what it said stands)
    if let Some(p) = lock().get_mut(id)
        && matches!(&p.archive, Some(Archived::Going(j)) if j.is_empty())
    {
        p.archive = Some(Archived::Going(job.to_string()));
    }
}

/// The archive ended: the ids it packed in full (and where), or why it failed.
pub fn archive_ended(
    id: &str,
    job: &str,
    outcome: std::result::Result<(HashSet<i64>, String), String>,
) {
    if let Some(p) = lock().get_mut(id) {
        p.settled = Some(Instant::now());
        p.archive = Some(match outcome {
            Ok((ok, dest)) => Archived::Done {
                job: job.to_string(),
                dest,
                ok,
            },
            Err(why) => Archived::Failed {
                job: job.to_string(),
                why,
            },
        });
    }
}

/// Calling it off (the dialog closed): the id stops working.
pub fn cancel(d: &Value) -> Value {
    let id = d["confirm"].as_str().unwrap_or_default();
    let gone = lock().remove(id).is_some();
    json!({"cancelled": gone})
}

/// The outcome for one file.
struct Done {
    result: &'static str,
    why: Option<String>,
    bytes: u64,
}

fn kept(why: impl Into<String>) -> Done {
    Done {
        result: "kept",
        why: Some(why.into()),
        bytes: 0,
    }
}

fn delete_one(
    f: &Planned,
    places: &Places,
    still_failed: &HashSet<i64>,
    busy: &HashMap<String, String>,
    archived: Option<&HashSet<i64>>,
    c: &fusion_reads::storage::Ctx,
) -> Done {
    if !still_failed.contains(&f.id) {
        return kept("it isn't a failed recording any more (transcribed since, or forgotten)");
    }
    if let Some(ok) = archived
        && f.target != Target::Gone
        && !ok.contains(&f.id)
    {
        return kept("not in the archive in full, so not deleted");
    }
    if busy.contains_key(&f.path) {
        return kept("being transcribed now");
    }
    match &f.target {
        Target::File(p) | Target::Placeholder(p) => {
            if let Err(why) = inside_local(p, places) {
                return kept(why);
            }
            match std::fs::symlink_metadata(p) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Done {
                        result: "gone",
                        why: Some("it went meanwhile".into()),
                        bytes: 0,
                    };
                }
                Err(e) => return kept(e.to_string()),
                Ok(m) if m.is_dir() => return kept("a folder, not a file"),
                Ok(_) => {}
            }
            if stamp(p) != (f.size, f.mtime_ns) {
                return kept("it changed since it was shown");
            }
            match std::fs::remove_file(p) {
                Ok(()) => Done {
                    result: "deleted",
                    why: None,
                    bytes: f.size.unwrap_or(0),
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Done {
                    result: "gone",
                    why: None,
                    bytes: 0,
                },
                Err(e) => Done {
                    result: "failed",
                    why: Some(e.to_string()),
                    bytes: 0,
                },
            }
        }
        Target::Remote(uri) => {
            if let Err(why) = inside_remote(uri, places) {
                return kept(why);
            }
            match fusion_reads::storage::run(c, &["deletefile", uri], 120.0, false, None) {
                Ok(r) if r.code == Some(0) => Done {
                    result: "deleted",
                    why: None,
                    bytes: f.size.unwrap_or(0),
                },
                Ok(r) if r.code == Some(3) || r.stderr.contains("not found") => Done {
                    result: "gone",
                    why: None,
                    bytes: 0,
                },
                Ok(r) => Done {
                    result: "failed",
                    why: Some(inspect::tail(&r.stderr, 1)),
                    bytes: 0,
                },
                Err(e) => Done {
                    result: "failed",
                    why: Some(e.message),
                    bytes: 0,
                },
            }
        }
        Target::Gone => {
            if Path::new(&f.path).exists() {
                kept("it's there again")
            } else {
                Done {
                    result: "gone",
                    why: None,
                    bytes: 0,
                }
            }
        }
    }
}

/// The second step: the confirmation id and the typed phrase; then each file deleted (or kept, and why), and the
/// catalogue entries of those deleted (or already gone) forgotten.
pub fn confirm(api: &Arc<Api>, d: &Value) -> Result<Value> {
    let id = d["confirm"]
        .as_str()
        .filter(|t| !t.is_empty())
        .ok_or_else(|| value_error("send the confirmation id from the first step (confirm)"))?;
    let typed = d["phrase"].as_str().unwrap_or_default();
    let (files_planned, archived) = {
        let mut all = lock();
        let (phrase, archive, files) = {
            let p = valid(&mut all, id)?;
            (p.phrase.clone(), p.archive.clone(), p.files.clone())
        };
        if !same_phrase(typed, &phrase) {
            return Err(value_error(format!("type “{phrase}” to delete them")));
        }
        let archived = match archive {
            None => None,
            Some(Archived::Going(_)) => {
                return Err(value_error(
                    "the archive isn't finished yet: delete once it is",
                ));
            }
            Some(Archived::Failed { why, .. }) => {
                all.remove(id);
                return Err(value_error(format!(
                    "the archive failed, so nothing was deleted: {why}"
                )));
            }
            Some(Archived::Done { ok, dest, job }) => Some((ok, dest, job)),
        };
        all.remove(id); // used: it works once
        (files, archived)
    };
    let st = api.store()?;
    let places = places(
        api,
        &st,
        files_planned
            .iter()
            .any(|f| matches!(f.target, Target::Remote(_))),
    )?;
    let busy = inspect::busy(&st);
    let ids: Vec<i64> = files_planned.iter().map(|f| f.id).collect();
    let still_failed: HashSet<i64> = inspect::failed_rows(&st, Some(&ids), None)?
        .into_iter()
        .map(|r| r.id)
        .collect();
    let cfg = api.cfg()?;
    let home = fusion_reads::api::home(api);
    let c = inspect::rclone_ctx(&cfg, api, &home);
    let mut results = Vec::new();
    let mut forget: Vec<i64> = Vec::new();
    let mut deleted_paths: Vec<String> = Vec::new();
    let (mut deleted, mut gone, mut kept_n, mut failed, mut freed) =
        (0usize, 0usize, 0usize, 0usize, 0u64);
    for f in &files_planned {
        let done = delete_one(
            f,
            &places,
            &still_failed,
            &busy,
            archived.as_ref().map(|a| &a.0),
            &c,
        );
        let shown = match &f.target {
            Target::File(p) | Target::Placeholder(p) => p.to_string_lossy().into_owned(),
            Target::Remote(u) => u.clone(),
            Target::Gone => f.path.clone(),
        };
        match done.result {
            "deleted" => {
                deleted += 1;
                freed += done.bytes;
                forget.push(f.id);
                fusion_reads::logs::info(&format!(
                    "failed files: deleted {shown} ({} bytes) from {}",
                    done.bytes,
                    f.folder.as_deref().unwrap_or("?")
                ));
                deleted_paths.push(shown.clone());
            }
            "gone" => {
                gone += 1;
                forget.push(f.id);
            }
            "kept" => kept_n += 1,
            _ => {
                failed += 1;
                fusion_reads::logs::warning(&format!(
                    "failed files: couldn't delete {shown}: {}",
                    done.why.as_deref().unwrap_or("")
                ));
            }
        }
        results.push(json!({"id": f.id, "name": f.name, "path": shown, "result": done.result, "why": done.why,
                            "bytes": done.bytes}));
    }
    let mut catalogue_error = Value::Null;
    if !forget.is_empty() {
        // as Forget does (POST /api/forget): the entries go, with what hangs on them
        let q = format!(
            "DELETE FROM media WHERE id IN ({})",
            db::marks(forget.len())
        );
        let r = db::exec(&st, &q, &db::ints(&forget)).and_then(|_| db::commit(&st));
        if let Err(e) = r {
            fusion_reads::logs::warning(&format!(
                "failed files: the catalogue entries stayed: {}",
                e.message
            ));
            catalogue_error = json!(e.message);
        } else {
            let shown: Vec<Py> = forget.iter().take(200).map(|&i| int(i)).collect();
            api.log(
                &st,
                Entry::new("forget").detail(dict([
                    ("ids", Py::List(shown)),
                    ("count", int(i64::try_from(forget.len()).unwrap_or(0))),
                    (
                        "deleted_files",
                        fusion_reads::py::strs(&deleted_paths.iter().take(200).collect::<Vec<_>>()),
                    ),
                    ("by", s("failed files")),
                ])),
            );
        }
    }
    fusion_reads::logs::info(&format!(
        "failed files: {deleted} deleted, {gone} already gone, {kept_n} kept, {failed} couldn't be deleted ({freed} bytes freed)"
    ));
    api.publish(&pycompat::from_json(
        &json!({"type": "triage.deleted", "deleted": deleted, "forgotten": forget.len()}),
    ));
    Ok(json!({
        "deleted": deleted,
        "gone": gone,
        "kept": kept_n,
        "failed": failed,
        "forgotten": if catalogue_error.is_null() { forget.len() } else { 0 },
        "bytes": freed,
        "archive": archived.as_ref().map(|a| json!({"dest": a.1, "job": a.2})),
        "catalogue_error": catalogue_error,
        "results": results,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phrase_as_typed() {
        assert_eq!(phrase_for(1), "delete 1 file");
        assert_eq!(phrase_for(42), "delete 42 files");
        assert!(same_phrase("Delete  42 files ", "delete 42 files"));
        assert!(same_phrase("“delete 42 files”", "delete 42 files"));
        assert!(!same_phrase("delete 41 files", "delete 42 files"));
        assert!(!same_phrase("", "delete 42 files"));
        assert!(!same_phrase("", ""));
    }

    #[test]
    fn a_confirmation_lasts_a_few_minutes_and_longer_while_its_archive_goes() {
        let now = Instant::now();
        let old = now.checked_sub(TTL + Duration::from_secs(1)).unwrap_or(now);
        let p = |made: Instant, archive: Option<Archived>, settled: Option<Instant>| Pending {
            made,
            settled,
            phrase: "delete 1 file".into(),
            files: Vec::new(),
            archive,
        };
        assert!(!p(now, None, None).expired(now));
        if old != now {
            assert!(p(old, None, None).expired(now));
            assert!(!p(old, Some(Archived::Going("j".into())), None).expired(now));
            let done = Archived::Done {
                job: "j".into(),
                dest: "x:y".into(),
                ok: HashSet::new(),
            };
            assert!(!p(old, Some(done), Some(now)).expired(now));
        }
    }

    #[test]
    fn only_inside_the_watched_folders_and_never_pytts_own() {
        let root = std::env::temp_dir().join(format!("pytts-triage-del-{}", std::process::id()));
        let watched = root.join("watched");
        let home = root.join("home");
        let outside = root.join("outside");
        for d in [&watched, &home, &outside, &home.join("inbox")] {
            std::fs::create_dir_all(d).unwrap();
        }
        for f in [
            watched.join("a.m4a"),
            outside.join("b.m4a"),
            home.join("pytts.db"),
            home.join("inbox/c.m4a"),
        ] {
            std::fs::write(f, b"x").unwrap();
        }
        let folder = |p: &Path, inbox: bool| Folder {
            path: p.to_string_lossy().into_owned(),
            remote: false,
            inbox,
            from: "catalogue",
            id: None,
            real: std::fs::canonicalize(p).ok(),
        };
        let places = Places {
            folders: vec![
                folder(&watched, false),
                folder(&root, false),
                folder(&home.join("inbox"), true),
            ],
            remotes: Some(vec!["box".into()]),
            own: vec![std::fs::canonicalize(&home).unwrap()],
        };
        assert!(inside_local(&watched.join("a.m4a"), &places).is_ok());
        // (root is watched too, but pytts's home is never deleted from)
        assert!(inside_local(&home.join("pytts.db"), &places).is_err());
        assert!(inside_local(&home.join("inbox/c.m4a"), &places).is_ok());
        let only = Places {
            folders: vec![folder(&watched, false)],
            remotes: None,
            own: Vec::new(),
        };
        assert!(inside_local(&outside.join("b.m4a"), &only).is_err());
        assert!(inside_local(&watched.join("../outside/b.m4a"), &only).is_err());
        assert!(inside_local(&watched, &only).is_err());
        #[cfg(unix)]
        {
            // a link in the folder to a folder outside: what's through it is outside
            std::os::unix::fs::symlink(&outside, watched.join("link")).unwrap();
            assert!(inside_local(&watched.join("link/b.m4a"), &only).is_err());
        }
        let remote = Places {
            folders: vec![Folder {
                path: "box:rec".into(),
                remote: true,
                inbox: false,
                from: "catalogue",
                id: None,
                real: None,
            }],
            remotes: Some(vec!["box".into()]),
            own: Vec::new(),
        };
        assert!(inside_remote("box:rec/a.m4a", &remote).is_ok());
        assert!(inside_remote("box:rec/../x.m4a", &remote).is_err());
        assert!(inside_remote("box:other/a.m4a", &remote).is_err());
        assert!(inside_remote("nope:rec/a.m4a", &remote).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
