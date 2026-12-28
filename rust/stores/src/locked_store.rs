//! A default store that is locked (ADR-150): what goes there leaves this computer encrypted, names and contents, in
//! rclone's crypt format over its chunker, like any secure store. What is different is its passwords: they come from
//! the archive's key, so the passphrase or the recovery key is all a new computer needs.
//!
//! For the place `gdrive:fusion` the locked files go in `gdrive:fusion/locked`, and beside it `locked-keys.json` holds
//! the key, locked by the passphrase and by the recovery key, with the store's own id. rclone alone opens the store
//! with its two passwords (Storage shows them). Copies that were there before stay where they are, readable.

use fusion_config::{PyError, Result};
use fusion_reads::py::{get_or_none, int, s};
use fusion_reads::storage as ST;
use pycompat::{Dict, Py};

use crate::backup::{self, Keys, Target};
use crate::offsite::{self, Here};

const KEYS: &str = "locked-keys.json";
const FOLDER: &str = "locked";
const CHUNK: &str = "64M";

fn bad(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m.into())
}

/// A store's two passwords, from the archive's key and the store's id.
fn passwords(keys: &Keys, id: &str) -> Result<(String, String)> {
    use base64::Engine;
    let one = |what: &str| {
        keys.for_use(&format!("default store {id} {what}"))
            .map(|k| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(k.secret()))
            .ok_or_else(|| bad("this computer's key can't lock a store"))
    };
    Ok((one("password")?, one("salt")?))
}

/// `remote:folder`, tidied; an error for anything else. A folder is needed: a remote's top can be a bucket's name.
fn place(text: &str) -> Result<(String, String)> {
    let text = text.trim().trim_end_matches('/');
    match text.split_once(':') {
        Some((r, f)) if !r.is_empty() && !f.trim_matches('/').is_empty() => {
            Ok((r.to_string(), format!("{r}:{f}")))
        }
        _ => Err(bad(
            "where the store goes: a remote and a folder in it, like gdrive:fusion",
        )),
    }
}

/// A name no remote has yet: `gdrive-locked`, `gdrive-locked-2`…
fn free_name(c: &ST::Ctx, remote: &str) -> Result<String> {
    let have: Vec<String> = ST::remotes(c)?
        .iter()
        .map(|r| get_or_none(r, "name").to_str())
        .collect();
    let taken = |n: &String| have.contains(n) || have.contains(&format!("{n}-chunks"));
    let first = format!("{remote}-locked");
    if !taken(&first) {
        return Ok(first);
    }
    (2..1000)
        .map(|n| format!("{first}-{n}"))
        .find(|n| !taken(n))
        .ok_or_else(|| bad(format!("too many remotes are called {first}")))
}

/// The locked store this computer has set up already for a place.
fn made(h: &Here, base: &str) -> Option<String> {
    ST::keys(&h.home)
        .into_iter()
        .find(|(_, v)| get_or_none(v, "base").to_str() == base)
        .map(|(n, _)| n)
}

fn keys_text(id: &str, doc: &Py) -> Result<String> {
    let mut d = Dict::new();
    d.insert(s("format"), int(1));
    d.insert(s("store"), s(id));
    d.insert(s("chunk_size"), s(CHUNK));
    d.insert(s("keys"), doc.clone());
    pycompat::json_dumps(&Py::Dict(d), true).map_err(|e| PyError::parse(&e, "TypeError"))
}

fn read_keys(t: &Target) -> Result<Option<Py>> {
    let Some(bytes) = t.read(KEYS)? else {
        return Ok(None);
    };
    let doc = String::from_utf8(bytes)
        .ok()
        .and_then(|x| pycompat::json_loads(&x).ok())
        .filter(|d| get_or_none(d, "format").to_str() == "1" && get_or_none(d, "store").truthy())
        .ok_or_else(|| bad(format!("{} can't be read", t.at(KEYS))))?;
    Ok(Some(doc))
}

fn set_up(h: &Here, remote: &str, base: &str, id: &str, keys: &Keys) -> Result<String> {
    let c = h.storage();
    if let Some(name) = made(h, base) {
        return Ok(name);
    }
    let name = free_name(&c, remote)?;
    ST::make_store_with(&c, &name, base, CHUNK, passwords(keys, id)?)?;
    Ok(name)
}

/// A locked store in a place, made or set up again: the remote's name with its colon, for `archive_store`.
pub fn lock(h: &Here, at: &str) -> Result<String> {
    let (remote, at) = place(at)?;
    if offsite::store_is_locked(h, &at)? {
        return Err(bad(format!("{remote} is locked already")));
    }
    // (a key whose recovery key nobody has seen may still give way to another)
    let keys = backup::local_keys(h).filter(|_| !backup::unshown(h)).ok_or_else(|| {
        bad("set up backups first (Settings › Backups): that makes the key, and its recovery key opens the store")
    })?;
    let have = backup::local(h).ok_or_else(|| bad("this computer has no key"))?;
    let doc = get_or_none(&have, "doc");
    let t = Target::new(h, &at);
    let id = match read_keys(&t)? {
        Some(d) => {
            if backup::text_of(get_or_none(&d, "keys"), "key_id") != keys.key_id {
                return Err(bad(format!(
                    "{at} has a locked store of another archive: open it with its own passphrase (fusion store open), \
                     or choose another folder"
                )));
            }
            get_or_none(&d, "store").to_str()
        }
        None => ST::token_urlsafe(12)?,
    };
    // the key first, read back: nothing goes in a store that only this computer could open
    let text = keys_text(&id, doc)?;
    t.write(KEYS, text.as_bytes())?;
    if t.read(KEYS)?.as_deref() != Some(text.as_bytes()) {
        return Err(bad(format!(
            "the key didn't arrive whole in {at}, so the store wasn't made"
        )));
    }
    let name = set_up(h, &remote, &t.at(FOLDER), &id, &keys)?;
    Ok(format!("{name}:"))
}

/// A locked store of an archive, opened on a computer that hasn't it: the remote's name with its colon.
pub fn open(h: &Here, at: &str, passphrase: &str, recovery: &str) -> Result<String> {
    let (remote, at) = place(at)?;
    let t = Target::new(h, &at);
    let d = read_keys(&t)?.ok_or_else(|| bad(format!("there is no locked store in {at}")))?;
    let keys = backup::unlock(get_or_none(&d, "keys"), passphrase, recovery)?;
    let id = get_or_none(&d, "store").to_str();
    let name = set_up(h, &remote, &t.at(FOLDER), &id, &keys)?;
    Ok(format!("{name}:"))
}

/// The key beside the default store brought up to date after the passphrase changed. True when it was written.
pub fn refresh(h: &Here) -> Result<bool> {
    let store = h.cfg.get("archive_store").to_str();
    let name = store.split(':').next().unwrap_or("");
    let Some(base) = ST::keys(&h.home)
        .into_iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| get_or_none(&v, "base").to_str())
    else {
        return Ok(false);
    };
    let (Some(at), Some(have)) = (base.strip_suffix(&format!("/{FOLDER}")), backup::local(h))
    else {
        return Ok(false);
    };
    let doc = get_or_none(&have, "doc");
    let t = Target::new(h, at);
    let Some(there) = read_keys(&t)? else {
        return Ok(false); // (a secure store the person made, in a folder of that name)
    };
    let old = get_or_none(&there, "keys");
    if backup::text_of(old, "key_id") != backup::text_of(doc, "key_id") || old == doc {
        return Ok(false);
    }
    let text = keys_text(&get_or_none(&there, "store").to_str(), doc)?;
    t.write(KEYS, text.as_bytes())?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// A home of its own, with one remote (`drive`) that is a folder here.
    fn home(root: &Path, name: &str, rclone: &str) -> Result<Here> {
        let io = |e: std::io::Error| bad(e.to_string());
        let home = root.join(name);
        std::fs::create_dir_all(&home).map_err(io)?;
        let drive = root.join("drive");
        std::fs::create_dir_all(&drive).map_err(io)?;
        let mut env = fusion_config::Env::default();
        env.set("HOME", &root.to_string_lossy());
        env.set("PATH", &std::env::var("PATH").unwrap_or_default());
        env.set("PYTTS_HOME", &home.to_string_lossy());
        let conf = home.join("rclone.conf");
        std::fs::write(
            &conf,
            format!("[drive]\ntype = alias\nremote = {}\n", drive.display()),
        )
        .map_err(io)?;
        let mut over = Dict::new();
        over.insert(s("db"), s(home.join("pytts.db").to_string_lossy()));
        over.insert(s("rclone_path"), s(rclone));
        over.insert(s("rclone_config"), s(conf.to_string_lossy()));
        over.insert(s("archive_store"), s("drive-locked:"));
        let paths = fusion_config::Paths::from_env(&env);
        let (cfg, _) = fusion_config::settings::load(&Py::Dict(over), None, &paths, &env)?;
        Ok(Here::new(cfg, env, home))
    }

    #[test]
    fn a_new_computer_opens_the_store_with_the_recovery_key_alone() -> Result<()> {
        let Ok(rclone) = std::env::var("FUSION_TEST_RCLONE") else {
            return Ok(()); // (no rclone here)
        };
        let root = std::env::temp_dir().join(format!("fusion-locked-store-{}", std::process::id()));
        let one = home(&root, "one", &rclone)?;
        assert!(lock(&one, "drive:fusion").is_err(), "no passphrase yet");
        let made = backup::set_passphrase(&one, "correct horse battery", "", "")?;
        let recovery = get_or_none(&made, "recovery_key").to_str();
        assert!(lock(&one, "drive:").is_err(), "a folder is needed");
        let store = lock(&one, "drive:fusion/")?;
        assert_eq!(store, "drive-locked:");
        assert_eq!(lock(&one, "drive:fusion")?, store, "asked twice, made once");
        Target::new(&one, &store).write("2026/Quillfeather.txt", b"the budget is settled")?;
        assert!(lock(&one, "drive-locked:more").is_err(), "locked already");

        // neither its name nor its words are readable where it went
        let there = Target::new(&one, "drive:fusion").files("")?;
        assert!(
            there.len() >= 2 && !there.iter().any(|f| f.contains("Quillfeather")),
            "{there:?}"
        );

        // another computer, with nothing but the drive and the recovery key
        let two = home(&root, "two", &rclone)?;
        assert!(open(&two, "drive:fusion", "wrong", "").is_err());
        let store = open(&two, "drive:fusion", "", &recovery)?;
        let got = Target::new(&two, &store).read("2026/Quillfeather.txt")?;
        assert_eq!(got.as_deref(), Some(b"the budget is settled".as_slice()));

        // the passphrase changes: the old one stays good until the key there is brought up to date
        backup::set_passphrase(&one, "a new passphrase", "correct horse battery", "")?;
        assert!(refresh(&one)? && !refresh(&one)?);
        let three = home(&root, "three", &rclone)?;
        assert!(open(&three, "drive:fusion", "correct horse battery", "").is_err());
        open(&three, "drive:fusion", "a new passphrase", "")?;

        // another archive doesn't take the place over
        backup::set_passphrase(&two, "someone else's", "", "")?;
        assert!(lock(&two, "drive:fusion").is_err());
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }
}
