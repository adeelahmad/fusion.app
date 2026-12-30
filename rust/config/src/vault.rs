//! Secrets in the operating system's own store: the Keychain on macOS, Credential Manager on Windows,
//! the Secret Service (GNOME Keyring, KWallet) on Linux. ADR-042.
//!
//! Fusion's secrets were files in its home, readable by the owner only: secrets.yml (the AI key, the MCP
//! server's and the Telegram bot's tokens), ask-secrets.json, the Hugging Face and Label Studio tokens, the
//! datasets' install key, the backups' key, the storage keys, the node's Noise key, the email accounts' passwords, the
//! webhooks' tokens, the mesh's keys, the one phones lock their calls for and the one their
//! notices are signed with ([`FILES`]). Once the home is moved to the OS store ([`enable`], which `serve` does as it starts), each of those
//! files is kept whole as one item there (service `Fusion`, account `<home>/<file>`; split into numbered pieces when
//! it's longer than Credential Manager takes) and taken off the disk. `<home>/secret-store.json` says which
//! files are there; it holds no secret.
//!
//! The rules:
//! - **A file on disk wins.** A secrets file that's on disk is read from disk, even when the store has one
//!   too: a restore, a hand edit or an older Fusion still running wrote it after. The next [`seal`] (each
//!   `serve` start) moves it into the store.
//! - **Writes go where the home's secrets are.** [`write`] puts the file in the store and takes it off the
//!   disk when the home uses the store, and answers `false` (the caller writes the file as before) when not.
//! - **Nothing is lost on the way.** A file leaves the disk only after the store gave the same bytes back.
//! - **Back to files** with [`disable`] (or `FUSION_SECRET_STORE=file` when `serve` starts): every file is
//!   written back (owner-only) and its items deleted.
//! - A home without `secret-store.json` never touches the store, so tests and other homes stay on files.

use std::collections::{BTreeMap, HashMap};
use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, RwLock};

use keyring_core::{CredentialStore, Entry};
use serde_json::{Value, json};

/// The service the items are kept under.
pub const SERVICE: &str = "Fusion";
/// The files (under the home) that hold secrets and move to the store.
pub const FILES: [&str; 21] = [
    "secrets.yml",
    "ask-secrets.json",
    "tune/hub.json",
    "tune/label-studio.json",
    "datasets.key",
    "backup-key.json",
    "storage-keys.json",
    "node.key",
    "rclone-pass",
    // the one before it (fusion_reads::rclone_conf)
    "rclone-pass-before",
    // the watched email accounts' passwords and tokens (fusion-mail)
    "mail-secrets.json",
    // the webhooks' tokens (fusion-steps' hooks, ADR-062)
    "hook-secrets.json",
    // the plugins' secret settings (fusion-plugins: RunPod's and AWS's keys, ADR-041)
    "plugin-secrets.json",
    // the mesh's certificate authority key and this machine's mesh key (fusion-mesh, ADR-080)
    "mesh-ca.key",
    "mesh-host.key",
    // the passphrase your devices' synced files are sealed with (ADR-143)
    "sync-secret.json",
    // what locks the work this machine keeps for the owner's other machines (fusion-nodes' sealed, ADR-156)
    "node-task-key.json",
    // the numbers your own voice is copied from, and your yes to it (ADR-181)
    "my-voice.json",
    // the key your phones lock their calls for (ADR-170)
    "phones.key",
    // the key notices to your phones and browsers are signed with (ADR-199)
    "push-key.json",
    // the key of the cheap model's provider (fusion-reads' cheap, ADR-123)
    "cheap-model-secrets.json",
];
/// Which files are in the store (no secrets in it).
pub const MARKER: &str = "secret-store.json";
const LOCK: &str = "secret-store.lock";
/// Credential Manager keeps at most 2,560 bytes an item; longer files are split.
const PIECE: usize = 2048;

static OVERRIDE: RwLock<Option<Arc<CredentialStore>>> = RwLock::new(None);
static OS: LazyLock<std::result::Result<Arc<CredentialStore>, String>> = LazyLock::new(os_store);
/// What was read from the store: the bytes and the generation they were read at, by account.
type Cache = HashMap<String, (u64, fusion_secret::Secret)>;
static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(|| Mutex::new(HashMap::new()));

#[cfg(target_os = "macos")]
fn os_store() -> std::result::Result<Arc<CredentialStore>, String> {
    apple_native_keyring_store::keychain::Store::new()
        .map(|s| s as Arc<CredentialStore>)
        .map_err(|e| e.to_string())
}

#[cfg(windows)]
fn os_store() -> std::result::Result<Arc<CredentialStore>, String> {
    windows_native_keyring_store::Store::new()
        .map(|s| s as Arc<CredentialStore>)
        .map_err(|e| e.to_string())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn os_store() -> std::result::Result<Arc<CredentialStore>, String> {
    zbus_secret_service_keyring_store::Store::new()
        .map(|s| s as Arc<CredentialStore>)
        .map_err(|e| e.to_string())
}

#[cfg(not(any(unix, windows)))]
fn os_store() -> std::result::Result<Arc<CredentialStore>, String> {
    Err("this system has no secret store Fusion knows".into())
}

/// Use another store in place of the OS's (tests: `keyring_core::mock::Store`).
#[doc(hidden)]
pub fn set_store(store: Arc<CredentialStore>) {
    *OVERRIDE.write().unwrap_or_else(|e| e.into_inner()) = Some(store);
}

fn store() -> Result<Arc<CredentialStore>> {
    if let Some(s) = OVERRIDE.read().unwrap_or_else(|e| e.into_inner()).clone() {
        return Ok(s);
    }
    OS.clone()
        .map_err(|e| other(format!("the system's secret store isn't there: {e}")))
}

/// What the store is called, for messages.
pub fn store_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "the Keychain"
    } else if cfg!(windows) {
        "Credential Manager"
    } else {
        "the Secret Service"
    }
}

fn other(m: impl Into<String>) -> Error {
    Error::other(m.into())
}

fn kr(e: keyring_core::Error, what: &str) -> Error {
    other(format!("{} {what}: {e}", store_name()))
}

fn account(home: &Path, rel: &str, piece: usize) -> String {
    let base = format!("{}/{rel}", home.display());
    if piece == 0 {
        base
    } else {
        format!("{base}#{piece}")
    }
}

fn entry(s: &Arc<CredentialStore>, account: &str) -> Result<Entry> {
    Entry::new_in_store(s, SERVICE, account).map_err(|e| kr(e, "refused an item"))
}

/// `<home>/secret-store.json`: `{"store": "os", "files": {"secrets.yml": {"pieces": 1, "gen": 3}}}`.
#[derive(Debug, Clone, Default)]
struct Marker {
    files: BTreeMap<String, (usize, u64)>,
}

fn marker_path(home: &Path) -> PathBuf {
    home.join(MARKER)
}

fn read_marker(home: &Path) -> Result<Option<Marker>> {
    let text = match std::fs::read_to_string(marker_path(home)) {
        Ok(t) => t,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let v: Value = serde_json::from_str(&text)
        .map_err(|e| other(format!("{} doesn't read: {e}", marker_path(home).display())))?;
    if v.get("store").and_then(Value::as_str) != Some("os") {
        return Ok(None);
    }
    let mut m = Marker::default();
    if let Some(files) = v.get("files").and_then(Value::as_object) {
        for (k, f) in files {
            let n = |key: &str| f.get(key).and_then(Value::as_u64).unwrap_or(0);
            m.files.insert(
                k.clone(),
                (usize::try_from(n("pieces")).unwrap_or(1).max(1), n("gen")),
            );
        }
    }
    Ok(Some(m))
}

fn write_marker(home: &Path, m: &Marker) -> Result<()> {
    let files: serde_json::Map<String, Value> = m
        .files
        .iter()
        .map(|(k, (pieces, generation))| (k.clone(), json!({"pieces": pieces, "gen": generation})))
        .collect();
    let text = serde_json::to_string_pretty(&json!({
        "store": "os",
        "service": SERVICE,
        "note": "Fusion's secrets files listed here are kept in the system's secret store, not on disk.",
        "files": files,
    }))
    .map_err(|e| other(e.to_string()))?;
    write_disk(&marker_path(home), text.as_bytes(), false)
}

/// One change to the marker and the store at a time, across processes.
fn locked<T>(home: &Path, f: impl FnOnce() -> Result<T>) -> Result<T> {
    std::fs::create_dir_all(home)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(home.join(LOCK))?;
    lock.lock()?;
    let out = f();
    let _ = lock.unlock();
    out
}

/// A file written whole (a temporary file renamed over it); `private`: readable by the owner only.
pub fn write_disk(path: &Path, data: &[u8], private: bool) -> Result<()> {
    use std::io::Write as _;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    if private {
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let written = o.open(&tmp).and_then(|mut f| {
        f.write_all(data)?;
        f.sync_all()
    });
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, path)
}

fn put(s: &Arc<CredentialStore>, home: &Path, rel: &str, data: &[u8]) -> Result<usize> {
    let pieces: Vec<&[u8]> = if data.is_empty() {
        vec![data]
    } else {
        data.chunks(PIECE).collect()
    };
    for (i, p) in pieces.iter().enumerate() {
        entry(s, &account(home, rel, i))?
            .set_secret(p)
            .map_err(|e| kr(e, "didn't keep a secret"))?;
    }
    Ok(pieces.len())
}

fn take(s: &Arc<CredentialStore>, home: &Path, rel: &str, pieces: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for i in 0..pieces {
        let got = entry(s, &account(home, rel, i))?.get_secret();
        match got {
            Ok(b) => out.extend(b),
            Err(keyring_core::Error::NoEntry) => {
                return Err(Error::new(
                    ErrorKind::NotFound,
                    format!(
                        "{} has no {rel} for {} any more",
                        store_name(),
                        home.display()
                    ),
                ));
            }
            Err(e) => return Err(kr(e, "didn't give a secret back")),
        }
    }
    Ok(out)
}

fn drop_items(s: &Arc<CredentialStore>, home: &Path, rel: &str, from: usize, to: usize) {
    for i in from..to {
        if let Ok(e) = entry(s, &account(home, rel, i)) {
            let _ = e.delete_credential();
        }
    }
}

/// Whether this home keeps its secrets in the OS store.
pub fn active(home: &Path) -> bool {
    matches!(read_marker(home), Ok(Some(_)))
}

/// A secrets file's bytes: from disk when it's there, else from the store when the home keeps it there.
/// `Ok(None)` when it's in neither.
pub fn read(home: &Path, rel: &str) -> Result<Option<Vec<u8>>> {
    match std::fs::read(home.join(rel)) {
        Ok(b) => return Ok(Some(b)),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let Some(m) = read_marker(home)? else {
        return Ok(None);
    };
    let Some(&(pieces, generation)) = m.files.get(rel) else {
        return Ok(None);
    };
    let key = account(home, rel, 0);
    if let Some((g, b)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).get(&key)
        && *g == generation
    {
        return Ok(Some(b.bytes().to_vec()));
    }
    let b = take(&store()?, home, rel, pieces)?;
    CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, (generation, fusion_secret::Secret::new(&b)));
    Ok(Some(b))
}

/// [`read`] as `std::fs::read_to_string` answers: NotFound when the file is in neither place.
pub fn read_to_string(home: &Path, rel: &str) -> Result<String> {
    match read(home, rel)? {
        Some(b) => String::from_utf8(b)
            .map_err(|_| Error::new(ErrorKind::InvalidData, format!("{rel} isn't text"))),
        None => Err(Error::new(
            ErrorKind::NotFound,
            format!("{}: no such file", home.join(rel).display()),
        )),
    }
}

/// Whether the secrets file is on disk or in the store.
pub fn exists(home: &Path, rel: &str) -> bool {
    home.join(rel).is_file()
        || read_marker(home)
            .ok()
            .flatten()
            .is_some_and(|m| m.files.contains_key(rel))
}

/// Keep a secrets file: in the store (taking it off the disk) when the home keeps its secrets there, and
/// `Ok(true)`; `Ok(false)` when it doesn't, for the caller to write the file as it always has.
pub fn write(home: &Path, rel: &str, data: &[u8]) -> Result<bool> {
    if !active(home) {
        return Ok(false);
    }
    locked(home, || {
        let Some(mut m) = read_marker(home)? else {
            return Ok(false);
        };
        keep(&store()?, home, &mut m, rel, data)?;
        write_marker(home, &m)?;
        match std::fs::remove_file(home.join(rel)) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
            _ => Ok(true),
        }
    })
}

/// Write a secrets file wherever the home keeps them: the store, or the disk (owner-only, whole).
pub fn write_or_disk(home: &Path, rel: &str, data: &[u8]) -> Result<()> {
    if write(home, rel, data)? {
        return Ok(());
    }
    write_disk(&home.join(rel), data, true)
}

/// Keep a secrets file made only once (a key): the one already kept when there is one (on disk or in the
/// store), else `data`, put in the store. `Ok(None)` when the home doesn't keep its secrets in the store (the
/// caller makes the file as it always has). One process wins when two make it at once.
pub fn create(home: &Path, rel: &str, data: &[u8]) -> Result<Option<Vec<u8>>> {
    if !active(home) {
        return Ok(None);
    }
    locked(home, || {
        if let Some(have) = read(home, rel)? {
            return Ok(Some(have));
        }
        let Some(mut m) = read_marker(home)? else {
            return Ok(None);
        };
        keep(&store()?, home, &mut m, rel, data)?;
        write_marker(home, &m)?;
        Ok(Some(data.to_vec()))
    })
}

/// Forget a secrets file in both places.
pub fn remove(home: &Path, rel: &str) -> Result<()> {
    match std::fs::remove_file(home.join(rel)) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    if !active(home) {
        return Ok(());
    }
    locked(home, || {
        let Some(mut m) = read_marker(home)? else {
            return Ok(());
        };
        if let Some((pieces, _)) = m.files.remove(rel) {
            drop_items(&store()?, home, rel, 0, pieces);
            write_marker(home, &m)?;
        }
        Ok(())
    })
}

/// Put the bytes in the store, check they come back the same, and note them in the marker.
fn keep(
    s: &Arc<CredentialStore>,
    home: &Path,
    m: &mut Marker,
    rel: &str,
    data: &[u8],
) -> Result<()> {
    let (old_pieces, generation) = m.files.get(rel).copied().unwrap_or((0, 0));
    let pieces = put(s, home, rel, data)?;
    if take(s, home, rel, pieces)? != data {
        return Err(other(format!(
            "{} gave back something else for {rel}: it stays on disk",
            store_name()
        )));
    }
    drop_items(s, home, rel, pieces, old_pieces);
    m.files.insert(rel.to_string(), (pieces, generation + 1));
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).insert(
        account(home, rel, 0),
        (generation + 1, fusion_secret::Secret::new(data)),
    );
    Ok(())
}

/// Whether the store answers: an item written, read back and deleted.
pub fn probe() -> Result<()> {
    let s = store()?;
    let e = entry(&s, &format!("probe {}", std::process::id()))?;
    let want = b"fusion".to_vec();
    e.set_secret(&want)
        .map_err(|e| kr(e, "didn't keep a test item"))?;
    let got = e
        .get_secret()
        .map_err(|e| kr(e, "didn't give a test item back"));
    let _ = e.delete_credential();
    if got? == want {
        Ok(())
    } else {
        Err(other(format!("{} gave back something else", store_name())))
    }
}

/// Move the home's secrets into the store: the marker made (after [`probe`]), then [`seal`].
pub fn enable(home: &Path) -> Result<Vec<String>> {
    probe()?;
    locked(home, || {
        if read_marker(home)?.is_none() {
            write_marker(home, &Marker::default())?;
        }
        Ok(())
    })?;
    seal(home)
}

/// Move the secrets files that are on disk into the store (when the home keeps them there): each is
/// written, read back, noted, then deleted. The files moved.
pub fn seal(home: &Path) -> Result<Vec<String>> {
    if !active(home) {
        return Ok(Vec::new());
    }
    locked(home, || {
        let Some(mut m) = read_marker(home)? else {
            return Ok(Vec::new());
        };
        let s = store()?;
        let mut moved = Vec::new();
        for rel in FILES {
            let p = home.join(rel);
            let data = match std::fs::read(&p) {
                Ok(d) => d,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            keep(&s, home, &mut m, rel, &data)?;
            write_marker(home, &m)?;
            std::fs::remove_file(&p)?;
            moved.push(rel.to_string());
        }
        Ok(moved)
    })
}

/// Back to files: each secrets file in the store written to disk (owner-only), its items deleted, and the
/// marker removed. The files written. A file already on disk stays as it is (it's the newer one).
pub fn disable(home: &Path) -> Result<Vec<String>> {
    if !active(home) {
        return Ok(Vec::new());
    }
    locked(home, || {
        let Some(mut m) = read_marker(home)? else {
            return Ok(Vec::new());
        };
        let s = store()?;
        let mut back = Vec::new();
        for (rel, (pieces, _)) in m.files.clone() {
            let p = home.join(&rel);
            if !p.is_file() {
                let data = take(&s, home, &rel, pieces)?;
                write_disk(&p, &data, true)?;
                back.push(rel.clone());
            }
            drop_items(&s, home, &rel, 0, pieces);
            m.files.remove(&rel);
            write_marker(home, &m)?;
            CACHE
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&account(home, &rel, 0));
        }
        std::fs::remove_file(marker_path(home))?;
        Ok(back)
    })
}

/// Where the home's secrets are, for the API and the CLI.
pub fn status(home: &Path) -> Value {
    let marker = read_marker(home);
    let in_store: Vec<String> = match &marker {
        Ok(Some(m)) => m.files.keys().cloned().collect(),
        _ => Vec::new(),
    };
    let on_disk: Vec<&str> = FILES
        .iter()
        .copied()
        .filter(|f| home.join(f).is_file())
        .collect();
    json!({
        "store": if matches!(marker, Ok(Some(_))) { "os" } else { "file" },
        "os_store": store_name(),
        "in_store": in_store,
        "on_disk": on_disk,
        "error": marker.err().map(|e| e.to_string()),
    })
}

/// [`startup`] with the process's environment: `FUSION_SECRET_STORE` (`os` or `file`; PYTTS_ too) says
/// which; unset, the usual home (no FUSION_HOME or PYTTS_HOME) moves to the OS store and a home given by
/// a variable (a test's, a fixture's) stays where it is.
pub fn startup_env(env: &crate::Env, home: &Path) -> Option<String> {
    let wanted = crate::brand::var_names("SECRET_STORE")
        .iter()
        .find_map(|n| env.non_empty(n).map(str::to_string));
    let given_home = crate::brand::var_names("HOME")
        .iter()
        .any(|n| env.non_empty(n).is_some());
    startup(home, wanted.as_deref(), !given_home)
}

/// What `serve` does as it starts: with `wanted` `file`, secrets go back to files; with `os` (or nothing
/// and `auto`) the home moves to the OS store when it answers; a home already there takes in the files
/// written since. A line for the log, or None when nothing changed. Never stops the start.
pub fn startup(home: &Path, wanted: Option<&str>, auto: bool) -> Option<String> {
    let files = |v: &[String]| v.join(", ");
    let wanted = wanted.map(str::trim).map(str::to_ascii_lowercase);
    match wanted.as_deref() {
        Some("file" | "files" | "off") => match disable(home) {
            Ok(v) if v.is_empty() => None,
            Ok(v) => Some(format!("secrets: moved back to files ({})", files(&v))),
            Err(e) => Some(format!("secrets: couldn't move them back to files: {e}")),
        },
        _ if active(home) => match seal(home) {
            Ok(v) if v.is_empty() => None,
            Ok(v) => Some(format!(
                "secrets: moved into {} ({})",
                store_name(),
                files(&v)
            )),
            Err(e) => Some(format!("secrets: {e}; they stay where they are")),
        },
        None if !auto => None,
        _ => match enable(home) {
            Ok(v) => Some(format!(
                "secrets: now kept in {}{}",
                store_name(),
                if v.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", files(&v))
                }
            )),
            Err(e) => Some(format!("secrets: kept in files (owner-only): {e}")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static MOCK: std::sync::Once = std::sync::Once::new();

    fn home() -> PathBuf {
        MOCK.call_once(|| set_store(keyring_core::mock::Store::new().expect("mock store")));
        let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let h = base.join(format!(
            "vault-test-{}-{}",
            std::process::id(),
            fastrand_u32()
        ));
        std::fs::create_dir_all(&h).expect("home");
        h
    }

    fn fastrand_u32() -> u32 {
        use std::hash::{BuildHasher, RandomState};
        u32::try_from(RandomState::new().hash_one(0u8) & 0xffff_ffff).unwrap_or(0)
    }

    #[test]
    fn a_home_without_the_marker_stays_on_files() -> Result<()> {
        let h = home();
        assert!(!write(&h, "secrets.yml", b"ai_api_key: x\n")?);
        write_or_disk(&h, "secrets.yml", b"ai_api_key: x\n")?;
        assert_eq!(std::fs::read(h.join("secrets.yml"))?, b"ai_api_key: x\n");
        assert_eq!(
            read(&h, "secrets.yml")?.as_deref(),
            Some(&b"ai_api_key: x\n"[..])
        );
        assert_eq!(seal(&h)?, Vec::<String>::new());
        assert!(h.join("secrets.yml").is_file());
        Ok(())
    }

    #[test]
    fn enable_moves_files_in_and_disable_puts_them_back() -> Result<()> {
        let h = home();
        std::fs::write(h.join("secrets.yml"), "ai_api_key: sk-1\n")?;
        std::fs::create_dir_all(h.join("tune"))?;
        let long: Vec<u8> = (0..5000u32)
            .map(|i| b'a' + u8::try_from(i % 26).unwrap_or(0))
            .collect();
        std::fs::write(h.join("tune/hub.json"), &long)?;
        std::fs::write(h.join("config.yml"), "port: 1\n")?;
        let moved = enable(&h)?;
        assert_eq!(moved, ["secrets.yml", "tune/hub.json"]);
        assert!(!h.join("secrets.yml").exists());
        assert!(!h.join("tune/hub.json").exists());
        assert!(h.join("config.yml").is_file(), "only secrets files move");
        let marker = std::fs::read_to_string(h.join(MARKER))?;
        assert!(!marker.contains("sk-1"));
        assert_eq!(read_to_string(&h, "secrets.yml")?, "ai_api_key: sk-1\n");
        assert_eq!(
            read(&h, "tune/hub.json")?,
            Some(long.clone()),
            "pieces join up"
        );
        assert!(exists(&h, "tune/hub.json"));
        // writes go to the store
        assert!(write(&h, "secrets.yml", b"ai_api_key: sk-2\n")?);
        assert!(!h.join("secrets.yml").exists());
        assert_eq!(read_to_string(&h, "secrets.yml")?, "ai_api_key: sk-2\n");
        // a file on disk wins, and the next seal takes it in
        std::fs::write(h.join("secrets.yml"), "ai_api_key: sk-3\n")?;
        assert_eq!(read_to_string(&h, "secrets.yml")?, "ai_api_key: sk-3\n");
        assert_eq!(seal(&h)?, ["secrets.yml"]);
        assert_eq!(read_to_string(&h, "secrets.yml")?, "ai_api_key: sk-3\n");
        // a short file after a long one leaves no stale pieces behind
        assert!(write(&h, "tune/hub.json", b"{}")?);
        assert_eq!(read(&h, "tune/hub.json")?.as_deref(), Some(&b"{}"[..]));
        let back = disable(&h)?;
        assert_eq!(back, ["secrets.yml", "tune/hub.json"]);
        assert!(!h.join(MARKER).exists());
        assert_eq!(
            std::fs::read_to_string(h.join("secrets.yml"))?,
            "ai_api_key: sk-3\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(h.join("secrets.yml"))?
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(!active(&h));
        Ok(())
    }

    #[test]
    fn remove_forgets_both_places() -> Result<()> {
        let h = home();
        std::fs::write(h.join("datasets.key"), "00\n")?;
        enable(&h)?;
        assert!(exists(&h, "datasets.key"));
        assert_eq!(
            create(&h, "datasets.key", b"11\n")?.as_deref(),
            Some(&b"00\n"[..]),
            "the first one stays"
        );
        assert_eq!(create(&h, "node.key", b"22")?.as_deref(), Some(&b"22"[..]));
        assert_eq!(read(&h, "node.key")?.as_deref(), Some(&b"22"[..]));
        remove(&h, "datasets.key")?;
        assert!(!exists(&h, "datasets.key"));
        assert_eq!(read(&h, "datasets.key")?, None);
        Ok(())
    }

    #[test]
    fn startup_follows_the_setting() {
        let h = home();
        let _ = std::fs::write(h.join("secrets.yml"), "a: b\n");
        assert_eq!(
            startup(&h, None, false),
            None,
            "a home given by a variable stays on files"
        );
        assert!(!active(&h));
        let line = startup(&h, None, true).unwrap_or_default();
        assert!(line.contains("now kept in"), "{line}");
        assert!(active(&h));
        assert_eq!(startup(&h, None, false), None, "nothing new to move");
        let line = startup(&h, Some("File"), true).unwrap_or_default();
        assert!(line.contains("back to files"), "{line}");
        assert!(!active(&h));
        assert!(h.join("secrets.yml").is_file());
        let st = status(&h);
        assert_eq!(st["store"], "file");
        assert_eq!(st["on_disk"][0], "secrets.yml");
        let line = startup(&h, Some("os"), false).unwrap_or_default();
        assert!(line.contains("now kept in"), "asked for: {line}");
    }
}
