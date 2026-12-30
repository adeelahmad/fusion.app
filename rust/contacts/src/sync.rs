//! An address book on a server and the one here, kept the same. What's changed here goes first, each card only over the
//! version it was made from; when someone else changed it too, both changes are put together (`vcard::merge`) and sent
//! again. Then what changed there comes in. Nothing is lost when the server can't be reached: it waits.

use std::collections::HashSet;

use fusion_catalogue::Store;
use fusion_config::PyError;
use fusion_papers::store::{i, now, opt_t, t};
use pycompat::Py;

use crate::store::{Held, New, add, books, cards, drop_cards, run, write};
use crate::vcard::{self, Card};
use crate::{settle, who};

/// Why a server didn't do what it was asked.
#[derive(Debug, Clone, PartialEq)]
pub enum Trouble {
    /// The user name or password isn't taken.
    SignIn(String),
    /// It understood, and said no.
    Refused(String),
    Missing,
    /// Someone changed it since.
    Changed,
    Offline(String),
    Other(String),
}

impl Trouble {
    pub fn says(&self) -> String {
        match self {
            Trouble::SignIn(m) | Trouble::Refused(m) | Trouble::Offline(m) | Trouble::Other(m) => {
                m.clone()
            }
            Trouble::Missing => "the address book isn’t there any more".into(),
            Trouble::Changed => "it was changed somewhere else at the same time".into(),
        }
    }
}

impl From<PyError> for Trouble {
    fn from(e: PyError) -> Trouble {
        Trouble::Other(e.message)
    }
}

/// What's different on the server since a token.
#[derive(Debug, Clone, Default)]
pub struct Changes {
    /// Each card's address and version.
    pub changed: Vec<(String, String)>,
    pub gone: Vec<String>,
    pub token: Option<String>,
    /// `changed` is everything there is.
    pub whole: bool,
}

/// A card on the server: its address, version and text.
pub type Sent = (String, String, String);

/// One address book on a server.
pub trait Remote {
    fn changes(&self, token: Option<&str>) -> Result<Changes, Trouble>;
    fn get(&self, hrefs: &[String]) -> Result<Vec<Sent>, Trouble>;
    /// A new card's address.
    fn place(&self, uid: &str) -> Result<String, Trouble>;
    /// Written: only where there's nothing (`over` None), or only over that version. The new version, when it's said.
    fn put(&self, href: &str, text: &str, over: Option<&str>) -> Result<Option<String>, Trouble>;
    fn delete(&self, href: &str, version: Option<&str>) -> Result<(), Trouble>;
}

/// What a sync did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Did {
    pub sent: usize,
    pub came: usize,
    pub went: usize,
    pub refused: usize,
}

impl Did {
    pub fn any(&self) -> bool {
        *self != Did::default()
    }
}

/// How many cards to ask for at once.
const AT_ONCE: usize = 50;

/// One address book brought up to date, both ways; how it went is kept with it.
pub fn book(st: &Store, id: &str, remote: &dyn Remote) -> Result<Did, Trouble> {
    let token = books(st)?
        .into_iter()
        .find(|b| b.id == id)
        .ok_or(Trouble::Missing)?;
    let mut did = Did::default();
    let r = (|| {
        if token.writable {
            push(st, id, remote, &mut did)?;
        }
        pull(st, id, remote, token.token.as_deref(), &mut did)
    })();
    match &r {
        Ok(new) => run(
            st,
            "UPDATE contact_books SET token = ?, checked = ?, error = NULL WHERE id = ?",
            &[opt_t(new.as_deref()), Py::Float(now()), t(id)],
        )?,
        Err(e) => run(
            st,
            "UPDATE contact_books SET checked = ?, error = ? WHERE id = ?",
            &[Py::Float(now()), t(&e.says()), t(id)],
        )?,
    }
    r.map(|_| did)
}

fn push(st: &Store, book: &str, remote: &dyn Remote, did: &mut Did) -> Result<(), Trouble> {
    for h in cards(st, "c.book = ? AND c.dirty = 1", &[t(book)])? {
        let r = if h.gone.is_some() {
            take(st, remote, &h, did)
        } else {
            send(st, remote, &h, did)
        };
        match r {
            // (one card the server won't have doesn't keep the others)
            Err(Trouble::Refused(why)) => {
                did.refused += 1;
                run(
                    st,
                    "UPDATE contact_cards SET error = ? WHERE id = ?",
                    &[t(&why), i(h.id)],
                )?;
            }
            Err(Trouble::Changed) => {
                // (someone is changing it this minute: the next time)
            }
            other => other?,
        }
    }
    Ok(())
}

/// A deleted card deleted there.
fn take(st: &Store, remote: &dyn Remote, h: &Held, did: &mut Did) -> Result<(), Trouble> {
    if let Some(href) = &h.href {
        match remote.delete(href, h.etag.as_deref()) {
            Ok(()) => did.sent += 1,
            Err(Trouble::Missing) => {}
            Err(Trouble::Changed) => {
                // it was changed there after it was deleted here: what someone wrote isn't thrown away
                let Some((href, etag, text)) = remote.get(std::slice::from_ref(href))?.pop() else {
                    return Err(Trouble::Changed);
                };
                crate::store::restore(st, &[h.id])?;
                if let Some(c) = Card::parse(&text) {
                    came(st, h.id, &c, &href, &etag)?;
                }
                did.came += 1;
                return Ok(());
            }
            Err(e) => return Err(e),
        }
    }
    run(
        st,
        "UPDATE contact_cards SET dirty = 0, href = NULL, etag = NULL, base = NULL WHERE id = ? AND gone IS NOT NULL",
        &[i(h.id)],
    )?;
    Ok(())
}

fn send(st: &Store, remote: &dyn Remote, h: &Held, did: &mut Did) -> Result<(), Trouble> {
    let mut card = h.card.clone();
    let mut href = h.href.clone();
    let mut etag = h.etag.clone();
    for _ in 0..4 {
        let to = match &href {
            Some(h) => h.clone(),
            None => remote.place(&h.uid)?,
        };
        let over = href.as_ref().and(etag.as_deref());
        match remote.put(&to, &card.text(), over) {
            Ok(new) => {
                let new = match new {
                    Some(e) => Some(e),
                    // (no version said: it was changed as it was written, so it's read again)
                    None => match remote.get(std::slice::from_ref(&to))?.pop() {
                        Some((_, e, text)) => {
                            if let Some(c) = Card::parse(&text) {
                                card = c;
                            }
                            Some(e)
                        }
                        None => None,
                    },
                };
                kept(st, h, &card, &to, new.as_deref())?;
                did.sent += 1;
                return Ok(());
            }
            Err(Trouble::Changed) => {
                let Some((at, e, text)) = remote.get(std::slice::from_ref(&to))?.pop() else {
                    (href, etag) = (None, None);
                    continue;
                };
                let theirs = Card::parse(&text).ok_or_else(|| {
                    Trouble::Refused("the server’s copy of this contact can’t be read".into())
                })?;
                let base = h.base.as_deref().and_then(Card::parse).unwrap_or_default();
                card = vcard::merge(&base, &h.card, &theirs);
                (href, etag) = (Some(at), Some(e));
            }
            // deleted there and changed here: it's put back
            Err(Trouble::Missing) if href.is_some() => (href, etag) = (None, None),
            Err(e) => return Err(e),
        }
    }
    Err(Trouble::Changed)
}

/// After the server took a card: it's the same now, unless it was changed here while it was sent.
fn kept(st: &Store, h: &Held, card: &Card, href: &str, etag: Option<&str>) -> Result<(), Trouble> {
    let now = cards(st, "c.id = ?", &[i(h.id)])?.pop();
    let still = now
        .as_ref()
        .is_some_and(|n| n.card == h.card && n.gone.is_none());
    if still && *card != h.card {
        write(st, h.id, card, false)?;
    }
    run(
        st,
        "UPDATE contact_cards SET href = ?, etag = ?, base = ?, error = NULL, dirty = ? WHERE id = ?",
        &[
            t(href),
            opt_t(etag),
            t(&card.text()),
            i(i64::from(!still)),
            i(h.id),
        ],
    )?;
    if still {
        settle::card(st, h.id)?;
    }
    Ok(())
}

/// A card as the server has it now, over what's here.
fn came(st: &Store, id: i64, card: &Card, href: &str, etag: &str) -> Result<(), Trouble> {
    write(st, id, card, false)?;
    run(
        st,
        "UPDATE contact_cards SET href = ?, etag = ?, base = ?, dirty = 0, error = NULL WHERE id = ?",
        &[t(href), t(etag), t(&card.text()), i(id)],
    )?;
    who::addresses(st, id)?;
    settle::card(st, id)?;
    Ok(())
}

fn pull(
    st: &Store,
    book: &str,
    remote: &dyn Remote,
    token: Option<&str>,
    did: &mut Did,
) -> Result<Option<String>, Trouble> {
    let c = remote.changes(token)?;
    let here = cards(st, "c.book = ? AND c.href IS NOT NULL", &[t(book)])?;
    let known: HashSet<(&str, &str)> = here
        .iter()
        .filter_map(|h| Some((h.href.as_deref()?, h.etag.as_deref()?)))
        .collect();
    let want: Vec<String> = c
        .changed
        .iter()
        .filter(|(h, e)| !known.contains(&(h.as_str(), e.as_str())))
        .map(|(h, _)| h.clone())
        .collect();
    let mut gone: HashSet<&str> = c.gone.iter().map(String::as_str).collect();
    if c.whole {
        let there: HashSet<&str> = c.changed.iter().map(|(h, _)| h.as_str()).collect();
        gone.extend(
            here.iter()
                .filter_map(|h| h.href.as_deref())
                .filter(|h| !there.contains(h)),
        );
    }
    let mut unread = 0;
    for some in want.chunks(AT_ONCE) {
        for (href, etag, text) in remote.get(some)? {
            let Some(card) = Card::parse(&text) else {
                unread += 1;
                continue;
            };
            let uid = match card.say("UID") {
                u if u.is_empty() => format!("at-{}", vcard::short(&href)),
                u => u,
            };
            let there = match cards(st, "c.book = ? AND c.href = ?", &[t(book), t(&href)])?.pop() {
                Some(h) => Some(h),
                None => match cards(st, "c.book = ? AND c.uid = ?", &[t(book), t(&uid)])?.pop() {
                    Some(h) => Some(h),
                    // (one sent from here that the server keeps under a name and a uid of its own, as Google does)
                    None => cards(
                        st,
                        "c.book = ? AND c.href IS NOT NULL AND c.etag IS NULL AND c.gone IS NULL AND c.name = ?",
                        &[t(book), t(&crate::details::Details::of(&card).name)],
                    )?
                    .pop(),
                },
            };
            match there {
                // (deleted here and not told yet: the next push says so, or finds it changed)
                Some(h) if h.gone.is_some() && h.dirty => {}
                Some(h) if h.dirty => {
                    // changed here while this went on: both changes, and it's sent next time
                    let base = h.base.as_deref().and_then(Card::parse).unwrap_or_default();
                    write(st, h.id, &vcard::merge(&base, &h.card, &card), true)?;
                    run(
                        st,
                        "UPDATE contact_cards SET href = ?, etag = ?, base = ? WHERE id = ?",
                        &[t(&href), t(&etag), t(&card.text()), i(h.id)],
                    )?;
                    did.came += 1;
                }
                Some(h) => {
                    if h.gone.is_some() {
                        crate::store::restore(st, &[h.id])?;
                    }
                    came(st, h.id, &card, &href, &etag)?;
                    did.came += 1;
                }
                None => {
                    let (voice, made) = who::person_for(st, &card, book)?;
                    let mut kept = card.clone();
                    if card.find("UID").is_none() {
                        kept.set("UID", Some(vcard::Line::new("UID", &[], &uid)));
                    }
                    let id = add(
                        st,
                        &mut kept,
                        &New {
                            book: book.into(),
                            voice,
                            made,
                            base: Some(card.text()),
                            href: Some(href),
                            etag: Some(etag),
                            ..New::default()
                        },
                    )?;
                    who::addresses(st, id)?;
                    settle::card(st, id)?;
                    did.came += 1;
                }
            }
        }
    }
    for href in gone {
        let Some(h) = cards(
            st,
            "c.book = ? AND c.href = ? AND c.gone IS NULL",
            &[t(book), t(href)],
        )?
        .pop() else {
            continue;
        };
        if h.dirty {
            // changed here: it goes back as a new one
            run(
                st,
                "UPDATE contact_cards SET href = NULL, etag = NULL, base = NULL WHERE id = ?",
                &[i(h.id)],
            )?;
            continue;
        }
        drop_cards(st, &[h.id], "server", false)?;
        run(
            st,
            "UPDATE contact_cards SET href = NULL, etag = NULL, base = NULL WHERE id = ?",
            &[i(h.id)],
        )?;
        did.went += 1;
    }
    if unread > 0 {
        fusion_reads::logs::warning(&format!(
            "contacts: {unread} cards on the server couldn't be read; they stay there as they are"
        ));
    }
    Ok(c.token)
}
