//! The watched accounts, running: one thread per account that's on and has its password, which logs in, takes what's
//! new (each message spooled into `<home>/mail/<id>/spool/` and catalogued as an email resource, `resource.added` on
//! the bus so the `email` flow and the others see it), then waits for more (IDLE when the server has it, else a
//! look every `poll_minutes`). A connection that was working and dropped is opened again at once, quietly; a server
//! that's down is tried again later, waiting longer each time (up to 5 minutes); nothing is lost meanwhile, as
//! progress is kept per UIDVALIDITY.
//!
//! A manager thread looks at `mail.json` every 30 seconds (and at once when the API changes it) and starts, restarts or
//! stops the accounts' threads to match.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use fusion_reads::api::Api;
use fusion_reads::py::{dict, s};
use pycompat::Py;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::imap::{self, Delivery, Mailbox, MessageSink, PassReport, SpooledMessage, Watcher};
use crate::settings::{self, Account};
use crate::{boxes, compose, hands, inbox, parse, relevance};

/// What an account is doing, for the app.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    /// starting | watching | retrying | off | no password | not set up
    pub state: String,
    /// The last time it looked (seconds since 1970).
    pub checked: Option<f64>,
    /// Messages taken since Fusion started.
    pub taken: u64,
    pub last_taken: Option<f64>,
    /// Messages skipped (not from a sender allowed) or parked (too big, or failing) since Fusion started.
    pub skipped: u64,
    pub parked: u64,
    /// What went wrong last, in plain words.
    pub error: Option<String>,
    /// The server tells Fusion of new mail as it comes (IDLE).
    pub idle: bool,
}

struct Worker {
    key: String,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<Status>>,
}

#[derive(Default)]
struct Shared {
    workers: HashMap<String, Worker>,
    started: bool,
}

static SHARED: LazyLock<Mutex<Shared>> = LazyLock::new(|| Mutex::new(Shared::default()));
static WAKE: LazyLock<(Mutex<bool>, Condvar)> =
    LazyLock::new(|| (Mutex::new(false), Condvar::new()));
/// One pass at a time per account (its state file): the account's thread and "look now" take turns.
static PASSES: LazyLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now() -> f64 {
    fusion_catalogue::clock::time()
}

pub(crate) fn pass_lock(id: &str) -> Arc<Mutex<()>> {
    lock(&PASSES).entry(id.to_string()).or_default().clone()
}

/// Starts the manager (once a process); it starts the accounts' threads.
pub fn start(api: Arc<Api>) {
    {
        let mut sh = lock(&SHARED);
        if sh.started {
            return;
        }
        sh.started = true;
    }
    let spawned = std::thread::Builder::new()
        .name("mail".into())
        .spawn(move || {
            thread_old_mail(&api);
            compose::start(&api);
            crate::rules::ask(&api);
            crate::important::look_back(&api);
            loop {
                reconcile(&api);
                let (m, cv) = &*WAKE;
                let mut woken = lock(m);
                if !*woken {
                    woken = cv
                        .wait_timeout(woken, Duration::from_secs(30))
                        .map(|(g, _)| g)
                        .unwrap_or_else(|e| e.into_inner().0);
                }
                *woken = false;
            }
        });
    if let Err(e) = spawned {
        fusion_reads::logs::warning(&format!("mail: the watched accounts can't start: {e}"));
    }
}

/// Mail kept before conversations were, put in its threads (its own thread of work; nothing waits for it).
fn thread_old_mail(api: &Arc<Api>) {
    let api = api.clone();
    let _ = std::thread::Builder::new()
        .name("mail threads".into())
        .spawn(move || {
            let mut n = 0;
            loop {
                let done = api
                    .store()
                    .and_then(|st| crate::threads::backfill(&st, 200));
                match done {
                    Ok(0) => break,
                    Ok(some) => n += some,
                    Err(e) => {
                        fusion_reads::logs::warning(&format!(
                            "mail: older email isn't in its conversations yet: {}",
                            e.message
                        ));
                        return;
                    }
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            if n > 0 {
                fusion_reads::logs::info(&format!(
                    "mail: {n} older emails put in their conversations"
                ));
            }
            index_old_mail(&api);
        });
}

/// The words, first line and folder of mail kept before those were.
fn index_old_mail(api: &Arc<Api>) {
    let checked = api.store().and_then(|st| boxes::check_words(&st));
    let mut done = checked.map(|()| 1);
    while let Ok(n) = done
        && n > 0
    {
        std::thread::sleep(Duration::from_millis(50));
        done = api.store().and_then(|st| boxes::catch_up(&st, 200));
    }
    match done {
        Ok(_) => hands::changed(api, ""),
        Err(e) => fusion_reads::logs::warning(&format!(
            "mail: older email can't be searched by all its words yet: {}",
            e.message
        )),
    }
}

/// The manager looks at `mail.json` now (after the API changed it).
pub fn poke() {
    let (m, cv) = &*WAKE;
    *lock(m) = true;
    cv.notify_all();
}

/// What makes a worker the same: the account as set, and its secret's hash.
fn key_of(a: &Account, secret: &str) -> String {
    let mut h = Sha256::new();
    h.update(serde_json::to_vec(a).unwrap_or_default());
    h.update([0]);
    h.update(secret.as_bytes());
    format!("{:x}", h.finalize())
}

fn reconcile(api: &Arc<Api>) {
    let home = fusion_reads::api::home(api);
    let set = settings::load(&home);
    let mut sh = lock(&SHARED);
    let mut keep = Vec::new();
    // (Email turned off under Storage, ADR-213: every account rests)
    let off = fusion_reads::budget::features::is_off(&home, "email");
    for a in &set.accounts {
        let secret = settings::secret(&home, &a.id);
        let why_not = if off || !a.enabled {
            Some("off")
        } else if !a.problems().is_empty() {
            Some("not set up")
        } else if secret.is_none() {
            Some("no password")
        } else {
            None
        };
        if let Some(state) = why_not {
            if let Some(w) = sh.workers.remove(&a.id) {
                w.stop.store(true, Ordering::SeqCst);
            }
            let status = Arc::new(Mutex::new(Status {
                state: state.into(),
                ..Status::default()
            }));
            sh.workers.insert(
                a.id.clone(),
                Worker {
                    key: String::new(),
                    stop: Arc::new(AtomicBool::new(true)),
                    status,
                },
            );
            keep.push(a.id.clone());
            continue;
        }
        let secret = secret.unwrap_or_default();
        let key = key_of(a, &secret);
        keep.push(a.id.clone());
        if sh.workers.get(&a.id).is_some_and(|w| w.key == key) {
            continue;
        }
        if let Some(w) = sh.workers.remove(&a.id) {
            w.stop.store(true, Ordering::SeqCst);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(Status {
            state: "starting".into(),
            ..Status::default()
        }));
        let secret_again = secret.clone();
        let (acc, st, sp, ap) = (a.clone(), status.clone(), stop.clone(), api.clone());
        let spawned = std::thread::Builder::new()
            .name(format!("mail {}", a.id))
            .spawn(move || run(&ap, &acc, &secret, &sp, &st));
        if let Err(e) = spawned {
            lock(&status).error = Some(format!("can't start: {e}"));
        }
        hands::start(api, a, &secret_again, &stop, &status);
        sh.workers
            .insert(a.id.clone(), Worker { key, stop, status });
    }
    sh.workers.retain(|id, w| {
        let on = keep.contains(id);
        if !on {
            w.stop.store(true, Ordering::SeqCst);
        }
        on
    });
}

/// An account's thread, until it's stopped. A connection that was working and dropped (Gmail and home routers close
/// ones that sit in IDLE; a Mac that slept wakes with a dead one) is opened again at once with an info line, the
/// account staying "watching"; one that can't connect is warned about and tried again later ([`imap::Reconnect`]).
fn run(api: &Arc<Api>, a: &Account, secret: &str, stop: &AtomicBool, status: &Mutex<Status>) {
    let home = fusion_reads::api::home(api);
    let mut retry = imap::Reconnect::new();
    let wait = Duration::from_secs(a.poll_minutes.clamp(1, 25) * 60);
    while !stop.load(Ordering::SeqCst) {
        let mut worked = false;
        let done = (|| -> anyhow::Result<()> {
            let cfg = a.config(secret).map_err(anyhow::Error::msg)?;
            let mut mailbox = imap::connect(&cfg)?;
            {
                let mut s = lock(status);
                s.state = "watching".into();
                s.idle = mailbox.has_idle();
                s.error = None;
            }
            if !retry.is_quiet() {
                fusion_reads::logs::info(&format!(
                    "mail: watching {} in {} ({})",
                    a.mailbox,
                    a.label(),
                    if mailbox.has_idle() {
                        "told of new mail as it comes"
                    } else {
                        "looking every few minutes"
                    }
                ));
            }
            while !stop.load(Ordering::SeqCst) {
                // paused: no mail is taken in until Resume
                if !fusion_reads::rest::wait(&|| stop.load(Ordering::SeqCst)) {
                    break;
                }
                pass(api, &home, a, &mut mailbox, status)?;
                worked = true;
                more_folders(api, &home, a, secret, stop, status);
                retry.worked();
                hands::wake(&a.id);
                mailbox.wait(wait)?;
            }
            Ok(())
        })();
        let Err(e) = done else { continue };
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let (pause, quiet) = match retry.failed(worked && imap::is_dropped(&e)) {
            imap::Retry::Quiet(d) => (d, true),
            imap::Retry::Loud(d) => (d, false),
        };
        if quiet {
            fusion_reads::logs::info(&format!(
                "mail: {}: the connection closed ({e:#}); logging in again{}",
                a.label(),
                if pause.is_zero() {
                    String::new()
                } else {
                    format!(" in {}s", pause.as_secs())
                }
            ));
        } else {
            {
                let mut s = lock(status);
                s.state = "retrying".into();
                s.error = Some(format!("{e:#}"));
            }
            fusion_reads::logs::warning(&format!(
                "mail: {}: {e:#}; trying again in {}s",
                a.label(),
                pause.as_secs()
            ));
        }
        let until = std::time::Instant::now() + pause;
        while std::time::Instant::now() < until && !stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

/// A look at each of the account's other folders, on a connection of its own (a server told to watch one folder
/// can't be asked about another). One that can't be opened is said and tried again next time; the rest still are.
/// How many messages they gave.
fn more_folders(
    api: &Arc<Api>,
    home: &Path,
    a: &Account,
    secret: &str,
    stop: &AtomicBool,
    status: &Mutex<Status>,
) -> usize {
    let mut taken = 0;
    let mut wrong = Vec::new();
    for folder in a.more_folders() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let one = Account {
            mailbox: folder.clone(),
            ..a.clone()
        };
        let looked = one
            .config(secret)
            .map_err(anyhow::Error::msg)
            .and_then(|cfg| imap::connect(&cfg))
            .and_then(|mut m| {
                pass_in(api, &one, a.folder_dir(home, &folder), home, &mut m, status)
            });
        match looked {
            Ok(r) => taken += r.delivered.len(),
            Err(e) => {
                fusion_reads::logs::warning(&format!("mail: {}: {folder}: {e:#}", a.label()));
                wrong.push(format!("the folder {folder}: {e:#}"));
            }
        }
    }
    if !a.folders.is_empty() {
        lock(status).error = (!wrong.is_empty()).then(|| wrong.join("; "));
    }
    taken
}

/// One look at the account's mailbox: what's new taken in. Errors from the state folder are the same as the
/// connection's here: both are tried again later.
fn pass(
    api: &Arc<Api>,
    home: &Path,
    a: &Account,
    mailbox: &mut dyn Mailbox,
    status: &Mutex<Status>,
) -> anyhow::Result<PassReport> {
    pass_in(api, a, a.dir(home), home, mailbox, status)
}

/// [`pass`] with the state and messages in `dir`.
fn pass_in(
    api: &Arc<Api>,
    a: &Account,
    dir: std::path::PathBuf,
    home: &Path,
    mailbox: &mut dyn Mailbox,
    status: &Mutex<Status>,
) -> anyhow::Result<PassReport> {
    // (at the limit new email waits in the mailbox)
    fusion_reads::budget::check_api(api, 0).map_err(|e| anyhow::anyhow!(e.message))?;
    let mut opts = a.options(home).map_err(anyhow::Error::msg)?;
    opts.state_dir = dir;
    let watcher = Watcher::new(a.host.trim(), a.user.trim(), &a.mailbox, opts);
    let mut sink = Catalogue {
        api: api.clone(),
        account: a.clone(),
    };
    let pl = pass_lock(&a.id);
    let _turn = lock(&pl);
    let report = watcher.poll_once(mailbox, &mut sink)?;
    let mut s = lock(status);
    s.checked = Some(now());
    if !report.delivered.is_empty() {
        s.taken += report.delivered.len() as u64;
        s.last_taken = Some(now());
    }
    s.skipped += report.rejected.len() as u64;
    s.parked += report.parked.len() as u64;
    Ok(report)
}

/// Takes each message in: kept in the Inbox with what the relevance rules said, and, when it's relevant (or the
/// account takes all mail), catalogued as an email resource whose file is the spooled message. A held-back message
/// stays a file and a row in the Inbox (ADR-122).
pub struct Catalogue {
    pub api: Arc<Api>,
    pub account: Account,
}

impl MessageSink for Catalogue {
    fn deliver(&mut self, m: &SpooledMessage) -> anyhow::Result<Delivery> {
        if let Some(row) = here_already(&self.api, &self.account, m) {
            // (another folder may have brought it a moment before: it's new all the same)
            if came_just_now(&self.api, row) {
                came(&self.api, row, &m.mailbox, &self.account);
            }
            let _ = std::fs::remove_file(&m.path);
            return Ok(Delivery {
                output: None,
                note: Some(format!("in the Inbox already (message {row})")),
            });
        }
        let (id, verdict) = take(&self.api, &self.account, m).map_err(|e| anyhow::anyhow!(e))?;
        if let Some(row) = row_at(&self.api, &m.path) {
            // (told of first: a rule that asks a model can take a while)
            tell(&self.api, &self.account);
            came(&self.api, row, &m.mailbox, &self.account);
        }
        let note = match id {
            Some(id) => {
                self.api.publish(&dict([
                    ("type", s("resource.added")),
                    ("resource_id", Py::Int(id.into())),
                ]));
                format!("catalogued as x{id} ({})", verdict.reasons.join("; "))
            }
            None => format!("held back in the Inbox: {}", verdict.reasons.join("; ")),
        };
        Ok(Delivery {
            output: None,
            note: Some(note),
        })
    }
}

/// A new message: the person's rules first, then whether it's important. One the rules put away isn't told of.
fn came(api: &Arc<Api>, row: i64, mailbox: &str, account: &Account) {
    use crate::rules::Ruled;
    let place = match crate::rules::arrived(api, row, mailbox, account) {
        Ruled::Stays => mailbox,
        Ruled::Away => "",
        Ruled::Asking => return unless_slow(api, row, mailbox, account),
    };
    crate::important::arrived(api, row, place, account);
}

/// How long a notice waits for a rule's model.
const ASKS_FOR: Duration = Duration::from_secs(10);

/// A message that waits for a rule's model is told of after the rule, which may put it away; but a model that has to load,
/// or can't, doesn't keep an important message from the person for long. (Each is told of once.)
fn unless_slow(api: &Arc<Api>, row: i64, mailbox: &str, account: &Account) {
    let (api, mailbox, account) = (api.clone(), mailbox.to_string(), account.clone());
    let waits = std::thread::Builder::new()
        .name("mail notice".into())
        .spawn(move || {
            std::thread::sleep(ASKS_FOR);
            if crate::rules::asking(&api, row) {
                crate::important::arrived(&api, row, &mailbox, &account);
            }
        });
    if let Err(e) = waits {
        fusion_reads::logs::warning(&format!("mail: a notice waits for a rule: {e}"));
    }
}

/// Tells the open pages, and what reads mail as it comes (the calendar's invitations), that there's a new message.
fn tell(api: &Api, account: &Account) {
    crate::hands::changed(api, &account.id);
}

/// The Inbox's row of the message kept in this file.
fn row_at(api: &Api, path: &Path) -> Option<i64> {
    let st = api.store().ok()?;
    let known = inbox::known(&st, &path.to_string_lossy(), None).ok()??;
    Some(known.0)
}

/// Whether another folder brought the message a moment ago. Longer, and one moved back to the inbox would be told as new.
fn came_just_now(api: &Api, row: i64) -> bool {
    api.store()
        .and_then(|st| inbox::row(&st, row))
        .ok()
        .and_then(|r| fusion_reads::py::number(fusion_reads::db::at(&r, "at")))
        .is_some_and(|at| now() - at < 120.0)
}

/// The Inbox's row of this message, when it came before in another file.
fn here_already(api: &Api, a: &Account, m: &SpooledMessage) -> Option<i64> {
    let e = parse::parse(&fusion_crypt::door::read(&m.path).ok()?).ok()?;
    let st = api.store().ok()?;
    let row = inbox::elsewhere(&st, &m.path.to_string_lossy(), &e)
        .ok()
        .flatten()?;
    // (the same message, now in this folder too)
    let placed = boxes::place(&st, row, &a.id, &m.mailbox, m.uid_validity, m.uid)
        .and_then(|()| fusion_reads::db::commit(&st));
    if let Err(e) = placed {
        fusion_reads::logs::warning(&format!("mail: message {row}: {}", e.message));
    }
    Some(row)
}

/// The message's address on its server.
pub(crate) fn url_of(a: &Account, m: &SpooledMessage) -> String {
    format!(
        "imap://{}@{}/{};UIDVALIDITY={}/;UID={}",
        a.user.trim(),
        a.host.trim(),
        m.mailbox,
        m.uid_validity,
        m.uid
    )
}

/// The message judged and kept in the Inbox; catalogued when it's relevant or the account takes all mail: its
/// resource's id (None: held back) and the rules' verdict.
pub fn take(
    api: &Api,
    a: &Account,
    m: &SpooledMessage,
) -> Result<(Option<i64>, relevance::Verdict), String> {
    let st = api
        .store()
        .map_err(|e| format!("the catalogue: {}", e.message))?;
    let bytes =
        fusion_crypt::door::read(&m.path).map_err(|e| format!("read {}: {e}", m.path.display()))?;
    let email = parse::parse(&bytes).ok();
    let known =
        relevance::Known::cached(&st).map_err(|e| format!("the catalogue: {}", e.message))?;
    let verdict = match &email {
        Some(e) => relevance::judge(e, &known, &a.user),
        None => relevance::Verdict {
            relevant: false,
            reasons: vec!["it can't be read as an email".into()],
        },
    };
    let url = url_of(a, m);
    let take_it = verdict.relevant || a.filter == settings::FILTER_ALL;
    let id = if take_it {
        Some(catalogue_file(api, a, &m.path, &url)?)
    } else {
        None
    };
    let path = m.path.to_string_lossy();
    inbox::record(
        &st,
        &inbox::Row {
            account: &a.id,
            path: &path,
            url: Some(&url),
            size: i64::try_from(m.size).ok(),
            email: email.as_ref(),
            verdict: &verdict,
            resource_id: id,
        },
    )
    .map_err(|e| format!("the Inbox: {}", e.message))?;
    Ok((id, verdict))
}

/// The message catalogued (found again by its file): its resource's id.
pub fn catalogue(api: &Api, a: &Account, m: &SpooledMessage) -> Result<i64, String> {
    catalogue_file(api, a, &m.path, &url_of(a, m))
}

/// A message's file catalogued as an email resource of the account (found again by its file): its id.
pub fn catalogue_file(api: &Api, a: &Account, path: &Path, url: &str) -> Result<i64, String> {
    catalogue_path(api, path, url, Some(a.watch_path()))
}

/// A message's file catalogued as an email resource (found again by its file): its id.
pub fn catalogue_path(
    api: &Api,
    path: &Path,
    url: &str,
    watch_path: Option<String>,
) -> Result<i64, String> {
    use fusion_resources::model::{self, Kind, NewResource, Origin};
    let bytes =
        fusion_crypt::door::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let digest = format!("{:x}", Sha256::digest(&bytes));
    let st = api
        .store()
        .map_err(|e| format!("the catalogue: {}", e.message))?;
    let mut r = NewResource::new(Kind::Email, Origin::Imported);
    r.path = Some(path.to_string_lossy().into_owned());
    r.name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    r.ext = Some(".eml".into());
    r.mime = Some("message/rfc822".into());
    r.size = i64::try_from(bytes.len()).ok();
    r.mtime_ns = std::fs::metadata(path)
        .and_then(|md| md.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_nanos()).ok());
    r.digest = Some(digest);
    r.url = Some(url.to_string());
    r.watch_path = watch_path;
    let (id, _) = model::add(&st, &r).map_err(|e| format!("the catalogue: {}", e.message))?;
    Ok(id)
}

/// A held-back message taken in by hand (the user opened it in the Inbox and imported it): its resource's id. One
/// whose account is gone is catalogued without one.
pub fn import(api: &Api, inbox_id: i64) -> Result<i64, String> {
    let st = api
        .store()
        .map_err(|e| format!("the catalogue: {}", e.message))?;
    let row = inbox::row(&st, inbox_id).map_err(|e| e.message)?;
    if let Some(id) = fusion_reads::db::i(fusion_reads::db::at(&row, "resource_id")) {
        return Ok(id);
    }
    let path = std::path::PathBuf::from(fusion_reads::db::at(&row, "path").to_str());
    if !path.is_file() {
        return Err("the message's file is no longer there".into());
    }
    let account_id = fusion_reads::db::at(&row, "account").to_str();
    let home = fusion_reads::api::home(api);
    let set = settings::load(&home);
    let a = settings::find(&set, &account_id)
        .cloned()
        .unwrap_or_else(|| Account {
            id: account_id.clone(),
            ..Account::default()
        });
    let url = match fusion_reads::db::at(&row, "url") {
        Py::Str(u) => u.clone(),
        _ => String::new(),
    };
    // (old mail from a mailbox file has no account to follow)
    let watch = (!account_id.starts_with("mbox-x")).then(|| a.watch_path());
    let id = catalogue_path(api, &path, &url, watch)?;
    inbox::imported(&st, inbox_id, id).map_err(|e| e.message)?;
    api.publish(&dict([
        ("type", s("resource.added")),
        ("resource_id", Py::Int(id.into())),
    ]));
    Ok(id)
}

/// Every account's status, by id.
pub fn statuses() -> HashMap<String, Value> {
    lock(&SHARED)
        .workers
        .iter()
        .map(|(id, w)| {
            (
                id.clone(),
                serde_json::to_value(&*lock(&w.status)).unwrap_or(Value::Null),
            )
        })
        .collect()
}

/// Logs in and opens the folder, without taking anything: what the server says.
pub fn test(a: &Account, secret: &str) -> Result<Value, String> {
    let cfg = a.config(secret)?;
    let mut mailbox = imap::connect(&cfg).map_err(|e| format!("{e:#}"))?;
    let st = mailbox.status().map_err(|e| format!("{e:#}"))?;
    Ok(json!({
        "ok": true,
        "uid_validity": st.uid_validity,
        "uid_next": st.uid_next,
        "idle": mailbox.has_idle(),
    }))
}

/// The account's folders, as the server names them: `[{name, shown, special}]` (`shown` in plain letters; `special`:
/// sent, drafts, trash, junk, all, archive, flagged, when the server says).
pub fn folders(a: &Account, secret: &str) -> Result<Value, String> {
    let cfg = a.config(secret)?;
    let mut mailbox = imap::connect(&cfg).map_err(|e| format!("{e:#}"))?;
    let list = mailbox.folders().map_err(|e| format!("{e:#}"))?;
    Ok(json!({ "folders": list }))
}

/// One look now, in this thread (the account's own thread waits its turn): what was taken.
pub fn look_now(api: &Arc<Api>, a: &Account, secret: &str) -> Result<Value, String> {
    let home = fusion_reads::api::home(api);
    let cfg = a.config(secret)?;
    let mut mailbox = imap::connect(&cfg).map_err(|e| format!("{e:#}"))?;
    let status = lock(&SHARED)
        .workers
        .get(&a.id)
        .map(|w| w.status.clone())
        .unwrap_or_default();
    let r = pass(api, &home, a, &mut mailbox, &status).map_err(|e| format!("{e:#}"))?;
    drop(mailbox);
    let more = more_folders(api, &home, a, secret, &AtomicBool::new(false), &status);
    Ok(json!({
        "taken": r.delivered.len() + more,
        "failed": r.failed.len(),
        "parked": r.parked.len(),
        "skipped": r.rejected.len(),
        "gone": r.vanished.len(),
    }))
}
