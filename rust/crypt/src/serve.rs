//! Hands a locked file's contents to a program that reads only files and addresses (ffmpeg), without a readable copy on
//! the disk: a small web server on this computer alone. Each file's address holds 256 random bits, so nothing that
//! wasn't given it reads the file, and it stops working when [`Served`] is dropped.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use crate::door;

struct Server {
    port: u16,
    files: Mutex<HashMap<String, PathBuf>>,
}

static SERVER: OnceLock<Server> = OnceLock::new();
static STARTING: Mutex<()> = Mutex::new(());
/// A program that stops reading, or never asks, is let go after this long.
const PATIENCE: Duration = Duration::from_secs(600);

fn server() -> io::Result<&'static Server> {
    let _one = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(s) = SERVER.get() {
        return Ok(s);
    }
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = l.local_addr()?.port();
    std::thread::Builder::new()
        .name("locked-files".into())
        .spawn(move || {
            for c in l.incoming().flatten() {
                // (a thread that can't be had: the connection closes, and the program says it couldn't read)
                let _ = std::thread::Builder::new()
                    .name("locked-file".into())
                    .spawn(move || answer(c));
            }
        })?;
    Ok(SERVER.get_or_init(|| Server {
        port,
        files: Mutex::default(),
    }))
}

/// What to give a program to read: an address for a locked file, else the file's own path.
pub struct Served {
    source: String,
    key: Option<String>,
}

impl Served {
    pub fn new(p: &Path) -> io::Result<Served> {
        if !door::open(p)?.is_locked() {
            return Ok(Served {
                source: p.to_string_lossy().into_owned(),
                key: None,
            });
        }
        let mut raw = [0u8; 32];
        getrandom::fill(&mut raw).map_err(|e| io::Error::other(e.to_string()))?;
        let key: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let s = server()?;
        s.files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.clone(), p.to_path_buf());
        // (its ending, which some programs go by)
        let end = p
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .filter(|e| e.len() <= 8 && e.bytes().all(|b| b.is_ascii_alphanumeric()))
            .map(|e| format!(".{e}"))
            .unwrap_or_default();
        Ok(Served {
            source: format!("http://127.0.0.1:{}/{key}{end}", s.port),
            key: Some(key),
        })
    }

    /// Something that isn't locked: a path, or an address already.
    pub fn plain(source: &str) -> Served {
        Served {
            source: source.to_string(),
            key: None,
        }
    }

    /// A path, or an address.
    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn is_locked(&self) -> bool {
        self.key.is_some()
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        if let (Some(k), Some(s)) = (&self.key, SERVER.get()) {
            s.files
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(k);
        }
    }
}

/// `bytes=a-b`, `bytes=a-` or `bytes=-n` of `len` bytes: from, and how many. None: the whole file.
fn part(range: Option<&str>, len: u64) -> Option<Result<(u64, u64), ()>> {
    let (a, b) = range?.trim().strip_prefix("bytes=")?.split_once('-')?;
    let (from, to) = match (a.trim(), b.trim()) {
        ("", n) => (len.saturating_sub(n.parse().ok()?), len),
        (a, "") => (a.parse().ok()?, len),
        (a, b) => (
            a.parse().ok()?,
            b.parse::<u64>().ok()?.saturating_add(1).min(len),
        ),
    };
    Some(if from < to {
        Ok((from, to - from))
    } else {
        Err(())
    })
}

fn answer(mut c: TcpStream) {
    // (what goes wrong here is the other side hanging up, or a file gone: either way the connection ends)
    let _ = c
        .set_read_timeout(Some(PATIENCE))
        .and_then(|()| c.set_write_timeout(Some(PATIENCE)))
        .and_then(|()| reply(&mut c));
}

fn reply(c: &mut TcpStream) -> io::Result<()> {
    let mut lines = BufReader::new(c.try_clone()?.take(16 * 1024)).lines();
    let first = lines.next().transpose()?.unwrap_or_default();
    let (mut range, mut host) = (None, false);
    for l in lines {
        let l = l?;
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            if k.eq_ignore_ascii_case("range") {
                range = Some(v.trim().to_string());
            }
            // (a web page elsewhere can't ask under a name of its own)
            if k.eq_ignore_ascii_case("host") {
                host = v.trim().starts_with("127.0.0.1:");
            }
        }
    }
    let mut words = first.split(' ');
    let (verb, path) = (
        words.next().unwrap_or_default(),
        words.next().unwrap_or_default(),
    );
    let key = path.trim_start_matches('/').split('.').next().unwrap_or("");
    let file = SERVER.get().filter(|_| host).and_then(|s| {
        let all = s.files.lock().unwrap_or_else(PoisonError::into_inner);
        all.get(key).cloned()
    });
    let none = |c: &mut TcpStream, what: &str| {
        write!(
            c,
            "HTTP/1.1 {what}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
    };
    let Some(file) = file.filter(|_| matches!(verb, "GET" | "HEAD")) else {
        return none(c, "404 Not Found");
    };
    let mut f = door::open(&file)?;
    let len = f.len()?;
    let (status, from, n) = match part(range.as_deref(), len) {
        None => ("200 OK", 0, len),
        Some(Ok((from, n))) => ("206 Partial Content", from, n),
        Some(Err(())) => return none(c, "416 Range Not Satisfiable"),
    };
    write!(
        c,
        "HTTP/1.1 {status}\r\nContent-Type: application/octet-stream\r\nContent-Length: {n}\r\nAccept-Ranges: \
         bytes\r\n"
    )?;
    if status.starts_with("206") {
        write!(c, "Content-Range: bytes {from}-{}/{len}\r\n", from + n - 1)?;
    }
    write!(c, "Connection: close\r\n\r\n")?;
    if verb == "GET" {
        f.seek(SeekFrom::Start(from))?;
        io::copy(&mut f.take(n), c)?;
    }
    c.flush()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn parts_of_a_file() {
        assert_eq!(part(None, 100), None);
        assert_eq!(part(Some("bytes=0-"), 100), Some(Ok((0, 100))));
        assert_eq!(part(Some("bytes=10-19"), 100), Some(Ok((10, 10))));
        assert_eq!(part(Some("bytes=90-200"), 100), Some(Ok((90, 10))));
        assert_eq!(part(Some("bytes=-5"), 100), Some(Ok((95, 5))));
        assert_eq!(part(Some("bytes=100-"), 100), Some(Err(())));
        assert_eq!(part(Some("lines=1-2"), 100), None);
    }

    /// Asks as ffmpeg does.
    pub fn get(url: &str, more: &str) -> io::Result<(String, Vec<u8>)> {
        let rest = url.trim_start_matches("http://");
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        let mut c = TcpStream::connect(host)?;
        write!(c, "GET /{path} HTTP/1.1\r\nHost: {host}\r\n{more}\r\n")?;
        let mut all = Vec::new();
        c.read_to_end(&mut all)?;
        let at = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(0);
        Ok((
            String::from_utf8_lossy(&all[..at]).into_owned(),
            all[at + 4..].to_vec(),
        ))
    }
}
