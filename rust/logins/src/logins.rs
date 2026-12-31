//! The managers of one home: connected, unlocked and locked; what's waiting for the person's yes; and [`Logins::fill`],
//! the one way a secret gets out.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;

use crate::place::{Place, Spot};
use crate::store::{self, Allowed, Manager, Used, now};
use crate::{Closed, Login, Open, Pointer, Secret, What, bitwarden, kdbx, onepassword, program};

/// Minutes an unlocked manager stays open unused, when the person chose nothing else.
pub const MINUTES: u32 = 15;
pub const MOST_MINUTES: u32 = 240;
const IDLE: &str = "lock_minutes";
/// How long "this time" lasts: a sign-in is a user name, a password and maybe a code, on a page or two.
const ONCE: Duration = Duration::from_secs(10 * 60);
/// Wrong master passwords before the next try has to wait.
const FREE_TRIES: u32 = 3;
/// A look at the clock ([`Logins::tick`]) this much later than it should be: the computer slept in between.
const SLEPT: Duration = Duration::from_secs(60);

/// Who wants to use a login.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asker {
    /// The routine's own id, the same at every run.
    pub id: String,
    /// As the person named it.
    pub name: String,
    /// This run of it: "this time" ends with it.
    pub run: String,
}

/// What a request needs from the person.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Needs {
    /// The manager is locked.
    Unlock,
    /// A yes or no.
    Allow,
}

/// A request that waits for the person.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Ask {
    pub id: u64,
    pub needs: Needs,
    pub asker_name: String,
    pub manager: String,
    pub manager_name: String,
    /// The login's name and user name; empty while the manager is locked.
    pub login_name: String,
    pub user: String,
    /// The site or app it would go to.
    pub place: String,
    /// It goes to an app, which has no address to check.
    pub is_app: bool,
    pub since: f64,
    #[serde(skip)]
    key: Key,
}

/// What a yes is for.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    asker: String,
    run: String,
    manager: String,
    login: String,
    place: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// This run, for a few minutes.
    Once,
    /// This routine, this login, in this place, until it's taken back.
    Always,
    No,
}

/// Why nothing was typed, in words for the person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

struct Unlocked {
    open: Arc<dyn Open>,
    logins: Arc<Vec<Login>>,
    last: Instant,
}

#[derive(Default)]
struct State {
    unlocked: HashMap<String, Unlocked>,
    /// Counts locks, so an unlock that was under way when everything locked doesn't leave one open.
    locks: u64,
    locked: HashMap<String, u64>,
    asks: Vec<Ask>,
    said: HashMap<u64, bool>,
    once: Vec<(Key, Instant)>,
    /// Wrong master passwords in a row, and when the next may be tried.
    wrong: HashMap<String, (u32, Instant)>,
    next: u64,
    looked: Option<(Instant, SystemTime)>,
}

/// An unlocked manager and its list.
type Opened = (Arc<dyn Open>, Arc<Vec<Login>>);
type Told = Box<dyn Fn(&Ask) + Send + Sync>;

pub struct Logins {
    home: PathBuf,
    state: Mutex<State>,
    changed: Condvar,
    told: Mutex<Option<Told>>,
}

fn kept(e: rusqlite::Error) -> String {
    format!("Fusion's list of logins can't be read: {e}")
}

fn id(kind: &str) -> Result<String, String> {
    let mut b = [0u8; 5];
    getrandom::fill(&mut b).map_err(|e| format!("This computer gave no random numbers: {e}"))?;
    let tail: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!("{kind}-{tail}"))
}

impl Logins {
    pub fn new(home: &Path) -> Logins {
        Logins {
            home: home.to_path_buf(),
            state: Mutex::default(),
            changed: Condvar::new(),
            told: Mutex::default(),
        }
    }

    /// `f` hears of each request that waits for the person.
    pub fn on_ask(&self, f: impl Fn(&Ask) + Send + Sync + 'static) {
        *self.told.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(f));
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn db(&self) -> Result<rusqlite::Connection, String> {
        store::db(&self.home).map_err(kept)
    }

    // --- the managers

    pub fn managers(&self) -> Result<Vec<Manager>, String> {
        // (asked for on every page that could show one: no file is made for somebody who never connects any)
        if !self.home.join(store::FILE).exists() {
            return Ok(Vec::new());
        }
        store::managers(&self.db()?).map_err(kept)
    }

    pub fn manager(&self, id: &str) -> Result<Manager, String> {
        self.managers()?
            .into_iter()
            .find(|m| m.id == id)
            .ok_or_else(|| "That password manager isn't connected.".to_string())
    }

    fn add(&self, m: Manager) -> Result<Manager, String> {
        if let Some(same) = self
            .managers()?
            .into_iter()
            .find(|x| (&x.kind, &x.path, &x.account) == (&m.kind, &m.path, &m.account))
        {
            return Err(format!("{} is connected already.", same.name));
        }
        store::add(&self.db()?, &m).map_err(kept)?;
        Ok(m)
    }

    /// Connects a KeePass file. It stays where it is and is only read.
    pub fn add_keepass(&self, path: &Path, key_file: Option<&Path>) -> Result<Manager, String> {
        for p in std::iter::once(path).chain(key_file) {
            if !p.is_absolute() || !p.is_file() {
                return Err(format!("There's no file at {}.", p.display()));
            }
        }
        let mut start = [0u8; 4];
        let read = std::fs::File::open(path)
            .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut start));
        if read.is_err() || start != [0x03, 0xd9, 0xa2, 0x9a] {
            return Err("That isn't a KeePass file. They end in .kdbx.".into());
        }
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.add(Manager {
            id: id("keepass")?,
            kind: "keepass".into(),
            name,
            path: path.to_path_buf(),
            key_file: key_file.map(Path::to_path_buf),
            account: String::new(),
        })
    }

    pub fn add_bitwarden(&self, at: &Path) -> Result<Manager, String> {
        program::safe(at)?;
        let who = bitwarden::account(at)?;
        self.add(Manager {
            id: id("bitwarden")?,
            kind: "bitwarden".into(),
            name: named("Bitwarden", &who),
            path: at.to_path_buf(),
            key_file: None,
            account: who,
        })
    }

    /// One account of the 1Password app; with several, `account` says which (its id).
    pub fn add_onepassword(&self, at: &Path, account: Option<&str>) -> Result<Manager, String> {
        program::safe(at)?;
        let all = onepassword::accounts(at)?;
        let a = match account {
            Some(id) => all.iter().find(|a| a.id == id),
            None if all.len() == 1 => all.first(),
            None => {
                return Err("1Password has more than one account. Pick which one.".into());
            }
        }
        .ok_or("1Password doesn't have that account.")?;
        self.add(Manager {
            id: id("1password")?,
            kind: "1password".into(),
            name: named("1Password", &a.email),
            path: at.to_path_buf(),
            key_file: None,
            account: a.id.clone(),
        })
    }

    /// Takes a manager off, with everything that was allowed of it. The manager itself stays as it is.
    pub fn remove(&self, id: &str) -> Result<(), String> {
        self.lock(id);
        if store::remove(&self.db()?, id).map_err(kept)? {
            Ok(())
        } else {
            Err("That password manager isn't connected.".into())
        }
    }

    // --- open and locked

    pub fn is_open(&self, id: &str) -> bool {
        self.state().unlocked.contains_key(id)
    }

    /// Unlocks a manager with its master password (1Password asks for its own).
    pub fn unlock(&self, id: &str, master: &Secret) -> Result<usize, String> {
        let m = self.manager(id)?;
        let locks = {
            let s = self.state();
            if let Some((_, until)) = s.wrong.get(id) {
                let left = until.saturating_duration_since(Instant::now());
                if !left.is_zero() {
                    return Err(format!(
                        "Too many wrong passwords. Try again in {} seconds.",
                        left.as_secs() + 1
                    ));
                }
            }
            (s.locks, s.locked.get(id).copied())
        };
        let open: Result<Arc<dyn Open>, Closed> = match m.kind.as_str() {
            "keepass" => kdbx::open(&m.path, master, m.key_file.as_deref())
                .map(|k| Arc::new(k) as Arc<dyn Open>),
            "bitwarden" => bitwarden::open(&m.path, master).map(|b| Arc::new(b) as Arc<dyn Open>),
            "1password" => {
                onepassword::open(&m.path, &m.account).map(|o| Arc::new(o) as Arc<dyn Open>)
            }
            _ => Err(Closed::Why(
                "This Fusion doesn't know that password manager.".into(),
            )),
        };
        let open = match open {
            Ok(o) => o,
            Err(Closed::Why(why)) => return Err(why),
            Err(Closed::Wrong) => {
                let mut s = self.state();
                let w = s.wrong.entry(id.to_string()).or_insert((0, Instant::now()));
                w.0 += 1;
                if w.0 >= FREE_TRIES {
                    let wait = 5u64 << (w.0 - FREE_TRIES).min(6);
                    w.1 = Instant::now() + Duration::from_secs(wait);
                }
                return Err("That isn't the right master password.".into());
            }
        };
        let logins = Arc::new(open.logins()?);
        let n = logins.len();
        let mut s = self.state();
        if (s.locks, s.locked.get(id).copied()) != locks {
            return Err("Fusion locked while it was unlocking. Unlock it again.".into());
        }
        s.wrong.remove(id);
        s.unlocked.insert(
            id.to_string(),
            Unlocked {
                open,
                logins,
                last: Instant::now(),
            },
        );
        s.asks
            .retain(|a| !(a.needs == Needs::Unlock && a.manager == id));
        drop(s);
        self.changed.notify_all();
        Ok(n)
    }

    pub fn lock(&self, id: &str) {
        let gone = {
            let mut s = self.state();
            *s.locked.entry(id.to_string()).or_default() += 1;
            s.unlocked.remove(id)
        };
        // (outside the lock: Bitwarden's program is told, which takes a moment)
        drop(gone);
        self.changed.notify_all();
    }

    /// Locks every manager, and takes back what was allowed for this time only.
    pub fn lock_all(&self) {
        let gone: Vec<Unlocked> = {
            let mut s = self.state();
            s.locks += 1;
            s.once.clear();
            s.unlocked.drain().map(|(_, u)| u).collect()
        };
        drop(gone);
        self.changed.notify_all();
    }

    pub fn minutes(&self) -> u32 {
        if !self.home.join(store::FILE).exists() {
            return MINUTES;
        }
        self.db()
            .ok()
            .and_then(|c| store::choice(&c, IDLE).ok().flatten())
            .and_then(|v| v.parse().ok())
            .unwrap_or(MINUTES)
            .clamp(1, MOST_MINUTES)
    }

    pub fn set_minutes(&self, minutes: u32) -> Result<(), String> {
        if !(1..=MOST_MINUTES).contains(&minutes) {
            return Err(format!("Give 1 to {MOST_MINUTES} minutes."));
        }
        store::choose(&self.db()?, IDLE, &minutes.to_string()).map_err(kept)
    }

    /// A look at the clock, every few seconds: locks what nobody used for a while, and everything once the computer
    /// slept (its clock moved on much further than this process saw).
    pub fn tick(&self, every: Duration) {
        self.tick_at(every, Instant::now(), SystemTime::now());
    }

    pub(crate) fn tick_at(&self, every: Duration, at: Instant, clock: SystemTime) {
        let slept = {
            let mut s = self.state();
            let before = s.looked.replace((at, clock));
            if s.unlocked.is_empty() && s.once.is_empty() {
                return;
            }
            before.is_some_and(|(i, c)| {
                let passed = clock.duration_since(c).unwrap_or_default();
                passed > every + SLEPT || at.duration_since(i) > every + SLEPT
            })
        };
        if slept {
            self.lock_all();
            return;
        }
        let most = Duration::from_secs(u64::from(self.minutes()) * 60);
        let idle: Vec<String> = {
            let mut s = self.state();
            s.once.retain(|(_, until)| *until > at);
            s.unlocked
                .iter()
                .filter(|(_, u)| at.saturating_duration_since(u.last) >= most)
                .map(|(id, _)| id.clone())
                .collect()
        };
        for id in idle {
            self.lock(&id);
        }
    }

    // --- finding one

    fn opened(&self, id: &str) -> Option<Opened> {
        let mut s = self.state();
        let u = s.unlocked.get_mut(id)?;
        u.last = Instant::now();
        Some((u.open.clone(), u.logins.clone()))
    }

    /// The logins of the unlocked managers that have these words, or that belong to `site`. Never a password.
    pub fn find(
        &self,
        words: &str,
        site: Option<&str>,
        most: usize,
    ) -> Result<Vec<(Manager, Login)>, String> {
        let words: Vec<String> = words.split_whitespace().map(plain).collect();
        let spot = match site.map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => {
                let site = if s.contains("://") {
                    s.to_string()
                } else {
                    format!("https://{s}")
                };
                let app = String::new();
                Some(Spot::of(&Place { app, site })?)
            }
            None => None,
        };
        let mut out = Vec::new();
        for m in self.managers()? {
            let Some((_, all)) = self.opened(&m.id) else {
                continue;
            };
            for l in all.iter() {
                let text = std::iter::once(l.name.as_str())
                    .chain([l.user.as_str()])
                    .chain(l.sites.iter().map(|s| s.host.as_str()))
                    .collect::<Vec<_>>()
                    .join(" ");
                let text = plain(&text);
                if words.iter().all(|w| text.contains(w))
                    && spot.as_ref().is_none_or(|s| s.takes(&l.sites))
                {
                    out.push((m.clone(), l.clone()));
                }
            }
        }
        out.sort_by_key(|(_, l)| (l.name.to_lowercase(), l.user.to_lowercase()));
        out.truncate(most);
        Ok(out)
    }

    // --- what the person says

    pub fn asks(&self) -> Vec<Ask> {
        self.state().asks.clone()
    }

    pub fn answer(&self, id: u64, a: Answer) -> Result<(), String> {
        let ask = self
            .state()
            .asks
            .iter()
            .find(|x| x.id == id)
            .cloned()
            .ok_or("That isn't waiting any more.")?;
        if a != Answer::No && ask.needs != Needs::Allow {
            return Err("Unlock the password manager first.".into());
        }
        if a == Answer::Always {
            store::allow(
                &self.db()?,
                &Allowed {
                    id: 0,
                    asker: ask.key.asker.clone(),
                    asker_name: ask.asker_name.clone(),
                    manager: ask.key.manager.clone(),
                    login: ask.key.login.clone(),
                    login_name: ask.login_name.clone(),
                    user: ask.user.clone(),
                    place: ask.key.place.clone(),
                    since: 0.0,
                    last: None,
                },
            )
            .map_err(kept)?;
        }
        let mut s = self.state();
        s.asks.retain(|x| x.id != id);
        s.said.insert(id, a != Answer::No);
        if a == Answer::Once {
            s.once.push((ask.key, Instant::now() + ONCE));
        }
        drop(s);
        self.changed.notify_all();
        Ok(())
    }

    pub fn allowed(&self) -> Result<Vec<Allowed>, String> {
        if !self.home.join(store::FILE).exists() {
            return Ok(Vec::new());
        }
        store::allowed(&self.db()?).map_err(kept)
    }

    pub fn disallow(&self, id: i64) -> Result<(), String> {
        if store::disallow(&self.db()?, id).map_err(kept)? {
            Ok(())
        } else {
            Err("That was taken back already.".into())
        }
    }

    /// A routine is gone: so is what it was allowed.
    pub fn forget(&self, asker: &str) -> Result<usize, String> {
        if !self.home.join(store::FILE).exists() {
            return Ok(0);
        }
        store::forget(&self.db()?, asker).map_err(kept)
    }

    pub fn used(&self, most: usize) -> Result<Vec<Used>, String> {
        if !self.home.join(store::FILE).exists() {
            return Ok(Vec::new());
        }
        store::used(&self.db()?, most).map_err(kept)
    }

    pub fn clear_used(&self) -> Result<(), String> {
        store::clear_used(&self.db()?).map(|_| ()).map_err(kept)
    }

    // --- the one way out

    /// Gives what `pointer` points at to `typing`, if it belongs where `place` says it's going and the person allows
    /// it. Waits up to `wait` for the person to unlock the manager or answer; `stopped` ends the waiting. `place` is
    /// asked when the request is made and again right before typing: somewhere else by then, and nothing is typed.
    pub fn fill(
        &self,
        pointer: &str,
        asker: &Asker,
        place: &mut dyn FnMut() -> Place,
        typing: &mut dyn FnMut(&str) -> Result<(), String>,
        wait: Duration,
        stopped: &dyn Fn() -> bool,
    ) -> Result<(), Refused> {
        let mut u = Used {
            at: now(),
            asker_name: asker.name.clone(),
            login_name: String::new(),
            what: String::new(),
            place: String::new(),
            ok: false,
            why: None,
        };
        let mut by = None;
        let r = self.filled(
            pointer,
            asker,
            place,
            typing,
            (wait, stopped),
            &mut u,
            &mut by,
        );
        u.at = now();
        u.ok = r.is_ok();
        u.why = r.as_ref().err().cloned();
        // (nothing is typed without the note of it being possible: `filled` opened the same database first)
        if let Ok(c) = self.db() {
            let _ = store::note(&c, &u, by);
        }
        r.map_err(Refused)
    }

    #[expect(clippy::too_many_arguments, reason = "one caller, which owns the note")]
    fn filled(
        &self,
        pointer: &str,
        asker: &Asker,
        place: &mut dyn FnMut() -> Place,
        typing: &mut dyn FnMut(&str) -> Result<(), String>,
        (wait, stopped): (Duration, &dyn Fn() -> bool),
        u: &mut Used,
        by: &mut Option<i64>,
    ) -> Result<(), String> {
        let p = Pointer::read(pointer)
            .ok_or("This step doesn't point at a login. Pick one again in the routine.")?;
        u.what = p.what.word().into();
        let m = self.manager(&p.manager)?;
        let spot = Spot::of(&place())?;
        u.place = spot.said();
        let key = Key {
            asker: asker.id.clone(),
            run: asker.run.clone(),
            manager: m.id.clone(),
            login: p.login.clone(),
            place: spot.key(),
        };
        let end = Instant::now() + wait;
        let mut ask = Ask {
            id: 0,
            needs: Needs::Unlock,
            asker_name: asker.name.clone(),
            manager: m.id.clone(),
            manager_name: m.name.clone(),
            login_name: String::new(),
            user: String::new(),
            place: spot.said(),
            is_app: spot.is_app(),
            since: now(),
            key: key.clone(),
        };
        let (open, login) = loop {
            let Some((open, all)) = self.opened(&m.id) else {
                ask.needs = Needs::Unlock;
                self.wait_for(&ask, end, stopped)?;
                continue;
            };
            let login = all
                .iter()
                .find(|l| l.id == p.login)
                .cloned()
                .ok_or_else(|| format!("That login isn't in {} any more.", m.name))?;
            u.login_name.clone_from(&login.name);
            check(&spot, &login, p.what)?;
            let yes = {
                let s = self.state();
                s.once
                    .iter()
                    .any(|(k, until)| *k == key && *until > Instant::now())
            };
            let standing = store::may(
                &self.db()?,
                &key.asker,
                &key.manager,
                &key.login,
                &key.place,
            )
            .map_err(kept)?;
            *by = standing.map(|a| a.id);
            if yes || by.is_some() {
                break (open, login);
            }
            ask.needs = Needs::Allow;
            ask.login_name.clone_from(&login.name);
            ask.user.clone_from(&login.user);
            self.wait_for(&ask, end, stopped)?;
        };
        let secret = open.read(&login.id, p.what)?;
        if secret.is_empty() {
            return Err(format!("{} has no {}.", login.name, p.what.said()));
        }
        if stopped() {
            return Err("Stopped.".into());
        }
        let here = Spot::of(&place())?;
        if here.key() != key.place {
            return Err(format!(
                "It was {} when you were asked and it's {} now, so Fusion typed nothing.",
                spot.said(),
                here.said()
            ));
        }
        // (an address that's compared whole has to fit the page as it is now, too)
        check(&here, &login, p.what)?;
        // what the one who types says of a failure is said again, unless it has the secret in it
        typing(secret.text()).map_err(|e| {
            if e.contains(secret.text()) {
                "It couldn't be typed.".into()
            } else {
                e
            }
        })
    }

    /// Asks the person and waits for them.
    fn wait_for(&self, ask: &Ask, end: Instant, stopped: &dyn Fn() -> bool) -> Result<(), String> {
        let nobody = || match ask.needs {
            Needs::Unlock => format!("{} is locked, and nobody unlocked it.", ask.manager_name),
            Needs::Allow => format!("Nobody said whether {} may use this login.", ask.asker_name),
        };
        if Instant::now() >= end {
            return Err(nobody());
        }
        let mut ask = ask.clone();
        {
            let mut s = self.state();
            if ask.needs == Needs::Unlock && s.unlocked.contains_key(&ask.manager) {
                return Ok(());
            }
            s.next += 1;
            ask.id = s.next;
            s.asks.push(ask.clone());
        }
        if let Some(tell) = &*self.told.lock().unwrap_or_else(PoisonError::into_inner) {
            tell(&ask);
        }
        let mut s = self.state();
        let r = loop {
            if let Some(yes) = s.said.remove(&ask.id) {
                break if yes {
                    Ok(())
                } else {
                    Err(format!("You said no to {}.", ask.asker_name))
                };
            }
            if ask.needs == Needs::Unlock && s.unlocked.contains_key(&ask.manager) {
                break Ok(());
            }
            if ask.needs == Needs::Allow && !s.unlocked.contains_key(&ask.manager) {
                // locked while it waited: it's unlocked first, then asked again
                break Ok(());
            }
            if stopped() {
                break Err("Stopped.".into());
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break Err(nobody());
            }
            s = self
                .changed
                .wait_timeout(s, left.min(Duration::from_millis(400)))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        };
        s.asks.retain(|a| a.id != ask.id);
        s.said.remove(&ask.id);
        r
    }
}

fn named(manager: &str, who: &str) -> String {
    if who.is_empty() {
        manager.to_string()
    } else {
        format!("{manager} ({who})")
    }
}

/// Whether this login may be used here at all, whatever the person says.
fn check(spot: &Spot, login: &Login, what: What) -> Result<(), String> {
    if login.asks_each_time {
        return Err(format!(
            "{} is set to ask for your master password each time, so Fusion leaves it to you.",
            login.name
        ));
    }
    if spot.takes(&login.sites) {
        return Ok(());
    }
    if spot.only_wants_https(&login.sites) {
        return Err(format!(
            "This page came over plain http, where others on the way can read what's typed, and {} is saved for https. \
             Fusion didn't type the {}.",
            login.name,
            what.said()
        ));
    }
    let of = match login.sites.as_slice() {
        [] => "has no website saved with it".to_string(),
        [one] => format!("is for {}", one.host),
        [one, ..] => format!("is for {} and others", one.host),
    };
    Err(format!(
        "{} {of}, and this page is {}. Fusion didn't type the {}.",
        login.name,
        spot.said(),
        what.said()
    ))
}
/// Small letters without their accents, so "backerei" finds "Bäckerei".
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.to_lowercase().chars() {
        out.push(match c {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'ď' => 'd',
            'é' | 'è' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
            'ğ' => 'g',
            'í' | 'ì' | 'î' | 'ï' | 'ī' | 'ı' => 'i',
            'ł' => 'l',
            'ñ' | 'ń' | 'ň' => 'n',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' | 'ō' | 'ő' => 'o',
            'ř' => 'r',
            'ś' | 'š' | 'ş' | 'ș' => 's',
            'ť' | 'ț' => 't',
            'ú' | 'ù' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            // (an accent written as a letter of its own)
            '\u{300}'..='\u{36f}' => continue,
            c => c,
        });
    }
    out
}
