//! Which computer is in charge, when one takes another's place (ADR-156).
//!
//! A computer restored from a backup has the identity of the one it replaces: its nodes and devices know it at once.
//! The lost one may only have been asleep, though, and wake up. So each takeover raises a number that goes with
//! every message between nodes (`turn: [number, id]`), and a machine that has heard a number refuses the ones before
//! it, for good (`<home>/coordinator.json`). The one refused is told the number (`newer`), and stops giving out work.
//!
//! - A takeover is always someone's own act (a restore they started, or a press of a button), never automatic: a
//!   computer asleep and a computer lost look the same from outside.
//! - Two takeovers from one backup reach the same number. Their ids decide, the same way on every machine.
//! - The number is as trustworthy as the message it's in: the link proves the sender's key ([`crate::peer`]).
//! - No number is sent before the first takeover, so nothing changes for a Fusion that never had one.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use fusion_config::{PyError, Result};
use fusion_reads::py::{int, s};
use pycompat::{Dict, Py};
use serde::{Deserialize, Serialize};

use crate::sandboxes::{lock, new_id};

pub const FILE: &str = "coordinator.json";

/// A takeover. The later one is the greater: by number, then by id.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Turn {
    pub n: u64,
    pub id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Written {
    /// This machine's own.
    mine: Turn,
    /// A later one of this same identity: another computer took this one's place.
    #[serde(skip_serializing_if = "Option::is_none")]
    newer: Option<Turn>,
    /// The latest heard from each node.
    heard: BTreeMap<String, Turn>,
}

/// What a home knows of who is in charge.
pub struct Turns {
    file: PathBuf,
    now: Mutex<Written>,
}

impl Turns {
    pub fn of(home: &Path) -> Arc<Turns> {
        static ALL: OnceLock<Mutex<HashMap<PathBuf, Arc<Turns>>>> = OnceLock::new();
        let mut all = lock(ALL.get_or_init(Mutex::default));
        all.entry(home.to_path_buf())
            .or_insert_with(|| Arc::new(Turns::read(home)))
            .clone()
    }

    fn read(home: &Path) -> Turns {
        let file = home.join(FILE);
        let now = std::fs::read(&file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Turns {
            file,
            now: Mutex::new(now),
        }
    }

    /// On the disk before anything is answered: a restart forgets nothing.
    fn write(&self, now: &mut Written, next: Written) -> std::io::Result<()> {
        let b = serde_json::to_vec_pretty(&next).map_err(std::io::Error::other)?;
        fusion_config::vault::write_disk(&self.file, &b, true)?;
        *now = next;
        Ok(())
    }

    /// This computer takes over: its number is above every one it knows of.
    pub fn take_over(&self) -> std::io::Result<Turn> {
        let mut now = lock(&self.now);
        let last = now
            .newer
            .as_ref()
            .map_or(now.mine.n, |t| t.n.max(now.mine.n));
        let mine = Turn {
            n: last + 1,
            id: new_id(),
        };
        let next = Written {
            mine: mine.clone(),
            newer: None,
            heard: now.heard.clone(),
        };
        self.write(&mut now, next)?;
        Ok(mine)
    }

    pub fn mine(&self) -> Turn {
        lock(&self.now).mine.clone()
    }

    /// Another computer took this one's place.
    pub fn replaced(&self) -> bool {
        lock(&self.now).newer.is_some()
    }

    /// The latest takeover heard from a node.
    pub fn of_node(&self, node: &str) -> Turn {
        lock(&self.now).heard.get(node).cloned().unwrap_or_default()
    }

    /// What a node's changes were read up to is another count after its takeover: the feed starts again.
    pub fn feed(&self, node: &str) -> String {
        let t = self.of_node(node);
        if t.n == 0 {
            node.to_string()
        } else {
            format!("{node}#{}.{}", t.n, t.id)
        }
    }

    /// This machine's number, on a message of its own.
    pub fn mark(&self, msg: &mut Dict) {
        let t = self.mine();
        if t.n > 0 {
            msg.insert(s("turn"), wire(&t));
        }
    }

    /// A message from a node: Err when it's from a computer that another one replaced, with what to answer it.
    pub fn hear(&self, node: &str, msg: &Dict) -> std::result::Result<(), Dict> {
        if let Some(t) = msg.get_str("newer").and_then(read_wire) {
            self.told(t);
        }
        let t = msg.get_str("turn").and_then(read_wire).unwrap_or_default();
        let mut now = lock(&self.now);
        let last = now.heard.get(node).cloned().unwrap_or_default();
        if t == last {
            return Ok(());
        }
        let refuse = |why: &str, newer: Option<&Turn>| {
            let mut out = Dict::new();
            out.insert(s("error"), s(why));
            if let Some(t) = newer {
                out.insert(s("newer"), wire(t));
            }
            Err(out)
        };
        if t < last {
            return refuse(REPLACED, Some(&last));
        }
        let mut next = now.clone();
        next.heard.insert(node.to_string(), t);
        if let Err(e) = self.write(&mut now, next) {
            return refuse(&format!("its disk: {e}"), None);
        }
        Ok(())
    }

    /// A later number of this computer's own identity: it was replaced.
    pub fn told(&self, t: Turn) {
        let mut now = lock(&self.now);
        if t <= now.mine || now.newer.as_ref().is_some_and(|n| t <= *n) {
            return;
        }
        eprintln!("node: {REPLACED}");
        let next = Written {
            newer: Some(t),
            ..now.clone()
        };
        if let Err(e) = self.write(&mut now, next.clone()) {
            // known until the next start, and told again then
            eprintln!("node: {}: {e}", self.file.display());
            *now = next;
        }
    }

    /// Err once another computer took over: this one gives out no work.
    pub fn in_charge(&self) -> Result<()> {
        if self.replaced() {
            return Err(PyError::new("Replaced", REPLACED));
        }
        Ok(())
    }
}

pub const REPLACED: &str = "another computer took over from this one, so this one gives out no more work. If that's a \
                            mistake, press Take over on its Nodes page";

/// A home restored onto a computer that is now in charge.
pub fn take_over(home: &Path) -> std::io::Result<Turn> {
    Turns::of(home).take_over()
}

fn wire(t: &Turn) -> Py {
    Py::List(vec![int(t.n as i64), s(&t.id)])
}

fn read_wire(v: &Py) -> Option<Turn> {
    let Py::List(l) = v else {
        return None;
    };
    let n = match l.first()? {
        Py::Int(i) => num_traits::ToPrimitive::to_u64(i)?,
        _ => return None,
    };
    let id = l.get(1)?.str_value()?;
    (n < 1 << 53 && crate::sandboxes::hex_id(id, 16)).then(|| Turn { n, id: id.into() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fusion-turn-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A message of `from`, heard by `by`; what `by` answers is heard back.
    fn say(from: &Turns, by: &Turns) -> bool {
        let mut m = Dict::new();
        from.mark(&mut m);
        match by.hear("MAC", &m) {
            Ok(()) => true,
            Err(no) => {
                let _ = from.hear("NODE", &no);
                false
            }
        }
    }

    #[test]
    fn the_one_replaced_is_refused_for_good_and_learns_of_it() {
        let (a, b, n) = (home("a"), home("b"), home("n"));
        let (old, node) = (Turns::read(&a), Turns::read(&n));
        assert!(say(&old, &node));
        assert!(!n.join(FILE).exists(), "nothing changes without a takeover");

        let new = Turns::read(&b);
        new.take_over().unwrap();
        assert!(say(&new, &node));
        // the old one wakes up; the node was restarted meanwhile
        let node = Turns::read(&n);
        assert!(!say(&old, &node));
        assert!(old.replaced() && old.in_charge().is_err());
        assert!(Turns::read(&a).replaced(), "also after a restart");
        assert!(say(&new, &node) && new.in_charge().is_ok());

        // the old one put back from a copy that knows nothing of it
        std::fs::remove_file(a.join(FILE)).unwrap();
        let old = Turns::read(&a);
        assert!(!say(&old, &node) && old.replaced());

        // and its owner wants that one after all
        old.take_over().unwrap();
        assert!(say(&old, &node) && !say(&new, &node) && new.replaced());
        for d in [a, b, n] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn two_takeovers_from_one_backup_end_with_one_in_charge() {
        let homes = [home("t1"), home("t2"), home("n1"), home("n2")];
        let [a, b, n1, n2] = homes.each_ref().map(|h| Turns::read(h));
        a.take_over().unwrap();
        b.take_over().unwrap();
        assert_eq!(a.mine().n, b.mine().n);
        // each reaches another node first
        say(&a, &n1);
        say(&b, &n2);
        for _ in 0..2 {
            say(&b, &n1);
            say(&a, &n2);
            say(&a, &n1);
            say(&b, &n2);
        }
        assert_eq!(n1.of_node("MAC"), n2.of_node("MAC"));
        assert!(a.replaced() != b.replaced());
        let won = if a.replaced() { &b } else { &a };
        assert_eq!(won.mine(), n1.of_node("MAC"));
        assert_ne!(n1.feed("MAC"), "MAC");
        for d in homes {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_number_that_makes_no_sense_changes_nothing() {
        let h = home("bad");
        let t = Turns::read(&h);
        for v in [
            Py::List(vec![int(-1), s("00000000000000aa")]),
            Py::List(vec![int(i64::MAX), s("00000000000000aa")]),
            Py::List(vec![int(3), s("../x")]),
            s("9"),
        ] {
            let mut m = Dict::new();
            m.insert(s("turn"), v.clone());
            m.insert(s("newer"), v);
            assert!(t.hear("MAC", &m).is_ok());
        }
        assert!(!t.replaced() && t.of_node("MAC").n == 0);
        let _ = std::fs::remove_dir_all(&h);
    }
}
