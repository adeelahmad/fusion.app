//! A KeePass file (`.kdbx`), only read: the format KeePass, KeePassXC, Strongbox, KeePassDX and others share. The
//! passwords stay under the crate's own wiping values until the file is locked again.

use std::path::Path;

use keepass::DatabaseKey;
use keepass::db::{Database, DatabaseOpenError, EntryRef, GroupRef, fields};
use keepass::error::DatabaseKeyError;

use crate::place::{How, Site};
use crate::{Closed, Login, Open, Secret, What};

/// The largest file taken: they hold attachments too.
const MOST: u64 = 256 << 20;

pub struct Kdbx(Database);

/// Unlocks the file with its master password, its key file, or both.
pub fn open(path: &Path, master: &Secret, key_file: Option<&Path>) -> Result<Kdbx, Closed> {
    let size = std::fs::metadata(path)
        .map_err(|_| format!("The KeePass file isn't at {} any more.", path.display()))?
        .len();
    if size > MOST {
        return Err(Closed::Why("The KeePass file is too large to open.".into()));
    }
    let mut key = DatabaseKey::new();
    if !master.is_empty() {
        key = key.with_password(master.text());
    }
    if let Some(k) = key_file {
        let mut f = std::fs::File::open(k)
            .map_err(|_| format!("The key file isn't at {} any more.", k.display()))?;
        key = key
            .with_keyfile(&mut f)
            .map_err(|_| "The key file can't be read.".to_string())?;
    }
    if master.is_empty() && key_file.is_none() {
        return Err(Closed::Wrong);
    }
    let bytes = std::fs::read(path)
        .map_err(|e| format!("The KeePass file can't be read ({}).", e.kind()))?;
    match Database::parse(&bytes, key) {
        Ok(d) => Ok(Kdbx(d)),
        Err(DatabaseOpenError::Key(DatabaseKeyError::IncorrectKey)) => Err(Closed::Wrong),
        Err(DatabaseOpenError::UnsupportedVersion | DatabaseOpenError::VersionParse(_)) => {
            Err(Closed::Why("That isn't a KeePass file Fusion can read. It takes .kdbx files.".into()))
        }
        Err(_) => Err(Closed::Why(
            "The KeePass file couldn't be opened: it's damaged, or made in a way Fusion doesn't know.".into(),
        )),
    }
}

impl Kdbx {
    /// Every entry but those in the recycle bin.
    fn entries(&self) -> Vec<EntryRef<'_>> {
        let bin = self.0.recycle_bin().map(|g| g.id());
        let mut out = Vec::new();
        let mut groups: Vec<GroupRef<'_>> = vec![self.0.root()];
        while let Some(g) = groups.pop() {
            let ids: (Vec<_>, Vec<_>) = (g.entry_ids().collect(), g.group_ids().collect());
            out.extend(ids.0.into_iter().filter_map(|i| self.0.entry(i)));
            groups.extend(
                ids.1
                    .into_iter()
                    .filter(|i| Some(*i) != bin)
                    .filter_map(|i| self.0.group(i)),
            );
        }
        out
    }
}

/// A value that points at another entry's (`{REF:P@I:…}`): the manager puts it in, Fusion doesn't.
fn points(v: &str) -> bool {
    v.contains("{REF:")
}

fn shown(e: &EntryRef<'_>) -> Login {
    let mut sites: Vec<Site> = e
        .get(fields::URL)
        .into_iter()
        .chain(
            // (more addresses of one entry, as KeePassXC and Keepass2Android save them)
            e.fields
                .iter()
                .filter(|(k, _)| k.starts_with("KP2A_URL"))
                .map(|(_, v)| v.get().as_str()),
        )
        .filter_map(|u| Site::read(u, How::Under))
        .collect();
    sites.dedup();
    let named = |f: &str| e.get(f).unwrap_or_default().trim().to_string();
    Login {
        id: e.id().uuid().simple().to_string(),
        name: named(fields::TITLE),
        user: named(fields::USERNAME),
        sites,
        has_password: e.get(fields::PASSWORD).is_some_and(|p| !p.is_empty()),
        has_code: Some(e.get_raw_otp_value().is_some_and(|o| !o.is_empty())),
        asks_each_time: false,
    }
}

impl Open for Kdbx {
    fn logins(&self) -> Result<Vec<Login>, String> {
        Ok(self
            .entries()
            .iter()
            .map(shown)
            .filter(|l| l.has_password || l.has_code == Some(true))
            .collect())
    }

    fn read(&self, login: &str, what: What) -> Result<Secret, String> {
        let e = self
            .entries()
            .into_iter()
            .find(|e| e.id().uuid().simple().to_string() == login)
            .ok_or("That login isn't in the KeePass file any more.")?;
        let text = match what {
            What::Username => e.get(fields::USERNAME).unwrap_or_default().to_string(),
            What::Password => e.get(fields::PASSWORD).unwrap_or_default().to_string(),
            What::Code => e
                .get_otp()
                .ok()
                .and_then(|o| o.value_now().ok())
                .map(|c| c.code)
                .unwrap_or_default(),
        };
        let s = Secret::new(text);
        if points(s.text()) {
            return Err(
                "This login takes its password from another one, which Fusion doesn't follow. Pick that one instead."
                    .into(),
            );
        }
        Ok(s)
    }
}
