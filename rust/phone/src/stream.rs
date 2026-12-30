//! A long video in short pieces (HLS, ADR-212), for a player that fetches by itself.
//!
//! iOS plays these on its own, but takes the pieces from a web address only, and Fusion answers this device's locked
//! calls (ADR-170) only. So the app is that address: it listens on this device alone (127.0.0.1), under a name nobody
//! can guess, and asks Fusion for each part with a locked call. Nothing of a video is written on this device.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::client::Problem;

/// The longest question a player asks, in bytes.
const LONGEST: usize = 16 << 10;
/// How long a caller may take to ask or to take the answer.
const PATIENCE: Duration = Duration::from_secs(20);
/// How many are answered at once: a player asks for two or three.
const MOST: usize = 12;
/// How often it looks whether it's still listening: iOS closes that of an app that was put away.
const LOOK: Duration = Duration::from_secs(2);
/// How many of the last pieces tell what the connection carries.
const LAST: usize = 3;

/// Asks Fusion for a part by its name (`index.m3u8`, `480.m3u8`, `480-12.ts`).
pub type Ask = dyn Fn(&str) -> Result<Vec<u8>, Problem> + Send + Sync;

struct Shared {
    ask: Box<Ask>,
    key: String,
    closed: AtomicBool,
    busy: AtomicUsize,
    /// The last pieces: how many bytes, in how many seconds.
    took: Mutex<Vec<(usize, f64)>>,
}

/// One video, for as long as it plays: dropping it stops the listening.
pub struct Stream {
    at: SocketAddr,
    shared: Arc<Shared>,
}

impl Stream {
    pub fn open(
        ask: impl Fn(&str) -> Result<Vec<u8>, Problem> + Send + Sync + 'static,
    ) -> Result<Stream, String> {
        let mut key = [0u8; 16];
        getrandom::fill(&mut key).map_err(|e| e.to_string())?;
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| e.to_string())?;
        let at = l.local_addr().map_err(|e| e.to_string())?;
        let shared = Arc::new(Shared {
            ask: Box::new(ask),
            key: key.iter().map(|b| format!("{b:02x}")).collect(),
            closed: AtomicBool::new(false),
            busy: AtomicUsize::new(0),
            took: Mutex::default(),
        });
        let s = shared.clone();
        std::thread::spawn(move || listen(&l, &s));
        let s = shared.clone();
        std::thread::spawn(move || stay(at, &s));
        Ok(Stream { at, shared })
    }

    /// What the player opens.
    pub fn address(&self) -> String {
        format!("http://{}/{}/index.m3u8", self.at, self.shared.key)
    }

    /// How many bits a second the last pieces came at. None: none has come yet.
    ///
    /// A player can't tell by itself: from this device, everything comes in a blink.
    pub fn carries(&self) -> Option<f64> {
        let took = held(&self.shared.took);
        let (bytes, seconds) = took
            .iter()
            .fold((0, 0.0), |(b, s), (n, t)| (b + n, s + t.max(0.001)));
        (bytes > 0).then(|| bytes as f64 * 8.0 / seconds)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Relaxed);
        // (whoever waits for a caller gets one, and sees that it's over)
        let _ = TcpStream::connect_timeout(&self.at, Duration::from_millis(200));
    }
}

fn held<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn listen(l: &TcpListener, shared: &Arc<Shared>) {
    let mut failed = 0;
    while !shared.closed.load(Ordering::Relaxed) {
        let Ok((caller, _)) = l.accept() else {
            failed += 1;
            // (closed by the system: `stay` listens again)
            if failed > 5 {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        failed = 0;
        if shared.busy.fetch_add(1, Ordering::Relaxed) >= MOST {
            shared.busy.fetch_sub(1, Ordering::Relaxed);
            continue;
        }
        let s = shared.clone();
        std::thread::spawn(move || {
            // (a player that went away needs no answer)
            let _ = answer(caller, &s);
            s.busy.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

/// Listen again at the same address whenever nobody does.
fn stay(at: SocketAddr, shared: &Arc<Shared>) {
    loop {
        std::thread::sleep(LOOK);
        if shared.closed.load(Ordering::Relaxed) {
            return;
        }
        if TcpStream::connect_timeout(&at, Duration::from_secs(1)).is_err()
            && let Ok(l) = TcpListener::bind(at)
        {
            let s = shared.clone();
            std::thread::spawn(move || listen(&l, &s));
        }
    }
}

fn answer(mut caller: TcpStream, shared: &Shared) -> std::io::Result<()> {
    caller.set_read_timeout(Some(PATIENCE))?;
    caller.set_write_timeout(Some(PATIENCE))?;
    let mut head = Vec::new();
    let mut some = [0u8; 2048];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = caller.read(&mut some)?;
        if n == 0 || head.len() + n > LONGEST {
            return Ok(());
        }
        head.extend_from_slice(&some[..n]);
    }
    let line = String::from_utf8_lossy(head.split(|b| *b == b'\r').next().unwrap_or_default());
    let mut words = line.split(' ');
    let (method, path) = (
        words.next().unwrap_or_default(),
        words.next().unwrap_or_default(),
    );
    let (status, kind, body) = match (method, part(path, &shared.key)) {
        ("GET" | "HEAD", Some(name)) => told(name, shared),
        ("GET" | "HEAD", None) => ("404 Not Found", "text/plain", Vec::new()),
        _ => ("405 Method Not Allowed", "text/plain", Vec::new()),
    };
    write!(
        caller,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         Connection: close\r\n\r\n",
        body.len()
    )?;
    if method == "GET" {
        caller.write_all(&body)?;
    }
    caller.flush()
}

/// The part that's asked for, when it's asked under this video's own name.
fn part<'a>(path: &'a str, key: &str) -> Option<&'a str> {
    let name = path
        .strip_prefix('/')?
        .strip_prefix(key)?
        .strip_prefix('/')?;
    let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.');
    ((1..=40).contains(&name.len()) && name.bytes().all(plain)).then_some(name)
}

fn told(name: &str, shared: &Shared) -> (&'static str, &'static str, Vec<u8>) {
    let began = Instant::now();
    match (shared.ask)(name) {
        Ok(b) if name.ends_with(".m3u8") => (
            "200 OK",
            "application/vnd.apple.mpegurl",
            here(&String::from_utf8_lossy(&b)).into_bytes(),
        ),
        Ok(b) => {
            let mut took = held(&shared.took);
            took.push((b.len(), began.elapsed().as_secs_f64()));
            if took.len() > LAST {
                took.remove(0);
            }
            ("200 OK", "video/mp2t", b)
        }
        Err(Problem::Unreachable) => ("503 Service Unavailable", "text/plain", Vec::new()),
        Err(Problem::Unpaired) => ("403 Forbidden", "text/plain", Vec::new()),
        Err(Problem::Said(_)) => ("404 Not Found", "text/plain", Vec::new()),
    }
}

/// A list with its parts beside it, wherever they are on Fusion.
fn here(list: &str) -> String {
    let mut out = String::with_capacity(list.len());
    for l in list.lines() {
        out.push_str(if l.starts_with('#') {
            l
        } else {
            l.rsplit('/').next().unwrap_or(l)
        });
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(url: &str, method: &str) -> (String, Vec<u8>) {
        let (host, path) = url
            .strip_prefix("http://")
            .unwrap()
            .split_once('/')
            .unwrap();
        let mut s = TcpStream::connect(host).unwrap();
        write!(s, "{method} /{path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
        let mut all = Vec::new();
        s.read_to_end(&mut all).unwrap();
        let cut = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (
            String::from_utf8_lossy(&all[..cut]).into_owned(),
            all[cut + 4..].to_vec(),
        )
    }

    fn film() -> Stream {
        Stream::open(|name| match name {
            "index.m3u8" => {
                Ok(b"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\n/media/4/stream/480.m3u8\n".to_vec())
            }
            "480.m3u8" => Ok(b"#EXTM3U\n#EXTINF:6.000,\n/media/4/stream/480-0.ts\n".to_vec()),
            "480-0.ts" => {
                std::thread::sleep(Duration::from_millis(100));
                Ok(vec![0x47; 100_000])
            }
            "480-1.ts" => Err(Problem::Unreachable),
            _ => Err(Problem::Said("there's no such part of this video".into())),
        })
        .unwrap()
    }

    #[test]
    fn a_player_finds_every_part_beside_the_first() {
        let s = film();
        let first = s.address();
        let (head, list) = get(&first, "GET");
        assert!(head.starts_with("HTTP/1.1 200") && head.contains("mpegurl"));
        assert!(String::from_utf8(list).unwrap().ends_with("\n480.m3u8\n"));
        let beside = |name: &str| first.replace("index.m3u8", name);
        assert!(get(&beside("480.m3u8"), "GET").1.ends_with(b"\n480-0.ts\n"));
        assert_eq!(s.carries(), None);
        let (head, piece) = get(&beside("480-0.ts"), "GET");
        assert!(head.contains("video/mp2t") && piece.len() == 100_000);
        assert!(get(&beside("480-1.ts"), "GET").0.contains(" 503 "));
        assert!(get(&beside("7.ts"), "GET").0.contains(" 404 "));
        assert_eq!(get(&first, "HEAD").1.len(), 0);
        assert!(get(&first, "POST").0.contains(" 405 "));
    }

    #[test]
    fn it_says_what_the_connection_carries() {
        let s = film();
        get(&s.address().replace("index.m3u8", "480-0.ts"), "GET");
        // 100 kB in a tenth of a second or more: 8 Mbit/s at most
        let is = s.carries().unwrap();
        assert!(is > 100_000.0 && is <= 8_000_000.0, "{is}");
    }

    #[test]
    fn nobody_else_on_this_device_finds_it() {
        let s = film();
        let host = format!("http://{}", s.at);
        for path in [
            "",
            "/index.m3u8",
            "/0123456789abcdef0123456789abcdef/index.m3u8",
        ] {
            assert!(get(&format!("{host}{path}/"), "GET").0.contains(" 404 "));
        }
        let key = &s.shared.key;
        assert_eq!(part(&format!("/{key}/../x.ts"), key), None);
        assert_eq!(part(&format!("/{key}/a?b=1"), key), None);
        assert_eq!(part(&format!("/{key}/480-1.ts"), key), Some("480-1.ts"));
        assert!(s.at.ip().is_loopback() && key.len() == 32);
    }

    #[test]
    fn it_stops_with_the_video() {
        let s = film();
        let at = s.at;
        drop(s);
        let gone = (0..50).any(|_| {
            std::thread::sleep(Duration::from_millis(20));
            TcpStream::connect(at).is_err()
        });
        assert!(gone);
    }

    #[test]
    fn it_listens_again_when_the_system_closed_it() {
        let s = film();
        // (as iOS leaves it: nobody listens there any more)
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let at = l.local_addr().unwrap();
        drop(l);
        let shared = s.shared.clone();
        std::thread::spawn(move || stay(at, &shared));
        std::thread::sleep(LOOK + Duration::from_millis(500));
        let again = s.address().replace(&s.at.to_string(), &at.to_string());
        assert!(get(&again, "GET").0.starts_with("HTTP/1.1 200"));
    }
}
