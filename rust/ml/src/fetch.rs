//! provision.py's `fetch` and voice.py's `hf_file`: a model file downloaded once, atomically, with the
//! machine's own certificate store (so it works behind company proxies that inspect TLS, as Python's
//! urllib does with the system's certificates).

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use crate::{MlError, Result};

fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(120)))
        .build()
        .into()
}

/// `fetch(url, dest, log)`: the file at `url` written to `dest` through `<dest>.partial`, with a line
/// to `log` every 5 s for files over 20 MB.
pub fn fetch(url: &str, dest: &Path, log: &dyn Fn(&str)) -> Result<PathBuf> {
    fetch_checked(url, dest, None, log)
}

/// `fetch`, and when `pin` gives a size and SHA-256 the download must match both before it's put in
/// place (a mismatch is refused and nothing is kept).
pub fn fetch_checked(
    url: &str,
    dest: &Path,
    pin: Option<(u64, &str)>,
    log: &dyn Fn(&str),
) -> Result<PathBuf> {
    fetch_from(url, None, dest, pin, log)
}

/// Only a part of the file at `url`, from byte `start` on, as long as `pin` says and with its SHA-256.
pub fn fetch_part(
    url: &str,
    start: u64,
    dest: &Path,
    pin: (u64, &str),
    log: &dyn Fn(&str),
) -> Result<PathBuf> {
    fetch_from(url, Some(start), dest, Some(pin), log)
}

/// Whether a download may go to this place, or why not.
pub type MayFetch = fn(&Path) -> std::result::Result<(), String>;

/// Asked before a download with its size (0: not known): an error keeps it from starting. The app sets it to the limit on
/// what Fusion takes (ADR-188).
pub static ROOM: std::sync::OnceLock<fn(u64) -> std::result::Result<(), String>> =
    std::sync::OnceLock::new();

/// Asked before a download, with where it goes: an error keeps it from starting. The app sets it to what's turned off
/// under Storage (ADR-213).
pub static ALLOWED: std::sync::OnceLock<MayFetch> = std::sync::OnceLock::new();

/// How long after its start a download is waited for: a small one is here by then, and a step that comes later
/// doesn't wait at all.
const MOMENT: Duration = Duration::from_secs(3);
/// How long a download that was given up is told as failed to those who ask, before it's tried anew.
const GIVEN_UP: Duration = Duration::from_secs(120);

thread_local! {
    /// Set while a step runs that gives its place up for a download; what it waits for, once it does.
    static STEP: RefCell<Option<Option<String>>> = const { RefCell::new(None) };
}

/// Run a step's work so that a model on its way doesn't hold the step's place: the download goes on by itself, `work`
/// is left (its call for the model fails) and what it waits for comes back beside its answer. Run it again later: once
/// the model is here, or its download was given up, `work` does what it would have done.
pub fn not_waiting<T>(work: impl FnOnce() -> T) -> (T, Option<String>) {
    struct Before(Option<Option<String>>);
    impl Drop for Before {
        fn drop(&mut self) {
            STEP.set(self.0.take());
        }
    }
    let _before = Before(STEP.replace(Some(None)));
    let out = work();
    (out, STEP.take().flatten())
}

/// Whether this runs inside [`not_waiting`] already.
pub fn is_not_waiting() -> bool {
    STEP.with_borrow(Option::is_some)
}

/// A download that goes on by itself. None: still on its way; else how it ended, and when.
struct Own {
    began: Instant,
    ended: Mutex<Option<(Result<PathBuf>, Instant)>>,
    told: Condvar,
}

type Downloads = Mutex<HashMap<PathBuf, Arc<Own>>>;

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The download of `dest`, started unless it's on its way already or was given up a moment ago. Waited for a moment.
fn by_itself(
    dest: &Path,
    get: impl FnOnce() -> Result<PathBuf> + Send + 'static,
) -> Result<PathBuf> {
    static ALL: OnceLock<Downloads> = OnceLock::new();
    let mut all = held(ALL.get_or_init(Mutex::default));
    all.retain(|_, d| match &*held(&d.ended) {
        Some((r, at)) => r.is_err() && at.elapsed() < GIVEN_UP,
        None => true,
    });
    let own = match all.get(dest) {
        Some(d) => d.clone(),
        None => {
            let own = Arc::new(Own {
                began: Instant::now(),
                ended: Mutex::new(None),
                told: Condvar::new(),
            });
            let to = own.clone();
            std::thread::Builder::new()
                .name("model-download".into())
                .spawn(move || {
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(get))
                        .unwrap_or_else(|_| Err(MlError("the download stopped".into())));
                    *held(&to.ended) = Some((r, Instant::now()));
                    to.told.notify_all();
                })
                .map_err(|e| MlError(format!("can't start a download: {e}")))?;
            all.insert(dest.to_path_buf(), own.clone());
            own
        }
    };
    drop(all);
    let (ended, _) = own
        .told
        .wait_timeout_while(
            held(&own.ended),
            MOMENT.saturating_sub(own.began.elapsed()),
            |e| e.is_none(),
        )
        .unwrap_or_else(PoisonError::into_inner);
    match &*ended {
        Some((r, _)) => r.clone(),
        None => {
            let name = dest.file_name().unwrap_or_default().to_string_lossy();
            let why = format!("waiting for a model to be downloaded ({name})");
            STEP.set(Some(Some(why.clone())));
            Err(MlError(why))
        }
    }
}

/// Tries in a row that brought nothing before a download is given up.
const TRIES: u32 = 8;

/// Why a try ended: whether another may work, and how long the server says to wait.
struct Ended {
    why: MlError,
    again: Option<Option<Duration>>,
}

/// A server that's busy, counts our requests or is being repaired, against one that says no.
fn passes(status: u16) -> bool {
    matches!(status, 408 | 429 | 500 | 502 | 503 | 504)
}

/// How long to wait before try `n` (1, 2, ...): what the server asks for, at most two minutes, else 5 s and twice as
/// long each time, up to a minute.
fn wait(n: u32, asked: Option<Duration>) -> Duration {
    asked.map_or_else(
        || Duration::from_secs((5u64 << n.saturating_sub(1).min(4)).min(60)),
        |d| d.clamp(Duration::from_secs(1), Duration::from_secs(120)),
    )
}

/// A file being downloaded: what's here of it so far, hashed.
struct Taking {
    file: std::fs::File,
    done: u64,
    hash: sha2::Sha256,
}

impl Taking {
    /// From what an earlier try or an earlier run left in the `.partial` file. Without a pin nothing says it's still
    /// the same file, so it starts again.
    fn open(mut file: std::fs::File, pin: Option<(u64, &str)>) -> std::io::Result<Taking> {
        use sha2::Digest as _;
        let mut t = Taking {
            done: 0,
            hash: sha2::Sha256::new(),
            file: file.try_clone()?,
        };
        let left = file.metadata()?.len();
        if pin.is_none_or(|(size, _)| left > size) {
            t.empty()?;
            return Ok(t);
        }
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                return Ok(t);
            }
            t.hash.update(&buf[..n]);
            t.done += n as u64;
        }
    }

    fn empty(&mut self) -> std::io::Result<()> {
        use sha2::Digest as _;
        self.file.set_len(0)?;
        self.file.rewind()?;
        self.done = 0;
        self.hash = sha2::Sha256::new();
        Ok(())
    }
}

/// Whether this open file is still the one at `path`: another download may have moved or removed it.
#[cfg(unix)]
fn still_at(file: &std::fs::File, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    match (file.metadata(), path.metadata()) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}

/// (Where files have no such number, one that's gone is all that can be seen.)
#[cfg(not(unix))]
fn still_at(_: &std::fs::File, path: &Path) -> bool {
    path.exists()
}

/// The download itself. A connection that drops or a server that's busy is tried again, going on from where it
/// stopped (a pinned file even after Fusion was closed), so a slow connection gets there. Two that want the same file
/// at once, in one Fusion or two, wait for one download.
fn fetch_from(
    url: &str,
    start: Option<u64>,
    dest: &Path,
    pin: Option<(u64, &str)>,
    log: &dyn Fn(&str),
) -> Result<PathBuf> {
    if STEP.with_borrow(Option::is_some) {
        let (url, to) = (url.to_string(), dest.to_path_buf());
        let pin = pin.map(|(size, sha)| (size, sha.to_string()));
        return by_itself(dest, move || {
            let pin = pin.as_ref().map(|(size, sha)| (*size, sha.as_str()));
            download(&url, start, &to, pin, &|line| eprintln!("fusion: {line}"))
        });
    }
    download(url, start, dest, pin, log)
}

fn download(
    url: &str,
    start: Option<u64>,
    dest: &Path,
    pin: Option<(u64, &str)>,
    log: &dyn Fn(&str),
) -> Result<PathBuf> {
    let failed = |e: &dyn std::fmt::Display| MlError(format!("download failed: {url}: {e}"));
    if let Some(ask) = ALLOWED.get() {
        ask(dest).map_err(MlError)?;
    }
    if let Some(ask) = ROOM.get() {
        ask(pin.map_or(0, |p| p.0)).map_err(MlError)?;
    }
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| failed(&e))?;
    }
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dest.with_file_name(format!("{name}.partial"));
    let stamp = || dest.metadata().and_then(|m| m.modified()).ok();
    let before = stamp();
    let file = loop {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&tmp)
            .map_err(|e| failed(&e))?;
        // (a disk that can't lock, some network ones, downloads as before)
        let _ = file.lock();
        let ours = still_at(&file, &tmp);
        if stamp().is_some_and(|now| Some(now) != before) {
            // another one brought it while this one waited; the empty file this one opened goes, unless it's another's
            if cfg!(unix) && ours && file.metadata().is_ok_and(|m| m.len() == 0) {
                let _ = std::fs::remove_file(&tmp);
            }
            let _ = file.unlock();
            return Ok(dest.to_path_buf());
        }
        // moved or removed while this one waited: what's written to it would be found by nobody
        if ours {
            break file;
        }
    };
    let mut taking = Taking::open(file, pin).map_err(|e| failed(&e))?;
    let mut tries = 0;
    loop {
        let had = taking.done;
        let Err(e) = attempt(url, start, pin, &name, &mut taking, log) else {
            break;
        };
        if taking.done > had {
            tries = 0;
        }
        tries += 1;
        let Some(asked) = e.again.filter(|_| tries < TRIES) else {
            // what a pinned file has so far is kept for the next time
            if pin.is_none() || e.again.is_none() {
                let _ = taking.file.unlock();
                let _ = std::fs::remove_file(&tmp);
            }
            return Err(failed(&e.why.0));
        };
        let wait = wait(tries, asked);
        log(&format!(
            "  {name}: {}; trying again in {} s",
            e.why.0,
            wait.as_secs()
        ));
        std::thread::sleep(wait);
        if pin.is_none() {
            taking.empty().map_err(|e| failed(&e))?;
        }
    }
    // put in place before the lock goes, so one that waits finds it there and not a `.partial` about to move
    let moved = std::fs::rename(&tmp, dest);
    let _ = taking.file.unlock();
    // (once more unlocked, for a system that won't move a locked file)
    moved
        .or_else(|_| std::fs::rename(&tmp, dest))
        .map_err(|e| failed(&e))?;
    Ok(dest.to_path_buf())
}

/// One try: from what's here to the end, checked against the pin.
fn attempt(
    url: &str,
    start: Option<u64>,
    pin: Option<(u64, &str)>,
    name: &str,
    t: &mut Taking,
    log: &dyn Fn(&str),
) -> std::result::Result<(), Ended> {
    use sha2::Digest as _;
    let stop = |e: &dyn std::fmt::Display| Ended {
        why: MlError(e.to_string()),
        again: None,
    };
    let again = |e: &dyn std::fmt::Display| Ended {
        why: MlError(e.to_string()),
        again: Some(None),
    };
    if pin.is_none_or(|(size, _)| t.done < size) {
        let mut ask = agent().get(url).header("User-Agent", "pytts");
        let from = start.unwrap_or(0) + t.done;
        let part = pin.filter(|_| start.is_some() || t.done > 0);
        if let Some((long, _)) = part {
            let end = (start.unwrap_or(0) + long).saturating_sub(1);
            ask = ask.header("Range", format!("bytes={from}-{end}"));
        }
        let mut resp = ask
            .config()
            .http_status_as_error(false)
            .build()
            .call()
            .map_err(|e| match e {
                // no such server, or no internet at all: waiting a little doesn't bring it
                ureq::Error::HostNotFound | ureq::Error::BadUri(_) | ureq::Error::Tls(_) => {
                    stop(&e)
                }
                e => again(&e),
            })?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            let asked = resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse().ok())
                .map(Duration::from_secs);
            return Err(Ended {
                why: MlError(format!("http status: {status}")),
                again: passes(status).then_some(asked),
            });
        }
        if part.is_some() && status != 206 {
            if start.is_some() {
                return Err(stop(&"the server doesn't send parts of files"));
            }
            // the whole file again
            t.empty().map_err(|e| stop(&e))?;
        }
        let here: u64 = resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let total = if here == 0 { 0 } else { here + t.done };
        let mut body = resp.body_mut().as_reader();
        let mut last = Instant::now();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = body.read(&mut buf).map_err(|e| again(&e))?;
            if n == 0 {
                break;
            }
            t.hash.update(&buf[..n]);
            t.file.write_all(&buf[..n]).map_err(|e| stop(&e))?;
            t.done += n as u64;
            if total > 20 << 20 && last.elapsed() > Duration::from_secs(5) {
                last = Instant::now();
                log(&format!("  {name}: {} / {} MB", t.done >> 20, total >> 20));
            }
        }
        if total > t.done || pin.is_some_and(|(size, _)| t.done < size && here > 0 && total == size)
        {
            return Err(again(&"the connection closed before the end"));
        }
        t.file.sync_all().map_err(|e| stop(&e))?;
    }
    if let Some((size, sha256)) = pin {
        let sum: String = t
            .hash
            .clone()
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if t.done != size || sum != sha256 {
            return Err(stop(&format!(
                "got {} bytes with SHA-256 {sum}, expected {size} bytes with {sha256}; not used",
                t.done
            )));
        }
    }
    Ok(())
}

/// A file of a Hugging Face model repo (`resolve/main`), kept in `dest` once it's there and at least
/// `min_bytes` long.
pub fn hf_file(
    repo: &str,
    name: &str,
    dest: &Path,
    min_bytes: u64,
    log: &dyn Fn(&str),
) -> Result<PathBuf> {
    hf_file_at(repo, "main", name, dest, min_bytes, log)
}

/// The commit a Hugging Face model repo's main branch is at (the snapshot folder of its cache).
pub fn hf_commit(repo: &str) -> Result<String> {
    let url = format!("https://huggingface.co/api/models/{repo}/revision/main");
    let failed = |e: &dyn std::fmt::Display| MlError(format!("{url}: {e}"));
    let mut resp = agent()
        .get(&url)
        .header("User-Agent", "pytts")
        .call()
        .map_err(|e| failed(&e))?;
    let text = resp.body_mut().read_to_string().map_err(|e| failed(&e))?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| failed(&e))?;
    v.get("sha")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| failed(&"no commit in the answer"))
}

/// A file of a Hugging Face model repo at `revision` (a branch or a commit), kept in `dest` once it's
/// there and at least `min_bytes` long.
pub fn hf_file_at(
    repo: &str,
    revision: &str,
    name: &str,
    dest: &Path,
    min_bytes: u64,
    log: &dyn Fn(&str),
) -> Result<PathBuf> {
    if dest
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() >= min_bytes)
    {
        return Ok(dest.to_path_buf());
    }
    let quoted: String = name
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect();
    fetch(
        &format!("https://huggingface.co/{repo}/resolve/{revision}/{quoted}"),
        dest,
        log,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server on this computer that gives each connection the next answer; what it was asked is kept.
    fn server(answers: Vec<Vec<u8>>) -> Option<(String, std::thread::JoinHandle<Vec<String>>)> {
        let l = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
        let at = format!("http://{}/m.bin", l.local_addr().ok()?);
        let run = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for a in answers {
                let Ok((mut c, _)) = l.accept() else { break };
                let (mut got, mut buf) = (Vec::new(), [0u8; 1024]);
                while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                    match c.read(&mut buf) {
                        Ok(n) if n > 0 => got.extend_from_slice(&buf[..n]),
                        _ => break,
                    }
                }
                asked.push(String::from_utf8_lossy(&got).to_lowercase());
                let _ = c.write_all(&a);
            }
            asked
        });
        Some((at, run))
    }

    fn sha(x: &[u8]) -> String {
        use sha2::Digest as _;
        sha2::Sha256::digest(x)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    #[test]
    fn a_step_leaves_while_its_model_comes() {
        let dir = std::env::temp_dir().join(format!("fusion_fetch_step_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let busy = |s: u8| {
            format!("HTTP/1.1 503 Busy\r\nRetry-After: {s}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes()
        };
        let mut all = b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\n".to_vec();
        all.extend_from_slice(b"okay");
        let gone = b"HTTP/1.1 404 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec();
        let (Some((url, run)), Some((no, _))) = (server(vec![busy(5), all]), server(vec![gone]))
        else {
            return;
        };
        let dest = dir.join("m.bin");
        let sum = sha(b"okay");
        let get = || fetch_checked(&url, &dest, Some((4, &sum)), &|_| {});
        // two steps want it: neither waits for the whole of it, and it's asked for once
        let began = Instant::now();
        let (first, second) = std::thread::scope(|s| {
            let a = s.spawn(|| not_waiting(get));
            let b = s.spawn(|| not_waiting(get));
            (a.join().unwrap(), b.join().unwrap())
        });
        assert!(began.elapsed() < Duration::from_millis(4500));
        for (r, waits) in [first, second] {
            assert!(r.is_err());
            assert!(waits.unwrap().contains("m.bin"));
        }
        std::thread::sleep(Duration::from_secs(3));
        assert_eq!(std::fs::read(&dest).ok().as_deref(), Some(&b"okay"[..]));
        assert_eq!(run.join().unwrap().len(), 2);
        // one that can't be had: its own words, as without a step
        let (r, waits) = not_waiting(|| fetch_checked(&no, &dir.join("n.bin"), None, &|_| {}));
        assert!(r.unwrap_err().0.contains("404"));
        assert_eq!(waits, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_download_that_drops_goes_on_where_it_stopped() {
        let dir = std::env::temp_dir().join(format!("fusion_fetch_drop_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let whole: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
        let mut first =
            b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\nConnection: close\r\n\r\n".to_vec();
        first.extend_from_slice(&whole[..400]);
        let busy = b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec();
        let mut rest =
            b"HTTP/1.1 206 Partial Content\r\nContent-Length: 600\r\nConnection: close\r\n\r\n"
                .to_vec();
        rest.extend_from_slice(&whole[400..]);
        let Some((url, run)) = server(vec![first, busy, rest]) else {
            return;
        };
        let dest = dir.join("m.bin");
        let sum = sha(&whole);
        let said = std::cell::RefCell::new(Vec::new());
        let got = fetch_checked(&url, &dest, Some((1000, &sum)), &|m| {
            said.borrow_mut().push(m.to_string());
        });
        assert_eq!(got.ok(), Some(dest.clone()), "{:?}", said.borrow());
        assert_eq!(std::fs::read(&dest).ok(), Some(whole));
        assert!(!dir.join("m.bin.partial").exists());
        let asked = run.join().unwrap_or_default();
        assert_eq!(asked.len(), 3);
        assert!(asked[2].contains("range: bytes=400-999"), "{asked:?}");
        assert!(said.borrow().iter().any(|m| m.contains("429")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn several_that_want_the_same_file_at_once_all_get_it() {
        let dir = std::env::temp_dir().join(format!("fusion_fetch_same_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let whole = vec![7u8; 5000];
        let sum = sha(&whole);
        for round in 0..40 {
            let mut answer =
                b"HTTP/1.1 200 OK\r\nContent-Length: 5000\r\nConnection: close\r\n\r\n".to_vec();
            answer.extend_from_slice(&whole);
            let Some((url, _run)) = server(vec![answer; 6]) else {
                return;
            };
            let dest = dir.join(format!("m{round}.bin"));
            let all: Vec<_> = std::thread::scope(|s| {
                let each: Vec<_> = (0..6)
                    .map(|_| s.spawn(|| fetch_checked(&url, &dest, Some((5000, &sum)), &|_| {})))
                    .collect();
                each.into_iter().map(|t| t.join().ok()).collect()
            });
            for got in all {
                assert!(matches!(got, Some(Ok(_))), "round {round}: {got:?}");
            }
            assert_eq!(std::fs::read(&dest).ok().as_deref(), Some(&whole[..]));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wrong_file_and_one_that_isnt_there_are_refused_at_once() {
        let dir = std::env::temp_dir().join(format!("fusion_fetch_no_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dest = dir.join("m.bin");
        for (answer, why) in [
            (
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                "404",
            ),
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nbad",
                "SHA-256",
            ),
        ] {
            let Some((url, _run)) = server(vec![answer.into()]) else {
                return;
            };
            let got = fetch_checked(&url, &dest, Some((3, &sha(b"yes"))), &|_| {});
            assert!(got.as_ref().is_err_and(|e| e.0.contains(why)), "{got:?}");
            assert!(!dest.exists() && !dir.join("m.bin.partial").exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn waits_grow_and_the_servers_word_counts() {
        let secs = |n| wait(n, None).as_secs();
        assert_eq!([secs(1), secs(2), secs(3), secs(9)], [5, 10, 20, 60]);
        assert_eq!(wait(1, Some(Duration::from_secs(3000))).as_secs(), 120);
    }

    #[test]
    fn a_file_already_there_is_kept() {
        let dir = std::env::temp_dir().join(format!("pytts_fetch_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("m.onnx");
        let _ = std::fs::write(&f, vec![1u8; 2000]);
        let got = hf_file("x/y", "m.onnx", &f, 1000, &|_| {});
        assert_eq!(got.ok(), Some(f.clone()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
