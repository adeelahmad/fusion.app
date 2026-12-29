//! What Fusion answered before, kept on this device and shown when the computer can't be reached (ADR-156).
//!
//! Only the app has this folder, not its keyboard. It holds what the app's screens asked for and small pictures, the
//! least used going first once it's full, and it's emptied when the device is paired anew or isn't paired any more.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime};

use crate::when::Clock;

/// The most it holds.
pub const MOST: u64 = 200 * 1024 * 1024;
/// A bigger answer isn't kept.
const BIGGEST: usize = 4 * 1024 * 1024;
/// How long after a computer didn't answer the kept answers come at once, without asking it again.
const LEFT_ALONE: Duration = Duration::from_secs(15);
/// How many new answers between two looks at the folder's size.
const LOOK_AFTER: u32 = 40;

pub struct Kept {
    dir: PathBuf,
    most: u64,
    away: Mutex<Option<Instant>>,
    new: AtomicU32,
}

/// Whether what a call answers is worth keeping. A job's progress and a file on its way aren't; the clipboard history
/// is kept elsewhere, and only while Fusion allows it. A conversation is gone once it ends, and whether
/// Fusion has a file is asked each time.
fn keeps(path: &str) -> bool {
    let call = path.split('?').next().unwrap_or_default();
    !matches!(
        call,
        "hello" | "job" | "changes" | "clips" | "clip" | "talk" | "known"
    )
}

/// FNV-1a, twice over, as a file's name. (The call itself stands in the file, so two that meet are told apart.)
pub(crate) fn name(path: &str) -> String {
    let hash = |start: u64| {
        path.bytes().fold(start, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
    };
    let a = hash(0xcbf2_9ce4_8422_2325);
    format!("{a:016x}{:016x}", hash(a))
}

impl Kept {
    /// `whose`: the pairing the answers belong to. Another's are taken away.
    pub fn new(dir: &Path, whose: &str) -> Kept {
        let k = Kept {
            dir: dir.into(),
            most: MOST,
            away: Mutex::new(None),
            new: AtomicU32::new(0),
        };
        let mark = dir.join("whose");
        if fs::read_to_string(&mark).ok().as_deref() != Some(whose) {
            k.clear();
            let _ = fs::create_dir_all(dir);
            let _ = fs::write(&mark, whose);
        }
        k
    }

    /// Everything goes.
    pub fn clear(&self) {
        let _ = fs::remove_dir_all(&self.dir);
    }

    /// The computer didn't answer a moment ago.
    pub fn is_away(&self) -> bool {
        self.since().is_some()
    }

    fn since(&self) -> Option<Instant> {
        *self
            .away
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Ask the computer the next time, however short ago it didn't answer.
    pub fn ask_again(&self) {
        let mut a = self
            .away
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *a = a.and_then(|_| Instant::now().checked_sub(LEFT_ALONE));
    }

    /// Whether the computer answered just now.
    pub fn heard(&self, answered: bool) {
        *self
            .away
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = (!answered).then(Instant::now);
    }

    /// The answer kept, without asking: the computer was away just now.
    pub(crate) fn at_once(&self, path: &str) -> Option<(i64, Vec<u8>)> {
        self.since().filter(|a| a.elapsed() < LEFT_ALONE)?;
        self.get(path)
    }

    /// What was answered last, and when (ms).
    pub(crate) fn get(&self, path: &str) -> Option<(i64, Vec<u8>)> {
        let at = self.dir.join(name(path));
        let mut whole = fs::read(&at).ok()?;
        let end = whole.iter().position(|b| *b == b'\n')?;
        let body = whole.split_off(end + 1);
        let head = std::str::from_utf8(&whole[..end]).ok()?;
        let (when, of) = head.split_once(' ')?;
        if of != path {
            return None;
        }
        // (used now: it's among the last to go)
        if let Ok(f) = fs::File::options().append(true).open(&at) {
            let _ = f.set_modified(SystemTime::now());
        }
        Some((when.parse().ok()?, body))
    }

    /// Everything kept: the call and its answer.
    pub(crate) fn each(&self, mut f: impl FnMut(&str, &[u8])) {
        for file in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            if file.file_name() == "whose" {
                continue;
            }
            let Ok(whole) = fs::read(file.path()) else {
                continue;
            };
            let Some(end) = whole.iter().position(|b| *b == b'\n') else {
                continue;
            };
            if let Ok(head) = std::str::from_utf8(&whole[..end])
                && let Some((_, call)) = head.split_once(' ')
            {
                f(call, &whole[end + 1..]);
            }
        }
    }

    pub(crate) fn put(&self, path: &str, body: &[u8], now: i64) {
        if !keeps(path) || body.len() > BIGGEST || path.contains('\n') {
            return;
        }
        let at = self.dir.join(name(path));
        // (two threads may keep the same one)
        let n = self.new.fetch_add(1, Ordering::Relaxed);
        let part = self.dir.join(format!("{}.{n}.part", name(path)));
        let mut whole = format!("{now} {path}\n").into_bytes();
        whole.extend_from_slice(body);
        // (a full disk costs only what's shown offline)
        let _ = fs::write(&part, whole)
            .and_then(|()| fs::rename(&part, &at))
            .or_else(|_| fs::remove_file(&part));
        if n.is_multiple_of(LOOK_AFTER) {
            self.make_room();
        }
    }

    /// Fusion says it isn't there any more, or isn't for this device.
    pub(crate) fn forget(&self, path: &str) {
        let _ = fs::remove_file(self.dir.join(name(path)));
    }

    fn make_room(&self) {
        let mut all: Vec<(SystemTime, u64, PathBuf)> = fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|f| f.file_name() != "whose")
            .filter_map(|f| {
                let m = f.metadata().ok()?;
                Some((m.modified().ok()?, m.len(), f.path()))
            })
            .collect();
        let mut size: u64 = all.iter().map(|(_, n, _)| n).sum();
        all.sort();
        for (_, n, p) in all {
            if size <= self.most {
                break;
            }
            if fs::remove_file(p).is_ok() {
                size -= n;
            }
        }
    }
}

/// The line on top of a screen while the computer is away. `old`: from when what's shown is, if it's from here (ms);
/// `waiting`: how much is still to be sent.
pub fn notice(away: bool, old: Option<i64>, waiting: usize, clock: &Clock) -> Option<String> {
    if !away && old.is_none() {
        return None;
    }
    let mut line = String::from("Your computer isn't connected.");
    if let Some(at) = old {
        let at = at as f64 / 1000.0;
        let now = clock.now as f64;
        let (day, _) = clock.day_of(now);
        if at >= day as f64 {
            line.push_str(&format!(" Showing what was saved at {}.", clock.time(at)));
        } else {
            line.push_str(&format!(" Showing what was saved on {}.", clock.day(at)));
        }
    }
    match waiting {
        0 => {}
        1 => line.push_str(" 1 change waits to be sent."),
        n => line.push_str(&format!(" {n} changes wait to be sent.")),
    }
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{account, fake, say};
    use crate::client::{Client, Problem};
    use serde_json::json;
    use std::sync::atomic::AtomicU16;

    #[test]
    fn what_was_seen_is_there_without_the_computer() {
        let d = tempfile::tempdir().unwrap();
        let k = Kept::new(&d.path().join("kept"), "p1");
        let status = AtomicU16::new(200);
        let h = fake(|_| match status.load(Ordering::Relaxed) {
            0 => Err("no route".into()),
            200 => say(200, &json!({"n": 1})),
            s => say(s, &json!({"error": "no"})),
        });
        let a = account();
        let ask = |path: &str| {
            let c = Client::new(&h, &a, "t").keeping(&k);
            c.json("GET", path, None)
                .map(|v| (v["n"].as_i64(), c.old()))
        };
        assert_eq!(ask("item?id=1").unwrap(), (Some(1), None));
        assert!(!k.is_away());

        status.store(0, Ordering::Relaxed);
        let (n, old) = ask("item?id=1").unwrap();
        assert!(n == Some(1) && old.is_some() && k.is_away());
        assert_eq!(ask("item?id=2"), Err(Problem::Unreachable));
        // it isn't asked again for each part of a screen
        let asked = h.1.lock().unwrap().len();
        ask("item?id=1").unwrap();
        assert_eq!(h.1.lock().unwrap().len(), asked);
        // until someone pulls the screen down
        status.store(200, Ordering::Relaxed);
        k.ask_again();
        assert_eq!(ask("item?id=1").unwrap(), (Some(1), None));
        assert!(!k.is_away());

        // what Fusion refuses is never shown from here
        status.store(403, Ordering::Relaxed);
        assert!(matches!(ask("item?id=1"), Err(Problem::Said(_))));
        status.store(0, Ordering::Relaxed);
        assert_eq!(ask("item?id=1"), Err(Problem::Unreachable));

        // not paired any more: all of it goes
        status.store(200, Ordering::Relaxed);
        k.ask_again();
        ask("item?id=1").unwrap();
        ask("item?id=3").unwrap();
        status.store(401, Ordering::Relaxed);
        assert_eq!(ask("item?id=3"), Err(Problem::Unpaired));
        assert!(k.get("item?id=1").is_none());
    }

    #[test]
    fn it_says_what_is_shown() {
        let clock = Clock {
            now: 1_716_236_000,
            offset: |_| 3600,
        };
        let say = |away, old, n| notice(away, old, n, &clock);
        assert_eq!(say(false, None, 2), None);
        assert_eq!(
            say(true, Some(1_716_210_300_000), 3).unwrap(),
            "Your computer isn't connected. Showing what was saved at 14:05. 3 changes wait to be sent."
        );
        assert_eq!(
            say(true, Some(1_716_000_000_000), 0).unwrap(),
            "Your computer isn't connected. Showing what was saved on 18 May 2024."
        );
        assert_eq!(
            say(true, None, 0).unwrap(),
            "Your computer isn't connected."
        );
    }

    #[test]
    fn it_belongs_to_one_pairing_and_stays_small() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("kept");
        let mut k = Kept::new(&dir, "p1");
        k.put("a", b"x", 5);
        assert_eq!(Kept::new(&dir, "p1").get("a"), Some((5, b"x".to_vec())));
        assert_eq!(Kept::new(&dir, "p2").get("a"), None);
        // the clipboard and a job's progress aren't kept
        k = Kept::new(&dir, "p2");
        k.put("clips?q=", b"x", 5);
        k.put("job?id=1", b"x", 5);
        assert!(k.get("clips?q=").is_none() && k.get("job?id=1").is_none());
        // the ones used longest ago go first
        k.most = 3000;
        for n in 0..4 {
            k.put(&format!("b{n}"), &[b'x'; 900], 5);
            std::thread::sleep(Duration::from_millis(20));
        }
        k.get("b0").unwrap();
        k.make_room();
        assert!(k.get("b0").is_some() && k.get("b3").is_some());
        assert!(k.get("b1").is_none());
    }
}
