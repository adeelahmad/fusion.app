//! fusion-logins: signing in with a login from the person's own password manager (ADR-217). Fusion isn't a vault and
//! has no format or cipher of its own. It asks the manager the person already has, when a login is needed:
//!
//! - a KeePass file ([`kdbx`]), as KeePass, KeePassXC, Strongbox and KeePassDX write it;
//! - Bitwarden, through its own `bw` program ([`bitwarden`]);
//! - 1Password, through its own `op` program ([`onepassword`]).
//!
//! What holds everywhere in here:
//!
//! - **Nothing secret is written down.** A routine has a pointer, `login:<manager>/<id>#password`. No password, master
//!   password or one-time code goes into a database, a file, a log, a message or an error.
//! - **Nothing secret is given back.** Lists have names, user names and sites. The one way out is [`Logins::fill`],
//!   which hands the text to a closure that types it, and wipes it.
//! - **Only where it belongs.** A login goes to its own site, over https ([`place`]), or to an app the person tied it
//!   to. Where that is gets asked again right before typing.
//! - **Only when the person said so**: this time, or this routine from now on.
//! - **It locks**: after a while unused, on Lock, when Fusion pauses, and when the computer slept.
//!
//! What a manager's program says when it fails isn't passed on: it may quote what it was given.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::todo,
        clippy::unimplemented
    )
)]

pub mod bitwarden;
pub mod kdbx;
mod logins;
pub mod onepassword;
pub mod place;
pub mod program;
mod store;
#[cfg(test)]
mod tests;

use fusion_secret::Zeroizing;
use serde::Serialize;

pub use logins::{Answer, Ask, Asker, Logins, MOST_MINUTES, Needs, Refused};
pub use place::{Place, Site};
pub use store::{Allowed, Manager, Used};

/// Something nobody may see: in memory that's kept out of swap and crash files (`rust/secret`), wiped when it's dropped,
/// and with no way to print, copy or save it.
pub struct Secret(fusion_secret::Secret);

impl Secret {
    pub fn new(text: String) -> Secret {
        Secret::from(Zeroizing::new(text))
    }

    pub fn is_empty(&self) -> bool {
        self.0.bytes().is_empty()
    }

    pub(crate) fn text(&self) -> &str {
        // (it's only ever made from text, so it always is)
        std::str::from_utf8(self.0.bytes()).unwrap_or_default()
    }
}

impl From<Zeroizing<String>> for Secret {
    fn from(text: Zeroizing<String>) -> Secret {
        Secret(text.into())
    }
}

/// Which part of a login.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum What {
    Username,
    Password,
    /// The one-time code, as it is now.
    Code,
}

impl What {
    pub fn word(self) -> &'static str {
        match self {
            What::Username => "username",
            What::Password => "password",
            What::Code => "code",
        }
    }

    fn said(self) -> &'static str {
        match self {
            What::Username => "user name",
            What::Password => "password",
            What::Code => "one-time code",
        }
    }
}

/// `login:<manager>/<id>#<what>`: where a login is, and nothing of what's in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pointer {
    pub manager: String,
    pub login: String,
    pub what: What,
}

impl Pointer {
    pub fn read(text: &str) -> Option<Pointer> {
        let (at, what) = text.strip_prefix("login:")?.split_once('#')?;
        let (manager, login) = at.split_once('/')?;
        let plain = |s: &str| {
            (1..=80).contains(&s.len())
                && !s.starts_with('-')
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        };
        let what = match what {
            "username" => What::Username,
            "password" => What::Password,
            "code" => What::Code,
            _ => return None,
        };
        (plain(manager) && plain(login)).then(|| Pointer {
            manager: manager.into(),
            login: login.into(),
            what,
        })
    }
}

impl std::fmt::Display for Pointer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "login:{}/{}#{}",
            self.manager,
            self.login,
            self.what.word()
        )
    }
}

/// A login as it's shown: never its password.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Login {
    pub id: String,
    pub name: String,
    pub user: String,
    pub sites: Vec<Site>,
    pub has_password: bool,
    /// Whether it has one-time codes; None: the manager doesn't say in its list.
    pub has_code: Option<bool>,
    /// The person told their manager to ask for the master password at each use of this one, so Fusion leaves it alone.
    pub asks_each_time: bool,
}

/// An unlocked manager. Dropping it locks it.
pub trait Open: Send + Sync {
    fn logins(&self) -> Result<Vec<Login>, String>;
    fn read(&self, login: &str, what: What) -> Result<Secret, String>;
}

/// Why a manager didn't open.
#[derive(Debug, PartialEq, Eq)]
pub enum Closed {
    /// The master password isn't the right one.
    Wrong,
    Why(String),
}

impl From<String> for Closed {
    fn from(why: String) -> Closed {
        Closed::Why(why)
    }
}
