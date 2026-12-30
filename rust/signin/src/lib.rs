//! Accounts elsewhere (email, calendars, contacts): their passwords and tokens ([`secret`]), and signing in with Google
//! or Microsoft instead of an app password. Both ask for an app that's
//! registered with them, and Fusion ships none of its own: the person registers one (free, a few minutes, once) and
//! gives its client id here; docs/user/capture.md has the steps.
//!
//! The browser goes to the provider and comes back to Fusion's own page on this computer with a code, which only
//! this process can use (PKCE, and a state it made). What's kept, in the same store as the passwords, is the refresh
//! token; access tokens last an hour and stay in memory. They go into IMAP and SMTP as `XOAUTH2`, and into CalDAV and
//! CardDAV as `Bearer`.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

/// The accounts' secrets (a secrets file: the OS store or the disk, ADR-042). Email's were the first, so it has their name.
pub const SECRETS: &str = "mail-secrets.json";

fn secrets(home: &Path) -> Map<String, Value> {
    fusion_config::vault::read(home, SECRETS)
        .ok()
        .flatten()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// The account's password or token, when one is kept. A sign-in with Google or Microsoft is named, not given
/// ([`handle`]).
pub fn secret(home: &Path, id: &str) -> Option<String> {
    let s = raw_secret(home, id)?;
    Some(if is_signin(&s) { handle(home, id) } else { s })
}

/// What's kept for the account, as it is.
fn raw_secret(home: &Path, id: &str) -> Option<String> {
    secrets(home)
        .get(id)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub fn has_secret(home: &Path, id: &str) -> bool {
    raw_secret(home, id).is_some()
}

/// Two accounts added at once don't lose each other's.
static WRITES: Mutex<()> = Mutex::new(());

/// Keep the account's secret (None: forget it).
pub fn set_secret(home: &Path, id: &str, secret: Option<&str>) -> std::io::Result<()> {
    let _one = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = secrets(home);
    match secret.filter(|s| !s.is_empty()) {
        Some(s) => {
            all.insert(id.to_string(), Value::String(s.to_string()));
        }
        None => {
            all.remove(id);
        }
    }
    let bytes = serde_json::to_vec_pretty(&Value::Object(all)).map_err(std::io::Error::other)?;
    fusion_config::vault::write_or_disk(home, SECRETS, &bytes)
}

/// Google's own words for what's asked: calendars and contacts, beside email (the provider's own `scope`).
pub const GOOGLE_CALENDARS: &str = "https://www.googleapis.com/auth/calendar";
pub const GOOGLE_CONTACTS: &str = "https://www.googleapis.com/auth/carddav";

/// Where the browser comes back to, on this computer: Fusion's own Email accounts page, which hands a sign-in for
/// something else ([`scoped`]) on. One address for all, so an app registered for email works for the rest.
pub const BACK: &str = "/capture/email";
/// How long a sign-in that was started waits for the browser.
const WAITS: Duration = Duration::from_secs(20 * 60);
/// An access token this close to its end is replaced.
const EARLY: Duration = Duration::from_secs(120);

/// A provider to sign in with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Provider {
    pub id: &'static str,
    pub name: &'static str,
    authorize: &'static str,
    token: &'static str,
    scope: &'static str,
    /// Asked for with the rest, so a refresh token comes too.
    more: &'static [(&'static str, &'static str)],
    pub imap: &'static str,
    pub smtp: &'static str,
    /// The name of this computer it takes in the address the browser comes back to.
    here: &'static str,
}

pub const PROVIDERS: [Provider; 2] = [
    Provider {
        id: "google",
        name: "Google",
        authorize: "https://accounts.google.com/o/oauth2/v2/auth",
        token: "https://oauth2.googleapis.com/token",
        scope: "https://mail.google.com/",
        more: &[("access_type", "offline"), ("prompt", "consent")],
        imap: "imap.gmail.com",
        smtp: "smtp.gmail.com:465",
        here: "127.0.0.1",
    },
    Provider {
        id: "microsoft",
        name: "Microsoft",
        authorize: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
        token: "https://login.microsoftonline.com/common/oauth2/v2.0/token",
        scope: "https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send offline_access",
        more: &[("prompt", "select_account")],
        imap: "outlook.office365.com",
        smtp: "smtp.office365.com:587",
        here: "localhost",
    },
];

pub fn provider(id: &str) -> Result<&'static Provider, String> {
    PROVIDERS
        .iter()
        .find(|p| p.id == id)
        .ok_or_else(|| "Sign in with google or microsoft.".to_string())
}

/// What's kept for an account, in place of its password.
#[derive(Clone, Serialize, Deserialize)]
struct Kept {
    provider: String,
    client_id: String,
    #[serde(default)]
    client_secret: String,
    refresh: String,
}

/// A sign-in under way.
#[derive(Clone)]
struct Waiting {
    provider: &'static Provider,
    client_id: String,
    client_secret: String,
    user: String,
    verifier: String,
    back: String,
    /// What it's for, and whatever the one who started it wants back.
    note: Value,
    began: Instant,
}

static WAITING: Mutex<Option<HashMap<String, Waiting>>> = Mutex::new(None);
/// Access tokens, by account: (home, id) to the token and when it ends.
type Tokens = HashMap<(PathBuf, String), (String, Instant)>;
static TOKENS: Mutex<Option<Tokens>> = Mutex::new(None);

fn random() -> Result<String, String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| format!("This computer gave no random numbers: {e}"))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Base64 for addresses, without padding (RFC 4648 §5).
fn base64url(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(c.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(c.get(2).copied().unwrap_or(0));
        for i in 0..=c.len() {
            out.push(char::from(A[(n >> (18 - 6 * i)) as usize & 63]));
        }
    }
    out
}

fn encoded(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(b).to_string()
            }
            b => format!("%{b:02X}"),
        })
        .collect()
}

/// A sign-in started for `user`: the address to open in the browser. `port` is where this Fusion's pages are.
pub fn start(
    provider_id: &str,
    client_id: &str,
    client_secret: &str,
    user: &str,
    port: u16,
) -> Result<String, String> {
    let scope = provider(provider_id)?.scope;
    begin(
        provider_id,
        (client_id, client_secret),
        user,
        port,
        scope,
        "",
        Value::Null,
    )
}

/// [`start`] for something else than email. `scope`: the provider's own words, with spaces between. `kind`: a word the
/// state starts with (`dav-…`), so the page the browser comes back to knows whose it is. `note` comes back in
/// [`Signed::note`].
pub fn scoped(
    provider_id: &str,
    app: (&str, &str),
    user: &str,
    port: u16,
    scope: &str,
    kind: &str,
    note: Value,
) -> Result<String, String> {
    begin(
        provider_id,
        app,
        user,
        port,
        scope,
        &format!("{kind}-"),
        note,
    )
}

fn begin(
    provider_id: &str,
    (client_id, client_secret): (&str, &str),
    user: &str,
    port: u16,
    scope: &str,
    kind: &str,
    note: Value,
) -> Result<String, String> {
    let p = provider(provider_id)?;
    let (client_id, user) = (client_id.trim(), user.trim());
    if client_id.is_empty() {
        return Err(format!(
            "Give the client id of your app at {}: Fusion can't sign in there without one.",
            p.name
        ));
    }
    if !user.contains('@') {
        return Err("Give the email address to sign in with.".into());
    }
    let (state, verifier) = (format!("{kind}{}", random()?), random()?);
    let back = format!("http://{}:{port}{BACK}", p.here);
    let mut url = format!(
        "{}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={state}&code_challenge={}\
         &code_challenge_method=S256&login_hint={}",
        p.authorize,
        encoded(client_id),
        encoded(&back),
        encoded(scope),
        base64url(&Sha256::digest(verifier.as_bytes())),
        encoded(user),
    );
    for (k, v) in p.more {
        url.push_str(&format!("&{k}={v}"));
    }
    let mut w = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    let all = w.get_or_insert_default();
    all.retain(|_, x| x.began.elapsed() < WAITS);
    all.insert(
        state,
        Waiting {
            provider: p,
            client_id: client_id.to_string(),
            client_secret: client_secret.trim().to_string(),
            user: user.to_string(),
            verifier,
            back,
            note,
            began: Instant::now(),
        },
    );
    Ok(url)
}

/// A sign-in the browser came back from.
pub struct Signed {
    pub provider: &'static Provider,
    pub user: String,
    /// To keep with [`set_secret`].
    pub secret: String,
    /// What the one who started it said.
    pub note: Value,
    access: String,
    lasts: Duration,
}

/// The browser is back with a code: exchanged for the tokens. Each state works once.
pub fn finish(state: &str, code: &str) -> Result<Signed, String> {
    let w = WAITING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_mut()
        .and_then(|all| all.remove(state))
        .filter(|w| w.began.elapsed() < WAITS)
        .ok_or("This sign-in wasn't started here, or it took too long. Start it again.")?;
    let v = ask(
        w.provider.token,
        w.provider.name,
        &[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("client_id", &w.client_id),
            ("client_secret", &w.client_secret),
            ("redirect_uri", &w.back),
            ("code_verifier", &w.verifier),
        ],
    )?;
    let refresh = v["refresh_token"].as_str().ok_or_else(|| {
        format!(
            "{} gave no lasting sign-in. Take Fusion's app out of your account's connected apps there, then sign \
             in again.",
            w.provider.name
        )
    })?;
    let kept = Kept {
        provider: w.provider.id.into(),
        client_id: w.client_id,
        client_secret: w.client_secret,
        refresh: refresh.to_string(),
    };
    let (access, lasts) = access_of(&v, w.provider.name)?;
    Ok(Signed {
        provider: w.provider,
        user: w.user,
        secret: serde_json::to_string(&kept).map_err(|e| e.to_string())?,
        note: w.note,
        access,
        lasts,
    })
}

impl Signed {
    /// The access token that came with it, to use now.
    pub fn access(&self) -> &str {
        &self.access
    }

    /// The access token that came with it, for the account it's kept as.
    pub fn use_for(&self, home: &Path, id: &str) {
        remember(home, id, &self.access, self.lasts);
    }
}

fn remember(home: &Path, id: &str, access: &str, lasts: Duration) {
    TOKENS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_default()
        .insert(
            (home.to_path_buf(), id.to_string()),
            (access.to_string(), Instant::now() + lasts),
        );
}

fn access_of(v: &Value, name: &str) -> Result<(String, Duration), String> {
    let access = v["access_token"]
        .as_str()
        .filter(|t| !t.is_empty())
        .ok_or_else(|| format!("{name} answered without a token."))?;
    let lasts = v["expires_in"].as_u64().unwrap_or(3600).min(86_400);
    Ok((access.to_string(), Duration::from_secs(lasts)))
}

/// One call to a provider's token address.
fn ask(url: &str, name: &str, form: &[(&str, &str)]) -> Result<Value, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();
    // (an app without a secret sends none: Microsoft refuses an empty one)
    let form = form.iter().filter(|(_, v)| !v.is_empty()).copied();
    let mut r = agent
        .post(url)
        .send_form(form)
        .map_err(|e| format!("{name} can't be reached: {e}"))?;
    let code = r.status().as_u16();
    let v: Value = r
        .body_mut()
        .read_to_string()
        .ok()
        .and_then(|b| serde_json::from_str(&b).ok())
        .unwrap_or(Value::Null);
    if code == 200 {
        return Ok(v);
    }
    let error = v["error"].as_str().unwrap_or("");
    let says = v["error_description"]
        .as_str()
        .and_then(|d| d.lines().next())
        .unwrap_or(error);
    Err(match error {
        "invalid_grant" => format!(
            "{name} no longer takes this sign-in: sign in again. With Google, an app \
             still in “Testing” is signed out every 7 days: publish it to stop that."
        ),
        "invalid_client" | "unauthorized_client" => format!(
            "{name} doesn't know the app: check its client id and secret, and its type. ({says})"
        ),
        "redirect_uri_mismatch" => {
            format!("{name} doesn't take Fusion's address: add it to your app there. ({says})")
        }
        _ => format!("{name} refused the sign-in (HTTP {code}): {says}"),
    })
}

/// Whether what's kept for an account is a sign-in, and not a password or a token of the person's own.
pub fn is_signin(secret: &str) -> bool {
    serde_json::from_str::<Kept>(secret).is_ok()
}

/// The app a kept sign-in was made with, to sign in again without typing it: (client id, client secret).
pub fn app_of(home: &Path, id: &str) -> Option<(String, String)> {
    let kept: Kept = serde_json::from_str(&raw_secret(home, id)?).ok()?;
    Some((kept.client_id, kept.client_secret))
}

/// What stands for a sign-in where a password would go: whose it is, not the sign-in itself, so it stays the same
/// when the provider changes the tokens.
pub fn handle(home: &Path, id: &str) -> String {
    json!({"signin": id, "home": home.to_string_lossy()}).to_string()
}

/// The account a [`handle`] is for.
pub fn of_handle(secret: &str) -> Option<(PathBuf, String)> {
    let v: Value = serde_json::from_str(secret).ok()?;
    Some((
        PathBuf::from(v["home"].as_str()?),
        v["signin"].as_str()?.to_string(),
    ))
}

/// An access token that works now for the account.
pub fn token(home: &Path, id: &str) -> Result<String, String> {
    token_at(home, id, None)
}

/// [`token`], asking `at` instead of the provider (the tests' stand-in).
fn token_at(home: &Path, id: &str, at: Option<&str>) -> Result<String, String> {
    let key = (home.to_path_buf(), id.to_string());
    // (held while asking, so two folders of one account don't both use the same refresh token)
    let mut tokens = TOKENS.lock().unwrap_or_else(PoisonError::into_inner);
    let all = tokens.get_or_insert_default();
    if let Some((t, ends)) = all.get(&key)
        && ends.saturating_duration_since(Instant::now()) > EARLY
    {
        return Ok(t.clone());
    }
    let mut kept: Kept = raw_secret(home, id)
        .and_then(|s| serde_json::from_str(&s).ok())
        .ok_or("This account isn't signed in: sign in again.")?;
    let p = provider(&kept.provider)?;
    let v = ask(
        at.unwrap_or(p.token),
        p.name,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &kept.refresh),
            ("client_id", &kept.client_id),
            ("client_secret", &kept.client_secret),
        ],
    )?;
    let (access, lasts) = access_of(&v, p.name)?;
    if let Some(new) = v["refresh_token"].as_str().filter(|r| *r != kept.refresh) {
        kept.refresh = new.to_string();
        let text = serde_json::to_string(&kept).map_err(|e| e.to_string())?;
        set_secret(home, id, Some(&text))
            .map_err(|e| format!("The new sign-in can't be kept: {e}"))?;
    }
    all.insert(key, (access.clone(), Instant::now() + lasts));
    Ok(access)
}

/// The account's access token is forgotten (signed in again, or removed).
pub fn forget(home: &Path, id: &str) {
    if let Some(all) = TOKENS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_mut()
    {
        all.remove(&(home.to_path_buf(), id.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// Answers each call in turn, and gives back what was sent.
    fn stand_in(answers: Vec<(u16, Value)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/token", l.local_addr().unwrap());
        let t = std::thread::spawn(move || {
            let mut got = Vec::new();
            for (code, body) in answers {
                let (mut s, _) = l.accept().unwrap();
                let mut raw = Vec::new();
                let mut b = [0u8; 4096];
                loop {
                    let n = s.read(&mut b).unwrap();
                    raw.extend_from_slice(&b[..n]);
                    let text = String::from_utf8_lossy(&raw).into_owned();
                    let Some((head, rest)) = text.split_once("\r\n\r\n") else {
                        continue;
                    };
                    let len: usize = head
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse().ok())?
                        })
                        .unwrap_or(0);
                    if rest.len() >= len {
                        got.push(rest.to_string());
                        break;
                    }
                }
                let body = body.to_string();
                write!(
                    s,
                    "HTTP/1.1 {code} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
            got
        });
        (url, t)
    }

    #[test]
    fn the_address_to_open() {
        let u = start("google", "abc.apps", "s", "ada@gmail.com", 8765).unwrap();
        assert!(u.starts_with(
            "https://accounts.google.com/o/oauth2/v2/auth?response_type=code&client_id=abc.apps&"
        ));
        assert!(u.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A8765%2Fcapture%2Femail"));
        assert!(u.contains("scope=https%3A%2F%2Fmail.google.com%2F&"));
        assert!(u.contains("code_challenge_method=S256") && u.contains("access_type=offline"));
        let m = start("microsoft", "x", "", "ada@outlook.com", 1).unwrap();
        assert!(
            m.contains("redirect_uri=http%3A%2F%2Flocalhost%3A1%2F")
                && m.contains("offline_access")
        );
        assert!(start("google", " ", "", "a@b", 1).is_err());
        assert!(start("yahoo", "x", "", "a@b", 1).is_err());
        assert!(finish("not one of these", "code").is_err());
        // the example of RFC 7636, appendix B
        assert_eq!(
            base64url(&Sha256::digest(
                b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"
            )),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn a_token_is_fetched_kept_and_changed() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        let kept =
            json!({"provider": "microsoft", "client_id": "app", "refresh": "one"}).to_string();
        assert!(is_signin(&kept) && !is_signin("hunter2") && !is_signin("{\"a\":1}"));
        set_secret(h, "a", Some(&kept)).unwrap();
        // what goes about in place of a password names the account only
        let handle = secret(h, "a").unwrap();
        assert!(!handle.contains("one"));
        assert_eq!(
            of_handle(&handle).unwrap(),
            (h.to_path_buf(), "a".to_string())
        );
        let (url, t) = stand_in(vec![
            (
                200,
                json!({"access_token": "t1", "expires_in": 60, "refresh_token": "two"}),
            ),
            (200, json!({"access_token": "t2", "expires_in": 3600})),
            (400, json!({"error": "invalid_grant"})),
        ]);
        assert_eq!(token_at(h, "a", Some(&url)).unwrap(), "t1");
        assert!(raw_secret(h, "a").unwrap().contains("two"));
        // (a minute left is too little: asked for again, with the new refresh token)
        assert_eq!(token_at(h, "a", Some(&url)).unwrap(), "t2");
        // an hour left: no call
        assert_eq!(token_at(h, "a", Some(&url)).unwrap(), "t2");
        forget(h, "a");
        let e = token_at(h, "a", Some(&url)).unwrap_err();
        assert!(e.contains("sign in again"), "{e}");
        let sent = t.join().unwrap();
        assert!(sent[0].contains("refresh_token=one") && !sent[0].contains("client_secret"));
        assert!(sent[1].contains("refresh_token=two"));
        assert_eq!(secret(h, "a").unwrap(), handle);
    }
}
