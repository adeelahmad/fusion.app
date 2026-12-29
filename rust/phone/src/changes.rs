//! Changes made while the computer couldn't be reached (ADR-156): told in their order once it answers, each under an id
//! of its own, so one whose answer got lost on the way counts once.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use serde::{Deserialize, Serialize};

use crate::client::{Client, Problem};
use crate::now_ms;
use crate::page::Tell;
use crate::screens;
use crate::store::Folder;

pub(crate) const FILE: &str = "changes.json";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Change {
    id: String,
    /// When it was made (ms).
    at: i64,
    tell: Tell,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct List {
    waiting: Vec<Change>,
    /// Those Fusion wouldn't take, in its words, until they've been shown.
    refused: Vec<String>,
}

/// What became of a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Told {
    Done,
    /// It waits on this device.
    Waits,
}

/// One sender at a time in this process.
static SENDING: Mutex<()> = Mutex::new(());

fn new_id() -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{nanos:x}-{:x}", N.fetch_add(1, Ordering::Relaxed))
}

fn one_by_one(t: &Tell, into: &mut Vec<Tell>) {
    match t {
        Tell::All(all) => all.iter().for_each(|t| one_by_one(t, into)),
        t => into.push(t.clone()),
    }
}

/// Tell Fusion a change, or keep it until it can be told. What waits already goes first, so the order stays.
pub fn tell(folder: &Folder, c: &Client<'_>, t: &Tell) -> Result<Told, Problem> {
    let mut all = Vec::new();
    one_by_one(t, &mut all);
    let mut left: Vec<Change> = all
        .into_iter()
        .map(|tell| Change {
            id: new_id(),
            at: now_ms(),
            tell,
        })
        .collect();
    let behind = waiting(folder) > 0 && send(folder, c) == Err(Problem::Unreachable);
    while !behind && !left.is_empty() {
        match screens::tell_once(c, &left[0].tell, &left[0].id, true) {
            Ok(()) => drop(left.remove(0)),
            Err(Problem::Unreachable) => break,
            Err(e) => return Err(e),
        }
    }
    if left.is_empty() {
        // (the keyboard's menu as it is now, not at the next sync)
        if matches!(t, Tell::Call { path, .. } if path.starts_with("template"))
            && let Ok(all) = c.templates()
        {
            folder.set_templates(&all).map_err(Problem::Said)?;
        }
        return Ok(Told::Done);
    }
    folder
        .edit(FILE, |l: &mut List| {
            for c in left {
                // (the same button pressed twice, since the screen can't show that it's done)
                if l.waiting.last().is_none_or(|w| w.tell != c.tell) {
                    l.waiting.push(c);
                }
            }
        })
        .map_err(Problem::Said)?;
    Ok(Told::Waits)
}

/// How many changes wait.
pub fn waiting(folder: &Folder) -> usize {
    folder.read::<List>(FILE).map_or(0, |l| l.waiting.len())
}

/// Tell Fusion all that waits: how many it was told. One it won't take is put aside ([`refused`]) and the rest go on.
pub fn send(folder: &Folder, c: &Client<'_>) -> Result<usize, Problem> {
    let _one = SENDING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut told = 0;
    while let Some(next) = folder
        .read::<List>(FILE)
        .and_then(|l| l.waiting.into_iter().next())
    {
        let why = match screens::tell_once(c, &next.tell, &next.id, false) {
            Ok(()) => {
                told += 1;
                None
            }
            Err(Problem::Said(why)) => Some(why),
            Err(e) => return Err(e),
        };
        folder
            .edit(FILE, |l: &mut List| {
                l.waiting.retain(|w| w.id != next.id);
                l.refused.extend(why);
            })
            .map_err(Problem::Said)?;
    }
    Ok(told)
}

/// Paired anew, maybe with another Fusion: what waited was meant for the one before, and it's said that it didn't go.
pub(crate) fn start_over(folder: &Folder) -> Result<(), String> {
    match waiting(folder) {
        0 => Ok(()),
        n => folder.edit(FILE, |l: &mut List| {
            l.waiting.clear();
            l.refused.push(format!(
                "{} made on this device before it was paired again {} sent.",
                crate::when::count(n as u64, "change"),
                if n == 1 { "wasn't" } else { "weren't" }
            ));
        }),
    }
}

/// Why changes made on this device weren't taken, each told once.
pub fn refused(folder: &Folder) -> Vec<String> {
    let some = |l: List| !l.refused.is_empty();
    if !folder.read::<List>(FILE).is_some_and(some) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let _ = folder.edit(FILE, |l: &mut List| out = std::mem::take(&mut l.refused));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{account, fake, say};
    use serde_json::{Value, json};
    use std::sync::atomic::AtomicU16;

    fn named(name: &str) -> Tell {
        Tell::call("PATCH", "meta?id=1".into(), json!({"title": name}))
    }

    #[test]
    fn changes_wait_in_order_and_count_once() {
        let d = tempfile::tempdir().unwrap();
        let f = Folder::new(d.path());
        let status = AtomicU16::new(0);
        // Fusion: each id counts once
        let did: Mutex<Vec<(String, String)>> = Mutex::default();
        let h = fake(|c| {
            let v: Value = serde_json::from_slice(c.body.as_deref().unwrap_or(b"{}")).unwrap();
            let once = c.url.split("_once=").nth(1).unwrap().to_string();
            let what = v["title"].as_str().unwrap_or("?").to_string();
            match status.load(Ordering::Relaxed) {
                0 => return Err("no route".into()),
                _ if what == "bad" => return say(400, &json!({"error": "No such file."})),
                _ => {}
            }
            let mut did = did.lock().unwrap();
            if !did.iter().any(|(id, _)| *id == once) {
                did.push((once, what));
            }
            // its answer gets lost on the way
            if status.load(Ordering::Relaxed) == 1 {
                return Err("reset".into());
            }
            say(200, &json!({"ok": true}))
        });
        let a = account();
        let c = Client::new(&h, &a, "t");
        assert_eq!(tell(&f, &c, &named("one")), Ok(Told::Waits));
        assert_eq!(
            tell(&f, &c, &named("one")),
            Ok(Told::Waits),
            "pressed twice"
        );
        let two = Tell::All(vec![named("two"), named("bad"), named("three")]);
        assert_eq!(tell(&f, &c, &two), Ok(Told::Waits));
        assert_eq!(waiting(&f), 4);
        assert_eq!(send(&f, &c), Err(Problem::Unreachable));

        status.store(1, Ordering::Relaxed);
        assert_eq!(send(&f, &c), Err(Problem::Unreachable));
        assert_eq!(waiting(&f), 4, "nobody said it arrived");
        status.store(200, Ordering::Relaxed);
        // a new one goes after those that wait
        assert_eq!(tell(&f, &c, &named("four")), Ok(Told::Done));
        let names: Vec<String> = did.lock().unwrap().iter().map(|(_, n)| n.clone()).collect();
        assert_eq!(names, ["one", "two", "three", "four"]);
        assert_eq!(waiting(&f), 0);
        assert_eq!(refused(&f), ["No such file."]);
        assert!(refused(&f).is_empty());
        // while it's there, a refusal is said at once and nothing waits
        assert!(matches!(tell(&f, &c, &named("bad")), Err(Problem::Said(_))));
        assert_eq!(waiting(&f), 0);
    }
}
