//! What an agent saw, said and did, in `<home>/agents/<workflow>.json`: its page's history, what to take back, and
//! what it needn't look at again.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const FOLDER: &str = "agents";
/// How much is remembered.
const TIMES: usize = 100;
const SEEN: usize = 2000;

/// One thing it did, and where it is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Did {
    /// `todo`, `note`, `draft`, `event` or `tag`.
    pub what: String,
    /// Its id there; a tag's is `x12 the tag`.
    pub id: String,
    pub words: String,
    pub href: String,
    /// Why it wasn't done.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub undone: bool,
}

/// One time it worked.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Time {
    pub run: String,
    pub at: f64,
    pub title: String,
    pub message: String,
    /// How many new things it looked at.
    pub things: usize,
    /// Tried out: nothing was done; `would` says what would have been.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub trial: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub would: Vec<String>,
    /// It waits for a yes, or waited for one that didn't come.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub asked: bool,
    /// What it wasn't shown, since it gives an AI orders.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<String>,
    pub did: Vec<Did>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// Nothing older than this is new to it.
    pub since: f64,
    /// When it last looked.
    pub looked: f64,
    pub seen: Vec<String>,
    /// Times in a row it looked and got no answer, and when the last one was: it waits longer each time.
    #[serde(skip_serializing_if = "is_zero")]
    pub tries: u32,
    #[serde(skip_serializing_if = "is_no_time")]
    pub tried: f64,
    /// The note its notes go in.
    pub note: String,
    /// The newest last.
    pub times: Vec<Time>,
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde hands a reference")]
fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde hands a reference")]
fn is_no_time(t: &f64) -> bool {
    *t == 0.0
}

static FILES: Mutex<()> = Mutex::new(());

fn path(home: &Path, id: &str) -> PathBuf {
    home.join(FOLDER).join(format!("{id}.json"))
}

pub fn load(home: &Path, id: &str) -> Kept {
    fusion_crypt::door::read_to_string(path(home, id))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Changes what's kept of one, under the lock.
pub fn change<T>(home: &Path, id: &str, f: impl FnOnce(&mut Kept) -> T) -> Result<T, String> {
    let _held = FILES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut k = load(home, id);
    let out = f(&mut k);
    let over = k.times.len().saturating_sub(TIMES);
    k.times.drain(..over);
    let over = k.seen.len().saturating_sub(SEEN);
    k.seen.drain(..over);
    let failed = |e: std::io::Error| format!("The agent's history wasn't saved: {e}");
    let p = path(home, id);
    std::fs::create_dir_all(home.join(FOLDER)).map_err(failed)?;
    let part = p.with_extension("part");
    let text = serde_json::to_string(&k).map_err(|e| e.to_string())?;
    fusion_crypt::door::put(&part, text).map_err(failed)?;
    std::fs::rename(&part, &p).map_err(failed)?;
    Ok(out)
}

pub fn forget(home: &Path, id: &str) {
    let _held = FILES.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = std::fs::remove_file(path(home, id));
}

impl Kept {
    /// This run's own line, the last one or a new one.
    pub fn time(&mut self, run: &str, at: f64) -> &mut Time {
        let i = match self.times.iter().position(|t| t.run == run) {
            Some(i) => i,
            None => {
                self.times.push(Time {
                    run: run.into(),
                    at,
                    ..Time::default()
                });
                self.times.len() - 1
            }
        };
        &mut self.times[i]
    }

    pub fn see(&mut self, keys: impl IntoIterator<Item = String>) {
        let have: HashSet<String> = self.seen.iter().cloned().collect();
        self.seen
            .extend(keys.into_iter().filter(|k| !have.contains(k)));
    }

    /// Whether it should rest before it tries again: 10 minutes after one try that got no answer, then twice as long
    /// each time, up to six hours.
    pub fn resting(&self, now: f64) -> bool {
        self.tries > 0
            && now - self.tried < (300.0 * f64::from(1 << self.tries.min(7))).min(21_600.0)
    }

    /// From when things are looked for: a day before the last look, for what took a while to be read; never from
    /// before it was turned on, and never more than a week.
    pub fn from(&self, now: f64) -> f64 {
        let last = if self.looked > 0.0 {
            self.looked
        } else {
            now - 86_400.0
        };
        (last - 86_400.0).max(self.since).max(now - 7.0 * 86_400.0)
    }
}

/// The notes agents wrote, by their refs: nothing an agent looks at.
pub fn notes(home: &Path) -> HashSet<String> {
    let mut out = HashSet::new();
    for e in std::fs::read_dir(home.join(FOLDER))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_suffix(".json") else {
            continue;
        };
        let k = load(home, id);
        out.insert(k.note);
        out.extend(
            k.times
                .into_iter()
                .flat_map(|t| t.did)
                .filter(|d| d.what == "note")
                .map(|d| d.id),
        );
    }
    out
}

/// What it was shown, out of a step's output: the things by their marks, and the keys to remember.
pub fn shown(seen: &Value) -> (serde_json::Map<String, Value>, Vec<String>) {
    let things = seen["things"].as_object().cloned().unwrap_or_default();
    let held = seen["held"].as_array().into_iter().flatten();
    let keys = things
        .values()
        .filter_map(|t| t["key"].as_str())
        .chain(held.filter_map(|h| h[0].as_str()))
        .map(str::to_string)
        .collect();
    (things, keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers() {
        let home = std::env::temp_dir().join(format!("agents-kept-{}", std::process::id()));
        let day = 86_400.0;
        change(&home, "agent-a", |k| {
            k.since = 100.0 * day;
            k.see(["email:1".into(), "email:1".into(), "email:2".into()]);
            k.note = "x1".into();
            k.time("r1", 5.0).did.push(Did {
                what: "note".into(),
                id: "x2".into(),
                ..Did::default()
            });
            k.time("r1", 6.0).title = "Hello".into();
        })
        .unwrap();
        let k = load(&home, "agent-a");
        assert_eq!((k.times.len(), k.times[0].at), (1, 5.0));
        assert!(notes(&home).contains("x2") && notes(&home).contains("x1"));
        assert_eq!(
            k.from(100.5 * day),
            100.0 * day,
            "not from before it was on"
        );
        let mut k = k;
        k.looked = 110.0 * day;
        assert_eq!(k.from(111.0 * day), 109.0 * day);
        (k.tries, k.tried) = (1, 1000.0);
        assert!(k.resting(1599.0) && !k.resting(1600.0));
        k.tries = 20;
        assert!(k.resting(22_000.0) && !k.resting(22_600.0));
        assert_eq!(k.from(130.0 * day), 123.0 * day, "off for long: a week");
        change(&home, "agent-a", |k| {
            for n in 0..300 {
                k.time(&format!("n{n}"), 0.0);
            }
        })
        .unwrap();
        assert_eq!(load(&home, "agent-a").times.len(), TIMES);
        forget(&home, "agent-a");
        assert_eq!(load(&home, "agent-a"), Kept::default());
        let _ = std::fs::remove_dir_all(&home);
    }
}
