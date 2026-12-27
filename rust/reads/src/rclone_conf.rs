//! Fusion's own rclone config as rclone encrypts it, read and written here, so that a config locked with a weak
//! password can be locked again with a strong one.
//!
//! Fusion 0.1.0 to 0.5.0 made the config's password from guessable random numbers. [`settle`] finds such a config and
//! locks it again. The password is in the secret store and the config on the disk, so the two can't change together;
//! the order makes every stop between them safe:
//!
//! 1. the old password is kept as [`BEFORE`];
//! 2. the new password takes its place;
//! 3. what rclone left beside the config (`rclone.conf.old…`) is locked again;
//! 4. the config is written beside itself, read back, opened with the new password and compared, then renamed in.
//!
//! Stopped before 2, it starts again. Stopped after, the config still opens with the password in [`BEFORE`], and the next
//! call finishes. So does an rclone that was running all along and writes its config back with the old password.
//!
//! The format (rclone's `fs/config/crypt.go`): comment lines, `RCLONE_ENCRYPT_V0:`, then in base64 a 24-byte nonce
//! and a NaCl secretbox whose key is the SHA-256 of `[password][rclone-config]`.

use std::fs::File;
use std::io::{Error, Result};
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use crypto_secretbox::aead::Aead as _;
use crypto_secretbox::{KeyInit as _, Nonce, XSalsa20Poly1305};
use fusion_config::vault;
use sha2::{Digest as _, Sha256};

use crate::storage::{CONF_PASS, token_urlsafe};

/// The password before this one (a secrets file, as [`CONF_PASS`]).
pub const BEFORE: &str = "rclone-pass-before";
const NAME: &str = "rclone.conf";
const LOCK: &str = "storage-settings.lock";
const HEAD: &str = "RCLONE_ENCRYPT_V0:";
const NONCE: usize = 24;

fn cipher(pass: &str) -> XSalsa20Poly1305 {
    XSalsa20Poly1305::new(&Sha256::digest(format!("[{pass}][rclone-config]")))
}

/// What an encrypted config says, or None when it isn't one or `pass` doesn't open it.
fn open(config: &[u8], pass: &str) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(config).ok()?;
    let mut lines = text.lines().map(str::trim);
    let head = lines.find(|l| !l.is_empty() && !l.starts_with([';', '#']))?;
    if head != HEAD {
        return None;
    }
    let sealed = STANDARD.decode(lines.collect::<String>()).ok()?;
    let (nonce, sealed) = sealed.split_at_checked(NONCE)?;
    cipher(pass).decrypt(Nonce::from_slice(nonce), sealed).ok()
}

fn seal(plain: &[u8], pass: &str) -> Result<Vec<u8>> {
    let mut out = vec![0u8; NONCE];
    getrandom::fill(&mut out)
        .map_err(|e| Error::other(format!("this computer gave no secure random numbers: {e}")))?;
    let sealed = cipher(pass)
        .encrypt(Nonce::from_slice(&out), plain)
        .map_err(|_| Error::other("sealing failed"))?;
    out.extend(sealed);
    Ok(format!(
        "# Encrypted rclone configuration File\n\n{HEAD}\n{}",
        STANDARD.encode(out)
    )
    .into_bytes())
}

/// Whether Fusion 0.1.0 to 0.5.0 made this password: 32 hexadecimal digits. (Those made since are 32 letters, digits,
/// `-` and `_`: one in 2^64 looks like this, and is only changed for another.)
fn weak(pass: &str) -> bool {
    pass.len() == 32 && pass.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn kept(home: &Path, name: &str) -> Result<Option<String>> {
    Ok(vault::read(home, name)?.map(|b| String::from_utf8_lossy(&b).trim().to_string()))
}

/// `path`, holding `was`, locked with `pass`: written beside it, read back and opened, then renamed over it. False when
/// something else wrote it in the meantime (it stays as that wrote it).
fn replace(path: &Path, was: &[u8], plain: &[u8], pass: &str) -> Result<bool> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let new = path.with_file_name(format!(".{name}.new"));
    vault::write_disk(&new, &seal(plain, pass)?, true)?;
    let good = std::fs::read(&new).is_ok_and(|b| open(&b, pass).is_some_and(|p| p == plain));
    if !good || std::fs::read(path)? != was {
        std::fs::remove_file(&new)?;
        return if good {
            Ok(false)
        } else {
            Err(Error::other(
                "the new file didn't open, so the old one stays",
            ))
        };
    }
    std::fs::rename(&new, path)?;
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        File::open(dir)?.sync_all()?; // (the rename on the disk too)
    }
    Ok(true)
}

/// The kept password that opens the config as it is now (this one, or the one before when [`settle`] was stopped).
pub fn opener(home: &Path) -> Result<Option<String>> {
    let conf = std::fs::read(home.join(NAME))?;
    let now = kept(home, CONF_PASS)?;
    if now.as_ref().is_some_and(|p| open(&conf, p).is_none())
        && let Some(before) = kept(home, BEFORE)?
        && open(&conf, &before).is_some()
    {
        return Ok(Some(before));
    }
    Ok(now)
}

/// The points [`settle_at`] can be stopped after (for the tests).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Did {
    KeptOld,
    KeptNew,
    Beside,
    Config,
}

/// The password that opens the home's encrypted config, the config locked again first when its password was guessable or
/// when it was written back with the one before. None when no password is kept.
pub fn settle(home: &Path) -> Result<Option<String>> {
    settle_at(home, &mut |_| Ok(()))
}

fn settle_at(home: &Path, did: &mut dyn FnMut(Did) -> Result<()>) -> Result<Option<String>> {
    let conf = home.join(NAME);
    let now = kept(home, CONF_PASS)?;
    match &now {
        None => return Ok(None),
        Some(p) if !weak(p) && open(&std::fs::read(&conf)?, p).is_some() => return Ok(now),
        Some(_) => {}
    }
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(home.join(LOCK))?;
    lock.lock()?;
    // (another process may have done it while this one waited)
    let Some(mut pass) = kept(home, CONF_PASS)? else {
        return Ok(None);
    };
    // (a link is followed, so the link stays)
    let conf = std::fs::canonicalize(&conf)?;
    for _ in 0..5 {
        let was = std::fs::read(&conf)?;
        let now = open(&was, &pass);
        if now.is_some() && !weak(&pass) {
            return Ok(Some(pass));
        }
        let before = match &now {
            Some(_) => pass.clone(),
            None => kept(home, BEFORE)?.unwrap_or_default(),
        };
        let Some(plain) = now.or_else(|| open(&was, &before)) else {
            return Ok(Some(pass)); // (neither opens it: rclone says so)
        };
        if weak(&pass) {
            vault::write_or_disk(home, BEFORE, pass.as_bytes())?;
            did(Did::KeptOld)?;
            pass = token_urlsafe(24).map_err(|e| Error::other(e.message))?;
            vault::write_or_disk(home, CONF_PASS, pass.as_bytes())?;
            did(Did::KeptNew)?;
        }
        for beside in beside(home, &conf) {
            let Ok(old) = std::fs::read(&beside) else {
                continue;
            };
            if let Some(plain) = open(&old, &before) {
                replace(&beside, &old, &plain, &pass)?;
            }
        }
        did(Did::Beside)?;
        if replace(&conf, &was, &plain, &pass)? {
            did(Did::Config)?;
            crate::logs::info(
                "the storage settings (rclone.conf) are locked again, with a new password",
            );
            return Ok(Some(pass));
        }
    }
    Err(Error::other(
        "something keeps writing rclone.conf: Fusion tries again next time",
    ))
}

/// The other files rclone or this left by the config.
fn beside(home: &Path, conf: &Path) -> Vec<std::path::PathBuf> {
    let mut dirs = vec![home];
    dirs.extend(conf.parent().filter(|d| *d != home));
    dirs.into_iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n != NAME && (n.starts_with("rclone.conf") || n.starts_with(".rclone.conf"))
        })
        .map(|e| e.path())
        .filter(|p| p != conf && p.is_file())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const PLAIN: &[u8] = b"[nas]\ntype = sftp\npass = invented-obscured\n\n";
    const OLD: &str = "0123456789abcdef0123456789abcdef";

    /// A home as 0.5.0 leaves it: the config locked with a weak password, which is in a stand-in secret store.
    fn home(name: &str) -> Result<PathBuf> {
        crate::storage::stand_in_store();
        let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let home = base.join(format!("rclone-conf-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home)?;
        vault::enable(&home)?;
        vault::write(&home, CONF_PASS, OLD.as_bytes())?;
        for n in [NAME, "rclone.conf.old123"] {
            std::fs::write(home.join(n), seal(PLAIN, OLD)?)?;
        }
        std::fs::write(home.join("rclone.conf.mine"), "not Fusion's")?;
        Ok(home)
    }

    /// Everything opens with the password that is kept, and nothing with the old one.
    fn sound(home: &Path) -> Result<()> {
        let pass = settle(home)?.unwrap_or_default();
        assert!(!weak(&pass) && pass.len() == 32);
        assert_eq!(kept(home, CONF_PASS)?.as_deref(), Some(pass.as_str()));
        for e in std::fs::read_dir(home)?.flatten() {
            let b = std::fs::read(e.path()).unwrap_or_default();
            assert!(
                open(&b, OLD).is_none(),
                "{:?} opens with the old password",
                e.path()
            );
            assert!(
                !b.windows(8).any(|w| w == b"invented"),
                "{:?} is readable",
                e.path()
            );
        }
        for n in [NAME, "rclone.conf.old123"] {
            assert_eq!(
                open(&std::fs::read(home.join(n))?, &pass).as_deref(),
                Some(PLAIN)
            );
        }
        assert_eq!(
            std::fs::read(home.join("rclone.conf.mine"))?,
            b"not Fusion's"
        );
        assert!(!home.join(CONF_PASS).exists() && !home.join(BEFORE).exists());
        Ok(())
    }

    #[test]
    fn a_weakly_locked_config_is_locked_again_once() -> Result<()> {
        let home = home("once")?;
        sound(&home)?;
        let (pass, bytes) = (settle(&home)?, std::fs::read(home.join(NAME))?);
        assert_eq!(settle(&home)?, pass);
        assert_eq!(
            std::fs::read(home.join(NAME))?,
            bytes,
            "left alone after that"
        );
        std::fs::remove_dir_all(&home)
    }

    #[test]
    fn stopped_anywhere_the_next_start_finishes() -> Result<()> {
        for at in [Did::KeptOld, Did::KeptNew, Did::Beside, Did::Config] {
            let home = home(&format!("{at:?}"))?;
            let out = settle_at(&home, &mut |d| {
                if d == at {
                    Err(Error::other("stopped"))
                } else {
                    Ok(())
                }
            });
            assert!(out.is_err());
            // whatever was reached, a password that is kept opens the config
            let conf = std::fs::read(home.join(NAME))?;
            let pass = opener(&home)?.unwrap_or_default();
            assert_eq!(open(&conf, &pass).as_deref(), Some(PLAIN), "after {at:?}");
            sound(&home)?;
            std::fs::remove_dir_all(&home)?;
        }
        Ok(())
    }

    #[test]
    fn written_back_with_the_old_password_it_is_locked_again() -> Result<()> {
        let home = home("back")?;
        let pass = settle(&home)?;
        std::fs::write(home.join(NAME), seal(PLAIN, OLD)?)?;
        assert_eq!(settle(&home)?, pass);
        sound(&home)?;
        std::fs::remove_dir_all(&home)
    }

    #[test]
    fn one_that_no_password_opens_stays_as_it_is() -> Result<()> {
        let home = home("neither")?;
        let theirs = seal(PLAIN, "another")?;
        std::fs::write(home.join(NAME), &theirs)?;
        assert_eq!(settle(&home)?.as_deref(), Some(OLD));
        assert_eq!(std::fs::read(home.join(NAME))?, theirs);
        std::fs::remove_dir_all(&home)
    }

    #[test]
    fn a_home_with_its_secrets_in_files_too() -> Result<()> {
        let home = home("files")?;
        vault::disable(&home)?;
        let pass = settle(&home)?.unwrap_or_default();
        assert!(!weak(&pass));
        assert_eq!(std::fs::read_to_string(home.join(CONF_PASS))?, pass);
        assert!(open(&std::fs::read(home.join(NAME))?, &pass).is_some());
        std::fs::remove_dir_all(&home)
    }

    /// Both ways with rclone itself, when FUSION_TEST_RCLONE names one.
    #[test]
    fn rclone_reads_ours_and_we_read_rclones() -> Result<()> {
        let Some(rclone) = std::env::var_os("FUSION_TEST_RCLONE") else {
            return Ok(());
        };
        let home = home("real")?;
        let conf = home.join(NAME);
        let run = |pass: &str, args: &[&str]| {
            std::process::Command::new(&rclone)
                .arg("--config")
                .arg(&conf)
                .args(args)
                .env("RCLONE_CONFIG_PASS", pass)
                .output()
                .map(|o| {
                    (
                        o.status.success(),
                        String::from_utf8_lossy(&o.stdout).into_owned(),
                    )
                })
        };
        let pass = settle(&home)?.unwrap_or_default();
        assert_eq!(
            run(&pass, &["listremotes", "--ask-password=false"])?,
            (true, "nas:\n".into())
        );
        assert!(!run(OLD, &["listremotes", "--ask-password=false"])?.0);
        // written back by an rclone that knows only the old password, then settled
        std::fs::write(&conf, seal(PLAIN, OLD)?)?;
        assert!(run(OLD, &["config", "create", "two", "local"])?.0);
        assert_eq!(settle(&home)?.as_deref(), Some(pass.as_str()));
        assert_eq!(run(&pass, &["listremotes"])?, (true, "nas:\ntwo:\n".into()));
        std::fs::remove_dir_all(&home)
    }
}
