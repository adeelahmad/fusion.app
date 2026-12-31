//! Encrypted backups, and putting them back: the places they go, their schedule, how long they're kept, the key, and
//! the restored catalogue and settings going in place. What's in a backup, and making and checking one, is
//! [`crate::repository`]: restic's format (ADR-164).
//!
//! The backups made before that, in the original's format (pytts/backup.py), are read here still, and never deleted:
//! in <place>/<machine>/, files cut in 1 MiB pieces, each stored once, named by HMAC-SHA256 (a key derived from the
//! backup key) of what's in it, zlib-compressed and sealed with AES-256-GCM (its name the associated data); a backup's
//! manifest sealed the same way in snapshots/<time>.bin; keys.json holds the key locked by the recovery key (HKDF) and,
//! when there is one, the passphrase (scrypt).

use std::collections::HashSet;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::Engine as _;
use fusion_catalogue::clock;
use fusion_config::{PyError, Result};
use fusion_reads::py::{dict, float, get_or_none as at, int, list, number, py_int, s, set};
use fusion_reads::storage as ST;
use fusion_secret::Zeroizing;
use hmac::{Hmac, Mac};
use pycompat::datetime::{Moment, fromtimestamp, ord_to_ymd, ymd_to_ord};
use pycompat::{Dict, Py};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::Sha256;

use crate::offsite::{self, Here};

pub const FORMAT: i64 = 1;
pub const CHUNK: usize = 1 << 20;
pub const CONTENTS: [&str; 4] = ["catalogue", "settings", "transcripts", "recordings"];
/// Contents the original app didn't have, kept apart so its defaults (and parity) stay as they were. `email` (every
/// message the watched accounts took, relevant or held back, ADR-122) also goes with `recordings` (the source files),
/// so the default and every backup place set up before it came take it.
pub const MORE_CONTENTS: [&str; 1] = ["email"];
const KEEP: [(&str, i64); 4] = [("last", 7), ("daily", 7), ("weekly", 4), ("monthly", 12)];
const KINDS: [&str; 4] = ["hours", "daily", "weekly", "manual"];
const SCRYPT_LOG_N: u8 = 17;
const SCRYPT_R: u32 = 8;
const SCRYPT_P: u32 = 1;
// (Fusion's flows.json and plugins.json, and its flows folder with each flow's history, are settings too (ADR-025,
// ADR-027); flows.db, the derived store and made things are rebuilt, never backed up, as ask.db)
pub const PENDING: &str = "restore-pending";

pub type Log<'a> = &'a (dyn Fn(&str) + Sync);
pub type Progress<'a> = &'a (dyn Fn(u64, u64) + Sync);

pub fn err(m: impl Into<String>) -> PyError {
    PyError::new("BackupError", m)
}

fn os(e: &std::io::Error, p: &Path) -> PyError {
    PyError::new("OSError", format!("{}: {e}", p.display()))
}

fn sql(e: &rusqlite::Error) -> PyError {
    PyError::new("OperationalError", e.to_string())
}

pub(crate) fn b64(data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(data)
}

pub(crate) fn unb64(text: &str) -> Result<Vec<u8>> {
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .map_err(|e| PyError::new("Error", e.to_string()))
}

/// From the system's own secure source, or an error: keys and nonces are never made from anything weaker.
pub(crate) fn random_bytes(n: usize) -> Result<Vec<u8>> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b)
        .map_err(|e| err(format!("this computer gave no secure random numbers: {e}")))?;
    Ok(b)
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn hmac256(key: &[u8], data: &[u8]) -> [u8; 32] {
    // INFALLIBLE: HMAC takes a key of any length
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).unwrap_or_else(|_| unreachable!());
    m.update(data);
    m.finalize().into_bytes().into()
}

/// HKDF-SHA256 (RFC 5869) with the salt "pytts-backup", 32 bytes.
pub(crate) fn hkdf(key: &[u8], info: &[u8]) -> Zeroizing<[u8; 32]> {
    let prk = Zeroizing::new(hmac256(b"pytts-backup", key));
    Zeroizing::new(hmac256(&*prk, &[info, b"\x01"].concat()))
}

pub(crate) fn seal(key: &[u8], data: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| err(e.to_string()))?;
    let mut out = random_bytes(12)?;
    let sealed = cipher
        .encrypt(Nonce::from_slice(&out), Payload { msg: data, aad })
        .map_err(|_| err("sealing failed"))?;
    out.extend(sealed);
    Ok(out)
}

pub(crate) fn open(key: &[u8], blob: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    let bad =
        || err("it doesn't open with this key (a wrong passphrase or recovery key, or damaged)");
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| bad())?;
    if blob.len() < 12 {
        return Err(bad());
    }
    cipher
        .decrypt(
            Nonce::from_slice(&blob[..12]),
            Payload {
                msg: &blob[12..],
                aad,
            },
        )
        .map_err(|_| bad())
}

/// The key everything is encrypted with, and the two derived from it.
#[derive(Clone)]
pub struct Keys {
    pub key_id: String,
    enc: Zeroizing<[u8; 32]>,
    ids: Zeroizing<[u8; 32]>,
    /// The key it came from, and the keys.json that gave it, when it was opened from one.
    root: Option<std::sync::Arc<(Zeroizing<Vec<u8>>, Py)>>,
}

impl Keys {
    pub fn new(master: &[u8], key_id: &str) -> Keys {
        Keys {
            enc: hkdf(master, b"pytts-backup pieces"),
            ids: hkdf(master, b"pytts-backup names"),
            key_id: key_id.into(),
            root: None,
        }
    }

    /// The same key for something other than backups (ADR-150): its own two keys, so what is sealed for one is never
    /// taken for the other.
    pub fn of(master: &[u8], key_id: &str, purpose: &str) -> Keys {
        Keys {
            enc: hkdf(master, format!("fusion {purpose} contents").as_bytes()),
            ids: hkdf(master, format!("fusion {purpose} names").as_bytes()),
            key_id: key_id.into(),
            root: None,
        }
    }

    /// The two keys themselves, for a format with its own cryptography (the backups' repository).
    pub(crate) fn raw(&self) -> (&[u8; 32], &[u8; 32]) {
        (&self.enc, &self.ids)
    }

    /// The key itself, for a format with a key of its own (a locked database).
    pub fn secret(&self) -> &[u8; 32] {
        &self.enc
    }

    /// The same archive's keys for another use; None when these weren't opened from a keys.json.
    pub fn for_use(&self, purpose: &str) -> Option<Keys> {
        let root = self.root.clone()?;
        let mut keys = Keys::of(&root.0, &self.key_id, purpose);
        keys.root = Some(root);
        Some(keys)
    }

    /// Kept as this computer's, when it has none ([`adopt`]).
    pub fn keep_here(&self, h: &Here) -> Result<bool> {
        self.root
            .as_ref()
            .map_or(Ok(false), |root| adopt(h, &root.0, &root.1))
    }

    pub fn name(&self, data: &[u8]) -> String {
        hex(&hmac256(&*self.ids, data))
    }

    pub fn seal(&self, data: &[u8], aad: &str) -> Result<Vec<u8>> {
        use std::io::Write as _;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
        let packed = z
            .write_all(data)
            .and_then(|()| z.finish())
            .map_err(|e| err(e.to_string()))?;
        seal(&*self.enc, &packed, aad.as_bytes())
    }

    pub fn open(&self, blob: &[u8], aad: &str) -> Result<Vec<u8>> {
        let packed = open(&*self.enc, blob, aad.as_bytes())?;
        let mut out = Vec::new();
        flate2::read::ZlibDecoder::new(&packed[..])
            .read_to_end(&mut out)
            .map_err(|e| {
                PyError::new("error", format!("Error -3 while decompressing data: {e}"))
            })?;
        Ok(out)
    }
}

fn passphrase_kek(
    passphrase: &str,
    salt: &[u8],
    n: i64,
    r: i64,
    p: i64,
) -> Result<Zeroizing<[u8; 32]>> {
    let bad = || {
        PyError::new(
            "ValueError",
            "Invalid parameter combination for n, r, p, maxmem.",
        )
    };
    let log_n = u8::try_from(n.max(1).ilog2()).map_err(|_| bad())?;
    if n < 2 || 1i64 << log_n != n {
        return Err(bad());
    }
    let r = u32::try_from(r).map_err(|_| bad())?;
    let p = u32::try_from(p).map_err(|_| bad())?;
    let params = scrypt::Params::new(log_n, r, p, 32).map_err(|_| bad())?;
    let mut out = Zeroizing::new([0u8; 32]);
    scrypt::scrypt(passphrase.as_bytes(), salt, &params, &mut *out).map_err(|_| bad())?;
    Ok(out)
}

const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

fn b32encode(raw: &[u8]) -> String {
    let (mut out, mut buf, mut bits) = (String::new(), 0u64, 0u32);
    for &b in raw {
        buf = (buf << 8) | u64::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(char::from(
                B32[usize::try_from((buf >> bits) & 31).unwrap_or(0)],
            ));
        }
    }
    if bits > 0 {
        out.push(char::from(
            B32[usize::try_from((buf << (5 - bits)) & 31).unwrap_or(0)],
        ));
    }
    out
}

fn b32decode(text: &str) -> Option<Vec<u8>> {
    let (mut out, mut buf, mut bits) = (Vec::new(), 0u64, 0u32);
    for ch in text.bytes() {
        buf = (buf << 5) | u64::try_from(B32.iter().position(|c| *c == ch)?).ok()?;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((buf >> bits) & 255).ok()?);
        }
    }
    Some(out)
}

/// A recovery key: 20 random bytes, shown as 8 groups of 4 letters and digits.
pub fn new_recovery() -> Result<(String, Vec<u8>)> {
    let raw = random_bytes(20)?;
    let text = b32encode(&raw);
    let groups: Vec<&str> = (0..32).step_by(4).map(|i| &text[i..i + 4]).collect();
    Ok((groups.join("-"), raw))
}

/// A recovery key as it's shown, however it was typed.
fn recovery_text(typed: &str) -> Result<String> {
    let text = b32encode(&recovery_bytes(typed)?);
    let groups: Vec<&str> = (0..32).step_by(4).map(|i| &text[i..i + 4]).collect();
    Ok(groups.join("-"))
}

pub fn recovery_bytes(text: &str) -> Result<Vec<u8>> {
    let clean: String = text
        .to_uppercase()
        .chars()
        .filter(|c| pycompat::is_alnum(*c))
        .collect::<String>()
        .replace('0', "O")
        .replace('1', "I");
    if clean.chars().count() != 32 {
        return Err(err(
            "a recovery key is 32 letters and digits (8 groups of 4)",
        ));
    }
    b32decode(&clean).ok_or_else(|| err("that isn't a recovery key"))
}

/// `str(d.get(k) or "")`.
pub fn text_of(d: &Py, k: &str) -> String {
    match at(d, k) {
        v if v.truthy() => v.to_str(),
        _ => String::new(),
    }
}

fn scrypt_doc(salt: &[u8]) -> Py {
    dict([
        ("n", int(1 << SCRYPT_LOG_N)),
        ("r", int(i64::from(SCRYPT_R))),
        ("p", int(i64::from(SCRYPT_P))),
        ("salt", s(b64(salt))),
    ])
}

fn lock_with_passphrase(
    master: &[u8],
    passphrase: &str,
    salt: &[u8],
    aad: &[u8],
) -> Result<String> {
    let kek = passphrase_kek(
        passphrase,
        salt,
        1 << SCRYPT_LOG_N,
        i64::from(SCRYPT_R),
        i64::from(SCRYPT_P),
    )?;
    Ok(b64(&seal(&*kek, master, aad)?))
}

/// keys.json: the key, locked by the passphrase and by the recovery key.
pub fn key_doc(master: &[u8], key_id: &str, passphrase: &str, recovery: &[u8]) -> Result<Py> {
    let salt = random_bytes(16)?;
    let aad = format!("pytts-backup key {key_id}");
    Ok(dict([
        ("format", int(FORMAT)),
        ("key_id", s(key_id)),
        ("scrypt", scrypt_doc(&salt)),
        (
            "passphrase",
            s(lock_with_passphrase(
                master,
                passphrase,
                &salt,
                aad.as_bytes(),
            )?),
        ),
        (
            "recovery",
            s(b64(&seal(
                &*hkdf(recovery, b"pytts-backup recovery"),
                master,
                aad.as_bytes(),
            )?)),
        ),
    ]))
}

/// The key from keys.json, with the passphrase or the recovery key.
pub fn unlock(doc: &Py, passphrase: &str, recovery: &str) -> Result<Keys> {
    unlock_master(doc, passphrase, recovery).map(|master| rooted(master, doc))
}

fn rooted(master: Zeroizing<Vec<u8>>, doc: &Py) -> Keys {
    let mut keys = Keys::new(&master, &text_of(doc, "key_id"));
    keys.root = Some(std::sync::Arc::new((master, doc.clone())));
    keys
}

/// The key itself. `more` in keys.json is room for other ways in (ADR-150): each a further recovery key's copy
/// (`{"kind": "recovery", "sealed": ..}`), such as one a person keeps encrypted to their GPG key. A kind this version
/// doesn't know is passed over.
pub fn unlock_master(doc: &Py, passphrase: &str, recovery: &str) -> Result<Zeroizing<Vec<u8>>> {
    if passphrase.is_empty() && recovery.is_empty() {
        return Err(err(
            "the passphrase or the recovery key is needed to open these backups",
        ));
    }
    let key_id = text_of(doc, "key_id");
    let aad = format!("pytts-backup key {key_id}");
    if !passphrase.is_empty() {
        let sc = at(doc, "scrypt");
        let num = |k: &str, d: i64| match at(sc, k) {
            Py::None => Ok(d),
            v => py_int(v).map_err(|e| PyError::new("ValueError", e)),
        };
        let kek = passphrase_kek(
            passphrase,
            &unb64(&text_of(sc, "salt"))?,
            num("n", 1 << SCRYPT_LOG_N)?,
            num("r", i64::from(SCRYPT_R))?,
            num("p", i64::from(SCRYPT_P))?,
        )?;
        match unb64(&text_of(doc, "passphrase")).and_then(|blob| open(&*kek, &blob, aad.as_bytes()))
        {
            Ok(master) => return Ok(Zeroizing::new(master)),
            Err(_) if recovery.is_empty() => {
                return Err(err("that passphrase doesn't open these backups"));
            }
            Err(_) => {}
        }
    }
    recovery_bytes(recovery)
        .and_then(|raw| {
            let kek = hkdf(&raw, b"pytts-backup recovery");
            let mut sealed = vec![text_of(doc, "recovery")];
            if let Py::List(more) = at(doc, "more") {
                sealed.extend(
                    more.iter()
                        .filter(|m| text_of(m, "kind") == "recovery")
                        .map(|m| text_of(m, "sealed")),
                );
            }
            sealed
                .iter()
                .find_map(|t| open(&*kek, &unb64(t).ok()?, aad.as_bytes()).ok())
                .map(Zeroizing::new)
                .ok_or_else(|| err("no copy opens"))
        })
        .map_err(|_| err("that recovery key doesn't open these backups"))
}

/// The backups' key in the home (fusion_config::vault keeps it in the OS's secret store when the home uses one).
const KEY_FILE: &str = "backup-key.json";

pub fn key_file(h: &Here) -> PathBuf {
    h.home.join(KEY_FILE)
}

/// The backups' key kept: in the OS's secret store when the home keeps its secrets there, else the file.
fn write_key(h: &Here, data: &str) -> Result<()> {
    match fusion_config::vault::write(&h.home, KEY_FILE, data.as_bytes()) {
        Ok(true) => Ok(()),
        Ok(false) => write_private(&key_file(h), data),
        Err(e) => Err(os(&e, &key_file(h))),
    }
}

/// `{key_id, master, doc}` kept here, or None (no passphrase set yet).
pub fn local(h: &Here) -> Option<Py> {
    let d = fusion_config::vault::read_to_string(&h.home, KEY_FILE)
        .ok()
        .and_then(|t| pycompat::json_loads(&t).ok())?;
    (at(&d, "master").truthy() && at(&d, "doc").truthy()).then_some(d)
}

pub fn local_keys(h: &Here) -> Option<Keys> {
    let d = local(h)?;
    let mut keys = rooted(
        unb64(&text_of(&d, "master")).map(Zeroizing::new).ok()?,
        at(&d, "doc"),
    );
    keys.key_id = text_of(&d, "key_id");
    Some(keys)
}

/// What opens a computer's backups at a place: the repository's (restic's format, ADR-164) and the ones made before it.
#[derive(Clone)]
pub struct PlaceKey {
    pub(crate) master: Zeroizing<Vec<u8>>,
    pub old: Keys,
    /// The keys.json it was opened from, when it isn't this computer's own.
    doc: Option<Py>,
}

impl PlaceKey {
    fn new(master: Zeroizing<Vec<u8>>, doc: &Py) -> PlaceKey {
        PlaceKey {
            old: rooted(master.clone(), doc),
            master,
            doc: None,
        }
    }

    /// Kept here when this computer has no key: after its disk died, or on a new one, the same recovery key goes on
    /// opening everything.
    pub fn adopt(&self, h: &Here) -> Result<bool> {
        self.doc
            .as_ref()
            .map_or(Ok(false), |d| adopt(h, &self.master, d))
    }

    pub(crate) fn repository(&self) -> rustic_core::repofile::MasterKey {
        crate::repository::master_key(&self.master, &self.old.key_id)
    }

    /// The password that opens the repository in restic itself.
    pub fn restic_password(&self) -> String {
        crate::repository::password(&self.master, &self.old.key_id)
    }
}

/// This computer's own, and its keys.json.
pub fn local_place_key(h: &Here) -> Option<(PlaceKey, Py)> {
    let old = local_keys(h)?;
    let root = old.root.clone()?;
    let key = PlaceKey {
        master: root.0.clone(),
        old,
        doc: None,
    };
    Some((key, root.1.clone()))
}

/// This computer's key, for something other than backups ([`Keys::of`]).
pub fn local_keys_of(h: &Here, purpose: &str) -> Option<Keys> {
    local_keys(h)?.for_use(purpose)
}

/// A key opened from what it locked (another computer's, or this one's before its disk died), kept here when this
/// computer has none: one passphrase and one recovery key for everything. False when it has its own.
pub fn adopt(h: &Here, master: &[u8], doc: &Py) -> Result<bool> {
    if let Some(have) = local(h) {
        // (one made here for a place that couldn't be used, never shown to anyone, gives way)
        let unused = at(&have, "unshown").truthy()
            && destinations(h).is_empty()
            && !h.home.join(crate::locked::MARKER).exists();
        if !unused || text_of(&have, "key_id") == text_of(doc, "key_id") {
            return Ok(false);
        }
    }
    let file = dict([
        ("key_id", s(text_of(doc, "key_id"))),
        ("master", s(b64(master))),
        ("doc", doc.clone()),
        ("made", float(clock::time())),
    ]);
    write_key(h, &dumps(&file))?;
    Ok(true)
}

pub(crate) fn write_private(path: &Path, data: &str) -> Result<()> {
    use std::io::Write as _;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| os(&e, dir))?;
    }
    let tmp = path.with_extension("tmp");
    o.open(&tmp)
        .and_then(|mut f| f.write_all(data.as_bytes()))
        .map_err(|e| os(&e, &tmp))?;
    std::fs::rename(&tmp, path).map_err(|e| os(&e, path))
}

fn dumps(v: &Py) -> String {
    pycompat::json_dumps(v, true).unwrap_or_default()
}

fn dumps_with(v: &Py, indent: Option<usize>, ensure_ascii: bool) -> String {
    let o = pycompat::JsonOpts {
        ensure_ascii,
        indent,
        ..pycompat::JsonOpts::default()
    };
    pycompat::json_dumps_opts(v, &o).unwrap_or_default()
}

/// The repository's key file for one more way in ([`crate::repository::key_file`]), in place of the one `who` had.
pub(crate) fn add_restic_key(doc: &mut Py, master: &[u8], who: &str, password: &str) -> Result<()> {
    drop_restic_key(doc, who);
    let mut all: Vec<Py> = match at(doc, "restic") {
        Py::List(v) => v.clone(),
        _ => Vec::new(),
    };
    all.push(crate::repository::key_file(
        master,
        &text_of(doc, "key_id"),
        password,
        who,
    )?);
    set(doc, "restic", list(all));
    Ok(())
}

pub(crate) fn drop_restic_key(doc: &mut Py, who: &str) {
    if let Py::List(v) = at(doc, "restic") {
        let left: Vec<Py> = v
            .iter()
            .filter(|k| text_of(k, "who") != who)
            .cloned()
            .collect();
        set(doc, "restic", list(left));
    }
}

/// The same key with other ways in; whether the recovery key is kept stays as it was.
pub(crate) fn keep_doc(h: &Here, master: &[u8], doc: Py) -> Result<()> {
    let not_kept = local(h).is_some_and(|d| matches!(at(&d, "kept"), Py::Bool(false)));
    keep_key(h, master, doc, !not_kept)
}

fn keep_key(h: &Here, master: &[u8], doc: Py, kept: bool) -> Result<()> {
    let before = local(h);
    let made = before
        .as_ref()
        .map_or_else(|| float(clock::time()), |b| at(b, "made").clone());
    let mut file = dict([
        ("key_id", s(text_of(&doc, "key_id"))),
        ("master", s(b64(master))),
        ("doc", doc),
        ("made", made),
        ("kept", Py::Bool(kept)),
    ]);
    if before.is_some() {
        set(&mut file, "changed", float(clock::time()));
    }
    write_key(h, &dumps(&file))?;
    crate::locked::passphrase_changed(h)
}

/// The key made by itself, with no passphrase: the recovery key (returned, shown once) opens the backups elsewhere.
/// None when there's a key already.
pub fn start(h: &Here) -> Result<Option<String>> {
    if local(h).is_some() {
        return Ok(None);
    }
    let key_id = hex(&random_bytes(8)?);
    let master = Zeroizing::new(random_bytes(32)?);
    let (text, raw) = new_recovery()?;
    let mut doc = dict([("format", int(FORMAT)), ("key_id", s(key_id.as_str()))]);
    lock_with_recovery(&mut doc, &master, &text, &raw)?;
    keep_key(h, &master, doc, false)?;
    Ok(Some(text))
}

/// The key itself, as the recovery key `raw` opens it.
pub(crate) fn sealed_for(master: &[u8], raw: &[u8], key_id: &str) -> Result<String> {
    let aad = format!("pytts-backup key {key_id}");
    let kek = hkdf(raw, b"pytts-backup recovery");
    Ok(b64(&seal(&*kek, master, aad.as_bytes())?))
}

fn lock_with_recovery(doc: &mut Py, master: &[u8], text: &str, raw: &[u8]) -> Result<()> {
    let sealed = sealed_for(master, raw, &text_of(doc, "key_id"))?;
    set(doc, "recovery", s(sealed));
    add_restic_key(doc, master, "fusion recovery key", text)
}

/// A new recovery key (returned, shown once) in place of the one before, which stops opening the backups at each place
/// with its next backup.
pub fn renew_recovery(h: &Here) -> Result<String> {
    let Some((key, mut doc)) = local_place_key(h) else {
        return Err(err("there's no key for the backups yet"));
    };
    crate::vault_lock::can_renew(h)?;
    let (text, raw) = new_recovery()?;
    lock_with_recovery(&mut doc, &key.master, &text, &raw)?;
    keep_key(h, &key.master, doc, false)?;
    crate::vault_lock::recovery_renewed(h, &raw)?;
    crate::locked::recovery_changed(h)?;
    Ok(text)
}

/// The key was made for a place that couldn't be used, so nobody has seen its recovery key: the next one asked for
/// ([`unshown`]) is a new one.
pub(crate) fn mark_unshown(h: &Here) -> Result<()> {
    let Some(mut have) = local(h) else {
        return Ok(());
    };
    set(&mut have, "unshown", Py::Bool(true));
    write_key(h, &dumps(&have))
}

pub(crate) fn unshown(h: &Here) -> bool {
    local(h).is_some_and(|d| at(&d, "unshown").truthy())
}

/// The person has kept the recovery key somewhere.
pub fn recovery_kept(h: &Here) -> Result<()> {
    let Some(mut have) = local(h) else {
        return Err(err("there's no key for the backups yet"));
    };
    set(&mut have, "kept", Py::Bool(true));
    write_key(h, &dumps(&have))
}

/// The fewest characters a new passphrase has: what it locks may be tried against guesses for years (as in sync).
pub const MIN_PASSPHRASE: usize = 12;

pub(crate) fn good_enough(passphrase: &str) -> Result<()> {
    if passphrase.chars().count() < MIN_PASSPHRASE {
        return Err(err(format!(
            "a passphrase is at least {MIN_PASSPHRASE} characters. Four or five words that don't go together are easy to \
             remember and hard to guess"
        )));
    }
    let kinds: std::collections::HashSet<char> =
        passphrase.chars().flat_map(char::to_lowercase).collect();
    if kinds.len() < 5 {
        return Err(err(
            "that passphrase is too easy to guess. Try four or five words that don't go together",
        ));
    }
    Ok(())
}

/// Whether this computer's passphrase was set by a Fusion that made guessing it easier than it is now: setting it again
/// is enough.
pub fn old_passphrase(h: &Here) -> bool {
    local(h).is_some_and(|d| {
        let doc = at(&d, "doc");
        at(doc, "passphrase").truthy()
            && py_int(at(at(doc, "scrypt"), "n")).is_ok_and(|n: i64| n < 1 << SCRYPT_LOG_N)
    })
}

/// The first time: a new key, and its recovery key (returned, shown once). Later: the passphrase set or changed (the
/// old one, or the recovery key, says it's you; a key without a passphrase takes its first); the key and the recovery
/// key stay.
pub fn set_passphrase(h: &Here, passphrase: &str, old: &str, recovery: &str) -> Result<Py> {
    good_enough(passphrase)?;
    let shown = match start(h)? {
        None if unshown(h) => Some(renew_recovery(h)?),
        shown => shown,
    };
    let Some((key, mut doc)) = local_place_key(h) else {
        return Err(err(
            "the key for the backups couldn't be kept on this computer",
        ));
    };
    let kept = at(&local(h).unwrap_or(Py::None), "kept").clone();
    let kept = !matches!(kept, Py::Bool(false));
    if at(&doc, "passphrase").truthy() {
        unlock(&doc, old, recovery)?; // (fails when neither opens it)
    }
    let salt = random_bytes(16)?;
    let key_id = text_of(&doc, "key_id");
    let aad = format!("pytts-backup key {key_id}");
    set(&mut doc, "scrypt", scrypt_doc(&salt));
    set(
        &mut doc,
        "passphrase",
        s(lock_with_passphrase(
            &key.master,
            passphrase,
            &salt,
            aad.as_bytes(),
        )?),
    );
    add_restic_key(&mut doc, &key.master, "fusion passphrase", passphrase)?;
    if !recovery.is_empty() && unlock_master(&doc, "", recovery).is_ok() {
        // (a recovery key from before restic's format opens it in restic too, now that it's known)
        let (text, raw) = (recovery_text(recovery)?, recovery_bytes(recovery)?);
        lock_with_recovery(&mut doc, &key.master, &text, &raw)?;
    }
    keep_key(h, &key.master, doc, kept)?;
    let mut out = dict([("key_id", s(key_id)), ("new", Py::Bool(shown.is_some()))]);
    if let Some(text) = shown {
        set(&mut out, "recovery_key", s(text));
    }
    Ok(out)
}

// ------------------------------------------------------------------------- the places

/// remote:path (rclone), not a folder here (C:\ is a drive, not a remote).
pub fn is_remote(where_: &str) -> bool {
    if where_.is_empty() || where_.starts_with(['/', '~', '.']) {
        return false;
    }
    let head = where_.split(':').next().unwrap_or("");
    where_.contains(':') && head.chars().count() > 1 && !head.contains(['/', '\\'])
}

/// `str(Path(p))`: separators doubled, `.` parts and a trailing slash gone.
fn normal(p: &str) -> String {
    let out: PathBuf = Path::new(p)
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .collect();
    match out.to_string_lossy().into_owned() {
        t if t.is_empty() => ".".into(),
        t => t,
    }
}

/// A place backups go: a folder here, or rclone's remote:path. Paths in it are relative ("chunks/ab/abcd").
pub struct Target<'a> {
    h: &'a Here,
    pub where_: String,
    pub remote: bool,
}

fn missing_there(message: &str) -> bool {
    let low = message.to_lowercase();
    low.contains("not found") || low.contains("doesn't exist")
}

impl<'a> Target<'a> {
    pub fn new(h: &'a Here, where_: &str) -> Target<'a> {
        let remote = is_remote(where_);
        let where_ = if remote {
            if where_ == "/" {
                where_.to_string()
            } else {
                where_.trim_end_matches('/').to_string()
            }
        } else {
            normal(&fusion_config::path::expanduser(where_, &h.env))
        };
        Target { h, where_, remote }
    }

    pub fn at(&self, rel: &str) -> String {
        if !self.remote {
            return Path::new(&self.where_)
                .join(rel)
                .to_string_lossy()
                .into_owned();
        }
        if self.where_.ends_with(':') {
            format!("{}{rel}", self.where_)
        } else {
            format!("{}/{rel}", self.where_)
        }
    }

    fn ctx(&self) -> ST::Ctx<'_> {
        ST::Ctx {
            cfg: &self.h.cfg,
            env: &self.h.env,
            home: &self.h.home,
        }
    }

    fn rc(&self, args: &[&str], timeout: f64, check: bool) -> Result<ST::Ran> {
        ST::run(&self.ctx(), args, timeout, check, Some("backup")).map_err(|e| err(e.message))
    }

    fn rc_json(&self, args: &[&str], timeout: f64) -> Result<Vec<Py>> {
        match ST::run_json(&self.ctx(), args, timeout, Some("backup")) {
            Ok(Py::List(rows)) => Ok(rows),
            Ok(_) => Ok(Vec::new()),
            Err(e) if missing_there(&e.message) => Ok(Vec::new()),
            Err(e) => Err(err(e.message)),
        }
    }

    /// A file of ours for rclone to read or write, in the cache.
    fn tmp(&self, what: &str) -> Result<PathBuf> {
        let dir = self.h.cache.join("backup");
        std::fs::create_dir_all(&dir).map_err(|e| os(&e, &dir))?;
        Ok(dir.join(format!("{what}-{}", hex(&random_bytes(4)?))))
    }

    /// rclone with a list of names in a file of ours (in `args`, `@list`).
    fn with_list(&self, what: &str, names: &[String], args: &[&str]) -> Result<()> {
        let lst = self.tmp(what)?.with_extension("txt");
        let list_text = lst.to_string_lossy().into_owned();
        let all: Vec<&str> = args
            .iter()
            .map(|a| if *a == "@list" { list_text.as_str() } else { a })
            .collect();
        let done = std::fs::write(&lst, format!("{}\n", names.join("\n")))
            .map_err(|e| os(&e, &lst))
            .and_then(|()| self.rc(&all, 86400.0, true));
        let _ = std::fs::remove_file(&lst);
        done.map(|_| ())
    }

    pub fn read(&self, rel: &str) -> Result<Option<Vec<u8>>> {
        if !self.remote {
            let p = self.at(rel);
            return match std::fs::read(&p) {
                Ok(b) => Ok(Some(b)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(err(format!("{p}: {e}"))),
            };
        }
        let tmp = self.tmp("read")?;
        let got = self
            .rc(
                &["copyto", &self.at(rel), &tmp.to_string_lossy()],
                1800.0,
                false,
            )
            .and_then(|p| {
                if p.code == Some(0) {
                    return Ok(std::fs::read(&tmp).ok());
                }
                if missing_there(&p.stderr) {
                    return Ok(None);
                }
                let t: Vec<char> = p.stderr.trim().chars().collect();
                let tail: String = t[t.len().saturating_sub(300)..].iter().collect();
                Err(err(format!("rclone copyto: {tail}")))
            });
        let _ = std::fs::remove_file(&tmp);
        got
    }

    pub fn write(&self, rel: &str, data: &[u8]) -> Result<()> {
        if !self.remote {
            let dest = PathBuf::from(self.at(rel));
            let mut part = dest.clone().into_os_string();
            part.push(".part");
            let put = || -> std::io::Result<()> {
                if let Some(dir) = dest.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                std::fs::write(&part, data)?;
                std::fs::rename(&part, &dest)
            };
            return put().map_err(|e| err(format!("{}: {e}", dest.display())));
        }
        let tmp = self.tmp("write")?;
        let done = std::fs::write(&tmp, data)
            .map_err(|e| os(&e, &tmp))
            .and_then(|()| {
                self.rc(
                    &["copyto", &tmp.to_string_lossy(), &self.at(rel)],
                    3600.0,
                    true,
                )
            });
        let _ = std::fs::remove_file(&tmp);
        done.map(|_| ())
    }

    /// The files under rel, as paths relative to it.
    pub fn files(&self, rel: &str) -> Result<Vec<String>> {
        if self.remote {
            let rows = self.rc_json(&["lsjson", &self.at(rel), "-R", "--files-only"], 3600.0)?;
            let mut out: Vec<String> = rows
                .iter()
                .map(|r| {
                    if at(r, "Path").truthy() {
                        at(r, "Path")
                    } else {
                        at(r, "Name")
                    }
                    .to_str()
                })
                .collect();
            out.sort();
            return Ok(out);
        }
        let root = PathBuf::from(self.at(rel));
        let mut out: Vec<String> = walk(&root)?
            .into_iter()
            .filter(|p| !p.to_string_lossy().ends_with(".part"))
            .filter_map(|p| {
                p.strip_prefix(&root)
                    .ok()
                    .map(|r| r.to_string_lossy().replace('\\', "/"))
            })
            .collect();
        out.sort();
        Ok(out)
    }

    pub fn dirs(&self) -> Result<Vec<String>> {
        if self.remote {
            let rows = self.rc_json(&["lsjson", &self.where_, "--dirs-only"], 600.0)?;
            let mut out: Vec<String> = rows
                .iter()
                .map(|r| {
                    if at(r, "Name").truthy() {
                        at(r, "Name")
                    } else {
                        at(r, "Path")
                    }
                    .to_str()
                })
                .collect();
            out.sort();
            return Ok(out);
        }
        let root = Path::new(&self.where_);
        let Ok(rd) = std::fs::read_dir(root) else {
            return Ok(Vec::new());
        };
        let mut out: Vec<String> = rd
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        out.sort();
        Ok(out)
    }

    pub fn delete(&self, rel: &str, names: &[String]) -> Result<()> {
        if names.is_empty() {
            return Ok(());
        }
        if !self.remote {
            for n in names {
                let p = Path::new(&self.at(rel)).join(n);
                match std::fs::remove_file(&p) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(os(&e, &p)),
                    _ => {}
                }
            }
            return Ok(());
        }
        self.with_list(
            "delete",
            names,
            &["delete", &self.at(rel), "--files-from", "@list"],
        )
    }

    /// Everything in stage/ to rel/ (only for a remote: a folder here is written directly).
    pub fn send(&self, stage: &Path, rel: &str) -> Result<()> {
        let args = [
            "copy",
            &stage.to_string_lossy(),
            &self.at(rel),
            "--no-traverse",
            "--transfers",
            "8",
            "--checkers",
            "16",
        ];
        self.rc(&args, 86400.0, true).map(|_| ())
    }

    /// These files of rel/ into dest/ (a remote's, through rclone).
    pub fn fetch(&self, rel: &str, names: &[String], dest: &Path) -> Result<()> {
        let dest = dest.to_string_lossy();
        let args = [
            "copy",
            &self.at(rel),
            &dest,
            "--files-from",
            "@list",
            "--no-traverse",
            "--transfers",
            "8",
        ];
        self.with_list("fetch", names, &args)
    }
}

/// The files under a folder (its folders followed, not links to folders), none when it isn't one.
pub(crate) fn walk(root: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    if !root.is_dir() {
        return Ok(out);
    }
    let mut todo = vec![root.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).map_err(|e| os(&e, &d))?.flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                todo.push(p);
            } else if p.is_file() {
                out.push(p);
            }
        }
    }
    out.sort();
    Ok(out)
}

pub fn piece(name: &str) -> String {
    format!("{}/{name}", name.get(..2).unwrap_or(name))
}

fn basename(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or("")
}

// ------------------------------------------------------------------------- what's set

fn settings_path(h: &Here) -> PathBuf {
    h.home.join("backups.json")
}

fn bad_schedule() -> PyError {
    err("schedule: hours a number, at a time like 02:30, day 0 (Monday) to 6 (Sunday)")
}

/// `{**SCHEDULE, **given}`, checked: hours 1 to a week, day 0 to 6, at HH:MM.
fn clean_schedule(given: &Py) -> Result<Py> {
    let mut sch = Dict::new();
    for (k, v) in [
        ("kind", s("daily")),
        ("hours", int(6)),
        ("at", s("02:30")),
        ("day", int(6)),
    ] {
        sch.insert(s(k), v);
    }
    if let Py::Dict(g) = given {
        for (k, v) in g.iter() {
            sch.insert(k.clone(), v.clone());
        }
    }
    let get = |k: &str| sch.get_str(k).cloned().unwrap_or(Py::None);
    let kind = get("kind");
    if !matches!(&kind, Py::Str(k) if KINDS.contains(&k.as_str())) {
        return Err(err(format!(
            "schedule: {} isn't one of {}",
            kind.repr(),
            KINDS.join(", ")
        )));
    }
    let hours = py_int(&get("hours"))
        .map_err(|_| bad_schedule())?
        .clamp(1, 24 * 7);
    let day = py_int(&get("day")).map_err(|_| bad_schedule())?.clamp(0, 6);
    let at_text = get("at").to_str();
    let parts: Vec<&str> = at_text.split(':').collect();
    let [hh, mm] = parts[..] else {
        return Err(bad_schedule());
    };
    let (hh, mm) = (
        py_int(&s(hh)).map_err(|_| bad_schedule())?,
        py_int(&s(mm)).map_err(|_| bad_schedule())?,
    );
    if !((0..24).contains(&hh) && (0..60).contains(&mm)) {
        return Err(bad_schedule());
    }
    sch.insert(s("hours"), int(hours));
    sch.insert(s("day"), int(day));
    sch.insert(s("at"), s(format!("{hh:02}:{mm:02}")));
    Ok(Py::Dict(sch))
}

/// A place as given, made safe (or why it can't be one).
pub fn clean_destination(d: &Py, keep_id: bool) -> Result<Py> {
    let Py::Dict(dd) = d else {
        return Err(err("a backup place is an object"));
    };
    let target = pycompat::strip(&text_of(d, "target")).to_string();
    if target.is_empty() {
        return Err(err(
            "where backups go: a folder here (/Volumes/Backup/pytts) or an rclone remote:path",
        ));
    }
    let given: Vec<Py> = match at(d, "contents") {
        Py::Dict(c) => CONTENTS
            .iter()
            .chain(MORE_CONTENTS.iter())
            .filter(|k| c.get_str(k).is_some_and(Py::truthy))
            .map(|k| s(*k))
            .collect(),
        Py::List(v) => v.clone(),
        _ => CONTENTS.iter().map(|k| s(*k)).collect(),
    };
    let mut contents: Vec<Py> = given
        .into_iter()
        .filter(|c| {
            matches!(c, Py::Str(t) if CONTENTS.contains(&t.as_str()) || MORE_CONTENTS.contains(&t.as_str()))
        })
        .collect();
    if contents.is_empty() {
        contents.push(s("catalogue"));
    }
    let schedule = clean_schedule(at(d, "schedule"))?;
    let mut keep = Dict::new();
    for (k, default) in KEEP {
        let v = match at(d, "keep") {
            Py::Dict(kd) => kd.get_str(k).cloned().unwrap_or(int(default)),
            _ => int(default),
        };
        let n = py_int(&v)
            .map_err(|_| err("keep: numbers of backups (last, daily, weekly, monthly)"))?;
        keep.insert(s(k), int(n.clamp(0, 10000)));
    }
    if keep.iter().all(|(_, v)| !v.truthy()) {
        keep.insert(s("last"), int(1));
    }
    let verify_days = dd
        .get_str("verify_days")
        .map_or(Ok(7), py_int)
        .map_or(7, |n| n.clamp(0, 365));
    let id = if keep_id && at(d, "id").truthy() {
        at(d, "id").to_str()
    } else {
        hex(&random_bytes(4)?)
    };
    let named: String = pycompat::strip(&text_of(d, "name"))
        .chars()
        .take(80)
        .collect();
    let name = match named {
        n if !n.is_empty() => n,
        _ => match basename(target.trim_end_matches(['/', ':'])) {
            "" => target.clone(),
            b => b.to_string(),
        },
    };
    Ok(dict([
        ("id", s(id)),
        ("name", s(name)),
        ("target", s(target)),
        ("contents", list(contents)),
        ("schedule", schedule),
        ("keep", Py::Dict(keep)),
        ("verify_days", int(verify_days)),
        (
            "enabled",
            Py::Bool(dd.get_str("enabled").is_none_or(Py::truthy)),
        ),
    ]))
}

pub fn destinations(h: &Here) -> Vec<Py> {
    let raw = std::fs::read_to_string(settings_path(h))
        .ok()
        .and_then(|t| pycompat::json_loads(&t).ok());
    match raw.as_ref().map(|r| at(r, "destinations")) {
        Some(Py::List(v)) => v
            .iter()
            .filter_map(|d| clean_destination(d, true).ok())
            .collect(),
        _ => Vec::new(),
    }
}

pub fn save_destinations(h: &Here, ds: Vec<Py>) -> Result<()> {
    let p = settings_path(h);
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| os(&e, dir))?;
    }
    let tmp = p.with_extension("tmp");
    std::fs::write(
        &tmp,
        dumps_with(&dict([("destinations", list(ds))]), Some(2), false),
    )
    .map_err(|e| os(&e, &tmp))?;
    std::fs::rename(&tmp, &p).map_err(|e| os(&e, &p))
}

pub fn destination(h: &Here, dest_id: &str) -> Option<Py> {
    destinations(h)
        .into_iter()
        .find(|d| text_of(d, "id") == dest_id)
}

// ------------------------------------------------------------------------- state here

pub(crate) fn state(h: &Here) -> Result<Connection> {
    let _ = std::fs::create_dir_all(&h.home);
    let con = fusion_db::open(h.home.join("backup.db")).map_err(|e| sql(&e))?;
    con.busy_timeout(std::time::Duration::from_secs(30))
        .map_err(|e| sql(&e))?;
    con.execute_batch(
        "CREATE TABLE IF NOT EXISTS meta (dest TEXT NOT NULL, key TEXT NOT NULL, value TEXT, PRIMARY KEY (dest, \
         key));",
    )
    .map_err(|e| sql(&e))?;
    Ok(con)
}

pub(crate) fn meta_get(con: &Connection, dest: &str, key: &str) -> Py {
    con.query_row(
        "SELECT value FROM meta WHERE dest = ?1 AND key = ?2",
        params![dest, key],
        |r| r.get::<_, Option<String>>(0),
    )
    .optional()
    .ok()
    .flatten()
    .flatten()
    .and_then(|t| pycompat::json_loads(&t).ok())
    .unwrap_or(Py::None)
}

pub(crate) fn meta_put(con: &Connection, dest: &str, key: &str, value: &Py) -> Result<()> {
    con.execute(
        "INSERT INTO meta(dest, key, value) VALUES (?1, ?2, ?3) ON CONFLICT(dest, key) DO UPDATE SET value = \
         excluded.value",
        params![dest, key, dumps(value)],
    )
    .map_err(|e| sql(&e))?;
    Ok(())
}

/// One backup or restore at a time on this machine (and with the original's, the same lock file).
#[cfg(unix)]
pub(crate) struct Busy(
    #[expect(dead_code, reason = "held: the lock goes when it does")]
    nix::fcntl::Flock<std::fs::File>,
);

/// Windows: std's lock (LockFileEx) on the same file (the original has none there: fcntl is Unix's). It
/// wants a handle that may read or write, not one that may only append.
#[cfg(not(unix))]
pub(crate) struct Busy(
    #[expect(dead_code, reason = "held: the lock goes when it does")] std::fs::File,
);

#[cfg(not(unix))]
impl Busy {
    pub(crate) fn take(h: &Here) -> Result<Busy> {
        let _ = std::fs::create_dir_all(&h.home);
        let p = h.home.join("backup.lock");
        let f = std::fs::OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(&p)
            .map_err(|e| os(&e, &p))?;
        match f.try_lock() {
            Ok(()) => Ok(Busy(f)),
            Err(_) => Err(err("a backup (or a restore) is under way already")),
        }
    }
}

#[cfg(unix)]
impl Busy {
    pub(crate) fn take(h: &Here) -> Result<Busy> {
        let _ = std::fs::create_dir_all(&h.home);
        let p = h.home.join("backup.lock");
        let f = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&p)
            .map_err(|e| os(&e, &p))?;
        nix::fcntl::Flock::lock(f, nix::fcntl::FlockArg::LockExclusiveNonblock)
            .map(Busy)
            .map_err(|_| err("a backup (or a restore) is under way already"))
    }
}

/// Whether no backup, check or restore is under way.
pub(crate) fn free(h: &Here) -> bool {
    Busy::take(h).is_ok()
}

// ------------------------------------------------------------------------- what goes in

/// A file a backup holds: what it is called in the backup, where it is read, where it goes back.
pub struct Entry {
    pub name: String,
    pub kind: &'static str,
    pub src: PathBuf,
    pub path: Option<String>,
    pub size: u64,
    pub mtime_ns: i64,
}

fn config_file(h: &Here) -> PathBuf {
    PathBuf::from(
        fusion_config::Paths::from_env(&h.env)
            .config_file()
            .to_string(),
    )
}

/// The settings as a config.yml in `to`, when they aren't in the home's: kept in the plist or the registry, or in a
/// file somewhere else.
pub(crate) fn config_copy(h: &Here, to: &Path, in_home: bool) -> Result<Option<PathBuf>> {
    let config = config_file(h);
    let dest = to.join("config.yml");
    if config.is_file() {
        if in_home && config.parent() == Some(h.home.as_path()) {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&config).map_err(|e| os(&e, &config))?;
        write_private(&dest, &text)?;
        return Ok((!in_home).then_some(dest));
    }
    let Some(Ok(values)) = fusion_config::prefs::read(&fusion_config::Paths::from_env(&h.env))
    else {
        return Ok(None);
    };
    let text = if values.is_empty() {
        String::new()
    } else {
        pycompat::safe_dump(&Py::Dict(values), pycompat::DumpOptions::default())
    };
    write_private(&dest, &text)?;
    Ok((!in_home).then_some(dest))
}

/// A folder only its owner can look into.
pub(crate) fn private_dir(d: &Path) -> Result<()> {
    std::fs::create_dir_all(d).map_err(|e| os(&e, d))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| os(&e, d))?;
    }
    Ok(())
}

/// When the newest finished backup of any place began, on this computer's clock: what was kept before then is safe.
pub fn last_good(h: &Here) -> Option<f64> {
    let con = state(h).ok()?;
    destinations(h)
        .iter()
        .filter(|d| whole(d))
        .filter_map(|d| {
            let last = meta_get(&con, &text_of(d, "id"), "last");
            // (one made before `began` was kept: its time less how long it took)
            number(at(&last, "began")).or_else(|| {
                Some(number(at(&last, "at"))? - number(at(&last, "seconds")).unwrap_or(0.0))
            })
        })
        .reduce(f64::max)
}

/// Whether any place backs up by itself.
pub fn on(h: &Here) -> bool {
    local(h).is_some()
        && destinations(h)
            .iter()
            .any(|d| whole(d) && next_at(d, &Py::None, None).is_some())
}

/// Whether a place gets the catalogue and Fusion's own files. One that only gets recordings says nothing about whether
/// a node's answer is safe.
fn whole(dest: &Py) -> bool {
    let Py::List(contents) = at(dest, "contents") else {
        return false;
    };
    ["catalogue", "settings"].iter().all(|k| {
        contents
            .iter()
            .any(|c| matches!(c, Py::Str(c) if &c.to_string() == k))
    })
}

// ------------------------------------------------------------------------- making one

/// The place's marker and keys: written when missing; a place with other keys is refused.
pub fn ensure_place(t: &Target, keys_doc: &Py, key_id: &str, folder: &str) -> Result<()> {
    if let Some(raw) = t.read(&format!("{folder}/keys.json"))? {
        let there = String::from_utf8(raw)
            .ok()
            .and_then(|t| pycompat::json_loads(&t).ok())
            .ok_or_else(|| err(format!("{}/keys.json can't be read", t.at(folder))))?;
        if text_of(&there, "key_id") != key_id {
            return Err(err(format!(
                "{} holds this computer's backups from before, made with another key. Put one back first, with its recovery key: \
                 new backups then go on from there",
                t.at(folder)
            )));
        }
        if there == *keys_doc {
            return Ok(());
        }
    }
    t.write(
        &format!("{folder}/keys.json"),
        dumps_with(keys_doc, Some(1), true).as_bytes(),
    )?;
    let marker = dict([
        ("format", int(FORMAT)),
        ("key_id", s(key_id)),
        ("machine", s(folder)),
        ("host", s(hostname())),
    ]);
    // (the original's name, still: older versions and the original find these backups by it; `marker` reads both)
    t.write(
        &format!("{folder}/pytts-backup.json"),
        dumps(&marker).as_bytes(),
    )
}

#[cfg(unix)]
pub(crate) fn hostname() -> String {
    nix::unistd::gethostname()
        .map(|h| h.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `socket.gethostname()` (Windows: the DNS host name, as CPython asks for it).
#[cfg(not(unix))]
pub(crate) fn hostname() -> String {
    fusion_config::win::hostname().unwrap_or_default()
}

/// A backup's name: when it was made, `%Y%m%dT%H%M%SZ` in UTC.
pub fn stamp_name(t: f64) -> String {
    let secs = t.floor() as i64;
    let (y, m, d) = ord_to_ymd(secs.div_euclid(86400) + 719_163);
    let rem = secs.rem_euclid(86400);
    format!(
        "{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

// ------------------------------------------------------------------------- the backups there

/// The backups of a machine's folder at a place, newest first.
pub fn snapshots(h: &Here, target: &str, folder: &str) -> Result<Vec<String>> {
    let mut out: Vec<String> = Target::new(h, target)
        .files(&format!("{folder}/snapshots"))?
        .into_iter()
        .filter_map(|f| {
            f.strip_suffix(".bin")
                .filter(|n| !n.contains('/'))
                .map(str::to_string)
        })
        .collect();
    out.sort_by(|a, b| b.cmp(a));
    Ok(out)
}

fn read_json(t: &Target, rel: &str) -> Result<Option<Py>> {
    Ok(t.read(rel)?
        .and_then(|raw| String::from_utf8(raw).ok())
        .and_then(|t| pycompat::json_loads(&t).ok()))
}

/// A computer's description of its backups: fusion-backup.json, else pytts-backup.json (the name
/// still written, so backups interchange with older versions and the original: ADR-026).
fn marker(t: &Target, dir: &str) -> Result<Option<Py>> {
    let names = std::iter::once(fusion_config::brand::BACKUP_FILE)
        .chain(fusion_config::brand::LEGACY_BACKUP_FILES.iter().copied());
    for name in names {
        if let Some(info) = read_json(t, &format!("{dir}/{name}"))? {
            return Ok(Some(info));
        }
    }
    Ok(None)
}

/// The computers with backups at a place: `[{machine, host, key_id, newest, count}]`.
pub fn machines(h: &Here, target: &str) -> Result<Vec<Py>> {
    let t = Target::new(h, target);
    let mut out = Vec::new();
    for d in t.dirs()? {
        let Some(info) = marker(&t, &d)? else {
            continue;
        };
        let names = snapshots(h, target, &d)?;
        let new = crate::repository::count(&t, &d)?;
        // (its GPG keys' messages: on a new computer they're read from here)
        let gpg = t
            .read(&format!("{d}/keys.json"))?
            .and_then(|b| String::from_utf8(b).ok())
            .and_then(|x| pycompat::json_loads(&x).ok())
            .map_or_else(Vec::new, |doc| crate::gpg::keys_in(&doc));
        out.push(dict([
            ("gpg", list(gpg)),
            ("machine", s(d.as_str())),
            (
                "host",
                if at(&info, "host").truthy() {
                    at(&info, "host").clone()
                } else {
                    s(d.as_str())
                },
            ),
            ("key_id", at(&info, "key_id").clone()),
            ("newest", names.first().map_or(Py::None, |n| s(n.as_str()))),
            ("count", int(i64::try_from(names.len() + new).unwrap_or(0))),
        ]));
    }
    Ok(out)
}

/// The key for a machine's backups at a place: this computer's own when it's the same, else the
/// passphrase's or the recovery key's.
pub fn open_place(
    h: &Here,
    target: &str,
    folder: &str,
    passphrase: &str,
    recovery: &str,
) -> Result<PlaceKey> {
    let t = Target::new(h, target);
    let Some(raw) = t.read(&format!("{folder}/keys.json"))? else {
        return Err(err(format!("no backups at {}", t.at(folder))));
    };
    let doc = String::from_utf8(raw)
        .ok()
        .and_then(|t| pycompat::json_loads(&t).ok())
        .ok_or_else(|| err(format!("{}/keys.json can't be read", t.at(folder))))?;
    let key_id = text_of(&doc, "key_id");
    match local_place_key(h) {
        Some((mine, _))
            if mine.old.key_id == key_id && passphrase.is_empty() && recovery.is_empty() =>
        {
            Ok(mine)
        }
        _ => {
            let master = unlock_master(&doc, passphrase, recovery)?;
            let mut key = PlaceKey::new(master, &doc);
            key.doc = Some(doc);
            Ok(key)
        }
    }
}

/// The backups at a place, newest first, with what each holds: the repository's, then the ones made before it (what the
/// newest 20 of those hold).
pub fn listed(h: &Here, target: &str, folder: &str, key: &PlaceKey) -> Result<Vec<Py>> {
    let mut out = crate::repository::listed(h, target, folder, key)?;
    for (i, name) in snapshots(h, target, folder)?.into_iter().enumerate() {
        let mut row = dict([("name", s(name.as_str())), ("format", s("fusion"))]);
        if i < 20 {
            let m = manifest(h, target, &name, &key.old, folder)?;
            for k in ["made", "host", "bytes", "counts", "contents", "pytts"] {
                set(&mut row, k, at(&m, k).clone());
            }
        }
        out.push(row);
    }
    out.sort_by_key(|r| std::cmp::Reverse(text_of(r, "name")));
    Ok(out)
}

pub fn manifest(h: &Here, target: &str, name: &str, keys: &Keys, folder: &str) -> Result<Py> {
    let t = Target::new(h, target);
    let Some(raw) = t.read(&format!("{folder}/snapshots/{name}.bin"))? else {
        return Err(err(format!("no backup {name} at {}", t.at(folder))));
    };
    let m = String::from_utf8(keys.open(&raw, &format!("manifest {name}"))?)
        .ok()
        .and_then(|t| pycompat::json_loads(&t).ok())
        .ok_or_else(|| {
            PyError::new(
                "JSONDecodeError",
                "Expecting value: line 1 column 1 (char 0)",
            )
        })?;
    let format = at(&m, "format");
    if *format != int(FORMAT) {
        let shown = if matches!(format, Py::None) {
            "None".to_string()
        } else {
            format.to_str()
        };
        return Err(err(format!(
            "backup {name} was made by a newer Fusion (format {shown})"
        )));
    }
    Ok(m)
}

/// The date of a backup's name.
fn stamp(name: &str) -> Option<(i64, i64, i64)> {
    if name.len() != 16 || !name.is_ascii() || name.as_bytes()[8] != b'T' || !name.ends_with('Z') {
        return None;
    }
    let n = |r: std::ops::Range<usize>| name[r].parse::<i64>().ok();
    Some((n(0..4)?, n(4..6)?, n(6..8)?))
}

/// The ISO year and week of a date.
fn iso_week(y: i64, m: i64, d: i64) -> (i64, i64) {
    let ord = ymd_to_ord(y, m, d);
    let thursday = ord - (ord + 6).rem_euclid(7) + 3;
    let (ty, _, _) = ord_to_ymd(thursday);
    (ty, (thursday - ymd_to_ord(ty, 1, 1)) / 7 + 1)
}

/// Which backups stay: the last N, and the newest of each of the last days, weeks and months.
pub fn kept(names: &[String], keep: &Py) -> HashSet<String> {
    let mut names = names.to_vec();
    names.sort_by(|a, b| b.cmp(a));
    let num = |k: &str| py_int(at(keep, k)).map_or(0, |n| usize::try_from(n).unwrap_or(0));
    let mut out: HashSet<String> = names.iter().take(num("last")).cloned().collect();
    for period in ["daily", "weekly", "monthly"] {
        let n = num(period);
        let mut buckets: Vec<String> = Vec::new();
        for name in &names {
            let Some((y, m, d)) = stamp(name) else {
                continue;
            };
            let b = match period {
                "daily" => format!("{y:04}-{m:02}-{d:02}"),
                "weekly" => {
                    let (iy, w) = iso_week(y, m, d);
                    format!("{iy}-{w:02}")
                }
                _ => format!("{y:04}-{m:02}"),
            };
            if !buckets.contains(&b) {
                buckets.push(b);
                if buckets.len() > n {
                    break;
                }
                out.insert(name.clone());
            }
        }
    }
    if out.is_empty() {
        out.extend(names.first().cloned());
    }
    out
}

/// The key, and each place: when it last backed up, what it sent, when it's next, the last check.
pub fn status(h: &Here) -> Result<Py> {
    status_as(h, paused(h))
}

fn status_as(h: &Here, held: bool) -> Result<Py> {
    let con = state(h)?;
    let mut out = Vec::new();
    for d in destinations(h) {
        let did = text_of(&d, "id");
        let last = meta_get(&con, &did, "last");
        let mut row = d.clone();
        set(&mut row, "last", last.clone());
        for k in ["error", "verify", "glance", "partial"] {
            set(&mut row, k, meta_get(&con, &did, k));
        }
        let (mut state, mut say) = health(&con, &did, &d);
        if held && due(h, &d, None) {
            (state, say) = while_paused(state, &say);
        }
        set(&mut row, "state", s(state));
        set(&mut row, "say", s(say));
        set(
            &mut row,
            "next",
            next_at(&d, &last, None).map_or(Py::None, float),
        );
        set(
            &mut row,
            "remote",
            Py::Bool(is_remote(&text_of(&d, "target"))),
        );
        out.push(row);
    }
    let have = local(h);
    Ok(dict([
        ("ready", s("")),
        (
            "key",
            dict([
                ("set", Py::Bool(have.is_some())),
                (
                    "key_id",
                    have.as_ref().map_or(Py::None, |d| at(d, "key_id").clone()),
                ),
                (
                    "passphrase",
                    Py::Bool(
                        have.as_ref()
                            .is_some_and(|d| at(at(d, "doc"), "passphrase").truthy()),
                    ),
                ),
                // (false: the recovery key was shown, and nobody has said it's kept)
                (
                    "kept",
                    Py::Bool(
                        !have
                            .as_ref()
                            .is_some_and(|d| matches!(at(d, "kept"), Py::Bool(false))),
                    ),
                ),
                ("gpg", list(crate::gpg::keys(h))),
            ]),
        ),
        ("machine", s(offsite::machine(h))),
        ("destinations", list(out)),
        ("pending", pending(h).unwrap_or(Py::None)),
    ]))
}

/// How a place's backups are, in a word (`good`, `first`: none is whole yet, `waiting`: it goes on by itself,
/// `problem`: they need the person) and a sentence.
fn health(con: &Connection, did: &str, dest: &Py) -> (&'static str, String) {
    use crate::repository::size_text;
    let last = number(at(&meta_get(con, did, "last"), "at"));
    let now = clock::time();
    let error = meta_get(con, did, "error");
    let why = text_of(&error, "error");
    let old = last.is_some_and(|l| now - l > 3.0 * 86400.0);
    let kind = text_of(at(dest, "schedule"), "kind");
    if error.truthy() {
        let many = py_int(at(&error, "count")).unwrap_or(1) >= 2;
        let away = at(&error, "away").truthy();
        let long = number(at(&error, "since")).is_some_and(|x| now - x > 3.0 * 86400.0);
        let state = if (many && !away) || (long && (old || last.is_none())) {
            "problem"
        } else {
            "waiting"
        };
        let stop = if why.ends_with('.') { "" } else { "." };
        return (state, format!("{why}{stop}"));
    }
    let seen = meta_get(con, did, "verify");
    if meta_get(con, did, "again").truthy() {
        return (
            "waiting",
            "Some of the backup was missing or damaged at the place. The next backup sends it again.".into(),
        );
    }
    let partial = meta_get(con, did, "partial");
    if partial.truthy() {
        let n = |k: &str| {
            number(at(&partial, k)).map_or(0, |x| {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a size in bytes"
                )]
                let b = x.max(0.0) as u64;
                b
            })
        };
        return (
            if last.is_some() { "waiting" } else { "first" },
            format!(
                "{} of {} is safe so far. The rest goes on by itself.",
                size_text(n("bytes")),
                size_text(n("total"))
            ),
        );
    }
    if last.is_none() {
        return ("first", "The first backup isn't finished yet.".into());
    }
    if old && kind != "manual" && kind != "weekly" {
        return (
            "waiting",
            "No backup in three days. Fusion backs up while it's open.".into(),
        );
    }
    let checked = match number(at(&seen, "restored")) {
        Some(n) if n > 0.0 && at(&seen, "ok").truthy() => {
            format!("Checked, and {n} files put back as a test.")
        }
        _ => "Checked after it was made.".into(),
    };
    ("good", checked)
}

/// This node's pause (paused.json beside the catalogue): nothing starts on its own while it holds.
pub(crate) fn paused(h: &Here) -> bool {
    offsite::catalogue(h)
        .and_then(|db| Some(db.parent()?.join("paused.json")))
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|t| pycompat::json_loads(&t).ok())
        .is_some_and(|d| matches!(at(&d, "mode"), Py::Str(m) if m == "finish" || m == "now"))
}

/// The same for a backup that is due and that a pause holds back: what's wrong or already safe, then what it waits for.
fn while_paused(state: &'static str, say: &str) -> (&'static str, String) {
    let before = say
        .trim_end_matches("The rest goes on by itself.")
        .trim_end();
    (
        if state == "problem" { state } else { "waiting" },
        format!(
            "{before} It waits because Fusion is paused. Resume Fusion, or press Back up now to back up during the pause."
        ),
    )
}

/// Whether to say now that a pause holds this place's backup back (it's due, and that wasn't said in the last day), and
/// if so whether it's worth a notification: the last good one is more than a day and a half old, or there is none.
pub(crate) fn held_now(h: &Here, dest: &Py, now: Option<f64>) -> Option<bool> {
    let now = now.unwrap_or_else(clock::time);
    if !due(h, dest, Some(now)) {
        return None;
    }
    let con = state(h).ok()?;
    let did = text_of(dest, "id");
    if number(&meta_get(&con, &did, "held")).is_some_and(|t| now - t < 86400.0) {
        return None;
    }
    let _ = meta_put(&con, &did, "held", &float(now));
    let last = number(at(&meta_get(&con, &did, "last"), "at"));
    Some(last.is_none_or(|l| now - l > 1.5 * 86400.0))
}

/// Whether a place's failure is one to tell now: it needs the person, and wasn't told in the last day.
pub(crate) fn tell_now(h: &Here, dest: &Py) -> bool {
    let Ok(con) = state(h) else {
        return true;
    };
    let did = text_of(dest, "id");
    let told = number(&meta_get(&con, &did, "told")).unwrap_or(0.0);
    let now = clock::time();
    if health(&con, &did, dest).0 != "problem" || now - told < 86400.0 {
        return false;
    }
    let _ = meta_put(&con, &did, "told", &float(now));
    true
}

/// Whether this is something a backup can hold.
pub(crate) fn has_kind(k: &str) -> bool {
    CONTENTS.contains(&k) || MORE_CONTENTS.contains(&k)
}

/// When this place's next backup is due (None: only when you say).
pub fn next_at(dest: &Py, last: &Py, now: Option<f64>) -> Option<f64> {
    let sch = at(dest, "schedule");
    let kind = text_of(sch, "kind");
    let enabled = match at(dest, "enabled") {
        Py::None => true,
        v => v.truthy(),
    };
    if !enabled || kind == "manual" {
        return None;
    }
    let after = number(at(last, "at")).unwrap_or(0.0);
    let now = now.filter(|n| *n != 0.0).unwrap_or_else(clock::time);
    let int_of = |k: &str| py_int(at(sch, k)).unwrap_or(0);
    if kind == "hours" {
        return Some(if after != 0.0 {
            after + int_of("hours") as f64 * 3600.0
        } else {
            now
        });
    }
    let at_text = text_of(sch, "at");
    let (hh, mm) = at_text.split_once(':')?;
    let base = fromtimestamp(if after != 0.0 {
        after.max(now - 7.0 * 86400.0)
    } else {
        now
    })
    .ok()?;
    let mut when = Moment {
        hour: hh.trim().parse().ok()?,
        minute: mm.trim().parse().ok()?,
        second: 0,
        micro: 0,
        ..base
    };
    let step = if kind == "weekly" {
        let weekday = (ymd_to_ord(when.year, when.month, when.day) + 6).rem_euclid(7);
        when = when.add_days((int_of("day") - weekday).rem_euclid(7));
        7
    } else {
        1
    };
    while when.timestamp().ok()? <= after {
        when = when.add_days(step);
    }
    when.timestamp().ok()
}

/// How long a backup the person stopped waits before it goes on by itself.
const STOPPED: f64 = 6.0 * 3600.0;

pub fn due(h: &Here, dest: &Py, now: Option<f64>) -> bool {
    let Ok(con) = state(h) else {
        return false;
    };
    let did = text_of(dest, "id");
    let now = now.unwrap_or_else(clock::time);
    let error = meta_get(&con, &did, "error");
    if let Some(failed_at) = number(at(&error, "at")) {
        // not again at once: in ten minutes, then twenty, forty, and each hour
        let tries = py_int(at(&error, "count")).unwrap_or(1).clamp(1, 4);
        let wait = [600.0, 1200.0, 2400.0, 3600.0]
            .get(usize::try_from(tries - 1).unwrap_or(3))
            .copied()
            .unwrap_or(3600.0);
        if now - failed_at < wait {
            return false;
        }
    }
    // (stopped by the person: left alone for a while)
    if number(&meta_get(&con, &did, "stopped")).is_some_and(|t| now - t < STOPPED) {
        return false;
    }
    let last = meta_get(&con, &did, "last");
    let Some(next) = next_at(dest, &last, Some(now)) else {
        return false;
    };
    // the first one, one that was cut off halfway, and one after damage was found don't wait for the hour
    next <= now
        || !last.truthy()
        || error.truthy()
        || ["partial", "again", "going"]
            .iter()
            .any(|k| meta_get(&con, &did, k).truthy())
}

pub fn verify_due(h: &Here, dest: &Py, now: Option<f64>) -> bool {
    let days = number(at(dest, "verify_days")).unwrap_or(0.0);
    if days == 0.0 {
        return false;
    }
    let Ok(con) = state(h) else {
        return false;
    };
    let did = text_of(dest, "id");
    let checked_at = number(at(&meta_get(&con, &did, "verify"), "at")).unwrap_or(0.0);
    meta_get(&con, &did, "last").truthy()
        && now.unwrap_or_else(clock::time) - checked_at >= days * 86400.0
}

// ------------------------------------------------------------------------- restoring

/// What to put back, and where.
pub struct Restore<'a> {
    pub name: &'a str,
    pub folder: &'a str,
    pub what: &'a [String],
    pub to: &'a str,
    pub overwrite: bool,
}

fn staged_kind(f: &Py) -> bool {
    matches!(text_of(f, "kind").as_str(), "catalogue" | "settings")
}

/// One file of a backup written to `dest`, piece by piece, checked.
fn put_back(
    t: &Target,
    keys: &Keys,
    folder: &str,
    whole: &Path,
    f: &Py,
    dest: &Path,
) -> Result<()> {
    use std::io::Write as _;
    let label = match text_of(f, "path") {
        p if p.is_empty() => text_of(f, "name"),
        p => p,
    };
    let size = py_int(at(f, "size")).unwrap_or(0);
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| os(&e, dir))?;
    }
    let mut part = dest.as_os_str().to_owned();
    part.push(".restoring");
    let part = PathBuf::from(part);
    let mut out = std::fs::File::create(&part).map_err(|e| os(&e, &part))?;
    let chunks: Vec<String> = match at(f, "chunks") {
        Py::List(v) => v.iter().map(Py::to_str).collect(),
        _ => Vec::new(),
    };
    for batch in chunks.chunks(256) {
        if t.remote {
            std::fs::create_dir_all(whole).map_err(|e| os(&e, whole))?;
            let mut need: Vec<String> = Vec::new();
            for n in batch {
                if !need.contains(n) && !whole.join(piece(n)).exists() {
                    need.push(n.clone());
                }
            }
            if !need.is_empty() {
                t.fetch(
                    &format!("{folder}/chunks"),
                    &need.iter().map(|n| piece(n)).collect::<Vec<_>>(),
                    whole,
                )?;
            }
        }
        for n in batch {
            let src = if t.remote {
                whole.join(piece(n))
            } else {
                PathBuf::from(t.at(&format!("{folder}/chunks/{}", piece(n))))
            };
            let blob = match std::fs::read(&src) {
                Ok(b) => b,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Err(err(format!("a piece of {label} is missing at the place")));
                }
                Err(e) => return Err(os(&e, &src)),
            };
            let b = keys.open(&blob, n)?;
            if keys.name(&b) != *n {
                return Err(err(format!("a piece of {label} doesn't match its name")));
            }
            out.write_all(&b).map_err(|e| os(&e, &part))?;
        }
    }
    drop(out);
    let got = std::fs::metadata(&part).map_or(0, |m| i64::try_from(m.len()).unwrap_or(0));
    if got != size {
        let _ = std::fs::remove_file(&part);
        return Err(err(format!("{label} came back {got} bytes, not {size}")));
    }
    std::fs::rename(&part, dest).map_err(|e| os(&e, dest))?;
    let mt = py_int(at(f, "mtime_ns")).unwrap_or(0);
    if let Ok(ns) = u64::try_from(mt)
        && ns != 0
        && let Ok(fh) = std::fs::File::options().write(true).open(dest)
    {
        let when = std::time::UNIX_EPOCH + std::time::Duration::from_nanos(ns);
        let _ = fh.set_times(
            std::fs::FileTimes::new()
                .set_accessed(when)
                .set_modified(when),
        );
    }
    Ok(())
}

/// A backup (the newest, or the one named) put back: recordings and transcript files where they were (or
/// under `to`), the ones there left alone unless overwrite; the catalogue and settings made ready to go in
/// place when the API next starts (pending).
pub fn restore(
    h: &Here,
    target: &str,
    key: &PlaceKey,
    r: &Restore,
    log: Log,
    progress: Option<Progress>,
    stop: Option<crate::repository::Stop>,
) -> Result<Py> {
    let folder = if r.folder.is_empty() {
        offsite::machine(h)
    } else {
        r.folder.to_string()
    };
    if crate::repository::has(h, target, &folder, key, r.name)? {
        let r = Restore {
            folder: &folder,
            ..*r
        };
        return crate::repository::restore(h, target, key, &r, log, progress, stop);
    }
    let keys = &key.old;
    let names = snapshots(h, target, &folder)?;
    let Some(newest) = names.first() else {
        return Err(err(format!(
            "no backups at {}",
            Target::new(h, target).at(&folder)
        )));
    };
    let pick = if r.name.is_empty() {
        newest.clone()
    } else {
        r.name.to_string()
    };
    if !names.contains(&pick) {
        return Err(err(format!("no backup {pick} there (newest: {newest})")));
    }
    let m = manifest(h, target, &pick, keys, &folder)?;
    let t = Target::new(h, target);
    let chosen: Vec<Py> = match at(&m, "files") {
        Py::List(v) => v
            .iter()
            .filter(|f| {
                let kind = text_of(f, "kind");
                r.what.contains(&kind)
                    || (kind == "email" && r.what.iter().any(|w| w == "recordings"))
            })
            .cloned()
            .collect(),
        _ => Vec::new(),
    };
    let staging = h.home.join(PENDING);
    let whole = h.cache.join("backup").join("restore");
    let _ = std::fs::remove_dir_all(&whole);
    if chosen.iter().any(staged_kind) {
        let _ = std::fs::remove_dir_all(&staging);
    }
    let size_of = |f: &Py| py_int(at(f, "size")).unwrap_or(0);
    let total: i64 = chosen.iter().map(size_of).sum();
    let (mut put, mut skipped, mut done) = (0i64, 0i64, 0i64);
    {
        let _busy = Busy::take(h)?;
        for f in &chosen {
            if stop.is_some_and(|f| f()) {
                return Err(PyError::new(
                    "Cancelled",
                    "stopped: what's back stays, and starting again goes on",
                ));
            }
            let dest = if staged_kind(f) {
                staging.join(text_of(f, "name"))
            } else {
                let original = PathBuf::from(text_of(f, "path"));
                let dest = if r.to.is_empty() {
                    original
                } else {
                    PathBuf::from(fusion_config::path::expanduser(r.to, &h.env))
                        .join(original.strip_prefix("/").unwrap_or(&original))
                };
                if dest.exists() && !r.overwrite {
                    skipped += 1;
                    done += size_of(f);
                    if std::fs::metadata(&dest)
                        .map_or(true, |m| i64::try_from(m.len()).unwrap_or(-1) != size_of(f))
                    {
                        log(&format!(
                            "restore: {} is there already, left as it is",
                            dest.display()
                        ));
                    }
                    continue;
                }
                dest
            };
            put_back(&t, keys, &folder, &whole, f, &dest)?;
            if staged_kind(f) && dest.extension().is_some_and(|x| x == "db") {
                crate::locked::settle(h, &dest, keys)?;
            }
            put += 1;
            done += size_of(f);
            if let Some(p) = progress {
                p(
                    u64::try_from(done).unwrap_or(0),
                    u64::try_from(total).unwrap_or(0),
                );
            }
        }
        let _ = std::fs::remove_dir_all(&whole);
    }
    let staged: Vec<String> = chosen
        .iter()
        .filter(|f| staged_kind(f))
        .map(|f| text_of(f, "name"))
        .collect();
    if !staged.is_empty() {
        write_pending(&staging, &pick, &folder, target, &staged)?;
    }
    Ok(dict([
        ("restored", s(pick)),
        ("machine", s(folder)),
        ("files", int(put)),
        ("skipped", int(skipped)),
        ("bytes", int(total)),
        ("pending", Py::Bool(!staged.is_empty())),
        ("made", at(&m, "made").clone()),
        ("host", at(&m, "host").clone()),
    ]))
}

/// What's waiting in `staging` goes in place at the next start ([`apply_pending`]).
pub(crate) fn write_pending(
    staging: &Path,
    name: &str,
    folder: &str,
    target: &str,
    files: &[String],
) -> Result<()> {
    let info = dict([
        ("backup", s(name)),
        ("machine", s(folder)),
        ("target", s(target)),
        ("at", float(clock::time())),
        ("files", list(files.iter().map(|f| s(f.as_str())).collect())),
    ]);
    let p = staging.join("restore.json");
    std::fs::write(&p, dumps(&info)).map_err(|e| os(&e, &p))
}

/// A restored catalogue or settings waiting to go in place (when the API starts).
pub fn pending(h: &Here) -> Option<Py> {
    std::fs::read_to_string(h.home.join(PENDING).join("restore.json"))
        .ok()
        .and_then(|t| pycompat::json_loads(&t).ok())
}

/// What was at `target` moved aside: `<name>.before-restore-<time>` (`-2`, `-3` when that's taken).
fn away(target: &Path, stamp: &str, aside: &mut Vec<String>) -> Result<()> {
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut moved = target.with_file_name(format!("{name}.before-restore-{stamp}"));
    let mut n = 2;
    while moved.exists() || moved.is_symlink() {
        moved = target.with_file_name(format!("{name}.before-restore-{stamp}-{n}"));
        n += 1;
    }
    std::fs::rename(target, &moved).map_err(|e| os(&e, target))?;
    aside.push(moved.to_string_lossy().into_owned());
    Ok(())
}

fn put_in_place(src: &Path, target: &Path, stamp: &str, aside: &mut Vec<String>) -> Result<()> {
    if !src.exists() {
        return Ok(());
    }
    if target.exists() || target.is_symlink() {
        away(target, stamp, aside)?;
    }
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir).map_err(|e| os(&e, dir))?;
    }
    std::fs::rename(src, target).map_err(|e| os(&e, target))
}

/// Put a restored catalogue and settings in place (the API starting: nothing has the catalogue open).
/// What was there is moved aside (`<name>.before-restore-<time>`).
pub fn apply_pending(h: &Here, log: Log) -> Result<Option<Py>> {
    let Some(info) = pending(h) else {
        return Ok(None);
    };
    let staging = h.home.join(PENDING);
    let now = fromtimestamp(clock::time()).map_err(|e| PyError::new("ValueError", e))?;
    let stamp = format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        now.year, now.month, now.day, now.hour, now.minute, now.second
    );
    let mut aside: Vec<String> = Vec::new();
    let cat = staging.join("catalogue");
    if cat.join("catalog.db").exists()
        && let Some(db) = offsite::catalogue(h)
    {
        for suffix in ["-wal", "-shm"] {
            let mut j = db.as_os_str().to_owned();
            j.push(suffix);
            let j = PathBuf::from(j);
            if j.exists() {
                away(&j, &stamp, &mut aside)?;
            }
        }
        put_in_place(
            &cat.join("prints"),
            &offsite::prints_folder(&db),
            &stamp,
            &mut aside,
        )?;
        let so = offsite::sonic_folder(h);
        // (asked of what the backup had: a start stopped halfway has moved some of it already)
        let state = matches!(at(&info, "files"), Py::List(l)
            if l.iter().any(|f| f.to_str() == "catalogue/sonic/state.db"));
        if state {
            put_in_place(
                &cat.join("sonic").join("state.db"),
                &so.join("state.db"),
                &stamp,
                &mut aside,
            )?;
            put_in_place(&cat.join("sonic"), &so.join("restore"), &stamp, &mut aside)?;
        } else if so.join("state.db").exists() {
            away(&so.join("state.db"), &stamp, &mut aside)?;
        }
        put_in_place(
            &cat.join("rag"),
            &h.home.join("lancedb"),
            &stamp,
            &mut aside,
        )?;
        // (the last one: while it waits, a start stopped halfway does the rest at the next)
        put_in_place(&cat.join("catalog.db"), &db, &stamp, &mut aside)?;
    }
    let conf = staging.join("settings");
    let config = config_file(h);
    for f in walk(&conf)? {
        let rel = f
            .strip_prefix(&conf)
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let target = if rel.as_os_str() == "config.yml" {
            config.clone()
        } else {
            h.home.join(&rel)
        };
        if target.extension().is_some_and(|e| e == "db") {
            // a database's log belongs to the one that was here
            for suffix in ["-wal", "-shm"] {
                let mut j = target.as_os_str().to_owned();
                j.push(suffix);
                let j = PathBuf::from(j);
                if j.exists() {
                    away(&j, &stamp, &mut aside)?;
                }
            }
        }
        put_in_place(&f, &target, &stamp, &mut aside)?;
    }
    if conf.is_dir() {
        // (for what a new computer does once, taking over from the one the backup is of)
        let p = h.home.join("restored-from.json");
        std::fs::write(&p, dumps(&info)).map_err(|e| os(&e, &p))?;
    }
    let _ = std::fs::remove_dir_all(&staging);
    let moved = if aside.is_empty() {
        String::new()
    } else {
        format!("; moved aside: {}", aside.join(", "))
    };
    log(&format!(
        "restore: backup {} put in place{moved}",
        at(&info, "backup").to_str()
    ));
    let mut out = info;
    set(
        &mut out,
        "moved_aside",
        list(aside.into_iter().map(s).collect()),
    );
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_keys_round_trip() {
        let (text, raw) = new_recovery().unwrap();
        assert_eq!(text.len(), 39);
        assert_eq!(
            recovery_bytes(&text.to_lowercase().replace('-', " ")).unwrap(),
            raw
        );
        assert!(recovery_bytes("short").is_err());
        assert_eq!(b32encode(b"hello"), "NBSWY3DP");
        assert_eq!(b32decode("NBSWY3DP").unwrap(), b"hello");
    }

    #[test]
    fn pieces_seal_and_open() {
        let keys = Keys::new(&[7u8; 32], "abc");
        let name = keys.name(b"some bytes");
        assert_eq!(name.len(), 64);
        let blob = keys.seal(b"some bytes", &name).unwrap();
        assert_eq!(keys.open(&blob, &name).unwrap(), b"some bytes");
        assert!(keys.open(&blob, "another name").is_err());
    }

    #[test]
    fn keys_unlock_both_ways() {
        let (text, raw) = new_recovery().unwrap();
        let doc = key_doc(&[9u8; 32], "k1", "a long passphrase", &raw).unwrap();
        let by_pass = unlock(&doc, "a long passphrase", "").unwrap();
        let by_key = unlock(&doc, "", &text).unwrap();
        assert_eq!(by_pass.name(b"x"), by_key.name(b"x"));
        assert_eq!(
            unlock(&doc, "wrong one", "").err().unwrap().message,
            "that passphrase doesn't open these backups"
        );
        assert_eq!(
            unlock(&doc, "wrong one", "nope").err().unwrap().message,
            "that recovery key doesn't open these backups"
        );
    }

    /// What a later version adds under `more` doesn't stop this one, and a further recovery key there opens it.
    #[test]
    fn a_key_file_has_room_for_other_ways_in() {
        let (first, raw) = new_recovery().unwrap();
        let mut doc = key_doc(&[9u8; 32], "k1", "a long passphrase", &raw).unwrap();
        let (second, raw) = new_recovery().unwrap();
        let sealed = seal(
            &*hkdf(&raw, b"pytts-backup recovery"),
            &[9u8; 32],
            b"pytts-backup key k1",
        )
        .unwrap();
        let more = [
            dict([("kind", s("something newer")), ("sealed", s("?"))]),
            dict([("kind", s("recovery")), ("sealed", s(b64(&sealed)))]),
        ];
        set(&mut doc, "more", Py::List(more.to_vec()));
        for (pass, recovery) in [
            ("a long passphrase", ""),
            ("", first.as_str()),
            ("", second.as_str()),
        ] {
            assert_eq!(*unlock_master(&doc, pass, recovery).unwrap(), [9u8; 32]);
        }
        let (other, _) = new_recovery().unwrap();
        assert!(unlock_master(&doc, "", &other).is_err());
    }

    #[test]
    fn a_passphrase_is_hard_to_guess() {
        for bad in ["elevenchars", "aaaaaaaaaaaaaaaa", "ababababABAB"] {
            assert!(good_enough(bad).is_err(), "{bad}");
        }
        good_enough("correct horse battery").unwrap();
        // what a new one is made with, and one from before, which still opens
        let raw = [3u8; 20];
        let doc = key_doc(&[9; 32], "k1", "a long passphrase", &raw).unwrap();
        assert_eq!(py_int(at(at(&doc, "scrypt"), "n")).unwrap(), 1 << 17);
        let mut old = doc.clone();
        let kek = passphrase_kek("a long passphrase", b"salt", 1 << 15, 8, 1).unwrap();
        let sealed = seal(&*kek, &[9; 32], b"pytts-backup key k1").unwrap();
        let how = dict([
            ("n", int(1 << 15)),
            ("r", int(8)),
            ("p", int(1)),
            ("salt", s(b64(b"salt"))),
        ]);
        set(&mut old, "scrypt", how);
        set(&mut old, "passphrase", s(b64(&sealed)));
        assert_eq!(
            *unlock_master(&old, "a long passphrase", "").unwrap(),
            [9u8; 32]
        );
    }

    #[test]
    fn names_and_kept() {
        assert_eq!(stamp_name(0.0), "19700101T000000Z");
        assert_eq!(stamp_name(1_764_547_200.5), "20251201T000000Z");
        let names: Vec<String> = [
            "20251201T020000Z",
            "20251130T020000Z",
            "20251129T020000Z",
            "20251101T020000Z",
        ]
        .iter()
        .map(|x| (*x).to_string())
        .collect();
        let keep = dict([
            ("last", int(1)),
            ("daily", int(2)),
            ("weekly", int(0)),
            ("monthly", int(0)),
        ]);
        let k = kept(&names, &keep);
        assert!(k.contains("20251201T020000Z") && k.contains("20251130T020000Z") && k.len() == 2);
        assert_eq!(iso_week(2021, 1, 3), (2020, 53));
        assert_eq!(iso_week(2025, 12, 29), (2026, 1));
    }

    #[test]
    fn places_are_cleaned() {
        let given = r#"{"target": "/x/y/", "schedule": {"at": "2:5", "kind": "weekly", "extra": 1},
                        "keep": {"last": 0, "daily": 0, "weekly": 0, "monthly": 0}}"#;
        let d = clean_destination(&pycompat::json_loads(given).unwrap(), false).unwrap();
        assert_eq!(text_of(&d, "name"), "y");
        assert_eq!(text_of(at(&d, "schedule"), "at"), "02:05");
        assert_eq!(
            pycompat::json_dumps(at(&d, "schedule"), true).unwrap(),
            r#"{"kind": "weekly", "hours": 6, "at": "02:05", "day": 6, "extra": 1}"#
        );
        assert_eq!(at(at(&d, "keep"), "last").to_str(), "1");
        assert!(
            clean_destination(&pycompat::json_loads(r#"{"target": ""}"#).unwrap(), true).is_err()
        );
        assert!(is_remote("gdrive:pytts") && !is_remote("C:\\x") && !is_remote("/a:b"));
        // the platform's own separators, as Python's os.path.normpath gives them
        let want = if cfg!(windows) { r"\a\b\c" } else { "/a/b/c" };
        assert_eq!(normal("/a//b/./c/"), want);
    }

    #[test]
    fn a_computers_description_by_either_name() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("fusion-backup-marker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let io = |e: std::io::Error| PyError::new("OSError", e.to_string());
        std::fs::create_dir_all(dir.join("mac")).map_err(io)?;
        let place = fusion_config::path::PurePath::new(&dir.to_string_lossy());
        let paths = fusion_config::Paths {
            home: place.clone(),
            root: place,
        };
        let h = Here::new(
            fusion_config::Settings::defaults(&paths),
            fusion_config::Env::default(),
            dir.clone(),
        );
        let t = Target::new(&h, &dir.to_string_lossy());
        assert_eq!(marker(&t, "mac")?, None);
        // the name written (by this version, older ones and the original), then the new one first
        std::fs::write(dir.join("mac/pytts-backup.json"), r#"{"key_id": "k1"}"#).map_err(io)?;
        assert_eq!(
            marker(&t, "mac")?.map(|m| text_of(&m, "key_id")).as_deref(),
            Some("k1")
        );
        std::fs::write(dir.join("mac/fusion-backup.json"), r#"{"key_id": "k2"}"#).map_err(io)?;
        assert_eq!(
            marker(&t, "mac")?.map(|m| text_of(&m, "key_id")).as_deref(),
            Some("k2")
        );
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    }

    /// A due backup that a pause holds back says so, and what to press; it's told once a day.
    #[test]
    fn a_pause_that_holds_a_backup_is_said() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("fusion-backup-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let io = |e: std::io::Error| PyError::new("OSError", e.to_string());
        std::fs::create_dir_all(&dir).map_err(io)?;
        let place = fusion_config::path::PurePath::new(&dir.to_string_lossy());
        let paths = fusion_config::Paths {
            home: place.clone(),
            root: place,
        };
        let h = Here::new(
            fusion_config::Settings::defaults(&paths),
            fusion_config::Env::default(),
            dir.clone(),
        );
        let given = r#"{"id": "p1", "name": "Disk", "target": "/x/y", "schedule": {"kind": "daily", "at": "02:30"}}"#;
        let d =
            pycompat::json_loads(given).map_err(|e| PyError::new("ValueError", e.to_string()))?;
        let now = clock::time();
        let last = |days: f64| -> Result<()> {
            let con = state(&h)?;
            meta_put(
                &con,
                "p1",
                "last",
                &dict([("at", float(now - days * 86400.0))]),
            )
        };
        // made a moment ago: nothing is held back
        last(0.0)?;
        assert_eq!(held_now(&h, &d, Some(now)), None);
        // four days without one: said, worth a notification, and not again within the day
        last(4.0)?;
        assert_eq!(held_now(&h, &d, Some(now)), Some(true));
        assert_eq!(held_now(&h, &d, Some(now + 60.0)), None);
        assert_eq!(held_now(&h, &d, Some(now + 90000.0)), Some(true));

        let (state, say) = while_paused(
            "first",
            "2 GB of 9 GB is safe so far. The rest goes on by itself.",
        );
        assert_eq!(state, "waiting");
        assert!(
            say.starts_with("2 GB of 9 GB is safe so far. It waits because Fusion is paused."),
            "{say}"
        );
        assert_eq!(while_paused("problem", "The disk is full.").0, "problem");
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    }
}
