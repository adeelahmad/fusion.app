//! The API for encrypted backups (pytts/web/backup_api.py), and each place's backup and check when they're due
//! (backup.py's `Backups`): the passphrase (and the recovery key, shown once), the places backups go, backing up
//! and checking now, the backups at a place - this computer's or another's - and putting one back.
//!
//! Answered here once the front door runs backups (`PYTTS_RUST_OWNS` has "backup"); installing what the
//! original's encryption needs and putting a restored catalogue in place (a restart) stay the original's:
//! the restored catalogue goes in place as the front door starts (`apply_pending`).

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fusion_config::{PyError, Result};
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::jobs::{self, Job};
use fusion_reads::py::{dict, get_or_none as at, list, s, set};
use pycompat::{Dict, Py};

use crate::backup::{self as BK, text_of};
use crate::offsite::{self, Here};

pub const ROUTES: [&str; 9] = [
    "GET /api/backups",
    "POST /api/backups/passphrase",
    "POST /api/backups/places",
    "PATCH /api/backups/places/{id}",
    "DELETE /api/backups/places/{id}",
    "POST /api/backups/places/{id}/now",
    "POST /api/backups/places/{id}/check",
    "POST /api/backups/browse",
    "POST /api/backups/restore",
];

/// The place being backed up now (its id).
static RUNNING: Mutex<Option<String>> = Mutex::new(None);

fn running() -> Option<String> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn here(api: &Api) -> Result<Here> {
    Ok(Here::new(
        (*api.cfg()?).clone(),
        api.env.clone(),
        fusion_reads::api::home(api),
    ))
}

fn json(status: u16, body: Py) -> Reply {
    Reply::Json { status, body }
}

fn error(status: u16, message: &str) -> Reply {
    json(status, dict([("error", s(message))]))
}

/// A `BackupError` as the original answers it (400 with its message); anything else fails as it would.
fn refused(e: PyError) -> Result<Reply> {
    if e.kind == "BackupError" {
        Ok(error(400, &e.message))
    } else {
        Err(e)
    }
}

pub fn handle(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    Some(match route {
        "GET /api/backups" => view(api).map(Reply::ok),
        "POST /api/backups/passphrase" => passphrase(api, req),
        "POST /api/backups/places" => add(api, req),
        "PATCH /api/backups/places/{id}" => change(api, req),
        "DELETE /api/backups/places/{id}" => forget(api, req),
        "POST /api/backups/places/{id}/now" => now(api, req),
        "POST /api/backups/places/{id}/check" => check(api, req),
        "POST /api/backups/browse" => browse(api, req),
        "POST /api/backups/restore" => restore(api, req),
        _ => return None,
    })
}

fn view(api: &Api) -> Result<Py> {
    let mut st = BK::status(&here(api)?)?;
    set(&mut st, "running", running().map_or(Py::None, s));
    Ok(st)
}

/// `{passphrase}` the first time (the answer has the recovery key: shown once); later `{passphrase, old}` or
/// `{passphrase, recovery_key}` changes it (the places get the new keys.json with their next backup).
fn passphrase(api: &Api, req: &Request) -> Result<Reply> {
    let d = Py::Dict(req.json()?);
    let h = here(api)?;
    match BK::set_passphrase(
        &h,
        &text_of(&d, "passphrase"),
        &text_of(&d, "old"),
        &text_of(&d, "recovery_key"),
    ) {
        Ok(mut r) => {
            set(&mut r, "status", view(api)?);
            Ok(Reply::ok(r))
        }
        Err(e) => refused(e),
    }
}

fn target_of(d: &Py) -> String {
    pycompat::strip(&text_of(d, "target")).to_string()
}

/// A place backups go, checked first: the keys go there (refused when it holds another key's).
fn add(api: &Api, req: &Request) -> Result<Reply> {
    let d = Py::Dict(req.json()?);
    let h = here(api)?;
    let checked = (|| {
        let dest = BK::clean_destination(&d, false)?;
        let Some(have) = BK::local(&h) else {
            return Err(BK::err("set a passphrase first"));
        };
        let target = text_of(&dest, "target");
        if BK::destinations(&h)
            .iter()
            .any(|x| text_of(x, "target").trim_end_matches('/') == target.trim_end_matches('/'))
        {
            return Err(BK::err(format!("backups go to {target} already")));
        }
        let t = BK::Target::new(&h, &target);
        BK::ensure_place(
            &t,
            at(&have, "doc"),
            &text_of(&have, "key_id"),
            &offsite::machine(&h),
        )?;
        Ok(dest)
    })();
    let dest = match checked {
        Ok(dest) => dest,
        Err(e) => return refused(e),
    };
    let mut all = BK::destinations(&h);
    all.push(dest.clone());
    BK::save_destinations(&h, all)?;
    Ok(json(201, dict([("place", dest), ("status", view(api)?)])))
}

/// `{**old, **new}`, with the schedule's and keep's own keys merged too.
fn merged(old: &Py, given: &Dict) -> Py {
    let mut out = old.clone();
    for (k, v) in given.iter() {
        if !matches!(k, Py::Str(t) if t == "id")
            && let Py::Dict(o) = &mut out
        {
            o.insert(k.clone(), v.clone());
        }
    }
    for part in ["schedule", "keep"] {
        if let Some(Py::Dict(g)) = given.get_str(part) {
            let mut inner = at(old, part).clone();
            if let Py::Dict(i) = &mut inner {
                for (k, v) in g.iter() {
                    i.insert(k.clone(), v.clone());
                }
            }
            set(&mut out, part, inner);
        }
    }
    out
}

fn change(api: &Api, req: &Request) -> Result<Reply> {
    let d = req.json()?;
    let h = here(api)?;
    let mut ds = BK::destinations(&h);
    let Some(i) = ds.iter().position(|x| text_of(x, "id") == req.param("id")) else {
        return Ok(error(404, "no such backup place"));
    };
    let new = match BK::clean_destination(&merged(&ds[i], &d), true) {
        Ok(new) if text_of(&new, "target") != text_of(&ds[i], "target") => {
            return Ok(error(
                400,
                "where a place's backups go stays: add another place instead",
            ));
        }
        Ok(new) => new,
        Err(e) => return refused(e),
    };
    ds[i] = new.clone();
    BK::save_destinations(&h, ds)?;
    Ok(Reply::ok(dict([("place", new), ("status", view(api)?)])))
}

/// Stop backing up there (what's there stays: delete it there yourself).
fn forget(api: &Api, req: &Request) -> Result<Reply> {
    let h = here(api)?;
    let ds = BK::destinations(&h);
    let left: Vec<Py> = ds
        .iter()
        .filter(|x| text_of(x, "id") != req.param("id"))
        .cloned()
        .collect();
    if left.len() == ds.len() {
        return Ok(error(404, "no such backup place"));
    }
    BK::save_destinations(&h, left)?;
    view(api).map(Reply::ok)
}

/// Progress for a job's bar, every tenth of the way: "12 of 230 MB read".
fn progress(job: &Arc<Job>, what: &'static str) -> impl Fn(u64, u64) + Sync + use<> {
    let (job, last) = (job.clone(), AtomicI64::new(-1));
    move |done: u64, total: u64| {
        let step = done
            .saturating_mul(10)
            .checked_div(total)
            .map_or(10, |x| i64::try_from(x).unwrap_or(10));
        if last.swap(step, Ordering::SeqCst) == step {
            return;
        }
        let mb = |b: u64| {
            let x = b as f64 / 1e6;
            let spec = if b >= 1_000_000 { ",.0f" } else { ".1f" };
            fusion_reads::pyfmt::format(&Py::Float(x), spec).unwrap_or_default()
        };
        let num = |n: u64| Py::Int(n.into());
        job.add(dict([
            ("type", s("progress")),
            ("done", num(done)),
            ("total", num(total)),
            (
                "text",
                s(format!("{} of {} MB {what}", mb(done), mb(total))),
            ),
        ]));
    }
}

fn note(job: &Arc<Job>) -> impl Fn(&str) + Sync + use<> {
    let job = job.clone();
    move |m: &str| job.add(dict([("type", s("note")), ("text", s(m))]))
}

/// A notification of backups' own: as the settings say.
fn tell(api: &Arc<Api>, kind: &str, title: &str, body: &str) {
    let Some(n) = fusion_reads::notify::get(api) else {
        return;
    };
    let render = |_n: i64, _d: &Dict| {
        (
            title.to_string(),
            body.to_string(),
            Some("/system/backups".to_string()),
        )
    };
    let mut data = Dict::new();
    data.insert(s("names"), list(vec![s(title)]));
    n.add(
        kind,
        &format!("{kind}:{title}"),
        &render,
        data,
        fusion_reads::notify::More::default(),
    );
}

fn short(e: &PyError) -> String {
    e.message.chars().take(300).collect()
}

/// A backup to this place now (asked for, or due): told in the notifications.
fn back_up(
    api: &Arc<Api>,
    h: &Here,
    dest: &Py,
    log: BK::Log,
    done: Option<BK::Progress>,
) -> Result<Py> {
    let name = text_of(dest, "name");
    *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = Some(text_of(dest, "id"));
    let r = BK::take(h, dest, log, done);
    *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = None;
    match &r {
        Ok(v) => {
            let n = |k: &str| fusion_reads::py::number(at(v, k)).unwrap_or(0.0);
            let pruned = fusion_reads::py::py_int(at(v, "pruned")).unwrap_or(0);
            let removed = if pruned == 0 {
                String::new()
            } else {
                format!(", {pruned} old ones removed")
            };
            let files = fusion_reads::py::py_int(at(v, "files")).unwrap_or(0);
            let body = format!("{files} files, {:.1} MB sent{removed}", n("sent") / 1e6);
            tell(api, "backup_done", &format!("Backed up to {name}"), &body);
        }
        Err(e) => tell(
            api,
            "backup_failed",
            &format!("The backup to {name} failed"),
            &short(e),
        ),
    }
    r
}

/// The newest backup at a place checked (`full`: every piece; else 50 of them): a problem is told.
fn check_place(api: &Arc<Api>, h: &Here, dest: &Py, full: bool) -> Result<Py> {
    BK::verify(h, dest, if full { None } else { Some(50) }).inspect_err(|e| {
        let title = format!(
            "The check of {}'s backups found a problem",
            text_of(dest, "name")
        );
        tell(api, "backup_failed", &title, &short(e));
    })
}

fn dest_of(h: &Here, req: &Request) -> std::result::Result<Py, Reply> {
    BK::destination(h, req.param("id")).ok_or_else(|| error(404, "no such backup place"))
}

fn now(api: &Arc<Api>, req: &Request) -> Result<Reply> {
    let h = here(api)?;
    let dest = match dest_of(&h, req) {
        Ok(d) => d,
        Err(r) => return Ok(r),
    };
    if running().is_some() {
        return Ok(error(409, "a backup is under way already"));
    }
    let a = api.clone();
    let title = format!("Backing up to {}", text_of(&dest, "name"));
    let work: jobs::Work = Arc::new(move |job: &Arc<Job>| {
        let h = here(&a)?;
        back_up(&a, &h, &dest, &note(job), Some(&progress(job, "read")))
    });
    let job = jobs::new_job(api, "backup", &title, work);
    Ok(json(202, dict([("job", s(job.id.as_str()))])))
}

/// `{full: true}`: every piece fetched and opened (else 50 of them, and that each is there).
fn check(api: &Arc<Api>, req: &Request) -> Result<Reply> {
    let h = here(api)?;
    let dest = match dest_of(&h, req) {
        Ok(d) => d,
        Err(r) => return Ok(r),
    };
    let full = if req.body.is_empty() {
        false
    } else {
        at(&Py::Dict(req.json()?), "full").truthy()
    };
    let a = api.clone();
    let title = format!("Checking the backups at {}", text_of(&dest, "name"));
    let work: jobs::Work =
        Arc::new(move |_job: &Arc<Job>| check_place(&a, &here(&a)?, &dest, full));
    let job = jobs::new_job(api, "backup", &title, work);
    Ok(json(202, dict([("job", s(job.id.as_str()))])))
}

/// `{target}`: the computers with backups there. `{target, machine, passphrase|recovery_key}`: its backups,
/// newest first, with what each holds (this computer's own open with the key kept here).
fn browse(api: &Api, req: &Request) -> Result<Reply> {
    let d = Py::Dict(req.json()?);
    let target = target_of(&d);
    if target.is_empty() {
        return Ok(error(400, "where: a folder here or an rclone remote:path"));
    }
    let h = here(api)?;
    let listed = (|| {
        if !at(&d, "machine").truthy() {
            let machines = BK::machines(&h, &target)?;
            return Ok(dict([
                ("machines", list(machines)),
                ("this", s(offsite::machine(&h))),
            ]));
        }
        let folder = text_of(&d, "machine");
        let keys = BK::open_place(
            &h,
            &target,
            &folder,
            &text_of(&d, "passphrase"),
            &text_of(&d, "recovery_key"),
        )?;
        let mut out = Vec::new();
        for (i, name) in BK::snapshots(&h, &target, &folder)?.into_iter().enumerate() {
            let mut row = dict([("name", s(name.as_str()))]);
            if i < 20 {
                let m = BK::manifest(&h, &target, &name, &keys, &folder)?;
                for k in ["made", "host", "bytes", "counts", "contents", "pytts"] {
                    set(&mut row, k, at(&m, k).clone());
                }
            }
            out.push(row);
        }
        Ok(dict([("backups", list(out))]))
    })();
    listed.map(Reply::ok).or_else(refused)
}

/// `{target, machine?, name?, what: [catalogue, settings, transcripts, recordings], to?, overwrite?,
/// passphrase?, recovery_key?}`: a job. Recordings and transcript files go back now; the catalogue and
/// settings when the API restarts (POST /api/backups/apply).
fn restore(api: &Arc<Api>, req: &Request) -> Result<Reply> {
    let d = Py::Dict(req.json()?);
    let target = target_of(&d);
    let what: Vec<String> = match at(&d, "what") {
        Py::List(v) => v
            .iter()
            .filter_map(|w| match w {
                Py::Str(t) if BK::CONTENTS.contains(&t.as_str()) => Some(t.clone()),
                _ => None,
            })
            .collect(),
        Py::Dict(m) => m
            .iter()
            .filter_map(|(k, _)| match k {
                Py::Str(t) if BK::CONTENTS.contains(&t.as_str()) => Some(t.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    if target.is_empty() || what.is_empty() {
        return Ok(error(400, "target, and what to put back"));
    }
    let h = here(api)?;
    let folder = match text_of(&d, "machine") {
        m if m.is_empty() => offsite::machine(&h),
        m => m,
    };
    let keys = match BK::open_place(
        &h,
        &target,
        &folder,
        &text_of(&d, "passphrase"),
        &text_of(&d, "recovery_key"),
    ) {
        Ok(k) => k,
        Err(e) => return refused(e),
    };
    let a = api.clone();
    let work: jobs::Work = Arc::new(move |job: &Arc<Job>| {
        let h = here(&a)?;
        let (name, to) = (text_of(&d, "name"), text_of(&d, "to"));
        let r = BK::Restore {
            name: &name,
            folder: &folder,
            what: &what,
            to: &to,
            overwrite: at(&d, "overwrite").truthy(),
        };
        BK::restore(
            &h,
            &target,
            &keys,
            &r,
            &note(job),
            Some(&progress(job, "put back")),
        )
    });
    let job = jobs::new_job(api, "restore", "Putting a backup back", work);
    Ok(json(202, dict([("job", s(job.id.as_str()))])))
}

// ------------------------------------------------------------------------- on their own

/// This node's pause (paused.json beside the catalogue): nothing starts on its own while it holds.
fn paused(h: &Here) -> bool {
    let Some(db) = offsite::catalogue(h) else {
        return false;
    };
    let file = db
        .parent()
        .map(|d| d.join("paused.json"))
        .unwrap_or_default();
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| pycompat::json_loads(&t).ok())
        .is_some_and(|d| matches!(at(&d, "mode"), Py::Str(m) if m == "finish" || m == "now"))
}

fn say(m: &str) {
    fusion_reads::logs::info(m);
}

/// Each place's backup when it's due, its check when that's due.
fn look(api: &Arc<Api>) -> Result<()> {
    let h = here(api)?;
    if paused(&h) || running().is_some() || BK::local(&h).is_none() {
        return Ok(());
    }
    for d in BK::destinations(&h) {
        let name = text_of(&d, "name");
        if BK::due(&h, &d, None) {
            if let Err(e) = back_up(api, &h, &d, &say, None) {
                // noted in the status, told, tried again in an hour
                say(&format!("backup to {name}: {}: {}", e.kind, e.message));
            }
        } else if BK::verify_due(&h, &d, None)
            && let Err(e) = check_place(api, &h, &d, false)
        {
            say(&format!("checking {name}: {}: {}", e.kind, e.message));
        }
    }
    Ok(())
}

/// Backups on their own schedule (a look every minute), in a thread of their own.
pub fn start(api: Arc<Api>) {
    let started = std::thread::Builder::new()
        .name("backups".into())
        .spawn(move || {
            loop {
                if let Err(e) = look(&api) {
                    say(&format!("backups: {}: {}", e.kind, e.message));
                }
                std::thread::sleep(Duration::from_secs(60));
            }
        });
    if let Err(e) = started {
        fusion_reads::logs::warning(&format!("backups: can't start the schedule: {e}"));
    }
}

/// A restored catalogue and settings put in place, before anything opens the catalogue (the front door
/// starting): what happened, for its log.
pub fn apply_pending(
    env: &fusion_config::Env,
    config: Option<String>,
    db: Option<String>,
) -> Option<String> {
    let api = Api::new(env.clone(), config, db);
    let h = match here(&api) {
        Ok(h) => h,
        Err(e) => return Some(format!("restore: {}: {}", e.kind, e.message)),
    };
    BK::pending(&h)?;
    let said: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let log = |m: &str| {
        said.lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(m.to_string())
    };
    match BK::apply_pending(&h, &log) {
        Ok(_) => Some(
            said.into_inner()
                .unwrap_or_else(|e| e.into_inner())
                .join("; "),
        ),
        Err(e) => Some(format!(
            "restore: couldn't put the restored catalogue in place: {}: {}",
            e.kind, e.message
        )),
    }
}
