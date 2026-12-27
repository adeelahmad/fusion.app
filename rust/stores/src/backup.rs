//! Encrypted backups, and putting them back (pytts/backup.py): the catalogue and its indexes, your settings,
//! the transcript files and the recordings themselves (each part on or off), to an rclone remote or a folder
//! here, on a schedule of their own, kept as long as you say, and checked now and then.
//!
//! The format is the original's, so either opens the other's backups (rust/tools/backup_parity.py): in
//! <place>/<machine>/, files cut in 1 MiB pieces, each stored once, named by HMAC-SHA256 (a key derived
//! from the backup key) of what's in it, zlib-compressed and sealed with AES-256-GCM (its name the
//! associated data); a backup's manifest sealed the same way in snapshots/<time>.bin; keys.json holds the
//! key locked by the passphrase (scrypt) and by the recovery key (HKDF). A backup made here leaves the Sonic
//! index out (it is built again from the catalogue).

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
use hmac::{Hmac, Mac};
use pycompat::datetime::{Moment, fromtimestamp, ord_to_ymd, ymd_to_ord};
use pycompat::{Dict, Py};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::Sha256;

use crate::offsite::{self, Here};

pub const FORMAT: i64 = 1;
pub const CHUNK: usize = 1 << 20;
/// Pieces staged before rclone sends them to a remote.
const BATCH: usize = 256 << 20;
pub const CONTENTS: [&str; 4] = ["catalogue", "settings", "transcripts", "recordings"];
/// Contents the original app didn't have, kept apart so its defaults (and parity) stay as they were. `email` (every
/// message the watched accounts took, relevant or held back, ADR-122) also goes with `recordings` (the source files),
/// so the default and every backup place set up before it came take it.
pub const MORE_CONTENTS: [&str; 1] = ["email"];
const KEEP: [(&str, i64); 4] = [("last", 7), ("daily", 7), ("weekly", 4), ("monthly", 12)];
const KINDS: [&str; 4] = ["hours", "daily", "weekly", "manual"];
const SCRYPT_LOG_N: u8 = 15;
const SCRYPT_R: u32 = 8;
const SCRYPT_P: u32 = 1;
// (Fusion's flows.json and plugins.json, and its flows folder with each flow's history, are settings too (ADR-025,
// ADR-027); flows.db, the derived store and made things are rebuilt, never backed up, as ask.db)
const SETTINGS_FILES: [&str; 13] = [
    "config.yml",
    "secrets.yml",
    "ask.json",
    "ask-secrets.json",
    "notify.json",
    "backups.json",
    "mcp.json",
    "telegram.json",
    "flows.json",
    "plugins.json",
    // your words and snippets, and the clipboard history's settings (not what you copied, ADR-138)
    "dictionary.json",
    "dictionary-skipped.json",
    "clips.json",
];
const SETTINGS_DIRS: [&str; 2] = ["prompts", "flows"];
const GC_EVERY: f64 = 7.0 * 86400.0;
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

fn b64(data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(data)
}

fn unb64(text: &str) -> Result<Vec<u8>> {
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .map_err(|e| PyError::new("Error", e.to_string()))
}

/// From the system's own secure source, or an error: keys and nonces are never made from anything weaker.
fn random_bytes(n: usize) -> Result<Vec<u8>> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b)
        .map_err(|e| err(format!("this computer gave no secure random numbers: {e}")))?;
    Ok(b)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn hmac256(key: &[u8], data: &[u8]) -> [u8; 32] {
    // INFALLIBLE: HMAC takes a key of any length
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).unwrap_or_else(|_| unreachable!());
    m.update(data);
    m.finalize().into_bytes().into()
}

/// HKDF-SHA256 (RFC 5869) with the salt "pytts-backup", 32 bytes.
fn hkdf(key: &[u8], info: &[u8]) -> [u8; 32] {
    let prk = hmac256(b"pytts-backup", key);
    hmac256(&prk, &[info, b"\x01"].concat())
}

fn seal(key: &[u8], data: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| err(e.to_string()))?;
    let mut out = random_bytes(12)?;
    let sealed = cipher
        .encrypt(Nonce::from_slice(&out), Payload { msg: data, aad })
        .map_err(|_| err("sealing failed"))?;
    out.extend(sealed);
    Ok(out)
}

fn open(key: &[u8], blob: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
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
    enc: [u8; 32],
    ids: [u8; 32],
}

impl Keys {
    pub fn new(master: &[u8], key_id: &str) -> Keys {
        Keys {
            enc: hkdf(master, b"pytts-backup pieces"),
            ids: hkdf(master, b"pytts-backup names"),
            key_id: key_id.into(),
        }
    }

    pub fn name(&self, data: &[u8]) -> String {
        hex(&hmac256(&self.ids, data))
    }

    pub fn seal(&self, data: &[u8], aad: &str) -> Result<Vec<u8>> {
        use std::io::Write as _;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
        let packed = z
            .write_all(data)
            .and_then(|()| z.finish())
            .map_err(|e| err(e.to_string()))?;
        seal(&self.enc, &packed, aad.as_bytes())
    }

    pub fn open(&self, blob: &[u8], aad: &str) -> Result<Vec<u8>> {
        let packed = open(&self.enc, blob, aad.as_bytes())?;
        let mut out = Vec::new();
        flate2::read::ZlibDecoder::new(&packed[..])
            .read_to_end(&mut out)
            .map_err(|e| {
                PyError::new("error", format!("Error -3 while decompressing data: {e}"))
            })?;
        Ok(out)
    }
}

fn passphrase_kek(passphrase: &str, salt: &[u8], n: i64, r: i64, p: i64) -> Result<[u8; 32]> {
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
    let mut out = [0u8; 32];
    scrypt::scrypt(passphrase.as_bytes(), salt, &params, &mut out).map_err(|_| bad())?;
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
    Ok(b64(&seal(&kek, master, aad)?))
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
                &hkdf(recovery, b"pytts-backup recovery"),
                master,
                aad.as_bytes(),
            )?)),
        ),
    ]))
}

/// The key from keys.json, with the passphrase or the recovery key.
pub fn unlock(doc: &Py, passphrase: &str, recovery: &str) -> Result<Keys> {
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
        match unb64(&text_of(doc, "passphrase")).and_then(|blob| open(&kek, &blob, aad.as_bytes()))
        {
            Ok(master) => return Ok(Keys::new(&master, &key_id)),
            Err(_) if recovery.is_empty() => {
                return Err(err("that passphrase doesn't open these backups"));
            }
            Err(_) => {}
        }
    }
    recovery_bytes(recovery)
        .and_then(|raw| {
            let blob = unb64(&text_of(doc, "recovery"))?;
            open(&hkdf(&raw, b"pytts-backup recovery"), &blob, aad.as_bytes())
        })
        .map(|master| Keys::new(&master, &key_id))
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
    Some(Keys::new(
        &unb64(&text_of(&d, "master")).ok()?,
        &text_of(&d, "key_id"),
    ))
}

fn write_private(path: &Path, data: &str) -> Result<()> {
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

/// The first time: a new key, and its recovery key (returned, shown once). Later: the passphrase changed
/// (the old one, or the recovery key, says it's you); the key and the recovery key stay.
pub fn set_passphrase(h: &Here, passphrase: &str, old: &str, recovery: &str) -> Result<Py> {
    if passphrase.chars().count() < 8 {
        return Err(err("a passphrase is at least 8 characters"));
    }
    let Some(mut have) = local(h) else {
        let key_id = hex(&random_bytes(8)?);
        let master = random_bytes(32)?;
        let (text, raw) = new_recovery()?;
        let doc = key_doc(&master, &key_id, passphrase, &raw)?;
        let file = dict([
            ("key_id", s(key_id.as_str())),
            ("master", s(b64(&master))),
            ("doc", doc),
            ("made", float(clock::time())),
        ]);
        write_key(h, &dumps(&file))?;
        return Ok(dict([
            ("key_id", s(key_id)),
            ("recovery_key", s(text)),
            ("new", Py::Bool(true)),
        ]));
    };
    let mut doc = at(&have, "doc").clone();
    unlock(&doc, old, recovery)?; // (fails when neither opens it)
    let master = unb64(&text_of(&have, "master"))?;
    let key_id = text_of(&have, "key_id");
    let salt = random_bytes(16)?;
    let aad = format!("pytts-backup key {key_id}");
    set(&mut doc, "scrypt", scrypt_doc(&salt));
    set(
        &mut doc,
        "passphrase",
        s(lock_with_passphrase(
            &master,
            passphrase,
            &salt,
            aad.as_bytes(),
        )?),
    );
    set(&mut have, "doc", doc);
    set(&mut have, "changed", float(clock::time()));
    write_key(h, &dumps(&have))?;
    Ok(dict([("key_id", s(key_id)), ("new", Py::Bool(false))]))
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
fn walk(root: &Path) -> Result<Vec<PathBuf>> {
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
        .map_or(Ok(30), py_int)
        .map_or(30, |n| n.clamp(0, 365));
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

fn state(h: &Here) -> Result<Connection> {
    let _ = std::fs::create_dir_all(&h.home);
    let con = Connection::open(h.home.join("backup.db")).map_err(|e| sql(&e))?;
    con.busy_timeout(std::time::Duration::from_secs(30))
        .map_err(|e| sql(&e))?;
    con.execute_batch(
        "CREATE TABLE IF NOT EXISTS pieces (dest TEXT NOT NULL, name TEXT NOT NULL, PRIMARY KEY (dest, name)) \
         WITHOUT ROWID;CREATE TABLE IF NOT EXISTS files (key_id TEXT NOT NULL, path TEXT NOT NULL, size INTEGER, \
         mtime_ns INTEGER, pieces TEXT, PRIMARY KEY (key_id, path));CREATE TABLE IF NOT EXISTS meta (dest TEXT NOT \
         NULL, key TEXT NOT NULL, value TEXT, PRIMARY KEY (dest, key));",
    )
    .map_err(|e| sql(&e))?;
    Ok(con)
}

fn meta_get(con: &Connection, dest: &str, key: &str) -> Py {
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

fn meta_put(con: &Connection, dest: &str, key: &str, value: &Py) -> Result<()> {
    con.execute(
        "INSERT INTO meta(dest, key, value) VALUES (?1, ?2, ?3) ON CONFLICT(dest, key) DO UPDATE SET value = \
         excluded.value",
        params![dest, key, dumps(value)],
    )
    .map_err(|e| sql(&e))?;
    Ok(())
}

fn known(con: &Connection, dest: &str, names: &[String]) -> Result<HashSet<String>> {
    let mut uniq: Vec<&String> = names.iter().collect::<HashSet<_>>().into_iter().collect();
    uniq.sort();
    let mut have = HashSet::new();
    for part in uniq.chunks(900) {
        let q = format!(
            "SELECT name FROM pieces WHERE dest = ? AND name IN ({})",
            vec!["?"; part.len()].join(",")
        );
        let mut args: Vec<&dyn rusqlite::ToSql> = vec![&dest];
        args.extend(part.iter().map(|n| *n as &dyn rusqlite::ToSql));
        let mut st = con.prepare(&q).map_err(|e| sql(&e))?;
        let rows = st
            .query_map(args.as_slice(), |r| r.get::<_, String>(0))
            .map_err(|e| sql(&e))?;
        for r in rows {
            have.insert(r.map_err(|e| sql(&e))?);
        }
    }
    Ok(have)
}

fn add_pieces(con: &Connection, dest: &str, names: &[String]) -> Result<()> {
    let mut sorted: Vec<&String> = names.iter().collect();
    sorted.sort();
    for n in sorted {
        con.execute(
            "INSERT OR IGNORE INTO pieces(dest, name) VALUES (?1, ?2)",
            params![dest, n],
        )
        .map_err(|e| sql(&e))?;
    }
    Ok(())
}

/// One backup or restore at a time on this machine (and with the original's, the same lock file).
#[cfg(unix)]
struct Busy(
    #[expect(dead_code, reason = "held: the lock goes when it does")]
    nix::fcntl::Flock<std::fs::File>,
);

/// Windows: std's lock (LockFileEx) on the same file (the original has none there: fcntl is Unix's). It
/// wants a handle that may read or write, not one that may only append.
#[cfg(not(unix))]
struct Busy(#[expect(dead_code, reason = "held: the lock goes when it does")] std::fs::File);

#[cfg(not(unix))]
impl Busy {
    fn take(h: &Here) -> Result<Busy> {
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
    fn take(h: &Here) -> Result<Busy> {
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

fn stat_of(p: &Path) -> Option<(u64, i64)> {
    let m = std::fs::metadata(p).ok()?;
    #[cfg(unix)]
    let ns = {
        use std::os::unix::fs::MetadataExt as _;
        m.mtime() * 1_000_000_000 + m.mtime_nsec()
    };
    #[cfg(not(unix))]
    let ns = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(0));
    Some((m.len(), ns))
}

fn entry(name: String, kind: &'static str, src: PathBuf, path: Option<String>) -> Option<Entry> {
    let (size, mtime_ns) = stat_of(&src)?;
    Some(Entry {
        name,
        kind,
        src,
        path,
        size,
        mtime_ns,
    })
}

/// `shutil.copy2`: the bytes and the times.
fn copy2(src: &Path, dest: &Path) -> std::io::Result<()> {
    std::fs::copy(src, dest)?;
    let m = std::fs::metadata(src)?;
    let times = std::fs::FileTimes::new()
        .set_modified(m.modified()?)
        .set_accessed(m.accessed()?);
    std::fs::File::options()
        .write(true)
        .open(dest)?
        .set_times(times)
}

fn config_file(h: &Here) -> PathBuf {
    PathBuf::from(
        fusion_config::Paths::from_env(&h.env)
            .config_file()
            .to_string(),
    )
}

fn has(contents: &[String], k: &str) -> bool {
    contents.iter().any(|c| c == k)
}

/// What a backup holds. The catalogue and settings are copied as they are now (consistent); files are
/// read where they are.
pub fn gather(h: &Here, contents: &[String], work: &Path, log: Log) -> Result<Vec<Entry>> {
    let mut out = Vec::new();
    let db = offsite::catalogue(h).filter(|d| d.is_file());
    if has(contents, "catalogue") && db.is_some() {
        for (name, f) in offsite::freeze(h, &work.join("catalogue"), None, log)? {
            out.extend(entry(format!("catalogue/{name}"), "catalogue", f, None));
        }
    }
    if has(contents, "settings") {
        let mut picked: Vec<(String, PathBuf)> = SETTINGS_FILES
            .iter()
            .map(|n| ((*n).to_string(), h.home.join(n)))
            .collect();
        let config = config_file(h);
        if config.parent() != Some(h.home.as_path()) {
            picked.push(("config.yml".into(), config));
        }
        for d in SETTINGS_DIRS {
            for f in walk(&h.home.join(d))? {
                if let Ok(rel) = f.strip_prefix(&h.home) {
                    picked.push((rel.to_string_lossy().replace('\\', "/"), f.clone()));
                }
            }
        }
        for (rel, f) in picked {
            // settings kept in the plist or the registry go into the backup as a config.yml
            if rel == "config.yml"
                && !f.is_file()
                && let Some(Ok(values)) =
                    fusion_config::prefs::read(&fusion_config::Paths::from_env(&h.env))
            {
                let dest = work.join("settings").join(&rel);
                let text = if values.is_empty() {
                    String::new()
                } else {
                    pycompat::safe_dump(
                        &pycompat::Py::Dict(values),
                        pycompat::DumpOptions::default(),
                    )
                };
                write_private(&dest, &text)?;
                out.extend(entry(format!("settings/{rel}"), "settings", dest, None));
                continue;
            }
            // a secrets file kept in the OS's secret store goes into the (encrypted) backup as its text
            if !f.is_file()
                && SETTINGS_FILES.contains(&rel.as_str())
                && let Ok(Some(data)) = fusion_config::vault::read(&h.home, &rel)
            {
                let dest = work.join("settings").join(&rel);
                write_private(&dest, &String::from_utf8_lossy(&data))?;
                out.extend(entry(format!("settings/{rel}"), "settings", dest, None));
                continue;
            }
            if f.is_file() {
                let dest = work.join("settings").join(&rel);
                if let Some(dir) = dest.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| os(&e, dir))?;
                }
                copy2(&f, &dest).map_err(|e| os(&e, &f))?;
                out.extend(entry(format!("settings/{rel}"), "settings", dest, None));
            }
        }
    }
    if has(contents, "email") || has(contents, "recordings") {
        let con = db.as_ref().and_then(|d| {
            Connection::open_with_flags(d, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()
        });
        for (account, f) in crate::mail_archive::messages(&h.home) {
            let path = f.to_string_lossy().into_owned();
            let k = con
                .as_ref()
                .map(|c| crate::mail_archive::known(c, &path))
                .unwrap_or_default();
            let Ok(rel) = f.strip_prefix(h.home.join("mail")) else {
                continue;
            };
            let rel = rel.to_string_lossy().replace('\\', "/");
            let dest = work.join("email").join(&rel);
            crate::mail_archive::write_copy(&f, &dest, &crate::mail_archive::headers(&account, &k))
                .map_err(|e| os(&e, &f))?;
            out.extend(entry(format!("email/{rel}"), "email", dest, Some(path)));
        }
    }
    let Some(db) = db.filter(|_| has(contents, "transcripts") || has(contents, "recordings"))
    else {
        return Ok(out);
    };
    let con = Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| sql(&e))?;
    con.busy_timeout(std::time::Duration::from_secs(60))
        .map_err(|e| sql(&e))?;
    let column = |q: &str| -> Result<Vec<Option<String>>> {
        let mut st = con.prepare(q).map_err(|e| sql(&e))?;
        let rows = st
            .query_map([], |r| r.get::<_, Option<String>>(0))
            .map_err(|e| sql(&e))?;
        rows.map(|r| r.map_err(|e| sql(&e))).collect()
    };
    let mut files: Vec<(&'static str, String)> = Vec::new();
    if has(contents, "recordings") {
        files.extend(
            column("SELECT path FROM media ORDER BY id")?
                .into_iter()
                .map(|p| ("recordings", p.unwrap_or_default())),
        );
    }
    if has(contents, "transcripts") {
        for raw in
            column("SELECT outputs FROM results WHERE outputs IS NOT NULL AND outputs != ''")?
                .into_iter()
                .flatten()
        {
            if let Ok(Py::List(paths)) = pycompat::json_loads(&raw) {
                files.extend(paths.iter().map(|p| ("transcripts", p.to_str())));
            }
        }
    }
    let mut seen: HashSet<String> = HashSet::new();
    for (kind, path) in files {
        if path.is_empty() || seen.contains(&path) || !path.starts_with('/') {
            continue;
        }
        seen.insert(path.clone());
        if Path::new(&path).is_file() {
            // (on a remote, or gone: what's here is backed up)
            out.extend(entry(
                format!("{kind}/{}", seen.len()),
                kind,
                PathBuf::from(&path),
                Some(path),
            ));
        }
    }
    Ok(out)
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
                "{} holds backups made with another key: pick another place, or restore from it with its passphrase",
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
fn hostname() -> String {
    nix::unistd::gethostname()
        .map(|h| h.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `socket.gethostname()` (Windows: the DNS host name, as CPython asks for it).
#[cfg(not(unix))]
fn hostname() -> String {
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

/// What a file of the backup failed with: reading it (left out, unless it's the catalogue or settings), or
/// anything else (the backup fails).
enum Fail {
    Io(std::io::Error),
    Other(PyError),
}

/// Pieces on their way to the place.
struct Upload<'a> {
    t: &'a Target<'a>,
    con: &'a Connection,
    keys: &'a Keys,
    did: &'a str,
    folder: &'a str,
    stage: &'a Path,
    staged: Vec<String>,
    staged_set: HashSet<String>,
    staged_bytes: usize,
    new: u64,
    sent: u64,
}

impl Upload<'_> {
    fn flush(&mut self) -> Result<()> {
        if self.t.remote && !self.staged.is_empty() {
            self.t
                .send(self.stage, &format!("{}/chunks", self.folder))?;
            let _ = std::fs::remove_dir_all(self.stage);
            std::fs::create_dir_all(self.stage).map_err(|e| os(&e, self.stage))?;
        }
        add_pieces(self.con, self.did, &self.staged)?;
        self.staged.clear();
        self.staged_set.clear();
        self.staged_bytes = 0;
        Ok(())
    }

    fn piece(&mut self, b: &[u8]) -> std::result::Result<String, Fail> {
        let n = self.keys.name(b);
        let there = self.staged_set.contains(&n)
            || known(self.con, self.did, std::slice::from_ref(&n))
                .map_err(Fail::Other)?
                .contains(&n);
        if there {
            return Ok(n);
        }
        let blob = self.keys.seal(b, &n).map_err(Fail::Other)?;
        if self.t.remote {
            let p = self.stage.join(piece(&n));
            if let Some(dir) = p.parent() {
                std::fs::create_dir_all(dir).map_err(Fail::Io)?;
            }
            std::fs::write(&p, &blob).map_err(Fail::Io)?;
        } else {
            self.t
                .write(&format!("{}/chunks/{}", self.folder, piece(&n)), &blob)
                .map_err(Fail::Other)?;
        }
        self.staged.push(n.clone());
        self.staged_set.insert(n.clone());
        self.staged_bytes += blob.len();
        self.new += b.len() as u64;
        self.sent += blob.len() as u64;
        if self.staged_bytes >= BATCH {
            self.flush().map_err(Fail::Other)?;
        }
        Ok(n)
    }

    /// A file's pieces, each sent unless the place has it.
    fn file(&mut self, src: &Path) -> std::result::Result<Vec<String>, Fail> {
        let mut fh = std::fs::File::open(src).map_err(Fail::Io)?;
        let (mut names, mut buf) = (Vec::new(), vec![0u8; CHUNK]);
        loop {
            let mut filled = 0;
            while filled < CHUNK {
                match fh.read(&mut buf[filled..]).map_err(Fail::Io)? {
                    0 => break,
                    k => filled += k,
                }
            }
            if filled == 0 {
                return Ok(names);
            }
            names.push(self.piece(&buf[..filled])?);
        }
    }

    /// The pieces a file had the last time, when it hasn't changed and they're all at the place still.
    fn had(&self, e: &Entry, path: &str) -> Result<Option<Vec<String>>> {
        let row: Option<(i64, i64, String)> = self
            .con
            .query_row(
                "SELECT size, mtime_ns, pieces FROM files WHERE key_id = ?1 AND path = ?2",
                params![self.keys.key_id, path],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| sql(&e))?;
        let Some((_, _, pieces)) =
            row.filter(|r| u64::try_from(r.0).ok() == Some(e.size) && r.1 == e.mtime_ns)
        else {
            return Ok(None);
        };
        let Ok(Py::List(v)) = pycompat::json_loads(&pieces) else {
            return Ok(None);
        };
        let names: Vec<String> = v.iter().map(Py::to_str).collect();
        let there = known(self.con, self.did, &names)?;
        Ok(names.iter().all(|n| there.contains(n)).then_some(names))
    }
}

/// A backup to this place now: what's new is sent, the list of what it holds is written, old backups go as
/// the place keeps them. Returns what it was.
pub fn take(h: &Here, dest: &Py, log: Log, progress: Option<Progress>) -> Result<Py> {
    let (Some(have), Some(keys)) = (local(h), local_keys(h)) else {
        return Err(err(
            "set a passphrase first (Backups): the backups are encrypted with a key it locks",
        ));
    };
    let t = Target::new(h, &text_of(dest, "target"));
    let folder = offsite::machine(h);
    let _busy = Busy::take(h)?;
    let con = state(h)?;
    let did = text_of(dest, "id");
    ensure_place(&t, at(&have, "doc"), &keys.key_id, &folder)?;
    let root = h.cache.join("backup").join(&did);
    let (work, stage) = (root.join("work"), root.join("stage"));
    for d in [&work, &stage] {
        let _ = std::fs::remove_dir_all(d);
        std::fs::create_dir_all(d).map_err(|e| os(&e, d))?;
    }
    let mut up = Upload {
        t: &t,
        con: &con,
        keys: &keys,
        did: &did,
        folder: &folder,
        stage: &stage,
        staged: Vec::new(),
        staged_set: HashSet::new(),
        staged_bytes: 0,
        new: 0,
        sent: 0,
    };
    let result = backup_now(h, dest, &mut up, &work, log, progress);
    if let Err(e) = &result {
        let text: String = format!("{}: {}", e.kind, e.message)
            .chars()
            .take(500)
            .collect();
        let _ = meta_put(
            &con,
            &did,
            "error",
            &dict([("at", float(clock::time())), ("error", s(text))]),
        );
    }
    let _ = std::fs::remove_dir_all(&root);
    result
}

fn backup_now(
    h: &Here,
    dest: &Py,
    up: &mut Upload,
    work: &Path,
    log: Log,
    progress: Option<Progress>,
) -> Result<Py> {
    let t0 = clock::time();
    let contents: Vec<String> = match at(dest, "contents") {
        Py::List(v) => v.iter().map(Py::to_str).collect(),
        _ => Vec::new(),
    };
    let entries = gather(h, &contents, work, log)?;
    let mut made = clock::time();
    let total: u64 = entries.iter().map(|e| e.size).sum();
    let mut done = 0u64;
    let mut listed: Vec<Py> = Vec::new();
    for e in &entries {
        let reusable = matches!(e.kind, "recordings" | "transcripts");
        let reused = match (&e.path, reusable) {
            (Some(path), true) => up.had(e, path)?,
            _ => None,
        };
        let names = match reused {
            Some(n) => n,
            None => match up.file(&e.src) {
                Ok(names) => {
                    if let (Some(path), true) = (&e.path, reusable) {
                        let pieces = dumps(&list(names.iter().map(|n| s(n.as_str())).collect()));
                        up.con
                            .execute(
                                "INSERT INTO files(key_id, path, size, mtime_ns, pieces) VALUES (?1, ?2, ?3, ?4, ?5) \
                                 ON CONFLICT(key_id, path) DO UPDATE SET size = excluded.size, mtime_ns = \
                                 excluded.mtime_ns, pieces = excluded.pieces",
                                params![up.keys.key_id, path, i64::try_from(e.size).unwrap_or(i64::MAX), e.mtime_ns, pieces],
                            )
                            .map_err(|x| sql(&x))?;
                    }
                    names
                }
                Err(Fail::Other(x)) => return Err(x),
                Err(Fail::Io(x)) if matches!(e.kind, "catalogue" | "settings") => {
                    return Err(err(format!("{}: {x}", e.src.display())));
                }
                Err(Fail::Io(x)) => {
                    log(&format!("backup: {} left out ({x})", e.src.display()));
                    continue;
                }
            },
        };
        done += e.size;
        if let Some(p) = progress {
            p(done, total);
        }
        let mut item = dict([
            ("name", s(e.name.as_str())),
            ("kind", s(e.kind)),
            ("size", int(i64::try_from(e.size).unwrap_or(i64::MAX))),
            ("mtime_ns", int(e.mtime_ns)),
        ]);
        if let Some(path) = &e.path {
            set(&mut item, "path", s(path.as_str()));
        }
        set(
            &mut item,
            "chunks",
            list(names.into_iter().map(s).collect()),
        );
        listed.push(item);
    }
    up.flush()?;
    let target = text_of(dest, "target");
    let taken: HashSet<String> = snapshots(h, &target, up.folder)?.into_iter().collect();
    while taken.contains(&stamp_name(made)) {
        made += 1.0; // (two in the same second: the second's name is the next second's)
    }
    let name = stamp_name(made);
    let mut counts = Dict::new();
    for k in CONTENTS {
        let n = listed.iter().filter(|x| text_of(x, "kind") == k).count();
        counts.insert(s(k), int(i64::try_from(n).unwrap_or(0)));
    }
    let seconds = pycompat::round_float(clock::time() - t0, 1);
    let bytes = int(i64::try_from(total).unwrap_or(i64::MAX));
    let (new, sent) = (
        int(i64::try_from(up.new).unwrap_or(0)),
        int(i64::try_from(up.sent).unwrap_or(0)),
    );
    let files_n = int(i64::try_from(listed.len()).unwrap_or(0));
    let manifest = dict([
        ("format", int(FORMAT)),
        ("pytts", s(fusion_config::VERSION)),
        ("host", s(hostname())),
        ("machine", s(up.folder)),
        ("made", float(made)),
        ("chunk", int(i64::try_from(CHUNK).unwrap_or(0))),
        (
            "contents",
            list(contents.iter().map(|c| s(c.as_str())).collect()),
        ),
        ("counts", Py::Dict(counts.clone())),
        ("bytes", bytes.clone()),
        ("new", new.clone()),
        ("sent", sent.clone()),
        ("seconds", float(seconds)),
        ("files", list(listed)),
    ]);
    let sealed = up
        .keys
        .seal(dumps(&manifest).as_bytes(), &format!("manifest {name}"))?;
    up.t.write(&format!("{}/snapshots/{name}.bin", up.folder), &sealed)?;
    let last = dict([
        ("name", s(name.as_str())),
        ("at", float(made)),
        ("bytes", bytes),
        ("sent", sent),
        ("new", new),
        ("files", files_n),
        ("counts", Py::Dict(counts)),
        ("seconds", float(seconds)),
    ]);
    meta_put(up.con, up.did, "last", &last)?;
    meta_put(up.con, up.did, "error", &Py::None)?;
    let pruned = prune(h, dest, up.con, log).unwrap_or_else(|x| {
        // the backup is there: old ones go next time
        log(&format!(
            "backup: couldn't remove old backups ({}: {})",
            x.kind, x.message
        ));
        0
    });
    let mut out = dict([("taken", Py::Bool(true)), ("place", s(up.t.at(up.folder)))]);
    if let (Py::Dict(o), Py::Dict(l)) = (&mut out, &last) {
        for (k, v) in l.iter() {
            o.insert(k.clone(), v.clone());
        }
    }
    set(&mut out, "pruned", int(pruned));
    Ok(out)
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
        out.push(dict([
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
            ("count", int(i64::try_from(names.len()).unwrap_or(0))),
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
) -> Result<Keys> {
    let t = Target::new(h, target);
    let Some(raw) = t.read(&format!("{folder}/keys.json"))? else {
        return Err(err(format!("no backups at {}", t.at(folder))));
    };
    let doc = String::from_utf8(raw)
        .ok()
        .and_then(|t| pycompat::json_loads(&t).ok())
        .ok_or_else(|| {
            PyError::new(
                "JSONDecodeError",
                "Expecting value: line 1 column 1 (char 0)",
            )
        })?;
    match local_keys(h) {
        Some(mine)
            if mine.key_id == text_of(&doc, "key_id")
                && passphrase.is_empty()
                && recovery.is_empty() =>
        {
            Ok(mine)
        }
        _ => unlock(&doc, passphrase, recovery),
    }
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

fn chunks_of(m: &Py) -> Vec<String> {
    let mut out = Vec::new();
    if let Py::List(files) = at(m, "files") {
        for f in files {
            if let Py::List(c) = at(f, "chunks") {
                out.extend(c.iter().map(Py::to_str));
            }
        }
    }
    out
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

/// Old backups go as the place keeps them; pieces no kept backup names go (after a prune, and weekly).
fn prune(h: &Here, dest: &Py, con: &Connection, log: Log) -> Result<i64> {
    let keys = local_keys(h);
    let target = text_of(dest, "target");
    let t = Target::new(h, &target);
    let folder = offsite::machine(h);
    let names = snapshots(h, &target, &folder)?;
    let stay = kept(&names, at(dest, "keep"));
    let gone: Vec<String> = names
        .iter()
        .filter(|n| !stay.contains(*n))
        .cloned()
        .collect();
    t.delete(
        &format!("{folder}/snapshots"),
        &gone.iter().map(|n| format!("{n}.bin")).collect::<Vec<_>>(),
    )?;
    let did = text_of(dest, "id");
    let gone_n = i64::try_from(gone.len()).unwrap_or(0);
    let gc_at = number(&meta_get(con, &did, "gc_at")).unwrap_or(0.0);
    let Some(keys) = keys.filter(|_| !gone.is_empty() || clock::time() - gc_at > GC_EVERY) else {
        return Ok(gone_n);
    };
    let mut named: HashSet<String> = HashSet::new();
    for n in &stay {
        named.extend(chunks_of(&manifest(h, &target, n, &keys, &folder)?));
    }
    let there: Vec<(String, String)> = t
        .files(&format!("{folder}/chunks"))?
        .into_iter()
        .map(|p| (basename(&p).to_string(), p))
        .collect();
    let extra: Vec<String> = there
        .iter()
        .filter(|(n, _)| !named.contains(n))
        .map(|(_, p)| p.clone())
        .collect();
    if !extra.is_empty() && !named.is_empty() {
        t.delete(&format!("{folder}/chunks"), &extra)?;
        log(&format!(
            "backup: {} piece{} no kept backup uses removed",
            extra.len(),
            if extra.len() == 1 { "" } else { "s" }
        ));
    }
    con.execute("DELETE FROM pieces WHERE dest = ?1", params![did])
        .map_err(|e| sql(&e))?;
    let kept_there: Vec<String> = there
        .into_iter()
        .map(|(n, _)| n)
        .filter(|n| named.contains(n))
        .collect();
    add_pieces(con, &did, &kept_there)?;
    meta_put(con, &did, "gc_at", &float(clock::time()))?;
    Ok(gone_n)
}

/// The newest backup checked: every piece it names is there, and `sample` of them (None: all) open and
/// match their names. Kept in the status; a problem fails.
pub fn verify(h: &Here, dest: &Py, sample: Option<usize>) -> Result<Py> {
    let Some(keys) = local_keys(h) else {
        return Err(err("set a passphrase first"));
    };
    let target = text_of(dest, "target");
    let t = Target::new(h, &target);
    let folder = offsite::machine(h);
    let con = state(h)?;
    let did = text_of(dest, "id");
    let names = snapshots(h, &target, &folder)?;
    let Some(newest) = names.first() else {
        return Err(err("no backups there yet"));
    };
    let m = manifest(h, &target, newest, &keys, &folder)?;
    let mut needed: Vec<String> = chunks_of(&m)
        .into_iter()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    needed.sort();
    let there: HashSet<String> = t
        .files(&format!("{folder}/chunks"))?
        .iter()
        .map(|p| basename(p).to_string())
        .collect();
    let missing: Vec<String> = needed
        .iter()
        .filter(|n| !there.contains(*n))
        .cloned()
        .collect();
    let mut pick = needed.clone();
    if let Some(k) = sample {
        fastrand::shuffle(&mut pick);
        pick.truncate(k);
    }
    let tmp = h.cache.join("backup").join(format!("verify-{did}"));
    let fresh = |p: &Path| {
        let _ = std::fs::remove_dir_all(p);
        std::fs::create_dir_all(p).map_err(|e| os(&e, p))
    };
    fresh(&tmp)?;
    let mut bad: Vec<String> = Vec::new();
    let checked = (|| -> Result<()> {
        for part in pick.chunks(500) {
            let part: Vec<String> = part
                .iter()
                .filter(|n| there.contains(*n))
                .cloned()
                .collect();
            if t.remote && !part.is_empty() {
                t.fetch(
                    &format!("{folder}/chunks"),
                    &part.iter().map(|n| piece(n)).collect::<Vec<_>>(),
                    &tmp,
                )?;
            }
            for n in &part {
                let src = if t.remote {
                    tmp.join(piece(n))
                } else {
                    PathBuf::from(t.at(&format!("{folder}/chunks/{}", piece(n))))
                };
                let ok = std::fs::read(&src)
                    .ok()
                    .and_then(|b| keys.open(&b, n).ok())
                    .is_some_and(|b| keys.name(&b) == *n);
                if !ok {
                    bad.push(n.clone());
                }
            }
            fresh(&tmp)?;
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    checked?;
    let len = |v: &[String]| int(i64::try_from(v.len()).unwrap_or(0));
    let ok = missing.is_empty() && bad.is_empty();
    let result = dict([
        ("at", float(clock::time())),
        ("backup", s(newest.as_str())),
        ("pieces", len(&needed)),
        ("checked", len(&pick)),
        ("missing", len(&missing)),
        ("damaged", len(&bad)),
        ("full", Py::Bool(sample.is_none())),
        ("ok", Py::Bool(ok)),
    ]);
    meta_put(&con, &did, "verify", &result)?;
    if !ok {
        // forgotten here, so the next backup sends them again
        for n in missing.iter().chain(&bad) {
            con.execute(
                "DELETE FROM pieces WHERE dest = ?1 AND name = ?2",
                params![did, n],
            )
            .map_err(|e| sql(&e))?;
        }
        return Err(err(format!(
            "backup {newest} at {}: {} pieces missing, {} damaged (the next backup sends them again)",
            t.at(&folder),
            missing.len(),
            bad.len()
        )));
    }
    Ok(result)
}

/// The key, and each place: when it last backed up, what it sent, when it's next, the last check.
pub fn status(h: &Here) -> Result<Py> {
    let con = state(h)?;
    let mut out = Vec::new();
    for d in destinations(h) {
        let did = text_of(&d, "id");
        let last = meta_get(&con, &did, "last");
        let mut row = d.clone();
        set(&mut row, "last", last.clone());
        set(&mut row, "error", meta_get(&con, &did, "error"));
        set(&mut row, "verify", meta_get(&con, &did, "verify"));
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
            ]),
        ),
        ("machine", s(offsite::machine(h))),
        ("destinations", list(out)),
        ("pending", pending(h).unwrap_or(Py::None)),
    ]))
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

pub fn due(h: &Here, dest: &Py, now: Option<f64>) -> bool {
    let Ok(con) = state(h) else {
        return false;
    };
    let did = text_of(dest, "id");
    let now = now.unwrap_or_else(clock::time);
    let failed_at = number(at(&meta_get(&con, &did, "error"), "at")).unwrap_or(0.0);
    if now - failed_at < 3600.0 {
        return false; // failed lately: not again at once
    }
    next_at(dest, &meta_get(&con, &did, "last"), Some(now)).is_some_and(|t| t <= now)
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
    keys: &Keys,
    r: &Restore,
    log: Log,
    progress: Option<Progress>,
) -> Result<Py> {
    let folder = if r.folder.is_empty() {
        offsite::machine(h)
    } else {
        r.folder.to_string()
    };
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
            .filter(|f| r.what.contains(&text_of(f, "kind")))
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
    let staged: Vec<Py> = chosen
        .iter()
        .filter(|f| staged_kind(f))
        .map(|f| s(text_of(f, "name")))
        .collect();
    if !staged.is_empty() {
        let info = dict([
            ("backup", s(pick.as_str())),
            ("machine", s(folder.as_str())),
            ("target", s(target)),
            ("at", float(clock::time())),
            ("files", list(staged.clone())),
        ]);
        let p = staging.join("restore.json");
        std::fs::write(&p, dumps(&info)).map_err(|e| os(&e, &p))?;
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
        put_in_place(&cat.join("catalog.db"), &db, &stamp, &mut aside)?;
        put_in_place(
            &cat.join("prints"),
            &offsite::prints_folder(&db),
            &stamp,
            &mut aside,
        )?;
        let so = offsite::sonic_folder(h);
        if cat.join("sonic").join("state.db").exists() {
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
        put_in_place(&f, &target, &stamp, &mut aside)?;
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

    /// A backup's settings carry Fusion's flows.json and plugins.json, and the flows folder with each flow's history
    /// (ADR-025); flows.db, the derived store and made things stay out (they're rebuilt).
    #[test]
    fn settings_carry_the_flows() -> Result<()> {
        let d = std::env::temp_dir().join(format!("backup-flows-{}", std::process::id()));
        let home = d.join("home");
        let os = |e: std::io::Error| PyError::new("OSError", e.to_string());
        std::fs::create_dir_all(home.join("flows/.history/look")).map_err(os)?;
        std::fs::create_dir_all(home.join("derived/ab")).map_err(os)?;
        for (f, text) in [
            ("config.yml", "graph_auto: false\n"),
            ("flows.json", "{}"),
            ("plugins.json", "{}"),
            ("flows/look.json", "{}"),
            ("flows/.history/look/1.json", "{}"),
            ("flows.db", "x"),
            ("derived/ab/frame.png", "y"),
        ] {
            std::fs::write(home.join(f), text).map_err(os)?;
        }
        let mut env = fusion_config::Env::default();
        env.set("HOME", &d.to_string_lossy());
        env.set("PYTTS_HOME", &home.to_string_lossy());
        let paths = fusion_config::Paths::from_env(&env);
        let (cfg, _) = fusion_config::settings::load(&Py::Dict(Dict::new()), None, &paths, &env)?;
        let h = Here::new(cfg, env, home.clone());
        let got = gather(&h, &["settings".to_string()], &d.join("work"), &|_| {})?;
        let names: Vec<&str> = got.iter().map(|e| e.name.as_str()).collect();
        for want in [
            "settings/config.yml",
            "settings/flows.json",
            "settings/plugins.json",
            "settings/flows/look.json",
            "settings/flows/.history/look/1.json",
        ] {
            assert!(names.contains(&want), "{want} in {names:?}");
        }
        let rebuilt = |n: &&str| n.contains("flows.db") || n.contains("derived");
        assert!(!names.iter().any(rebuilt), "{names:?}");
        let _ = std::fs::remove_dir_all(&d);
        Ok(())
    }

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
}
