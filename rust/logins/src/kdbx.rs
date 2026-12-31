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

/// A value that has another entry's in it (`{REF:P@I:…}`).
fn points(v: &str) -> bool {
    v.contains("{REF:")
}

/// The field and the entry a value stands for, when it's nothing but another entry's (as KeePass and KeePassXC write it
/// for a copied login): the field's letter, and the entry's id.
fn pointed(v: &str) -> Option<(&'static str, String)> {
    let v = v.trim().strip_prefix("{REF:")?.strip_suffix('}')?;
    let (field, id) = v.split_once("@I:")?;
    let field = match field {
        "P" => fields::PASSWORD,
        "U" => fields::USERNAME,
        _ => return None,
    };
    let id = id.to_ascii_lowercase();
    (id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())).then_some((field, id))
}

/// How an entry makes its one-time codes, as an `otpauth:` address: as KeePassXC keeps it, as KeePass itself does
/// (`TimeOtp-…`), or as older add-ons did (`TOTP Seed`). None: it has none, or a kind that isn't known here (Steam's).
fn codes(e: &EntryRef<'_>) -> Option<Secret> {
    let field = |f: &str| e.get(f).map(str::trim).filter(|v| !v.is_empty());
    if let Some(v) = e.get_raw_otp_value().filter(|v| !v.is_empty()) {
        return Some(Secret::new(v.to_string()));
    }
    let (secret, period, digits, how) = if let Some(s) = field("TimeOtp-Secret-Base32") {
        (
            s,
            field("TimeOtp-Period"),
            field("TimeOtp-Length"),
            field("TimeOtp-Algorithm").unwrap_or_default(),
        )
    } else {
        let mut set = field("TOTP Settings").unwrap_or_default().split(';');
        (field("TOTP Seed")?, set.next(), set.next(), "")
    };
    let number = |v: Option<&str>, usual: u32| match v.map(str::trim) {
        None | Some("") => Some(usual),
        Some(v) => v.parse::<u32>().ok().filter(|n| *n > 0),
    };
    let (period, digits) = (number(period, 30)?, number(digits, 6)?);
    let how = how.trim_start_matches("HMAC-").replace('-', "");
    let how = if how.is_empty() { "SHA1" } else { &how };
    let secret = Secret::new(
        secret
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_uppercase(),
    );
    Some(Secret::new(format!(
        "otpauth://totp/x?secret={}&period={period}&digits={digits}&algorithm={how}",
        secret.text()
    )))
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
        has_code: Some(codes(e).is_some()),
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
            What::Code => codes(&e)
                .and_then(|c| c.text().parse::<keepass::db::TOTP>().ok())
                .and_then(|o| o.value_now().ok())
                .map(|c| c.code)
                .unwrap_or_default(),
        };
        let s = Secret::new(text);
        if let Some((field, id)) = pointed(s.text())
            && let Some(other) = self
                .entries()
                .into_iter()
                .find(|e| e.id().uuid().simple().to_string() == id)
        {
            let v = Secret::new(other.get(field).unwrap_or_default().to_string());
            // (one that points on again is left to the person)
            if !points(v.text()) {
                return Ok(v);
            }
        }
        if points(s.text()) {
            return Err(
                "This login takes its password from another one, in a way Fusion can't follow. Pick that one instead."
                    .into(),
            );
        }
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_and_passwords_kept_other_ways() {
        let mut db = Database::new();
        let mut root = db.root_mut();
        let mut add = |fields: &[(&str, &str)]| {
            let mut e = root.add_entry();
            for (k, v) in fields {
                e.set_protected(*k, *v);
            }
            e.id().uuid().simple().to_string()
        };
        let old = add(&[
            ("TOTP Seed", "jbsw y3dp ehpk 3pxp"),
            ("TOTP Settings", "30;8"),
        ]);
        let own = add(&[
            ("TimeOtp-Secret-Base32", "JBSWY3DPEHPK3PXP"),
            ("TimeOtp-Algorithm", "HMAC-SHA-256"),
        ]);
        let steam = add(&[("TOTP Seed", "JBSWY3DPEHPK3PXP"), ("TOTP Settings", "30;S")]);
        let first = add(&[(fields::PASSWORD, "bread")]);
        let same = format!("{{REF:P@I:{}}}", first.to_uppercase());
        let second = add(&[(fields::PASSWORD, &same)]);
        let third = add(&[(
            fields::PASSWORD,
            &format!("{{REF:P@I:{}}}", second.to_uppercase()),
        )]);
        let k = Kdbx(db);
        let code = |id: &str| k.read(id, What::Code).unwrap().text().to_string();
        assert_eq!(code(&old).len(), 8);
        assert_eq!(code(&own).len(), 6);
        assert_eq!(code(&steam), "");
        let has = |id: &str| {
            k.logins()
                .unwrap()
                .iter()
                .any(|l| l.id == id && l.has_code == Some(true))
        };
        assert!(has(&old) && has(&own) && !has(&steam));
        assert_eq!(k.read(&second, What::Password).unwrap().text(), "bread");
        assert!(k.read(&third, What::Password).is_err());
    }
}
