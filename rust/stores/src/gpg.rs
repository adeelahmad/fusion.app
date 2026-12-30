//! An OpenPGP key (gpg's, on a YubiKey too) as one more way into the archive (ADR-150): a recovery key of its own is
//! made and encrypted to the person's public key. `gpg --decrypt` gives it back, and it's typed where a recovery key
//! is. Fusion never runs gpg and never sees the private key; what it writes down opens nothing by itself.

use fusion_catalogue::clock;
use fusion_config::{PyError, Result};
use fusion_reads::py::{dict, float, get_or_none as at, list, s, set};
use pgp::composed::{ArmorOptions, Deserializable as _, MessageBuilder, SignedPublicKey};
use pgp::crypto::sym::SymmetricKeyAlgorithm;
use pgp::packet::{Signature, SignatureType};
use pgp::types::{EncryptionKey, KeyDetails as _, Timestamp};
use pycompat::Py;

use crate::backup::{self, text_of};
use crate::offsite::Here;

fn err(m: impl Into<String>) -> PyError {
    PyError::new("BackupError", m.into())
}

/// The person's public key: its fingerprint, whose it is, and the message only its private half opens.
struct Sealed {
    fingerprint: String,
    who: String,
    message: String,
}

fn seconds(t: Timestamp) -> u64 {
    std::time::SystemTime::from(t)
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The newest of the key's own signatures over itself or a part of it, which says what it's for and until when.
fn newest<'a>(all: impl Iterator<Item = &'a Signature>) -> Option<&'a Signature> {
    all.max_by_key(|g| g.created().map_or(0, seconds))
}

fn over(made: Timestamp, says: &Signature, now: u64) -> bool {
    says.key_expiration_time()
        .and_then(|e| e.as_secs())
        .is_some_and(|n| seconds(made) + u64::from(n) <= now)
}

fn encrypts(g: &Signature) -> bool {
    let f = g.key_flags();
    f.encrypt_comms() || f.encrypt_storage()
}

/// `secret` encrypted to the public key in `armored`.
fn seal(armored: &str, secret: &str) -> Result<Sealed> {
    if armored.contains("PRIVATE KEY BLOCK") {
        return Err(err(
            "that's your private key: Fusion mustn't have it. Paste the public one (gpg --armor --export)",
        ));
    }
    let bad = |e: pgp::errors::Error| err(format!("that isn't a public key gpg can read: {e}"));
    let start = armored
        .find("-----BEGIN PGP PUBLIC KEY BLOCK-----")
        .ok_or_else(|| {
            err("paste the whole public key, from -----BEGIN PGP PUBLIC KEY BLOCK----- on")
        })?;
    let (key, _) = SignedPublicKey::from_string(&armored[start..]).map_err(bad)?;
    let (main, now) = (&key.primary_key, seconds(Timestamp::now()));
    if key
        .details
        .revocation_signatures
        .iter()
        .any(|g| g.verify_key(main).is_ok())
    {
        return Err(err("that key was revoked"));
    }
    // (other people's signatures on the key don't count)
    let of_users = key.details.users.iter().flat_map(|u| {
        u.signatures.iter().filter(|g| {
            g.typ() != Some(SignatureType::CertRevocation)
                && g.verify_certification(main, pgp::types::Tag::UserId, &u.id)
                    .is_ok()
        })
    });
    let of_key = key
        .details
        .direct_signatures
        .iter()
        .filter(|g| g.verify_key(main).is_ok());
    let says =
        newest(of_users.chain(of_key)).ok_or_else(|| err("that key isn't signed by itself"))?;
    if over(main.created_at(), says, now) {
        return Err(err("that key has expired"));
    }
    let part = key
        .public_subkeys
        .iter()
        .filter(|k| k.key.algorithm().can_encrypt() && k.verify_bindings(main).is_ok())
        .filter(|k| {
            let gone = |g: &Signature| g.typ() == Some(SignatureType::SubkeyRevocation);
            !k.signatures.iter().any(gone)
                && newest(k.signatures.iter())
                    .is_some_and(|g| encrypts(g) && !over(k.key.created_at(), g, now))
        })
        .max_by_key(|k| seconds(k.key.created_at()));
    let message = match part {
        Some(k) => encrypted(&k.key, secret),
        None if main.algorithm().can_encrypt() && encrypts(says) => encrypted(main, secret),
        None => {
            return Err(err(
                "that key can't be used to encrypt, or the part of it that does has expired",
            ));
        }
    }
    .map_err(|e| err(format!("nothing could be encrypted to that key: {e}")))?;
    let who = key.details.users.iter().find(|u| u.is_primary());
    Ok(Sealed {
        fingerprint: main.fingerprint().to_string().to_uppercase(),
        who: who
            .or_else(|| key.details.users.first())
            .map(|u| String::from_utf8_lossy(u.id.id()).into_owned())
            .unwrap_or_default(),
        message,
    })
}

/// (the older of OpenPGP's two containers: every gpg opens it)
fn encrypted(to: &impl EncryptionKey, secret: &str) -> pgp::errors::Result<String> {
    let mut rng = rand::rng();
    let mut m = MessageBuilder::from_bytes("", format!("{secret}\n").into_bytes())
        .seipd_v1(&mut rng, SymmetricKeyAlgorithm::AES256);
    m.encrypt_to_key(&mut rng, to)?;
    m.to_armored_string(&mut rng, ArmorOptions::default())
}

fn restic_name(fingerprint: &str) -> String {
    let short = fingerprint.get(fingerprint.len().saturating_sub(16)..);
    format!("fusion GPG key {}", short.unwrap_or(fingerprint))
}

fn fingerprint_of(slot: &Py) -> String {
    text_of(at(slot, "openpgp"), "fingerprint")
}

/// The keys added to a keys.json: `{fingerprint, who, at, message}` each.
pub fn keys_in(doc: &Py) -> Vec<Py> {
    match at(doc, "more") {
        Py::List(more) => more
            .iter()
            .map(|m| at(m, "openpgp"))
            .filter(|k| k.truthy())
            .cloned()
            .collect(),
        _ => Vec::new(),
    }
}

/// The ones that open this computer's archive.
pub fn keys(h: &Here) -> Vec<Py> {
    backup::local(h).map_or_else(Vec::new, |d| keys_in(at(&d, "doc")))
}

/// `doc` without the key of this fingerprint, and whether it had it.
fn without(doc: &mut Py, fingerprint: &str) -> bool {
    let Py::List(more) = at(doc, "more").clone() else {
        return false;
    };
    let left: Vec<Py> = more
        .iter()
        .filter(|m| fingerprint_of(m) != fingerprint)
        .cloned()
        .collect();
    let had = left.len() < more.len();
    set(doc, "more", list(left));
    backup::drop_restic_key(doc, &restic_name(fingerprint));
    had
}

/// Lets the holder of this public key into the archive and its backups (each place learns of it with its next one).
pub fn add(h: &Here, armored: &str) -> Result<()> {
    let Some((key, mut doc)) = backup::local_place_key(h).filter(|_| !backup::unshown(h)) else {
        return Err(err("set up backups first: there's no key yet"));
    };
    let (text, raw) = backup::new_recovery()?;
    let sealed = seal(armored, &text)?;
    without(&mut doc, &sealed.fingerprint);
    let slot = dict([
        ("kind", s("recovery")),
        (
            "sealed",
            s(backup::sealed_for(
                &key.master,
                &raw,
                &text_of(&doc, "key_id"),
            )?),
        ),
        (
            "openpgp",
            dict([
                ("fingerprint", s(sealed.fingerprint.as_str())),
                ("who", s(sealed.who)),
                ("at", float(clock::time())),
                ("message", s(sealed.message)),
            ]),
        ),
    ]);
    let mut more = match at(&doc, "more") {
        Py::List(v) => v.to_vec(),
        _ => Vec::new(),
    };
    more.push(slot);
    set(&mut doc, "more", list(more));
    let who = restic_name(&sealed.fingerprint);
    backup::add_restic_key(&mut doc, &key.master, &who, &text)?;
    backup::keep_doc(h, &key.master, doc)
}

/// It stops opening the archive now, and the backups at each place with the next one there.
pub fn remove(h: &Here, fingerprint: &str) -> Result<()> {
    let Some((key, mut doc)) = backup::local_place_key(h) else {
        return Err(err("there's no key for the backups yet"));
    };
    if fingerprint.is_empty() || !without(&mut doc, fingerprint) {
        return Err(err("no such GPG key"));
    }
    backup::keep_doc(h, &key.master, doc)
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::path::Path;
    use std::process::{Command, Stdio};

    use super::*;
    use crate::locked::tests::a_home;

    /// gpg with a folder of its own; None where it isn't installed.
    fn gpg(dir: &Path, args: &[&str], input: &str) -> Option<String> {
        let mut c = Command::new("gpg")
            // (from inside it: the gpg that comes with Git for Windows doesn't take a C:\ path)
            .current_dir(dir)
            .args(["--homedir", "."])
            .args(["--batch", "--yes", "--quiet", "--trust-model", "always"])
            .args(["--pinentry-mode", "loopback", "--passphrase", ""])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .ok()?;
        c.stdin.take()?.write_all(input.as_bytes()).ok()?;
        let out = c.wait_with_output().ok()?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    #[test]
    fn a_gpg_key_opens_the_archive() -> Result<()> {
        // (short: gpg's agent makes a socket in it)
        let dir = std::env::temp_dir().join(format!("g{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ring = dir.join("k");
        std::fs::create_dir_all(&ring).map_err(|e| err(e.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(&ring, std::fs::Permissions::from_mode(0o700));
        }
        if Command::new("gpg").arg("--version").output().is_err() {
            return Ok(());
        }
        let run = |args: &[&str], input: &str| {
            gpg(&ring, args, input).ok_or_else(|| err("gpg didn't start"))
        };
        let h = a_home(&dir, "home");
        std::fs::create_dir_all(&h.home).map_err(|e| err(e.to_string()))?;
        assert!(add(&h, "x").is_err());
        let recovery = backup::start(&h)?.ok_or_else(|| err("a key already"))?;
        let master = |typed: &str| -> Result<fusion_secret::Zeroizing<Vec<u8>>> {
            let d = backup::local(&h).ok_or_else(|| err("no key"))?;
            backup::unlock_master(at(&d, "doc"), "", typed)
        };

        // the kinds of key gpg makes: curves, and RSA as older YubiKeys have it
        for (who, kind) in [("Ada <ada@example.com>", "ed25519"), ("Bo", "rsa2048")] {
            run(&["--quick-generate-key", who, kind, "cert", "never"], "")?;
            let fpr = run(&["--list-keys", "--with-colons", who], "")?
                .lines()
                .find(|l| l.starts_with("fpr"))
                .and_then(|l| l.split(':').nth(9).map(str::to_string))
                .ok_or_else(|| err("no fingerprint"))?;
            let public = |r: &[&str]| run(&[&["--armor", "--export"], r].concat(), "");
            // (no part that encrypts yet)
            assert!(add(&h, &public(&[&fpr])?).is_err());
            let enc = if kind == "ed25519" { "cv25519" } else { kind };
            run(&["--quick-add-key", &fpr, enc, "encr", "never"], "")?;
            add(&h, &format!("My key:\n{}", public(&[&fpr])?))?;
            add(&h, &public(&[&fpr])?)?; // (again: in place of the first)
            let slot = keys(&h).pop().ok_or_else(|| err("not kept"))?;
            assert_eq!(text_of(&slot, "fingerprint"), fpr);
            assert_eq!(text_of(&slot, "who"), who);
            let typed = run(&["--decrypt"], &text_of(&slot, "message"))?;
            assert_ne!(typed.trim(), recovery);
            assert_eq!(master(&typed)?, master(&recovery)?);
        }
        assert_eq!(keys(&h).len(), 2);
        let private = run(&["--armor", "--export-secret-keys", "Bo"], "")?;
        assert!(add(&h, &private).is_err_and(|e| e.message.contains("private")));

        // expired, and revoked
        run(
            &[
                "--quick-generate-key",
                "Cy",
                "default",
                "default",
                "seconds=1",
            ],
            "",
        )?;
        std::thread::sleep(std::time::Duration::from_secs(2));
        let old = run(&["--armor", "--export", "Cy"], "")?;
        assert!(add(&h, &old).is_err_and(|e| e.message.contains("expired")));

        // a new recovery key leaves them; one that's removed opens nothing any more
        let slot = keys(&h).remove(0);
        let typed = run(&["--decrypt"], &text_of(&slot, "message"))?;
        let newer = backup::renew_recovery(&h)?;
        assert!(master(&recovery).is_err() && master(&typed).is_ok());
        remove(&h, &text_of(&slot, "fingerprint"))?;
        assert!(remove(&h, &text_of(&slot, "fingerprint")).is_err());
        assert!(master(&typed).is_err() && master(&newer).is_ok());
        assert_eq!(keys(&h).len(), 1);
        let d = backup::local(&h).ok_or_else(|| err("no key"))?;
        assert!(matches!(at(at(&d, "doc"), "restic"), Py::List(v) if v.len() == 2));

        let _ = Command::new("gpgconf")
            .arg("--homedir")
            .arg(&ring)
            .args(["--kill", "gpg-agent"])
            .output();
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
