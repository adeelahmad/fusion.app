//! Calls to the owner's Fusion. Each goes to the address that answered last, then the others in Fusion's order.
//!
//! Once the phone has Fusion's key, each call and its answer are locked for the two of them (ADR-170), and none goes
//! without: an answer that isn't locked, or isn't from that Fusion, says nothing here.

use std::sync::Mutex;

use fusion_dictionary::writing::Shown;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::kept::Kept;
use crate::keyboard::Order;
use crate::link::{Pair, address_ok, key_of};
use crate::text::encode;

/// How many times a text that's still being written is asked for: each waits up to 12 seconds on the computer.
const TURNS: usize = 14;

/// One HTTP call, as the platform's own networking sends it.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub method: &'static str,
    pub url: String,
    pub token: Option<String>,
    pub body: Option<Vec<u8>>,
    /// What the body is.
    pub kind: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
}

/// The platform's networking (URLSession on iOS). Blocking: never called on the main thread.
pub trait Http: Send + Sync {
    /// Err: the address couldn't be reached, in the system's words.
    fn send(&self, call: &Call) -> Result<Answer, String>;
}

/// Why a call didn't work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// No address answered.
    Unreachable,
    /// The token isn't taken any more.
    Unpaired,
    /// Fusion's own words.
    Said(String),
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Problem::Unreachable => f.write_str(
                "Your Fusion can't be reached. Check that your computer is awake, Fusion is running and its tunnel or mesh is on.",
            ),
            Problem::Unpaired => f.write_str(
                "This device isn't paired with your Fusion. Open the Fusion app and pair it.",
            ),
            Problem::Said(s) => f.write_str(s),
        }
    }
}

/// The paired Fusion, as kept on the phone (the token is in the keychain).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub addresses: Vec<String>,
    /// The owner lets this phone read the clipboard history.
    #[serde(default)]
    pub clips: bool,
    /// It may search and open the library.
    #[serde(default)]
    pub library: bool,
    /// It may add files, name people and answer what's waiting.
    #[serde(default)]
    pub change: bool,
    /// The namespace this Fusion has open, when it has several.
    #[serde(default)]
    pub space: Option<Space>,
    /// Where the whole Fusion opens in a browser, behind its own sign-in; "": it doesn't.
    #[serde(default)]
    pub web: String,
    /// The last takeover it told of (`2.<id>`): a computer that was replaced is known by not having it (ADR-156).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
    /// Fusion's public key, which calls are locked for; "": it hasn't told one yet.
    #[serde(default)]
    pub key: String,
    /// Its ML-KEM key, for the second lock on calls (ADR-227); "": it hasn't told one yet.
    #[serde(default)]
    pub lock: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Space {
    pub name: String,
    pub color: String,
}

/// Something found in the archive, ready to insert.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Found {
    pub text: String,
    pub title: String,
    pub kind: String,
}

/// A clip from the Mac's clipboard history.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Clip {
    pub id: String,
    pub kind: String,
    pub text: String,
    pub app_name: String,
    pub cut: bool,
}

/// The end of a recording ([`crate::tape`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Last {
    /// The whole file's SHA-256: Fusion checks it before this device lets go of its copy.
    pub sum: String,
    /// When it began, in seconds since 1970.
    pub began: f64,
    /// [`crate::tape::About`], as JSON.
    pub about: String,
}

pub struct Client<'a> {
    http: &'a dyn Http,
    addresses: Vec<String>,
    token: Option<String>,
    turn: Option<String>,
    key: Option<Vec<u8>>,
    lock: Option<Vec<u8>>,
    /// The index of the address that answered last.
    good: Mutex<usize>,
    /// Earlier answers, for when no address does.
    kept: Option<&'a Kept>,
    /// When the oldest of those used was given (ms).
    old: Mutex<Option<i64>>,
}

/// What an address says that isn't the Fusion this phone is paired with, or can't open its calls.
const NOT_IT: &str = "Something answered, but not the Fusion this device is paired with. Update Fusion on your computer. If this stays, unpair this device and pair it again.";

/// An answer, once it's known to be Fusion's.
#[derive(Default)]
struct Got {
    status: u16,
    kind: String,
    range: String,
    body: Vec<u8>,
}

/// A part of a file: what the file is, how long all of it is, and the bytes.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub kind: String,
    pub of: u64,
    pub bytes: Vec<u8>,
}

/// Where a part starts and how long the whole is, from `bytes 0-1/234`.
fn part_of(range: &str) -> Option<(u64, u64)> {
    let (part, of) = range.strip_prefix("bytes ")?.split_once('/')?;
    Some((part.split_once('-')?.0.parse().ok()?, of.parse().ok()?))
}

/// Fusion's ML-KEM key from its words.
fn lock_of(words: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(words)
        .ok()
        .filter(|k| fusion_envelope::kem_key_ok(k))
}

fn error_in(body: &[u8]) -> Option<String> {
    let v = serde_json::from_slice::<Value>(body).ok()?;
    v["error"].as_str().map(str::to_string)
}

fn addresses_of(v: &Value) -> Vec<String> {
    v["addresses"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a["url"].as_str())
        .filter(|a| address_ok(a))
        .map(str::to_string)
        .collect()
}

impl<'a> Client<'a> {
    pub fn new(http: &'a dyn Http, account: &Account, token: &str) -> Client<'a> {
        Client {
            http,
            addresses: account.addresses.clone(),
            token: Some(token.to_string()),
            turn: account.turn.clone(),
            key: key_of(&account.key),
            lock: lock_of(&account.lock),
            good: Mutex::new(0),
            kept: None,
            old: Mutex::new(None),
        }
    }

    /// Keep what's answered, and answer from it while the computer can't be reached.
    pub fn keeping(mut self, kept: &'a Kept) -> Client<'a> {
        self.kept = Some(kept);
        self
    }

    /// From when the oldest answer is that was given without the computer (ms); None: they're all the computer's.
    pub fn old(&self) -> Option<i64> {
        *self
            .old
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// What's kept of earlier answers.
    pub(crate) fn kept(&self) -> Option<&Kept> {
        self.kept
    }

    /// Start with the address that answered another time: one that's away costs a wait each time it's asked.
    pub fn starting_at(self, address: usize) -> Client<'a> {
        if address < self.addresses.len() {
            *self
                .good
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = address;
        }
        self
    }

    /// The address that answered last.
    pub fn answering(&self) -> usize {
        *self
            .good
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn raw(
        &self,
        method: &'static str,
        path: &str,
        body: Option<(&[u8], &'static str)>,
    ) -> Result<Vec<u8>, Problem> {
        let Some(k) = self.kept else {
            return self.told(method, path, body, "").map(|g| g.body);
        };
        let from = |k: Option<(i64, Vec<u8>)>| {
            let (at, b) = k?;
            let mut old = self
                .old
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *old = Some(old.map_or(at, |o| o.min(at)));
            Some(b)
        };
        let reads = method == "GET";
        if reads && let Some(b) = from(k.at_once(path)) {
            return Ok(b);
        }
        let out = self.told(method, path, body, "").map(|g| g.body);
        k.heard(out != Err(Problem::Unreachable));
        match &out {
            Ok(b) if reads => k.put(path, b, crate::now_ms()),
            Err(Problem::Unreachable) if reads => {
                return from(k.get(path)).ok_or(Problem::Unreachable);
            }
            Err(Problem::Unpaired) => k.clear(),
            Err(Problem::Said(_)) if reads => k.forget(path),
            _ => {}
        }
        out
    }

    fn told(
        &self,
        method: &'static str,
        path: &str,
        body: Option<(&[u8], &'static str)>,
        range: &str,
    ) -> Result<Got, Problem> {
        let n = self.addresses.len();
        let first = self.answering();
        let path = &match &self.turn {
            Some(t) => format!(
                "{path}{}_turn={}",
                if path.contains('?') { '&' } else { '?' },
                encode(t)
            ),
            None => path.to_string(),
        };
        let mut why = Problem::Unreachable;
        for i in (0..n).map(|i| (first + i) % n) {
            let at = &self.addresses[i];
            let got = match &self.key {
                Some(k) => self.locked(k, at, method, path, body, range),
                None => self.open(at, method, path, body),
            };
            let a = match got {
                Ok(a) => a,
                Err(Problem::Unreachable) => continue,
                Err(p) => {
                    why = p;
                    continue;
                }
            };
            // a Fusion that's starting (503) can't answer yet, nor should one that another computer replaced (421)
            if matches!(a.status, 421 | 503) {
                continue;
            }
            *self
                .good
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = i;
            return match a.status {
                200..=299 => Ok(a),
                401 => Err(Problem::Unpaired),
                s => Err(Problem::Said(error_in(&a.body).unwrap_or_else(|| {
                    format!("Fusion answered with an error ({s}).")
                }))),
            };
        }
        Err(why)
    }

    /// What this address answers to a call as it is. Err: another one may.
    fn open(
        &self,
        at: &str,
        method: &'static str,
        path: &str,
        body: Option<(&[u8], &'static str)>,
    ) -> Result<Got, Problem> {
        let call = Call {
            method,
            url: format!("{at}/phone/v1/{path}"),
            token: self.token.clone(),
            body: body.map(|(b, _)| b.to_vec()),
            kind: body.map_or("", |(_, k)| k),
        };
        let a = self.http.send(&call).map_err(|_| Problem::Unreachable)?;
        // a tunnel whose computer is off answers for it (Cloudflare's 502, 530…), with a page of its own
        if a.status >= 500 && error_in(&a.body).is_none() {
            return Err(Problem::Unreachable);
        }
        Ok(Got {
            status: a.status,
            body: a.body,
            ..Got::default()
        })
    }

    /// The same with the call and its answer locked. What's said outside of the lock may be anybody's: it's never shown
    /// as Fusion's words, nor taken as the end of the pairing.
    fn locked(
        &self,
        key: &[u8],
        at: &str,
        method: &'static str,
        path: &str,
        body: Option<(&[u8], &'static str)>,
        range: &str,
    ) -> Result<Got, Problem> {
        let ask = fusion_envelope::Ask {
            at: crate::now_ms() / 1000,
            method: method.into(),
            path: path.into(),
            token: self.token.clone(),
            kind: body.map_or("", |(_, k)| k).into(),
            range: range.into(),
        };
        let to = fusion_envelope::To {
            key,
            kem: self.lock.as_deref(),
        };
        let (waiting, sent) = fusion_envelope::ask(to, &ask, body.map_or(&[], |(b, _)| b))
            .ok_or_else(|| {
                Problem::Said("This call couldn't be locked, so it wasn't sent.".into())
            })?;
        let call = Call {
            method: "POST",
            url: format!("{at}/phone/v1/sealed"),
            token: None,
            body: Some(sent),
            kind: "application/octet-stream",
        };
        let a = self.http.send(&call).map_err(|_| Problem::Unreachable)?;
        if a.status >= 500 {
            return Err(Problem::Unreachable);
        }
        let (told, body) = Some(a)
            .filter(|a| a.status == 200)
            .and_then(|a| waiting.told(&a.body))
            .ok_or_else(|| Problem::Said(NOT_IT.into()))?;
        Ok(Got {
            status: told.status,
            kind: told.kind,
            range: told.range,
            body,
        })
    }

    /// Whether this phone locks its calls.
    pub fn locks(&self) -> bool {
        self.key.is_some()
    }

    /// A part of what a call answers, `size` bytes from `from`: for a player, which fetches as it plays.
    pub fn part(&self, path: &str, from: u64, size: u64) -> Result<Part, Problem> {
        let last = from.saturating_add(size.max(1)) - 1;
        let g = self.told("GET", path, None, &format!("bytes={from}-{last}"))?;
        // (one that answers with all of it, as it may)
        let whole = g.body.len() as u64;
        let (start, of) = part_of(&g.range).unwrap_or((0, whole));
        if start > from {
            return Err(Problem::Said(
                "Fusion sent another part of the file.".into(),
            ));
        }
        let skip = usize::try_from(from - start).unwrap_or(usize::MAX);
        let bytes: Vec<u8> = g.body.into_iter().skip(skip).collect();
        Ok(Part {
            kind: g.kind,
            of,
            bytes,
        })
    }

    /// What a call answers, all of it and never kept on this device: a piece of a video.
    pub fn fresh(&self, path: &str) -> Result<Vec<u8>, Problem> {
        self.told("GET", path, None, "").map(|g| g.body)
    }

    pub(crate) fn json(
        &self,
        method: &'static str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, Problem> {
        let text = body.map(Value::to_string);
        let body = text.as_deref().map(|t| (t.as_bytes(), "application/json"));
        serde_json::from_slice(&self.raw(method, path, body)?).map_err(|_| {
            Problem::Said("Fusion's answer couldn't be read. Update Fusion and this app.".into())
        })
    }

    /// A call that carries sound (16 kHz mono).
    #[cfg(feature = "talk")]
    pub(crate) fn sound(&self, path: &str, samples: &[f32]) -> Result<Value, Problem> {
        let wav = fusion_voice::wav::encode(samples, 16_000);
        let b = self.raw("POST", path, Some((&wav, "audio/wav")))?;
        serde_json::from_slice(&b).map_err(|_| {
            Problem::Said("Fusion's answer couldn't be read. Update Fusion and this app.".into())
        })
    }

    /// Several questions at once, answered in their order.
    pub(crate) fn each(&self, paths: &[String]) -> Vec<Result<Value, Problem>> {
        std::thread::scope(|on| {
            let asked: Vec<_> = paths
                .iter()
                .map(|p| on.spawn(move || self.json("GET", p, None)))
                .collect();
            asked
                .into_iter()
                .map(|a| a.join().unwrap_or(Err(Problem::Unreachable)))
                .collect()
        })
    }

    /// Fusion's ML-KEM key, the one with this hash. It's asked for with the one lock there is; None: there's another one,
    /// or this Fusion has none.
    fn learn(&self, hash: &str) -> Result<Option<String>, Problem> {
        let g = self.told("GET", "lock", None, "")?;
        let v: Value = serde_json::from_slice(&g.body).unwrap_or_default();
        let words = v["lock"].as_str().unwrap_or_default();
        Ok(lock_of(words)
            .filter(|k| key_of(hash).is_some_and(|h| h == fusion_envelope::hash_of(k)))
            .map(|_| words.to_string()))
    }

    /// The account as Fusion has it now. Its addresses stay as they were when Fusion names none.
    pub fn hello(&self, account: &Account) -> Result<Account, Problem> {
        let v = self.json("GET", "hello", None)?;
        let addresses = addresses_of(&v);
        Ok(Account {
            id: account.id.clone(),
            name: v["name"].as_str().unwrap_or(&account.name).to_string(),
            addresses: if addresses.is_empty() {
                account.addresses.clone()
            } else {
                addresses
            },
            clips: v["clips"].as_bool().unwrap_or(false),
            library: v["library"].as_bool().unwrap_or(false),
            change: v["change"].as_bool().unwrap_or(false),
            space: serde_json::from_value(v["space"].clone()).unwrap_or(None),
            web: v["web"]
                .as_str()
                .filter(|w| w.starts_with("https://"))
                .unwrap_or_default()
                .trim_end_matches('/')
                .to_string(),
            turn: v["turn"]
                .as_str()
                .map(str::to_string)
                .or_else(|| account.turn.clone()),
            // (the first one told is the one: whoever answers later can't put theirs in its place)
            key: if account.key.is_empty() {
                v["key"]
                    .as_str()
                    .filter(|k| key_of(k).is_some())
                    .unwrap_or_default()
                    .to_string()
            } else {
                account.key.clone()
            },
            // (the same; and only what came through the first lock)
            lock: match v["lock"].as_str() {
                Some(h) if account.lock.is_empty() && self.locks() => {
                    self.learn(h).ok().flatten().unwrap_or_default()
                }
                _ => account.lock.clone(),
            },
        })
    }

    /// What Fusion answers a call with, as it is: a picture, a file.
    pub fn bytes(&self, path: &str) -> Result<Vec<u8>, Problem> {
        self.raw("GET", path, None)
    }

    /// Where a call is answered, for a player that asks by itself: the address that answered last.
    pub fn address(&self, path: &str) -> Option<String> {
        Some(format!(
            "{}/phone/v1/{path}",
            self.addresses.get(self.answering())?
        ))
    }

    /// A piece of a file being added, starting at `from`; `last`: Fusion has it whole and takes it in, `with` what goes
    /// with it ([`crate::sent::With`]).
    pub fn add_piece(
        &self,
        up: &str,
        name: &str,
        from: u64,
        piece: &[u8],
        last: bool,
        with: Option<&str>,
    ) -> Result<Value, Problem> {
        let path = format!(
            "add?up={up}&from={from}&name={}{}{}",
            encode(name),
            if last { "&last=1" } else { "" },
            with.map(|w| format!("&with={}", encode(w)))
                .unwrap_or_default()
        );
        let b = self.raw("POST", &path, Some((piece, "application/octet-stream")))?;
        Ok(serde_json::from_slice(&b).unwrap_or_default())
    }

    /// A piece of a recording. `end`: it's the last, with what makes sure Fusion has the whole of it.
    pub fn add_part(
        &self,
        up: &str,
        name: &str,
        from: u64,
        piece: &[u8],
        end: Option<&Last>,
    ) -> Result<(), Problem> {
        let mut path = format!("add?up={up}&from={from}&name={}", encode(name));
        if let Some(l) = end {
            path.push_str(&format!(
                "&last=1&sha={}&began={}&about={}",
                l.sum,
                l.began,
                encode(&l.about)
            ));
        }
        self.raw("POST", &path, Some((piece, "application/octet-stream")))
            .map(|_| ())
    }

    /// Tell Fusion to forget this phone.
    pub fn leave(&self) -> Result<(), Problem> {
        self.json("DELETE", "me", None).map(|_| ())
    }

    pub fn archive(&self, words: &str, limit: usize) -> Result<Vec<Found>, Problem> {
        let v = self.json(
            "GET",
            &format!("archive?q={}&limit={limit}", encode(words)),
            None,
        )?;
        Ok(items(&v))
    }

    /// The newest clips, or those with `words`.
    pub fn clips(&self, words: &str, limit: usize) -> Result<Vec<Clip>, Problem> {
        let v = self.json(
            "GET",
            &format!("clips?q={}&limit={limit}", encode(words)),
            None,
        )?;
        Ok(items(&v))
    }

    /// The pencil's templates and tones, and which one a tap uses.
    pub fn templates(&self) -> Result<Shown, Problem> {
        serde_json::from_value(self.json("GET", "writing", None)?).map_err(|_| {
            Problem::Said("Fusion's templates couldn't be read. Update Fusion and this app.".into())
        })
    }

    /// A text written as `order` says, and the model that wrote it. A small model may take a minute or more: each call
    /// ends in time and the next asks how far it is, until `stop` says that nobody waits for it.
    pub fn reword(
        &self,
        order: &Order,
        stop: &dyn Fn() -> bool,
    ) -> Result<(String, String), Problem> {
        let mut v = self.json(
            "POST",
            "reword",
            Some(&json!({"text": order.text, "id": order.id, "ask": order.ask})),
        )?;
        let mut missed = 0;
        for _ in 0..TURNS {
            if let Some(t) = v["text"].as_str() {
                let by = v["by"]["name"].as_str().unwrap_or_default();
                return Ok((t.into(), by.into()));
            }
            if stop() {
                break;
            }
            let Some(run) = v["run"].as_str().map(encode) else {
                return Err(Problem::Said(
                    "Your Fusion can't write for the keyboard yet. Update Fusion on your computer."
                        .into(),
                ));
            };
            match self.json("GET", &format!("reworded?id={run}"), None) {
                Ok(next) => v = next,
                // (one answer lost on its way isn't the end of the text)
                Err(Problem::Unreachable) if missed < 2 => missed += 1,
                Err(p) => return Err(p),
            }
        }
        Err(Problem::Said(
            "The writing took too long. Try again.".into(),
        ))
    }

    /// Keep a template of the person's own.
    pub fn keep_template(&self, name: &str, ask: &str) -> Result<(), Problem> {
        self.json("POST", "template", Some(&json!({"name": name, "ask": ask})))
            .map(drop)
    }

    /// A long clip's whole text.
    pub fn clip_text(&self, id: &str) -> Result<String, Problem> {
        let b = self.raw("GET", &format!("clip?id={}", encode(id)), None)?;
        String::from_utf8(b).map_err(|_| Problem::Said("This clip isn't text.".into()))
    }
}

/// The items that read as `T`; one that doesn't is left out rather than losing the rest.
fn items<T: serde::de::DeserializeOwned>(v: &Value) -> Vec<T> {
    v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| serde_json::from_value(i.clone()).ok())
        .collect()
}

/// Pair with the code from a link: the account and its token.
pub fn pair(
    http: &dyn Http,
    link: &Pair,
    name: &str,
    model: &str,
) -> Result<(Account, String), Problem> {
    let mut c = Client {
        http,
        addresses: link.addresses.clone(),
        token: None,
        turn: None,
        key: key_of(&link.key),
        lock: None,
        good: Mutex::new(0),
        kept: None,
        old: Mutex::new(None),
    };
    let mut lock = String::new();
    if !link.lock.is_empty() {
        // (before the token is told: that's what's worth keeping a call for)
        lock = c
            .learn(&link.lock)?
            .ok_or_else(|| Problem::Said(NOT_IT.into()))?;
        c.lock = lock_of(&lock);
    }
    let v = c.json(
        "POST",
        "pair",
        Some(&json!({"code": link.code, "name": name, "model": model})),
    )?;
    let token = v["token"].as_str().unwrap_or_default().to_string();
    if token.is_empty() {
        return Err(Problem::Said(
            "Fusion's answer couldn't be read. Update Fusion and this app.".into(),
        ));
    }
    let named = addresses_of(&v);
    Ok((
        Account {
            id: v["id"].as_str().unwrap_or_default().to_string(),
            name: v["name"].as_str().unwrap_or_default().to_string(),
            addresses: if named.is_empty() {
                link.addresses.clone()
            } else {
                named
            },
            clips: false,
            key: link.key.clone(),
            lock,
            // (what it may do comes with the first hello)
            ..Account::default()
        },
        token,
    ))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Answers by a function, and keeps what was asked.
    pub struct Fake<F: Fn(&Call) -> Result<Answer, String> + Send + Sync>(
        pub F,
        pub Mutex<Vec<Call>>,
    );

    impl<F: Fn(&Call) -> Result<Answer, String> + Send + Sync> Http for Fake<F> {
        fn send(&self, c: &Call) -> Result<Answer, String> {
            self.1.lock().unwrap().push(c.clone());
            (self.0)(c)
        }
    }

    pub fn fake<F: Fn(&Call) -> Result<Answer, String> + Send + Sync>(f: F) -> Fake<F> {
        Fake(f, Mutex::new(Vec::new()))
    }

    pub fn say(status: u16, v: &Value) -> Result<Answer, String> {
        Ok(Answer {
            status,
            body: v.to_string().into_bytes(),
        })
    }

    #[test]
    fn a_text_that_takes_long_is_asked_for_again() {
        let n = std::sync::atomic::AtomicUsize::new(0);
        let http = fake(
            move |c| match n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                0 => {
                    assert!(c.url.ends_with("/reword") && c.method == "POST");
                    say(200, &json!({"run": "r1"}))
                }
                1 => Err("gone".into()),
                2 => say(200, &json!({"run": "r1"})),
                _ => {
                    assert!(c.url.ends_with("/reworded?id=r1"), "{}", c.url);
                    say(
                        200,
                        &json!({"text": "the cat", "by": {"name": "Qwen", "local": true}}),
                    )
                }
            },
        );
        let a = account();
        let a = Account {
            addresses: a.addresses[..1].to_vec(),
            ..a
        };
        let c = Client::new(&http, &a, "t");
        let order = Order {
            text: "teh cat".into(),
            id: "fix".into(),
            ..Order::default()
        };
        assert_eq!(
            c.reword(&order, &|| false),
            Ok(("the cat".into(), "Qwen".into()))
        );
        let http = fake(|_| say(200, &json!({"run": "r1"})));
        let c = Client::new(&http, &a, "t");
        assert!(c.reword(&order, &|| true).is_err(), "nobody waits for it");
    }

    pub fn account() -> Account {
        Account {
            id: "p1".into(),
            name: "Phone".into(),
            addresses: vec!["https://a.example".into(), "http://10.73.0.1:8765".into()],
            library: true,
            change: true,
            ..Account::default()
        }
    }

    #[test]
    fn goes_to_the_next_address_and_stays_there() {
        let h = fake(|c| {
            if c.url.starts_with("https://a.") {
                // Cloudflare's own page while the computer is off
                Ok(Answer {
                    status: 530,
                    body: b"<html>".to_vec(),
                })
            } else {
                say(200, &json!({"items": [{"text": "x", "title": "T"}, 5]}))
            }
        });
        let a = account();
        let c = Client::new(&h, &a, "fph_t");
        assert_eq!(c.archive("a b", 5).unwrap().len(), 1);
        assert_eq!(c.archive("a b", 5).unwrap()[0].title, "T");
        let asked = h.1.lock().unwrap();
        assert_eq!(asked.len(), 3, "the second search went straight there");
        assert_eq!(
            asked[2].url,
            "http://10.73.0.1:8765/phone/v1/archive?q=a%20b&limit=5"
        );
        assert_eq!(asked[2].token.as_deref(), Some("fph_t"));
    }

    #[test]
    fn a_computer_that_was_replaced_is_passed_over() {
        let h = fake(|c| {
            if c.url.starts_with("https://a.") {
                say(421, &json!({"error": "another computer took over"}))
            } else {
                say(200, &json!({"items": [], "turn": "1.00000000000000ee"}))
            }
        });
        let a = account();
        let a = Client::new(&h, &a, "t").hello(&a).unwrap();
        assert_eq!(a.turn.as_deref(), Some("1.00000000000000ee"));
        Client::new(&h, &a, "t").archive("x", 1).unwrap();
        let asked = h.1.lock().unwrap();
        assert!(
            asked[2].url.ends_with("limit=1&_turn=1.00000000000000ee"),
            "{}",
            asked[2].url
        );
    }

    #[test]
    fn says_what_went_wrong() {
        let a = account();
        let h = fake(|_| Err("no route".into()));
        assert_eq!(
            Client::new(&h, &a, "t").archive("x", 1),
            Err(Problem::Unreachable)
        );
        let h = fake(|_| say(401, &json!({"error": "no"})));
        assert_eq!(
            Client::new(&h, &a, "t").archive("x", 1),
            Err(Problem::Unpaired)
        );
        let h = fake(|_| say(500, &json!({"error": "The catalogue is busy."})));
        assert_eq!(
            Client::new(&h, &a, "t").archive("x", 1),
            Err(Problem::Said("The catalogue is busy.".into()))
        );
    }

    #[test]
    fn pairs_and_follows_fusions_addresses() {
        let link = Pair {
            code: "c".into(),
            addresses: vec!["https://old.example".into()],
            key: String::new(),
            lock: String::new(),
        };
        let h = fake(|c| {
            assert!(c.token.is_none());
            say(
                200,
                &json!({"id": "p", "name": "N", "token": "fph_x", "addresses":
                [{"kind": "tunnel", "url": "https://new.example"}, {"kind": "x", "url": "http://evil.example"}]}),
            )
        });
        let (a, token) = pair(&h, &link, "N", "m").unwrap();
        assert_eq!(token, "fph_x");
        assert_eq!(a.addresses, ["https://new.example"]);
        let h = fake(|_| say(200, &json!({"addresses": [], "clips": true})));
        let after = Client::new(&h, &a, &token).hello(&a).unwrap();
        assert_eq!(after.addresses, a.addresses, "none named: kept");
        assert!(after.clips);
    }

    /// A Fusion that opens locked calls with `private`, and answers by a function.
    fn fusion(
        private: Vec<u8>,
        say: impl Fn(&fusion_envelope::Ask, &[u8]) -> (fusion_envelope::Told, Vec<u8>) + Send + Sync,
    ) -> impl Fn(&Call) -> Result<Answer, String> + Send + Sync {
        twice(private, Vec::new(), move |ask, body, _| say(ask, body))
    }

    /// The same with an ML-KEM key; the function hears whether the call had both locks.
    fn twice(
        private: Vec<u8>,
        seed: Vec<u8>,
        say: impl Fn(&fusion_envelope::Ask, &[u8], bool) -> (fusion_envelope::Told, Vec<u8>)
        + Send
        + Sync,
    ) -> impl Fn(&Call) -> Result<Answer, String> + Send + Sync {
        move |c| {
            assert!(c.url.ends_with("/phone/v1/sealed") && c.token.is_none());
            let asked = fusion_envelope::open(
                fusion_envelope::Own {
                    private: &private,
                    seed: &seed,
                },
                c.body.as_deref().unwrap(),
            )
            .unwrap();
            let (told, body) = say(&asked.ask, &asked.body, asked.answer.twice());
            let (mut out, mut with) = asked.answer.start(&told).unwrap();
            out.extend(with.push(&body).unwrap());
            out.extend(with.finish().unwrap());
            Ok(Answer {
                status: 200,
                body: out,
            })
        }
    }

    fn words_of(k: &[u8]) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(k)
    }

    #[test]
    fn locked_from_the_pairing_on() {
        let k = fusion_envelope::keys().unwrap();
        let link = Pair {
            code: "c-1".into(),
            addresses: vec!["https://a.example".into()],
            key: words_of(&k.public),
            lock: String::new(),
        };
        let h = fake(fusion(k.private.to_vec(), |ask, body| {
            let told = |status| fusion_envelope::Told {
                status,
                ..fusion_envelope::Told::default()
            };
            let v: Value = serde_json::from_slice(body).unwrap_or_default();
            match (ask.path.as_str(), ask.token.as_deref()) {
                ("pair", None) => {
                    assert_eq!(v["code"], "c-1");
                    (told(200), br#"{"id": "p", "token": "fph_x"}"#.to_vec())
                }
                ("hello", Some("fph_x")) => (told(200), br#"{"key": "another"}"#.to_vec()),
                _ => (told(401), Vec::new()),
            }
        }));
        let (a, token) = pair(&h, &link, "N", "m").unwrap();
        assert_eq!(
            (a.key.as_str(), token.as_str()),
            (link.key.as_str(), "fph_x")
        );
        let c = Client::new(&h, &a, &token);
        assert!(c.locks());
        assert_eq!(c.hello(&a).unwrap().key, link.key, "never another's");
        assert_eq!(c.bytes("me"), Err(Problem::Unpaired));
    }

    #[test]
    fn both_locks_from_the_pairing_on() {
        let (k, kem) = (
            fusion_envelope::keys().unwrap(),
            fusion_envelope::kem_keys().unwrap(),
        );
        let hash = words_of(&fusion_envelope::hash_of(&kem.public));
        let link = Pair {
            code: "c-1".into(),
            addresses: vec!["https://a.example".into()],
            key: words_of(&k.public),
            lock: hash.clone(),
        };
        let there = |shown: Vec<u8>| {
            let hash = hash.clone();
            twice(
                k.private.to_vec(),
                kem.seed.to_vec(),
                move |ask, _, both| {
                    let v = match ask.path.as_str() {
                        "lock" => json!({"lock": words_of(&shown)}),
                        "hello" => json!({"name": both.to_string(), "lock": hash}),
                        // (nothing with a token goes with one lock)
                        _ => {
                            assert!(both, "{}", ask.path);
                            json!({"id": "p", "token": "fph_x"})
                        }
                    };
                    let told = fusion_envelope::Told {
                        status: 200,
                        ..fusion_envelope::Told::default()
                    };
                    (told, v.to_string().into_bytes())
                },
            )
        };
        let h = fake(there(kem.public.clone()));
        let (a, token) = pair(&h, &link, "N", "m").unwrap();
        assert_eq!(a.lock, words_of(&kem.public));
        let after = Client::new(&h, &a, &token).hello(&a).unwrap();
        assert_eq!((after.name.as_str(), &after.lock), ("true", &a.lock));
        // another's key isn't taken, and nothing is told
        let other = fusion_envelope::kem_keys().unwrap().public;
        let h = fake(there(other.clone()));
        assert_eq!(pair(&h, &link, "N", "m"), Err(Problem::Said(NOT_IT.into())));
        assert_eq!(h.1.lock().unwrap().len(), 1);
        // one paired before learns it with its next hello, and has both from then on
        let before = Account {
            key: words_of(&k.public),
            ..account()
        };
        let h = fake(there(kem.public.clone()));
        let after = Client::new(&h, &before, "t").hello(&before).unwrap();
        assert_eq!((after.name.as_str(), &after.lock), ("false", &a.lock));
        let h = fake(there(other));
        assert_eq!(
            Client::new(&h, &before, "t").hello(&before).unwrap().lock,
            ""
        );
    }

    #[test]
    fn what_isnt_locked_isnt_fusions() {
        let k = fusion_envelope::keys().unwrap();
        let a = Account {
            key: words_of(&k.public),
            ..account()
        };
        // neither an answer in the open, nor "unpaired", nor another's lock
        for (status, body) in [
            (200, &b"{\"items\": []}"[..]),
            (401, b"{\"error\": \"no\"}"),
            (404, b""),
        ] {
            let h = fake(move |_| {
                Ok(Answer {
                    status,
                    body: body.to_vec(),
                })
            });
            assert_eq!(
                Client::new(&h, &a, "t").archive("x", 1),
                Err(Problem::Said(NOT_IT.into())),
                "{status}"
            );
            assert_eq!(h.1.lock().unwrap().len(), 2, "each address was asked");
        }
        // one that's off, and then the one that's there
        let there = fusion(k.private.to_vec(), |_, _| {
            (
                fusion_envelope::Told {
                    status: 200,
                    ..fusion_envelope::Told::default()
                },
                br#"{"items": []}"#.to_vec(),
            )
        });
        let h = fake(move |c| {
            if c.url.starts_with("https://a.") {
                Ok(Answer {
                    status: 530,
                    body: b"<html>".to_vec(),
                })
            } else {
                there(c)
            }
        });
        assert_eq!(Client::new(&h, &a, "t").archive("x", 1), Ok(Vec::new()));
    }

    #[test]
    fn learns_the_key_and_locks_from_then_on() {
        let key = words_of(&fusion_envelope::keys().unwrap().public);
        let told = key.clone();
        let h = fake(move |_| say(200, &json!({"key": told})));
        let a = account();
        assert!(!Client::new(&h, &a, "t").locks());
        let after = Client::new(&h, &a, "t").hello(&a).unwrap();
        assert_eq!(after.key, key);
        assert!(Client::new(&h, &after, "t").locks());
        let h = fake(|_| say(200, &json!({"key": "nonsense"})));
        assert_eq!(Client::new(&h, &a, "t").hello(&a).unwrap().key, "");
    }

    #[test]
    fn a_part_of_a_file() {
        let k = fusion_envelope::keys().unwrap();
        let a = Account {
            key: words_of(&k.public),
            ..account()
        };
        let h = fake(fusion(k.private.to_vec(), |ask, _| {
            let (status, range, body) = match ask.range.as_str() {
                "bytes=2-4" => (206, "bytes 2-4/10", &b"234"[..]),
                // (as a file that can't be asked in parts)
                _ => (200, "", &b"0123456789"[..]),
            };
            let told = fusion_envelope::Told {
                status,
                kind: "audio/mp4".into(),
                range: range.into(),
            };
            (told, body.to_vec())
        }));
        let c = Client::new(&h, &a, "t");
        let p = c.part("sound?id=1", 2, 3).unwrap();
        assert_eq!(
            (p.of, p.bytes.as_slice(), p.kind.as_str()),
            (10, &b"234"[..], "audio/mp4")
        );
        let p = c.part("sound?id=1", 7, 2).unwrap();
        assert_eq!((p.of, p.bytes.as_slice()), (10, &b"789"[..]));
    }
}
