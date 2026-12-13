//! A stand-in server for the executors' tests (std only, on 127.0.0.1): each request gets what the test's script says
//! (a status, headers, a body whole or in timed pieces, cut off or stalled, after a wait); it keeps what it was sent and
//! counts the requests it's answering at once, and the most there were.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

/// A request as it came.
#[derive(Clone, Debug, Default)]
pub struct Got {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Got {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

pub enum Body {
    /// Whole, with its length.
    Whole(Vec<u8>),
    /// Chunked: each piece after a wait (ms), then the end.
    Pieces(Vec<(u64, Vec<u8>)>),
    /// Chunked: these pieces, then the connection closed without the end.
    Cut(Vec<Vec<u8>>),
    /// Chunked: the first piece, then nothing for this long (ms), then closed.
    Stall(Vec<u8>, u64),
}

pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Body,
    /// Nothing at all for this long (ms) first.
    pub delay_ms: u64,
}

impl Answer {
    pub fn json(status: u16, v: &Value) -> Answer {
        Answer {
            status,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: Body::Whole(v.to_string().into_bytes()),
            delay_ms: 0,
        }
    }

    pub fn text(status: u16, content_type: &str, text: &str) -> Answer {
        Answer {
            status,
            headers: vec![("Content-Type".into(), content_type.into())],
            body: Body::Whole(text.as_bytes().to_vec()),
            delay_ms: 0,
        }
    }

    pub fn header(mut self, k: &str, v: &str) -> Answer {
        self.headers.push((k.into(), v.into()));
        self
    }

    pub fn after(mut self, ms: u64) -> Answer {
        self.delay_ms = ms;
        self
    }
}

pub type Script = Arc<dyn Fn(&Got) -> Answer + Send + Sync>;

pub struct Fake {
    pub url: String,
    pub port: u16,
    pub got: Arc<Mutex<Vec<Got>>>,
    /// The most requests it was answering at once.
    pub most: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        408 => "Request Timeout",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Whatever",
    }
}

fn read_request(stream: &TcpStream) -> std::io::Result<Got> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut first = line.split_whitespace();
    let method = first.next().unwrap_or("").to_string();
    let path = first.next().unwrap_or("").to_string();
    let mut headers = Vec::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let len: usize = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    Ok(Got {
        method,
        path,
        headers,
        body,
    })
}

fn chunk(stream: &mut TcpStream, piece: &[u8]) -> std::io::Result<()> {
    write!(stream, "{:x}\r\n", piece.len())?;
    stream.write_all(piece)?;
    stream.write_all(b"\r\n")?;
    stream.flush()
}

fn answer(stream: &mut TcpStream, a: Answer) -> std::io::Result<()> {
    if a.delay_ms > 0 {
        std::thread::sleep(Duration::from_millis(a.delay_ms));
    }
    let mut head = format!("HTTP/1.1 {} {}\r\n", a.status, reason(a.status));
    for (k, v) in &a.headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("Connection: close\r\n");
    match a.body {
        Body::Whole(b) => {
            head.push_str(&format!("Content-Length: {}\r\n\r\n", b.len()));
            stream.write_all(head.as_bytes())?;
            stream.write_all(&b)?;
            stream.flush()
        }
        Body::Pieces(pieces) => {
            head.push_str("Transfer-Encoding: chunked\r\n\r\n");
            stream.write_all(head.as_bytes())?;
            stream.flush()?;
            for (wait, p) in pieces {
                if wait > 0 {
                    std::thread::sleep(Duration::from_millis(wait));
                }
                chunk(stream, &p)?;
            }
            stream.write_all(b"0\r\n\r\n")?;
            stream.flush()
        }
        Body::Cut(pieces) => {
            head.push_str("Transfer-Encoding: chunked\r\n\r\n");
            stream.write_all(head.as_bytes())?;
            for p in pieces {
                chunk(stream, &p)?;
            }
            stream.shutdown(Shutdown::Both)
        }
        Body::Stall(first, ms) => {
            head.push_str("Transfer-Encoding: chunked\r\n\r\n");
            stream.write_all(head.as_bytes())?;
            chunk(stream, &first)?;
            std::thread::sleep(Duration::from_millis(ms));
            stream.shutdown(Shutdown::Both)
        }
    }
}

/// A port on 127.0.0.1 that nothing listens on now (a server that isn't running: connections to it are refused).
pub fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .unwrap_or_else(|e| panic!("bind: {e}"))
}

impl Fake {
    pub fn start(script: Script) -> Fake {
        Fake::start_at(0, script)
    }

    /// The same on the port given (0: any): a server coming up where none was.
    pub fn start_at(port: u16, script: Script) -> Fake {
        let listener =
            TcpListener::bind(("127.0.0.1", port)).unwrap_or_else(|e| panic!("bind: {e}"));
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        let got = Arc::new(Mutex::new(Vec::new()));
        let busy = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (g, b, m, st) = (got.clone(), busy, most.clone(), stop.clone());
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                if st.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = conn else { continue };
                let (script, g, b, m) = (script.clone(), g.clone(), b.clone(), m.clone());
                std::thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                    let Ok(req) = read_request(&stream) else {
                        return;
                    };
                    lock(&g).push(req.clone());
                    let now = b.fetch_add(1, Ordering::SeqCst) + 1;
                    m.fetch_max(now, Ordering::SeqCst);
                    let a = script(&req);
                    let _ = answer(&mut stream, a);
                    b.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        Fake {
            url: format!("http://127.0.0.1:{port}"),
            port,
            got,
            most,
            stop,
        }
    }

    pub fn requests(&self) -> Vec<Got> {
        lock(&self.got).clone()
    }

    /// Requests whose path starts with `prefix`.
    pub fn count(&self, prefix: &str) -> usize {
        lock(&self.got)
            .iter()
            .filter(|g| g.path.starts_with(prefix))
            .count()
    }

    pub fn clear(&self) {
        lock(&self.got).clear();
        self.most.store(0, Ordering::SeqCst);
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}
