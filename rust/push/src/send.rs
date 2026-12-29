//! Sending: one thread and a queue in memory. A carrier that can't be reached is tried again, waiting longer each
//! time, for as long as the notice is worth telling; a computer that just woke has no network for a moment.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;
use web_push_native::{Auth, encrypt};

use crate::devices::{self, Device};
use crate::key::Key;

/// A notice is worth telling this long: the carrier keeps it as long for a device that's off, and it's tried as long.
const WORTH: Duration = Duration::from_secs(12 * 3600);
/// Between tries; the last again and again.
const WAITS: [u64; 6] = [5, 30, 120, 600, 1800, 1800];
/// One that grew is sent again when it hasn't grown for this long.
const SETTLES: Duration = Duration::from_secs(20);

/// A notice for a device's screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// The same one again takes its place on the screen.
    pub tag: String,
    pub title: String,
    pub body: String,
    /// Where it opens, in Fusion (`/inbox?id=4`).
    pub link: String,
    pub kind: String,
    /// It was sent before and grew: put in its place without a sound.
    pub again: bool,
}

fn cut(t: &str, most: usize) -> String {
    if t.chars().count() <= most {
        return t.to_string();
    }
    let short: String = t.chars().take(most.saturating_sub(1)).collect();
    format!("{}…", short.trim_end())
}

/// What the device gets: Declarative Web Push (Safari shows it by itself, even with the page's worker gone), which
/// Fusion's worker (`web/public/notify-sw.js`) reads in other browsers. Well under the 4,096 bytes a carrier takes.
fn message(n: &Note, origin: &str) -> String {
    let path = if n.link.starts_with('/') && !n.link.starts_with("//") {
        n.link.as_str()
    } else {
        "/"
    };
    json!({
        "web_push": 8030,
        "notification": {
            "title": cut(&n.title, 120),
            "body": cut(&n.body, 400),
            "navigate": format!("{origin}{}", cut(path, 300)),
            "tag": n.tag,
            "silent": n.again,
            "data": {"link": cut(path, 300), "kind": n.kind},
        },
    })
    .to_string()
}

/// What came of a try.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Came {
    Taken,
    /// The carrier has no such device any more.
    Gone,
    /// Worth trying again (after so many seconds, when the carrier said), and what went wrong.
    Later(Option<u64>, String),
    /// Trying again would be the same.
    Refused(String),
}

/// Seconds since 1970.
pub(crate) fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// One notice sent to one device.
pub fn send(home: &Path, d: &Device, n: &Note) -> Came {
    let bad = |m: &str| Came::Refused(m.to_string());
    let (who, carrier) = match devices::carrier(&d.endpoint) {
        Ok(c) => c,
        Err(e) => return Came::Refused(e),
    };
    let key = match Key::of(home) {
        Ok(k) => k,
        Err(e) => return Came::Later(None, e),
    };
    let public = devices::bytes(&d.p256dh).and_then(|k| p256::PublicKey::from_sec1_bytes(&k).ok());
    let auth = devices::bytes(&d.auth).and_then(|a| Auth::try_from(a.as_slice()).ok());
    let (Some(public), Some(auth)) = (public, auth) else {
        return bad(
            "what this device gave to lock its notices with can't be read: turn them on again there",
        );
    };
    let locked = match encrypt(message(n, &d.origin).into_bytes(), &public, &auth) {
        Ok(b) => b,
        Err(_) => {
            return bad("the notice couldn't be locked for this device: turn them on again there");
        }
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(20)))
        // (a carrier has no reason to send this computer elsewhere)
        .max_redirects(0)
        .user_agent("Fusion")
        .build()
        .into();
    let topic: String = n
        .tag
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(32)
        .collect();
    let sent = agent
        .post(&d.endpoint)
        .header("TTL", WORTH.as_secs().to_string())
        .header("Urgency", "high")
        .header("Topic", topic)
        .header("Content-Encoding", "aes128gcm")
        .header("Content-Type", "application/notification+json")
        .header("Authorization", key.authorization(&carrier, now() as u64))
        .send(&locked[..]);
    let mut r = match sent {
        Ok(r) => r,
        Err(e) => return Came::Later(None, format!("{who} couldn't be reached: {e}")),
    };
    let status = r.status().as_u16();
    let after = r
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|s| s.min(3600));
    match status {
        200..=299 => Came::Taken,
        404 | 410 => Came::Gone,
        429 | 500..=599 => Came::Later(after, format!("{who} is busy (it answered {status})")),
        _ => {
            let said = r.body_mut().read_to_string().unwrap_or_default();
            Came::Refused(format!(
                "{who} refused it ({status}{})",
                match cut(said.trim(), 160) {
                    s if s.is_empty() => s,
                    s => format!(": {s}"),
                }
            ))
        }
    }
}

/// What came of it kept with the device, for the page and the next time.
pub fn noted(home: &Path, id: &str, came: &Came) {
    let kept = devices::change(home, |k| {
        if let Some(d) = k.devices.iter_mut().find(|d| d.id == id) {
            match came {
                Came::Taken => {
                    (d.told, d.problem, d.gone) = (Some(now()), None, false);
                }
                Came::Gone => {
                    d.gone = true;
                    d.problem = Some(
                        "It stopped taking notices: Fusion was deleted there, or its notices were turned off".into(),
                    );
                }
                Came::Later(_, why) | Came::Refused(why) => d.problem = Some(why.clone()),
            }
        }
    });
    if let Err(e) = kept {
        fusion_reads::logs::warning(&format!("push: {e}"));
    }
}

struct Job {
    home: PathBuf,
    note: Note,
    /// The devices it's still to go to; None: each one, once it's due.
    to: Option<Vec<String>>,
    due: Instant,
    until: Instant,
    tries: usize,
}

static QUEUE: LazyLock<Mutex<Option<Sender<Job>>>> = LazyLock::new(|| Mutex::new(None));

/// The notice sent to every device, soon (returns at once).
pub fn queue(home: &Path, note: Note) {
    let now = Instant::now();
    let job = Job {
        home: home.to_path_buf(),
        due: if note.again { now + SETTLES } else { now },
        until: now + WORTH,
        note,
        to: None,
        tries: 0,
    };
    let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if q.is_none() {
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("push".into())
            .spawn(move || work(&rx));
        match spawned {
            Ok(_) => *q = Some(tx),
            Err(e) => {
                fusion_reads::logs::warning(&format!("push: notices can't be sent: {e}"));
                return;
            }
        }
    }
    if let Some(tx) = q.as_ref()
        && tx.send(job).is_err()
    {
        // (its thread is gone: the next one starts another)
        *q = None;
    }
}

/// A job joins the ones waiting: one that grew takes the place of its earlier self that's still waiting to be sent.
fn join(waiting: &mut Vec<Job>, mut new: Job) {
    if let Some(i) = waiting
        .iter()
        .position(|j| j.note.tag == new.note.tag && j.home == new.home)
    {
        let old = waiting.remove(i);
        // never told yet: this one is the first they hear of it, sound and all
        new.note.again = new.note.again && old.note.again;
    }
    waiting.push(new);
}

fn work(rx: &Receiver<Job>) {
    let mut waiting: Vec<Job> = Vec::new();
    loop {
        let now = Instant::now();
        let next = waiting.iter().map(|j| j.due).min();
        let came = match next {
            Some(at) => rx.recv_timeout(at.saturating_duration_since(now)),
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match came {
            Ok(j) => join(&mut waiting, j),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        while let Ok(j) = rx.try_recv() {
            join(&mut waiting, j);
        }
        let now = Instant::now();
        let (ready, rest): (Vec<Job>, Vec<Job>) = waiting.into_iter().partition(|j| j.due <= now);
        waiting = rest;
        waiting.extend(ready.into_iter().filter_map(deliver));
    }
}

/// One try at each device it's still to go to; what's left to do, if anything.
fn deliver(mut j: Job) -> Option<Job> {
    let kept = devices::load(&j.home);
    let mut left = Vec::new();
    let mut wait = WAITS[j.tries.min(WAITS.len() - 1)];
    for d in &kept.devices {
        if d.gone || j.to.as_ref().is_some_and(|to| !to.contains(&d.id)) {
            continue;
        }
        let came = send(&j.home, d, &j.note);
        noted(&j.home, &d.id, &came);
        match came {
            Came::Taken => {}
            Came::Later(after, why) => {
                fusion_reads::logs::info(&format!("push: {}: {why}; trying again", d.name));
                wait = wait.max(after.unwrap_or(0));
                left.push(d.id.clone());
            }
            Came::Gone => {
                fusion_reads::logs::info(&format!("push: {} takes no more notices", d.name));
            }
            Came::Refused(why) => {
                fusion_reads::logs::warning(&format!("push: {}: {why}", d.name));
            }
        }
    }
    j.tries += 1;
    j.due = Instant::now() + Duration::from_secs(wait);
    (!left.is_empty() && j.due < j.until).then_some(Job {
        to: Some(left),
        ..j
    })
}
