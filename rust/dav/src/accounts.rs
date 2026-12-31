//! Who is signed in where, for calendars and contacts alike: `<home>/dav-accounts.json`. No password is in it: those are
//! where email's are ([`fusion_signin::secret`]), under `dav-<id>`, or an email account's own when it's the same one.

use std::path::Path;
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::client::{Auth, Client, Error, Found, Result, Service};

pub const FILE: &str = "dav-accounts.json";
/// The first word of a sign-in's state, for the page the browser comes back to.
pub const SIGNIN: &str = "dav";

/// Where people's calendars and contacts are; `other` is by its address.
pub const KINDS: [(&str, &str); 4] = [
    ("icloud", "iCloud"),
    ("google", "Google"),
    ("fastmail", "Fastmail"),
    ("other", "Another server"),
];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Account {
    pub id: String,
    /// One of [`KINDS`].
    pub kind: String,
    /// Who is signed in: an email address, or a user name.
    pub user: String,
    /// The server's address, for `other`.
    pub url: String,
    /// Where its calendars and its address books are; empty: not used for that.
    pub calendars: String,
    pub contacts: String,
    /// The owner's own addresses there.
    pub me: Vec<String>,
    /// The email account whose app password this one uses.
    pub mail: String,
    /// What's wrong with it now, in words.
    pub error: String,
    pub added: i64,
    /// Whether the server writes to an event's guests by itself, for `other`; None: it wasn't asked yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tells: Option<bool>,
}

/// A new account, or one signed in to again.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Ask {
    pub kind: String,
    pub user: String,
    pub url: String,
    pub password: String,
    /// An email account's id, to use its password.
    pub mail: String,
}

static WRITES: Mutex<()> = Mutex::new(());

pub fn list(home: &Path) -> Vec<Account> {
    std::fs::read(home.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn get(home: &Path, id: &str) -> Option<Account> {
    list(home).into_iter().find(|a| a.id == id)
}

fn change(home: &Path, f: impl FnOnce(&mut Vec<Account>)) -> std::result::Result<(), String> {
    let _one = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = list(home);
    let was = all.clone();
    f(&mut all);
    if all == was {
        return Ok(());
    }
    let text = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?;
    // (whole or not at all: a full disk doesn't lose the list)
    let part = home.join(format!("{FILE}.part"));
    std::fs::write(&part, text)
        .and_then(|()| std::fs::rename(&part, home.join(FILE)))
        .map_err(|e| format!("The accounts can't be saved: {e}"))
}

impl Account {
    /// The name its secret is kept under.
    pub fn secret(&self) -> String {
        if self.mail.is_empty() {
            format!("dav-{}", self.id)
        } else {
            self.mail.clone()
        }
    }

    /// Whether its service writes to the guests of an event by itself, as soon as it has it.
    pub fn tells_guests(&self) -> bool {
        self.kind != "other" || self.tells == Some(true)
    }

    pub fn uses(&self, s: Service) -> bool {
        !self.home(s).is_empty()
    }

    /// Where its calendars or its address books are.
    pub fn home(&self, s: Service) -> &str {
        match s {
            Service::Calendars => &self.calendars,
            Service::Contacts => &self.contacts,
        }
    }

    /// What pages show of it.
    pub fn json(&self) -> Value {
        let name = KINDS.iter().find(|k| k.0 == self.kind).map_or("", |k| k.1);
        let host = Client::new(&self.url, Auth::None).map(|c| c.host().to_string());
        json!({"id": self.id, "kind": self.kind, "user": self.user, "error": self.error,
               "name": if self.kind == "other" { host.unwrap_or_default() } else { name.to_string() },
               "calendars": self.uses(Service::Calendars), "contacts": self.uses(Service::Contacts)})
    }
}

/// The address to start from.
fn address(kind: &str, user: &str, url: &str, s: Service) -> String {
    match (kind, s) {
        ("icloud", Service::Calendars) => "https://caldav.icloud.com".into(),
        ("icloud", Service::Contacts) => "https://contacts.icloud.com".into(),
        ("fastmail", Service::Calendars) => "https://caldav.fastmail.com".into(),
        ("fastmail", Service::Contacts) => "https://carddav.fastmail.com".into(),
        ("google", Service::Calendars) => format!(
            "https://apidata.googleusercontent.com/caldav/v2/{}/user",
            user.replace('/', "%2F")
        ),
        ("google", Service::Contacts) => "https://www.googleapis.com".into(),
        // (only an email address given: its own server knows where they are)
        _ if url.trim().is_empty() => user
            .rsplit_once('@')
            .map(|(_, d)| d.to_string())
            .unwrap_or_default(),
        _ => url.trim().to_string(),
    }
}

fn auth(home: &Path, user: &str, secret: &str) -> Result<Auth> {
    if let Some((_, id)) = fusion_signin::of_handle(secret) {
        return fusion_signin::token(home, &id)
            .map(Auth::Bearer)
            .map_err(|e| {
                if e.contains("can't be reached") {
                    Error::Offline(e)
                } else {
                    Error::SignIn(e)
                }
            });
    }
    Ok(Auth::Basic {
        user: user.to_string(),
        password: secret.to_string(),
    })
}

/// A client for an account's calendars or contacts, signed in.
pub fn client(home: &Path, a: &Account, s: Service) -> Result<Client> {
    let secret = fusion_signin::secret(home, &a.secret())
        .ok_or_else(|| Error::SignIn("Its password isn't here any more. Sign in again.".into()))?;
    let auth = auth(home, &a.user, &secret)?;
    let there = a.home(s);
    if there.is_empty() {
        Client::new(&address(&a.kind, &a.user, &a.url, s), auth)
    } else {
        Client::new(there, auth)
    }
}

/// Signs in, looks for what's there, and keeps the account. One signed in for the other service already is the same
/// account, with this one added.
pub fn connect(home: &Path, ask: &Ask, s: Service) -> Result<(Account, Found)> {
    let user = ask.user.trim();
    let said = |m: &str| Err(Error::Other(m.into()));
    if !KINDS.iter().any(|k| k.0 == ask.kind) {
        return said("kind: icloud, google, fastmail or other");
    }
    if user.is_empty() {
        return said("Give the name you sign in with: often your email address.");
    }
    if ask.kind == "google" && ask.mail.is_empty() {
        return said("Google asks you to sign in on its own page.");
    }
    let password = ask.password.trim();
    let known = list(home).into_iter().find(|a| {
        a.kind == ask.kind
            && a.user.eq_ignore_ascii_case(user)
            && (a.url.trim() == ask.url.trim() || ask.url.trim().is_empty())
    });
    let secret = if !password.is_empty() {
        password.to_string()
    } else {
        let from = match &known {
            _ if !ask.mail.is_empty() => ask.mail.clone(),
            Some(a) => a.secret(),
            None => String::new(),
        };
        match fusion_signin::secret(home, &from) {
            Some(s) => s,
            None => return said("Give the password."),
        }
    };
    let start = address(&ask.kind, user, &ask.url, s);
    if start.is_empty() {
        return said("Give the server's address.");
    }
    let look = |at: &str| Client::new(at, auth(home, user, &secret)?)?.find(s);
    // (a server at home often has no https, and nobody types the http://)
    let plain = format!("http://{start}");
    let bare = !start.contains("://") && url::Url::parse(&plain).is_ok_and(|u| crate::near(&u));
    let (found, url) = match look(&start) {
        Err(Error::Offline(_)) if bare => (look(&plain)?, plain.as_str()),
        got => (got?, ask.url.trim()),
    };
    let a = keep(
        home,
        known,
        Account {
            kind: ask.kind.clone(),
            user: user.into(),
            url: url.into(),
            mail: if password.is_empty() {
                ask.mail.clone()
            } else {
                String::new()
            },
            ..Account::default()
        },
        s,
        &found,
        (!password.is_empty()).then_some(password),
    )?;
    Ok((a, found))
}

fn keep(
    home: &Path,
    known: Option<Account>,
    new: Account,
    s: Service,
    found: &Found,
    secret: Option<&str>,
) -> Result<Account> {
    let mut a = match known {
        Some(k) => Account {
            mail: if secret.is_some() || !new.mail.is_empty() {
                new.mail
            } else {
                k.mail.clone()
            },
            ..k
        },
        None => {
            let key = format!("{}\n{}\n{}", new.kind, new.user.to_lowercase(), new.url);
            let id = Sha256::digest(key.as_bytes())[..5]
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
            Account {
                id,
                added: now,
                ..new
            }
        }
    };
    match s {
        Service::Calendars => a.calendars.clone_from(&found.home),
        Service::Contacts => a.contacts.clone_from(&found.home),
    }
    a.me.extend(found.me.iter().cloned());
    if a.user.contains('@') {
        a.me.push(a.user.to_lowercase());
    }
    a.me.sort();
    a.me.dedup();
    a.error = String::new();
    let cant = |e: std::io::Error| Error::Other(format!("The password can't be kept: {e}"));
    if let Some(p) = secret {
        fusion_signin::set_secret(home, &a.secret(), Some(p)).map_err(cant)?;
        fusion_signin::forget(home, &a.secret());
    }
    change(home, |all| match all.iter_mut().find(|x| x.id == a.id) {
        Some(x) => *x = a.clone(),
        None => all.push(a.clone()),
    })
    .map_err(Error::Other)?;
    Ok(a)
}

/// Google's page to sign in on. `port`: where Fusion's pages are on this computer; `back`: the page to come back to.
pub fn google(
    home: &Path,
    app: (&str, &str),
    user: &str,
    port: u16,
    services: &[Service],
    back: &str,
) -> std::result::Result<String, String> {
    // (what it's signed in for already is asked for again: the new sign-in takes the place of the old one)
    let known = list(home)
        .into_iter()
        .find(|a| a.kind == "google" && a.user.eq_ignore_ascii_case(user.trim()));
    let has = |s: Service| services.contains(&s) || known.as_ref().is_some_and(|a| a.uses(s));
    let mut scope = Vec::new();
    if has(Service::Calendars) {
        scope.push(fusion_signin::GOOGLE_CALENDARS);
    }
    if has(Service::Contacts) {
        scope.push(fusion_signin::GOOGLE_CONTACTS);
    }
    let mut app = (app.0.trim().to_string(), app.1.trim().to_string());
    if app.0.is_empty()
        && let Some(a) = known.and_then(|a| fusion_signin::app_of(home, &a.secret()))
    {
        app = a;
    }
    let note = json!({"services": services, "back": back});
    fusion_signin::scoped(
        "google",
        (&app.0, &app.1),
        user,
        port,
        &scope.join(" "),
        SIGNIN,
        note,
    )
}

/// A sign-in that Google's page came back from.
pub struct Signed {
    pub account: Account,
    /// What was found for each service that was asked for.
    pub found: Vec<(Service, Found)>,
    /// The page to go back to.
    pub back: String,
}

/// The browser is back from Google.
pub fn signed(home: &Path, state: &str, code: &str) -> Result<Signed> {
    let done = fusion_signin::finish(state, code).map_err(Error::Other)?;
    let services: Vec<Service> =
        serde_json::from_value(done.note["services"].clone()).unwrap_or_default();
    let mut out = Vec::new();
    let mut last = None;
    for s in services {
        let known = list(home)
            .into_iter()
            .find(|a| a.kind == "google" && a.user.eq_ignore_ascii_case(&done.user));
        let auth = Auth::Bearer(done.access().to_string());
        let found = Client::new(&address("google", &done.user, "", s), auth)?
            .find(s)
            .map_err(|e| match e {
                Error::Refused(_) => Error::Refused(
                    "Google signed you in, but doesn't allow this yet: turn on the CalDAV API (for contacts, the CardDAV API) for your app in Google Cloud, wait a minute and sign in again."
                        .into(),
                ),
                e => e,
            })?;
        let new = Account {
            kind: "google".into(),
            user: done.user.clone(),
            ..Account::default()
        };
        let a = keep(home, known, new, s, &found, Some(&done.secret))?;
        done.use_for(home, &a.secret());
        last = Some(a);
        out.push((s, found));
    }
    let back = done.note["back"].as_str().unwrap_or("/").to_string();
    let account = last.ok_or_else(|| Error::Other("Nothing was asked of Google.".into()))?;
    Ok(Signed {
        account,
        found: out,
        back,
    })
}

/// What's wrong with an account now ('' when nothing is).
pub fn note(home: &Path, id: &str, error: &str) {
    // (a note that can't be written is said at the next try)
    let _ = change(home, |all| {
        for a in all.iter_mut().filter(|a| a.id == id) {
            a.error = error.into();
        }
    });
}

/// Whether an account's server writes to guests by itself.
pub fn tells(home: &Path, id: &str, yes: bool) {
    // (one that can't be written is asked again at the next look)
    let _ = change(home, |all| {
        for a in all.iter_mut().filter(|a| a.id == id) {
            a.tells = Some(yes);
        }
    });
}

/// Stops using an account for one of the two; when it's used for neither, it's gone, with its password.
pub fn forget(home: &Path, id: &str, s: Service) -> std::result::Result<(), String> {
    let Some(mut a) = get(home, id) else {
        return Ok(());
    };
    match s {
        Service::Calendars => a.calendars = String::new(),
        Service::Contacts => a.contacts = String::new(),
    }
    let left = a.uses(Service::Calendars) || a.uses(Service::Contacts);
    if !left {
        fusion_signin::forget(home, &a.secret());
        if a.mail.is_empty() {
            fusion_signin::set_secret(home, &a.secret(), None)
                .map_err(|e| format!("The password can't be forgotten: {e}"))?;
        }
    }
    change(home, |all| {
        all.retain(|x| x.id != a.id || left);
        for x in all.iter_mut().filter(|x| x.id == a.id) {
            *x = a.clone();
        }
    })
}
