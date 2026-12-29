//! Files kept on this device to open without the computer (ADR-194): the ones the person picked, whole, until they take
//! them off again. What screens answered before is kept apart, by itself, in [`crate::kept`].

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::client::{Client, Problem};
use crate::kept::name as mark;
use crate::now_ms;
use crate::page::{Act, Block, Lead, Row};
use crate::screens::{Here, button, join, size};

/// How much of a file is fetched at once.
const PART: u64 = 4 << 20;
const LIST: &str = "list.json";

/// A file kept here.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stays {
    /// What fetches it from the computer.
    pub call: String,
    pub name: String,
    pub size: u64,
    /// When it was fetched (ms).
    pub at: i64,
}

pub struct Offline {
    dir: PathBuf,
}

/// Its name on this device: its owner's, never a way to another folder.
pub fn tidy(name: &str) -> String {
    let name = name.replace(['/', '\\', '\0'], " ");
    match name.trim_matches(['.', ' ']) {
        "" => "File".into(),
        n => n.into(),
    }
}

/// Fetch what a call answers into a file, a part at a time, so a long video needs no more memory than a page.
pub fn fetch(c: &Client<'_>, call: &str, to: &Path) -> Result<u64, String> {
    let full = |e: std::io::Error| format!("It couldn't be saved on this device: {e}");
    let mut f = File::create(to).map_err(full)?;
    let (mut at, mut whole) = (0, None);
    loop {
        let part = match c.part(call, at, PART) {
            Ok(p) => p,
            // (an empty file has no part to give)
            Err(Problem::Said(_)) if at == 0 => {
                let b = c.bytes(call).map_err(|e| e.to_string())?;
                f.write_all(&b).map_err(full)?;
                return Ok(b.len() as u64);
            }
            Err(e) => return Err(e.to_string()),
        };
        if *whole.get_or_insert(part.of) != part.of {
            return Err("It changed on your computer while it was fetched. Try again.".into());
        }
        f.write_all(&part.bytes).map_err(full)?;
        at += part.bytes.len() as u64;
        if at >= part.of {
            return Ok(at);
        }
        if part.bytes.is_empty() {
            return Err("Only a part of it came. Try again.".into());
        }
    }
}

impl Offline {
    /// `whose`: the pairing the files belong to. Another's are taken away.
    pub fn new(dir: &Path, whose: &str) -> Offline {
        let o = Offline { dir: dir.into() };
        let of = dir.join("whose");
        if fs::read_to_string(&of).ok().as_deref() != Some(whose) {
            o.clear();
            let _ = fs::create_dir_all(dir);
            let _ = fs::write(&of, whose);
        }
        o
    }

    /// Everything goes: this device isn't paired any more.
    pub fn clear(&self) {
        let _ = fs::remove_dir_all(&self.dir);
    }

    fn place(&self, f: &Stays) -> PathBuf {
        self.dir.join(mark(&f.call)).join(tidy(&f.name))
    }

    /// The files kept, the newest first.
    pub fn all(&self) -> Vec<Stays> {
        let all: Vec<Stays> = fs::read(self.dir.join(LIST))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        all.into_iter()
            .filter(|f| self.place(f).is_file())
            .collect()
    }

    /// Where the file that call answers is kept.
    pub fn at(&self, call: &str) -> Option<PathBuf> {
        let all = self.all();
        all.iter().find(|f| f.call == call).map(|f| self.place(f))
    }

    fn write(&self, all: &[Stays]) -> Result<(), String> {
        let fail = |e: &dyn std::fmt::Display| format!("It couldn't be saved on this device: {e}");
        let part = self.dir.join("list.part");
        fs::write(&part, serde_json::to_vec(all).map_err(|e| fail(&e))?).map_err(|e| fail(&e))?;
        fs::rename(&part, self.dir.join(LIST)).map_err(|e| fail(&e))
    }

    /// Fetch a file and keep it, or its newest version. The one kept before stays until the new one is whole.
    pub fn keep(&self, c: &Client<'_>, call: &str, name: &str) -> Result<(), String> {
        let new = Stays {
            call: call.into(),
            name: name.into(),
            size: 0,
            at: now_ms(),
        };
        fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let part = self.dir.join(format!("{}.part", mark(call)));
        let size = match fetch(c, call, &part) {
            Ok(n) => n,
            Err(e) => {
                let _ = fs::remove_file(&part);
                return Err(e);
            }
        };
        let at = self.place(&new);
        let dir = self.dir.join(mark(call));
        // (kept under another name before)
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)
            .and_then(|()| fs::rename(&part, &at))
            .map_err(|e| e.to_string())?;
        let mut all = self.all();
        all.retain(|f| f.call != call);
        all.insert(0, Stays { size, ..new });
        self.write(&all)
    }

    /// Take a file off this device. The one on the computer stays.
    pub fn let_go(&self, call: &str) -> Result<(), String> {
        let mut all = self.all();
        all.retain(|f| f.call != call);
        self.write(&all)?;
        let _ = fs::remove_dir_all(self.dir.join(mark(call)));
        Ok(())
    }
}

/// What keeps a file here, or takes it off again.
pub(crate) fn switch(here: &Here<'_>, call: String, name: &str) -> (&'static str, Act) {
    if here.offline.iter().any(|f| f.call == call) {
        ("Remove from this device", Act::LetGo(call))
    } else {
        let name = name.into();
        ("Keep on this device", Act::Keep { call, name })
    }
}

/// The files kept here, which needs no answer from the computer.
pub(crate) fn page(here: &Here<'_>) -> Vec<Block> {
    if here.offline.is_empty() {
        return vec![Block::Note(
            "No files here yet. In a file's menu, choose Keep on this device, and it opens even when your computer is off or you have no signal.".into(),
        )];
    }
    let all: u64 = here.offline.iter().map(|f| f.size).sum();
    let mut b = vec![Block::Note(format!(
        "These open without your computer. They take up {} on this device.",
        size(all)
    ))];
    b.extend(here.offline.iter().map(|f| {
        let keep = |call: &str| Act::Keep {
            call: call.into(),
            name: f.name.clone(),
        };
        Block::Row(Row {
            lead: Lead::Icon("doc"),
            title: f.name.clone(),
            detail: join([
                size(f.size),
                format!("as it was on {}", here.clock.moment(f.at as f64 / 1000.0)),
            ]),
            act: Some(Act::Kept(f.call.clone())),
            menu: vec![
                button("Get the newest version", false, keep(&f.call)),
                button("Remove from this device", false, Act::LetGo(f.call.clone())),
            ],
            ..Row::default()
        })
    }));
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::Answer;
    use crate::client::tests::{account, fake};
    use std::sync::atomic::{AtomicU16, Ordering};

    #[test]
    fn a_file_kept_opens_without_the_computer_until_it_is_taken_off() {
        let d = tempfile::tempdir().unwrap();
        let o = Offline::new(&d.path().join("offline"), "p1");
        let status = AtomicU16::new(200);
        let h = fake(|_| match status.load(Ordering::Relaxed) {
            0 => Err("no route".into()),
            n => Ok(Answer {
                status: 200,
                body: format!("version {n}").into_bytes(),
            }),
        });
        let a = account();
        let c = Client::new(&h, &a, "t");
        o.keep(&c, "file?id=x7", "../Trip/hotel.pdf").unwrap();
        let at = o.at("file?id=x7").unwrap();
        assert!(at.starts_with(d.path().join("offline")) && at.ends_with("Trip hotel.pdf"));
        assert_eq!(fs::read(&at).unwrap(), b"version 200");
        assert_eq!(o.all()[0].size, 11);

        // the computer is away: what's here stays as it is
        status.store(0, Ordering::Relaxed);
        assert!(o.keep(&c, "file?id=x7", "hotel.pdf").is_err());
        assert_eq!(fs::read(&at).unwrap(), b"version 200");

        // its newest version, under its new name
        status.store(201, Ordering::Relaxed);
        o.keep(&c, "file?id=x7", "inn.pdf").unwrap();
        assert!(!at.exists() && o.all().len() == 1);
        let at = o.at("file?id=x7").unwrap();
        assert_eq!(fs::read(&at).unwrap(), b"version 201");

        o.let_go("file?id=x7").unwrap();
        assert!(!at.exists() && o.all().is_empty());

        // paired with another Fusion: the first one's files go
        o.keep(&c, "file?id=x8", "a").unwrap();
        assert_eq!(Offline::new(&d.path().join("offline"), "p1").all().len(), 1);
        assert!(
            Offline::new(&d.path().join("offline"), "p2")
                .all()
                .is_empty()
        );
    }
}
