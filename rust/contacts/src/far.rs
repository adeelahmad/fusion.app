//! Address books on a server: which there are, which are used, and when each is brought up to date. The accounts are
//! fusion-dav's (one list, for calendars and contacts); what's said to the server is there, and what's done about it in
//! [`crate::sync`].

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_dav::{Client, Collection, Error, Put, Service, accounts};
use fusion_papers::store::{all, i, lookup_error, now, num, opt_t, t, value_error};
use fusion_reads::api::Api;
use pycompat::Py;

use crate::store::{Book, OWN, books, cards, drop_cards, new_uid, own_book, run};
use crate::sync::{self, Changes, Did, Remote, Sent, Trouble};
use crate::{settle, store, vcard};

/// How often a book is looked at when nothing was changed here, in seconds.
const EVERY: f64 = 600.0;

/// One at a time: two would send the same card twice.
static ONE: Mutex<()> = Mutex::new(());

impl From<Error> for Trouble {
    fn from(e: Error) -> Trouble {
        match e {
            Error::SignIn(m) => Trouble::SignIn(m),
            Error::Refused(m) => Trouble::Refused(m),
            Error::Missing => Trouble::Missing,
            Error::Changed => Trouble::Changed,
            Error::Offline(m) => Trouble::Offline(m),
            Error::Other(m) => Trouble::Other(m),
        }
    }
}

struct There {
    client: Client,
    url: String,
    /// Google keeps a new card under a name of its own, so it's looked for after it was sent.
    moves: bool,
}

impl Remote for There {
    fn changes(&self, token: Option<&str>) -> std::result::Result<Changes, Trouble> {
        let c = self.client.changes(&self.url, token)?;
        Ok(Changes {
            changed: c.changed,
            gone: c.gone,
            token: c.token,
            whole: c.whole,
        })
    }

    fn get(&self, hrefs: &[String]) -> std::result::Result<Vec<Sent>, Trouble> {
        Ok(self
            .client
            .get(Service::Contacts, &self.url, hrefs)?
            .into_iter()
            .map(|i| (i.href, i.etag, i.text))
            .collect())
    }

    fn place(&self, uid: &str) -> std::result::Result<String, Trouble> {
        // (a name that's safe in an address, whatever another app made of the uid)
        let plain = !uid.is_empty()
            && uid.len() <= 100
            && uid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b));
        let name = if plain {
            uid.to_string()
        } else {
            vcard::short(uid)
        };
        Ok(self
            .client
            .path(&self.url, &format!("{name}{}", Service::Contacts.ends()))?)
    }

    fn put(
        &self,
        href: &str,
        text: &str,
        over: Option<&str>,
    ) -> std::result::Result<Option<String>, Trouble> {
        let how = over.map_or(Put::New, Put::Over);
        let etag = self.client.put(Service::Contacts, href, text, how)?;
        Ok(etag.filter(|_| !(self.moves && over.is_none())))
    }

    fn delete(&self, href: &str, version: Option<&str>) -> std::result::Result<(), Trouble> {
        Ok(self.client.delete(href, version.unwrap_or(""))?)
    }
}

fn id_of(account: &str, url: &str) -> String {
    format!("{account}-{}", vcard::short(url))
}

/// The books an account has now: new ones added, renamed ones renamed, and those that are gone there left behind here.
fn known(st: &Store, account: &str, there: &[Collection]) -> Result<()> {
    own_book(st)?;
    let had = books(st)?;
    // the first address book connected is where new contacts go, so they're on the person's phone too
    let mut main = had.iter().any(|b| b.main && b.id != OWN);
    for c in there {
        let id = id_of(account, &c.url);
        let name = if c.name.trim().is_empty() {
            "Contacts"
        } else {
            c.name.trim()
        };
        if had.iter().any(|b| b.id == id) {
            run(
                st,
                "UPDATE contact_books SET name = ?, writable = ? WHERE id = ?",
                &[t(name), i(i64::from(c.writable)), t(&id)],
            )?;
            continue;
        }
        run(
            st,
            "INSERT INTO contact_books(id, name, account, url, writable, created) VALUES (?, ?, ?, ?, ?, ?)",
            &[
                t(&id),
                t(name),
                t(account),
                t(&c.url),
                i(i64::from(c.writable)),
                Py::Float(now()),
            ],
        )?;
        if c.writable && !main {
            set_main(st, &id)?;
            main = true;
        }
    }
    let gone: Vec<String> = had
        .iter()
        .filter(|b| b.account.as_deref() == Some(account))
        .filter(|b| !there.iter().any(|c| id_of(account, &c.url) == b.id))
        .map(|b| b.id.clone())
        .collect();
    for id in gone {
        leave(st, &id, true)?;
        run(st, "DELETE FROM contact_books WHERE id = ?", &[t(&id)])?;
    }
    mains(st)
}

fn set_main(st: &Store, id: &str) -> Result<()> {
    run(st, "UPDATE contact_books SET main = (id = ?)", &[t(id)])
}

/// There's always somewhere for a new contact.
fn mains(st: &Store) -> Result<()> {
    if !books(st)?.iter().any(|b| b.main && b.used && b.writable) {
        set_main(st, OWN)?;
    }
    Ok(())
}

/// A book's contacts, no longer kept in step with it. `keep`: they stay in Fusion; else only what the server doesn't
/// have yet does.
fn leave(st: &Store, id: &str, keep: bool) -> Result<()> {
    let all_ = cards(st, "c.book = ?", &[t(id)])?;
    let mut go = Vec::new();
    for h in all_ {
        if h.gone.is_none() && !keep && !h.dirty {
            go.push(h.id);
            continue;
        }
        let there = !cards(st, "c.book = ? AND c.uid = ?", &[t(OWN), t(&h.uid)])?.is_empty();
        let mut card = h.card.clone();
        let uid = if there { new_uid() } else { h.uid.clone() };
        if there {
            card.set("UID", Some(vcard::Line::new("UID", &[], &uid)));
        }
        run(
            st,
            "UPDATE contact_cards SET book = ?, uid = ?, vcard = ?, href = NULL, etag = NULL, base = NULL, dirty = 0, \
             error = NULL WHERE id = ?",
            &[t(OWN), t(&uid), t(&card.text()), i(h.id)],
        )?;
    }
    drop_cards(st, &go, "left", false)?;
    for id in go {
        run(st, "DELETE FROM contact_cards WHERE id = ?", &[i(id)])?;
    }
    Ok(())
}

/// An account was signed in to: its address books are there from now on.
pub fn arrived(st: &Store, account: &str, there: &[Collection]) -> Result<()> {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    known(st, account, there)
}

/// An account isn't used for contacts any more. `keep`: its contacts stay in Fusion.
pub fn left(st: &Store, account: &str, keep: bool) -> Result<()> {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    for b in books(st)? {
        if b.account.as_deref() == Some(account) {
            leave(st, &b.id, keep)?;
            run(st, "DELETE FROM contact_books WHERE id = ?", &[t(&b.id)])?;
        }
    }
    mains(st)
}

/// What the owner says of one book. `bring`: the contacts that are only in Fusion go in it too.
pub fn change(
    st: &Store,
    id: &str,
    used: Option<bool>,
    main: Option<bool>,
    bring: bool,
) -> Result<usize> {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let find = || -> Result<Book> {
        books(st)?
            .into_iter()
            .find(|b| b.id == id)
            .ok_or_else(|| lookup_error("that address book isn’t in Fusion any more"))
    };
    let b = find()?;
    if used == Some(false) && b.used {
        if b.id == OWN {
            return Err(value_error(
                "contacts that are only in Fusion can’t be turned off",
            ));
        }
        leave(st, id, false)?;
        run(
            st,
            "UPDATE contact_books SET used = 0, main = 0, token = NULL, ctag = NULL, error = NULL WHERE id = ?",
            &[t(id)],
        )?;
        mains(st)?;
    }
    if used == Some(true) && !b.used {
        run(
            st,
            "UPDATE contact_books SET used = 1, checked = NULL WHERE id = ?",
            &[t(id)],
        )?;
    }
    if main == Some(true) || bring {
        let b = find()?;
        if !b.used || !b.writable {
            return Err(value_error(format!("“{}” can only be read", b.name)));
        }
    }
    if main == Some(true) {
        set_main(st, id)?;
    }
    if !bring || id == OWN {
        return Ok(0);
    }
    let mut n = 0;
    for h in cards(st, "c.book = ? AND c.gone IS NULL AND c.grp = 0", &[t(OWN)])? {
        // (someone who's in it already isn't put in twice)
        let there = match h.voice {
            Some(v) => !cards(
                st,
                "c.book = ? AND c.voice_id = ? AND c.gone IS NULL",
                &[t(id), i(v)],
            )?
            .is_empty(),
            None => false,
        } || !cards(st, "c.book = ? AND c.uid = ?", &[t(id), t(&h.uid)])?.is_empty();
        if there {
            continue;
        }
        run(
            st,
            "UPDATE contact_cards SET book = ?, dirty = 1 WHERE id = ?",
            &[t(id), i(h.id)],
        )?;
        n += 1;
    }
    Ok(n)
}

/// One account's books brought up to date. `now`: also those nothing changed in.
fn account(st: &Store, home: &Path, id: &str, all_: bool) -> Result<Did> {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut did = Did::default();
    let Some(a) = accounts::get(home, id).filter(|a| a.uses(Service::Contacts)) else {
        return Ok(did);
    };
    let there = accounts::client(home, &a, Service::Contacts)
        .and_then(|c| c.collections(Service::Contacts, a.home(Service::Contacts)));
    let there = match there {
        // (nothing at all where there were address books is a server in trouble, not a person who deleted them)
        Ok(v) if v.is_empty() => Err(Error::Other(
            "The server gives no address books now. Fusion looks again later.".into(),
        )),
        other => other,
    };
    let there = match there {
        Ok(v) => v,
        Err(e) => {
            run(
                st,
                "UPDATE contact_books SET checked = ?, error = ? WHERE account = ? AND used = 1",
                &[Py::Float(now()), t(&e.to_string()), t(id)],
            )?;
            accounts::note(home, id, &told(&e));
            return Ok(did);
        }
    };
    accounts::note(home, id, "");
    known(st, id, &there)?;
    for b in books(st)? {
        if b.account.as_deref() != Some(id) || !b.used {
            continue;
        }
        let Some(url) = b.url.clone() else { continue };
        let ctag = there
            .iter()
            .find(|c| c.url == url)
            .and_then(|c| c.ctag.clone());
        if !all_ && b.waiting == 0 && b.error.is_none() && ctag.is_some() && ctag == b.ctag {
            run(
                st,
                "UPDATE contact_books SET checked = ? WHERE id = ?",
                &[Py::Float(now()), t(&b.id)],
            )?;
            continue;
        }
        let client = match accounts::client(home, &a, Service::Contacts) {
            Ok(c) => c,
            Err(e) => {
                accounts::note(home, id, &told(&e));
                break;
            }
        };
        let remote = There {
            client,
            url,
            moves: a.kind == "google",
        };
        match sync::book(st, &b.id, &remote) {
            Ok(d) => {
                // (what was sent changed it again: it's looked at once more the next time, which costs nothing)
                run(
                    st,
                    "UPDATE contact_books SET ctag = ? WHERE id = ?",
                    &[opt_t(ctag.as_deref()), t(&b.id)],
                )?;
                did.sent += d.sent;
                did.came += d.came;
                did.went += d.went;
                did.refused += d.refused;
            }
            Err(e) => fusion_reads::logs::info(&format!("contacts: “{}”: {}", b.name, e.says())),
        }
    }
    Ok(did)
}

/// What an account's own note says: only what the person can do something about.
fn told(e: &Error) -> String {
    match e {
        Error::Offline(_) => String::new(),
        e => e.to_string(),
    }
}

/// Every account's address books, now.
pub fn all_now(st: &Store, home: &Path) -> Result<Did> {
    let mut did = Did::default();
    settle::every(st)?;
    for a in accounts::list(home) {
        let d = account(st, home, &a.id, true)?;
        did.sent += d.sent;
        did.came += d.came;
        did.went += d.went;
        did.refused += d.refused;
    }
    Ok(did)
}

/// The accounts with a book that something waits in, or that wasn't looked at for a while.
fn due(st: &Store) -> Result<Vec<String>> {
    if !crate::schema::here(st)? {
        return Ok(Vec::new());
    }
    Ok(all(
        st,
        "SELECT DISTINCT b.account AS account FROM contact_books b WHERE b.account IS NOT NULL AND b.used = 1 AND \
         (b.checked IS NULL OR b.checked < ? OR (b.error IS NULL AND EXISTS \
         (SELECT 1 FROM contact_cards c WHERE c.book = b.id AND c.dirty = 1 AND c.error IS NULL)))",
        &[Py::Float(now() - EVERY)],
    )?
    .iter()
    .filter_map(|r| r.get("account").and_then(|v| v.as_str()).map(str::to_string))
    .collect())
}

/// Address books kept in step while Fusion runs, and people's names and birthdays with their cards.
pub fn start(api: Arc<Api>) {
    let started = std::thread::Builder::new()
        .name("contacts".into())
        .spawn(move || {
            let mut n = 0_u32;
            loop {
                std::thread::sleep(Duration::from_secs(10));
                if let Err(e) = once(&api, n) {
                    fusion_reads::logs::info(&format!("contacts: not looked at: {}", e.message));
                }
                n = n.wrapping_add(1);
            }
        });
    if let Err(e) = started {
        fusion_reads::logs::warning(&format!("contacts aren't kept in step: {e}"));
    }
}

fn once(api: &Arc<Api>, n: u32) -> Result<()> {
    let st = api.store()?;
    if !crate::schema::here(&st)? {
        return Ok(());
    }
    let mut any = settle::every(&st)? > 0;
    // (an hour)
    if n.is_multiple_of(360) {
        store::purge(&st)?;
    }
    let home = fusion_reads::api::home(api);
    for a in due(&st)? {
        any |= account(&st, &home, &a, false)?.any();
    }
    if any {
        crate::api::told(api);
    }
    Ok(())
}

/// How many contacts are only in Fusion.
pub fn only_here(st: &Store) -> Result<i64> {
    if !crate::schema::here(st)? {
        return Ok(0);
    }
    Ok(all(
        st,
        "SELECT COUNT(*) AS n FROM contact_cards WHERE book = 'own' AND gone IS NULL AND grp = 0",
        &[],
    )?
    .first()
    .and_then(|r| num(r, "n"))
    .unwrap_or(0))
}
