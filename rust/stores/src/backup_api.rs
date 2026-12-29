//! The API for encrypted backups, and each place's backup and check when they're due: the places Fusion can suggest
//! and the ones backups go to, the recovery key (made with the first place, shown once) and the passphrase, backing up
//! and checking now, the backups at a place - this computer's or another's - and putting one back.
//!
//! A restored catalogue goes in place as the front door starts (`apply_pending`).

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fusion_config::{PyError, Result};
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::jobs::{self, Job};
use fusion_reads::py::{dict, get_or_none as at, list, s, set};
use pycompat::{Dict, Py};

use crate::backup::{self as BK, text_of};
use crate::offsite::{self, Here};
use crate::repository::{self, For, Stop};

pub const ROUTES: [&str; 12] = [
    "GET /api/backups",
    "GET /api/backups/suggested",
    "POST /api/backups/recovery",
    "POST /api/backups/gpg",
    "POST /api/backups/passphrase",
    "POST /api/backups/places",
    "PATCH /api/backups/places/{id}",
    "DELETE /api/backups/places/{id}",
    "POST /api/backups/places/{id}/now",
    "POST /api/backups/places/{id}/check",
    "POST /api/backups/browse",
    "POST /api/backups/restore",
];

/// The place being backed up now (its id), and how far it is: read, of how much.
static RUNNING: Mutex<Option<(String, u64, u64)>> = Mutex::new(None);

fn now_running() -> std::sync::MutexGuard<'static, Option<(String, u64, u64)>> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner())
}

/// A backup asked for by hand waits for the check Fusion does by itself: that stops, and comes round again.
static WANTED: AtomicBool = AtomicBool::new(false);

fn wait_for_turn(h: &Here, job: &Arc<Job>) {
    WANTED.store(true, Ordering::SeqCst);
    let end = std::time::Instant::now() + Duration::from_secs(120);
    while !BK::free(h) && !job.is_cancelled() && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(200));
    }
    WANTED.store(false, Ordering::SeqCst);
}

/// The backup going on now, if one is.
pub fn running() -> Option<String> {
    now_running().as_ref().map(|r| r.0.clone())
}

pub fn here(api: &Api) -> Result<Here> {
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
        "GET /api/backups/suggested" => suggested(api),
        "POST /api/backups/recovery" => recovery(api, req),
        "POST /api/backups/gpg" => gpg(api, req),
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
    let run = now_running().clone();
    if let Some((id, done, total)) = run {
        set(&mut st, "running", s(id));
        set(&mut st, "read", Py::Int(done.into()));
        set(&mut st, "of", Py::Int(total.into()));
    } else {
        set(&mut st, "running", Py::None);
    }
    Ok(st)
}

/// Places this computer has now that backups could go: drives plugged in, and the cloud drives set up in Storage.
fn suggested(api: &Api) -> Result<Reply> {
    crate::places::suggested(&here(api)?).map(Reply::ok)
}

/// `{kept: true}`: the recovery key shown is kept somewhere. Otherwise a new one, shown once, in place of the old.
fn recovery(api: &Api, req: &Request) -> Result<Reply> {
    let d = Py::Dict(req.json()?);
    let h = here(api)?;
    let done = if at(&d, "kept").truthy() {
        BK::recovery_kept(&h).map(|()| Py::None)
    } else {
        BK::renew_recovery(&h).map(s)
    };
    match done {
        Ok(key) => Ok(Reply::ok(dict([
            ("recovery_key", key),
            ("status", view(api)?),
        ]))),
        Err(e) => refused(e),
    }
}

/// `{key}`: an OpenPGP public key that opens the backups and the archive too. `{remove}`: a fingerprint that doesn't any
/// more.
fn gpg(api: &Api, req: &Request) -> Result<Reply> {
    let d = Py::Dict(req.json()?);
    let h = here(api)?;
    let done = match text_of(&d, "remove") {
        gone if !gone.is_empty() => crate::gpg::remove(&h, &gone),
        _ => crate::gpg::add(&h, &text_of(&d, "key")),
    };
    done.map_or_else(refused, |()| view(api).map(Reply::ok))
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

/// A place backups go, checked first: the keys go there (refused when it holds another key's). With the first one the
/// key is made, and the answer has its recovery key: shown once.
fn add(api: &Api, req: &Request) -> Result<Reply> {
    let d = Py::Dict(req.json()?);
    let h = here(api)?;
    match crate::places::add(&h, &d) {
        Ok((dest, key)) => Ok(json(
            201,
            dict([
                ("place", dest),
                ("recovery_key", key.map_or(Py::None, s)),
                ("status", view(api)?),
            ]),
        )),
        Err(e) => refused(e),
    }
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

/// A backup to this place now: asked for (`by_hand`), or due.
fn back_up(
    api: &Arc<Api>,
    h: &Here,
    dest: &Py,
    log: BK::Log,
    done: Option<BK::Progress>,
    stop: Option<Stop>,
    by_hand: bool,
) -> Result<Py> {
    let name = text_of(dest, "name");
    *now_running() = Some((text_of(dest, "id"), 0, 0));
    let shown = |read: u64, of: u64| {
        if let Some(r) = now_running().as_mut() {
            (r.1, r.2) = (read, of);
        }
        if let Some(p) = done {
            p(read, of);
        }
    };
    let whose = For {
        stop,
        work: (!by_hand).then(|| Arc::new(fusion_reads::rest::steady("a backup"))),
    };
    let r = repository::take(h, dest, log, Some(&shown), &whose);
    *now_running() = None;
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
        Err(e) if e.kind == "Cancelled" => {}
        // one that failed on its own is tried again by itself: told when that isn't helping, and once a day
        Err(e) => {
            if by_hand || BK::tell_now(h, dest) {
                tell(
                    api,
                    "backup_failed",
                    &format!("The backup to {name} isn't getting through"),
                    &short(e),
                );
            }
        }
    }
    r
}

/// The next part of a place's backups checked, and some files put back to try them (`full`: all of it): a problem is
/// told.
fn check_place(
    api: &Arc<Api>,
    h: &Here,
    dest: &Py,
    full: bool,
    by_itself: bool,
    log: BK::Log,
    stop: Option<Stop>,
) -> Result<Py> {
    let whose = For {
        stop,
        work: by_itself.then(|| Arc::new(fusion_reads::rest::steady("checking the backups"))),
    };
    repository::verify(h, dest, full, log, &whose).inspect_err(|e| {
        if matches!(e.kind, "Cancelled" | "Away") {
            return;
        }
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
        wait_for_turn(&h, job);
        back_up(
            &a,
            &h,
            &dest,
            &note(job),
            Some(&progress(job, "read")),
            Some(&|| job.is_cancelled()),
            true,
        )
    });
    let job = jobs::new_job(api, "backup", &title, work);
    Ok(json(202, dict([("job", s(job.id.as_str()))])))
}

/// `{full: true}`: everything there read (else the next part of it).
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
    let work: jobs::Work = Arc::new(move |job: &Arc<Job>| {
        let stop = || job.is_cancelled();
        check_place(&a, &here(&a)?, &dest, full, false, &note(job), Some(&stop))
    });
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
        let out = BK::listed(&h, &target, &folder, &keys)?;
        Ok(dict([("backups", list(out))]))
    })();
    listed.map(Reply::ok).or_else(refused)
}

/// `{target, machine?, name?, what: [catalogue, settings, transcripts, recordings, email], to?, overwrite?,
/// passphrase?, recovery_key?}`: a job. Recordings and transcript files go back now; the catalogue and
/// settings when the API restarts (POST /api/backups/apply).
fn restore(api: &Arc<Api>, req: &Request) -> Result<Reply> {
    let d = Py::Dict(req.json()?);
    let target = target_of(&d);
    let what: Vec<String> = match at(&d, "what") {
        Py::List(v) => v
            .iter()
            .filter_map(|w| match w {
                Py::Str(t) if BK::has_kind(t) => Some(t.clone()),
                _ => None,
            })
            .collect(),
        Py::Dict(m) => m
            .iter()
            .filter_map(|(k, _)| match k {
                Py::Str(t) if BK::has_kind(t) => Some(t.clone()),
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
        // (a new computer, or this one after its disk died, goes on with the key the backups have)
        keys.adopt(&h)?;
        BK::restore(
            &h,
            &target,
            &keys,
            &r,
            &note(job),
            Some(&progress(job, "put back")),
            Some(&|| job.is_cancelled()),
        )
    });
    let job = jobs::new_job(api, "restore", "Putting a backup back", work);
    Ok(json(202, dict([("job", s(job.id.as_str()))])))
}

// ------------------------------------------------------------------------- on their own

fn say(m: &str) {
    fusion_reads::logs::info(m);
}

/// Each place's backup when it's due, its check when that's due.
fn look(api: &Arc<Api>) -> Result<()> {
    let h = here(api)?;
    if running().is_some() || BK::local(&h).is_none() {
        return Ok(());
    }
    if BK::paused(&h) {
        for d in BK::destinations(&h) {
            let Some(long) = BK::held_now(&h, &d, None) else {
                continue;
            };
            let name = text_of(&d, "name");
            say(&format!(
                "backup to {name}: due, and waits because Fusion is paused"
            ));
            if long {
                tell(
                    api,
                    "backup_failed",
                    &format!("The backup to {name} waits because Fusion is paused"),
                    "The last good one is more than a day old. Press Back up now to back up during the pause, or resume \
                     Fusion.",
                );
            }
        }
        return Ok(());
    }
    for d in BK::destinations(&h) {
        let name = text_of(&d, "name");
        if BK::due(&h, &d, None) {
            if let Err(e) = back_up(api, &h, &d, &say, None, None, false) {
                // noted in the status, and tried again by itself
                say(&format!("backup to {name}: {}: {}", e.kind, e.message));
            }
        } else if BK::verify_due(&h, &d, None)
            && let Err(e) = check_place(
                api,
                &h,
                &d,
                false,
                true,
                &say,
                Some(&|| WANTED.load(Ordering::SeqCst)),
            )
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
