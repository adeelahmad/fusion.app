//! The files the app and its keyboard share (an app group's folder on iOS). Both may be running, so every change is
//! made holding a lock file, and never across a network call: iOS ends an app that sleeps holding one.
//!
//! - `account.json`: the paired Fusion. Its token is in the keychain ([`Secrets`]).
//! - `dictionary.json`: the owner's words and snippets (fusion-dictionary's own file), complete, for offline.
//! - `sync.json`: how far the two dictionaries have been brought in step.
//! - `outbox/`: recordings and files added on this device, until Fusion has them ([`crate::outbox`]).
//! - `changes.json`: changes made on this device while the computer couldn't be reached ([`crate::changes`]).
//! - `links.json`: the apps that may get answers by a link ([`crate::links`]).
//! - `sent-choices.json`: the people, tags and collections to give what's sent ([`crate::sent`]).
//! - `glance.json`: what the widgets show; `outside.json`: the switches for them and notices ([`crate::outside`]).
//! - `writing.json`: the pencil's templates and tones, as Fusion has them.
//! - `clips.json`: the newest clips, only while Fusion lets this phone have them.

use std::fs::{self, File};
use std::path::{Path, PathBuf};

use fusion_dictionary::Store;
use fusion_dictionary::writing::{self, Shown, Writing};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::client::{Account, Clip};

/// The platform's keychain.
pub trait Secrets: Send + Sync {
    /// The token; None: there's none (or it can't be read now).
    fn token(&self) -> Option<String>;
    /// Keep it; None takes it away.
    fn set_token(&self, token: Option<&str>) -> Result<(), String>;
}

/// How far each side has heard of the other's changes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Synced {
    /// Fusion's cursor: what this phone has taken.
    pub fusion: String,
    /// This phone's: what Fusion has been given.
    pub phone: String,
    /// When they were last in step, in ms.
    pub at: i64,
}

const ACCOUNT: &str = "account.json";
const SYNC: &str = "sync.json";
const CLIPS: &str = "clips.json";
/// How many clips are kept for offline.
pub const KEPT_CLIPS: usize = 50;

#[derive(Clone, Debug)]
pub struct Folder {
    dir: PathBuf,
}

/// Held while the files change; let go when dropped.
struct Held(#[expect(dead_code, reason = "the lock lasts as long as the file is open")] File);

impl Folder {
    pub fn new(dir: &Path) -> Folder {
        Folder { dir: dir.into() }
    }

    fn hold(&self) -> Result<Held, String> {
        let fail =
            |e: std::io::Error| format!("Fusion's files on this device can't be opened: {e}");
        let f = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join("lock"))
            .map_err(fail)?;
        f.lock().map_err(fail)?;
        Ok(Held(f))
    }

    pub(crate) fn read<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        serde_json::from_slice(&fs::read(self.dir.join(name)).ok()?).ok()
    }

    pub(crate) fn write<T: Serialize>(&self, name: &str, v: &T) -> Result<(), String> {
        let fail = |e: &dyn std::fmt::Display| format!("{name} wasn't saved: {e}");
        let part = self.dir.join(format!("{name}.part"));
        fs::write(&part, serde_json::to_vec(v).map_err(|e| fail(&e))?).map_err(|e| fail(&e))?;
        fs::rename(&part, self.dir.join(name)).map_err(|e| fail(&e))
    }

    /// Read, change and write a file of these, held meanwhile.
    pub(crate) fn edit<T: DeserializeOwned + Serialize + Default>(
        &self,
        name: &str,
        f: impl FnOnce(&mut T),
    ) -> Result<(), String> {
        let _held = self.hold()?;
        let mut v = self.read(name).unwrap_or_default();
        f(&mut v);
        self.write(name, &v)
    }

    pub(crate) fn remove(&self, name: &str) -> Result<(), String> {
        match fs::remove_file(self.dir.join(name)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("{name} wasn't removed: {e}"))
            }
            _ => Ok(()),
        }
    }

    /// The paired Fusion; None: not paired.
    pub fn account(&self) -> Option<Account> {
        self.read(ACCOUNT)
    }

    /// Keep the account. The clips go when Fusion doesn't let this phone have them any more.
    pub fn set_account(&self, a: &Account) -> Result<(), String> {
        let _held = self.hold()?;
        if !a.clips {
            self.remove(CLIPS)?;
        }
        self.write(ACCOUNT, a)
    }

    /// Paired anew: the two dictionaries start over telling each other everything.
    pub fn joined(&self, a: &Account) -> Result<(), String> {
        {
            let _held = self.hold()?;
            self.remove(SYNC)?;
        }
        crate::changes::start_over(self)?;
        crate::roll::start_over(self)?;
        self.set_account(a)
    }

    /// Fusion doesn't know this phone any more: its account and clips go. The dictionary stays, with what was
    /// added offline.
    pub fn unpaired(&self) -> Result<(), String> {
        let _held = self.hold()?;
        for f in [
            ACCOUNT,
            SYNC,
            CLIPS,
            writing::FILE,
            crate::links::KEPT_IN,
            crate::sent::CHOICES,
            crate::outside::GLANCE,
            crate::outside::FILE,
            crate::roll::FILE,
        ] {
            self.remove(f)?;
        }
        Ok(())
    }

    /// The pencil's templates and tones; before Fusion told of them, the ones that come with it.
    pub fn templates(&self) -> Shown {
        self.read(writing::FILE)
            .unwrap_or_else(|| Writing::default().shown())
    }

    pub fn set_templates(&self, t: &Shown) -> Result<(), String> {
        let _held = self.hold()?;
        self.write(writing::FILE, t)
    }

    /// A file or folder of this one's own.
    pub(crate) fn at(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// Where what's added on this device waits to be sent.
    pub fn outbox(&self) -> PathBuf {
        self.dir.join("outbox")
    }

    /// Everything of Fusion's on this phone goes, what's still to be sent too.
    pub fn clear(&self) -> Result<(), String> {
        self.unpaired()?;
        let _held = self.hold()?;
        match fs::remove_dir_all(self.outbox()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("What was waiting to be sent wasn't removed: {e}"));
            }
            _ => {}
        }
        self.remove(crate::changes::FILE)?;
        self.remove(fusion_dictionary::FILE)
    }

    /// Read or change the dictionary, as it is on disk now.
    pub fn dictionary<T>(
        &self,
        f: impl FnOnce(&mut Store) -> Result<T, String>,
    ) -> Result<T, String> {
        let _held = self.hold()?;
        f(&mut self.open()?)
    }

    fn open(&self) -> Result<Store, String> {
        Store::open(&self.dir.join(fusion_dictionary::FILE)).map_err(|e| e.to_string())
    }

    /// The dictionary to read only: no lock, so it works where a keyboard may read but not write.
    pub fn look(&self) -> Result<Store, String> {
        self.open()
    }

    /// When the dictionary's file last changed, to know when to read it again.
    pub fn stamp(&self) -> Option<std::time::SystemTime> {
        fs::metadata(self.dir.join(fusion_dictionary::FILE))
            .and_then(|m| m.modified())
            .ok()
    }

    pub fn synced(&self) -> Synced {
        self.read(SYNC).unwrap_or_default()
    }

    /// The dictionary with where the two sides are, both changed together.
    pub(crate) fn step<T>(
        &self,
        f: impl FnOnce(&mut Store, &mut Synced) -> Result<T, String>,
    ) -> Result<T, String> {
        let _held = self.hold()?;
        let mut synced = self.synced();
        let before = synced.clone();
        let out = f(&mut self.open()?, &mut synced)?;
        if synced != before {
            self.write(SYNC, &synced)?;
        }
        Ok(out)
    }

    /// An empty dictionary in place of the one there (the caller holds the lock, through [`Folder::step`]).
    pub(crate) fn fresh(&self) -> Result<Store, String> {
        self.remove(fusion_dictionary::FILE)?;
        self.open()
    }

    pub fn clips(&self) -> Vec<Clip> {
        self.read(CLIPS).unwrap_or_default()
    }

    /// Keep the newest clips' text, while the account still allows them.
    pub fn set_clips(&self, clips: &[Clip]) -> Result<(), String> {
        let _held = self.hold()?;
        if !self.account().is_some_and(|a| a.clips) {
            return self.remove(CLIPS);
        }
        let kept: Vec<&Clip> = clips
            .iter()
            .filter(|c| !c.text.is_empty())
            .take(KEPT_CLIPS)
            .collect();
        self.write(CLIPS, &kept)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::account;

    #[test]
    fn clips_go_when_they_are_turned_off() {
        let d = tempfile::tempdir().unwrap();
        let f = Folder::new(d.path());
        let clip = Clip {
            id: "1".into(),
            text: "x".into(),
            ..Clip::default()
        };
        let mut a = account();
        f.set_clips(std::slice::from_ref(&clip)).unwrap();
        assert!(f.clips().is_empty(), "not paired: none kept");
        a.clips = true;
        f.set_account(&a).unwrap();
        f.set_clips(std::slice::from_ref(&clip)).unwrap();
        assert_eq!(f.clips().len(), 1);
        a.clips = false;
        f.set_account(&a).unwrap();
        assert!(f.clips().is_empty());
        f.clear().unwrap();
        assert!(f.account().is_none());
    }
}
