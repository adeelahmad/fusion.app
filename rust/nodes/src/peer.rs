//! pytts/peer.py: talking to other pytts nodes. Each has a static X25519 key (its identity; the node
//! ID is derived from it, Syncthing-style), and nodes talk over TCP inside the Noise protocol
//! (Noise_XX_25519_ChaChaPoly_BLAKE2s, prologue `pytts-node/1`): mutual authentication by those
//! keys, forward secrecy, everything encrypted.
//!
//! On the wire: Noise handshake and transport messages framed by a 2-byte length; inside,
//! application messages framed by a 4-byte length (split over as many Noise messages as they need),
//! JSON. Either side can send a request (`{"rid": n, ...}`) and the other answers (`{"re": n,
//! ...}`), so both pull over one connection. The bytes are the original's, so a Rust node and a
//! Python node talk to each other.

use std::collections::HashMap;
use std::future::Future;
use std::io::Write as _;
use std::net::SocketAddr;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use std::time::Duration;

use fusion_config::{PyError, Result};
use pycompat::{Dict, Py};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, Notify, oneshot};
use tokio::task::JoinHandle;

use crate::turn::Turns;

pub const PROTOCOL: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
pub const PROLOGUE: &[u8] = b"pytts-node/1";
/// A transport message's payload (16: the AEAD tag).
pub const MAX_NOISE: usize = 65535 - 16;
pub const MAX_MESSAGE: usize = 256 * 1024 * 1024;

pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// `PeerError(text)`.
pub fn peer_error(m: impl Into<String>) -> PyError {
    PyError::new("PeerError", m)
}

/// `type(e).__name__` of an error (`sqlite3.OperationalError` -> `OperationalError`).
pub fn short(kind: &str) -> &str {
    kind.rsplit('.').next().unwrap_or(kind)
}

/// `f"{type(e).__name__}: {e}"`.
pub fn described(e: &PyError) -> String {
    format!("{}: {}", short(e.kind), e.message)
}

fn lock<T>(m: &StdMutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The libraries Noise needs that aren't here: none, it is built in.
pub fn noise_missing() -> Vec<String> {
    Vec::new()
}

/// '' when Noise works here, which it always does in this build.
pub fn noise_ready() -> String {
    String::new()
}

// --------------------------------------------------------------------------------- identity

/// The X25519 public key of a 32-byte private key.
pub fn public_key(private: &[u8]) -> Result<[u8; 32]> {
    let k: [u8; 32] = private
        .try_into()
        .map_err(|_| peer_error("a node key is 32 bytes"))?;
    let secret = x25519_dalek::StaticSecret::from(k);
    Ok(x25519_dalek::PublicKey::from(&secret).to_bytes())
}

pub fn new_private_key() -> Result<[u8; 32]> {
    let mut k = [0u8; 32];
    getrandom::fill(&mut k).map_err(|e| PyError::new("OSError", e.to_string()))?;
    k[0] &= 248;
    k[31] &= 127;
    k[31] |= 64;
    Ok(k)
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `bytes.fromhex(text)`, as a node's key arrives.
pub fn from_hex(text: &str) -> Result<Vec<u8>> {
    pycompat::fromhex(text).map_err(|e| PyError::parse(&e, "ValueError"))
}

/// This node's key and what follows from it.
#[derive(Clone)]
pub struct Identity {
    pub private: Vec<u8>,
    pub public: [u8; 32],
    pub id: String,
}

impl Identity {
    pub fn new(private: Vec<u8>) -> Result<Identity> {
        let public = public_key(&private)?;
        Ok(Identity {
            id: node_id(&public),
            public,
            private,
        })
    }

    /// The node's key (made once, readable by you only): `<home>/node.key`.
    pub fn load(home: &Path) -> Result<Identity> {
        let p = home.join("node.key");
        let shown = p.to_string_lossy().to_string();
        // the OS's secret store when the home keeps its secrets there (the key already kept wins)
        if !p.is_file() {
            let made = new_private_key()?;
            if let Some(kept) = fusion_config::vault::create(home, "node.key", &made)
                .map_err(|e| fusion_config::path::os_error(&e, &shown))?
            {
                return Identity::new(kept);
            }
            std::fs::create_dir_all(home)
                .map_err(|e| fusion_config::path::os_error(&e, &home.to_string_lossy()))?;
            let mut open = std::fs::OpenOptions::new();
            open.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
            match open.open(&p) {
                Ok(mut f) => f
                    .write_all(&made)
                    .map_err(|e| fusion_config::path::os_error(&e, &shown))?,
                // made by another pytts a moment ago
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(fusion_config::path::os_error(&e, &shown)),
            }
        }
        let bytes = std::fs::read(&p).map_err(|e| fusion_config::path::os_error(&e, &shown))?;
        Identity::new(bytes)
    }

    pub fn pubkey(&self) -> String {
        hex(&self.public)
    }
}

fn base32(data: &[u8]) -> String {
    const ABC: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = String::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for &b in data {
        acc = (acc << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ABC[((acc >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ABC[((acc << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// ABCDEFG-HIJKLMN-... : base32 of the key's SHA-256, in groups of 7 (like Syncthing's device IDs).
pub fn node_id(public: &[u8]) -> String {
    let b: Vec<char> = base32(&Sha256::digest(public)).chars().take(49).collect();
    b.chunks(7)
        .map(|c| c.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("-")
}

// --------------------------------------------------------------------------------- errors

fn errno_kind(n: i32) -> &'static str {
    match n {
        111 => "ConnectionRefusedError",
        104 => "ConnectionResetError",
        103 => "ConnectionAbortedError",
        32 => "BrokenPipeError",
        110 => "TimeoutError",
        _ => "OSError",
    }
}

fn strerror(e: &std::io::Error) -> String {
    let text = e.to_string();
    match text.rfind(" (os error ") {
        Some(i) => text[..i].to_string(),
        None => text,
    }
}

/// `str(sockaddr)` as asyncio shows it: `('127.0.0.1', 8790)`, `('::1', 8790, 0, 0)`.
fn sockaddr(a: &SocketAddr) -> String {
    match a {
        SocketAddr::V4(v) => format!("('{}', {})", v.ip(), v.port()),
        SocketAddr::V6(v) => format!(
            "('{}', {}, {}, {})",
            v.ip(),
            v.port(),
            v.flowinfo(),
            v.scope_id()
        ),
    }
}

/// An error of the socket while a message goes or comes, as Python's would read.
fn io_error(e: &std::io::Error) -> PyError {
    match e.raw_os_error() {
        Some(n) => PyError::new(errno_kind(n), format!("[Errno {n}] {}", strerror(e))),
        None => PyError::new("OSError", strerror(e)),
    }
}

fn connect_error(e: &std::io::Error, at: &SocketAddr) -> PyError {
    let n = e.raw_os_error().unwrap_or(0);
    PyError::new(
        errno_kind(n),
        format!("[Errno {n}] Connect call failed {}", sockaddr(at)),
    )
}

fn noise_error(e: snow::Error) -> PyError {
    PyError::new("NoiseError", e.to_string())
}

fn timeout_error() -> PyError {
    PyError::new("TimeoutError", "")
}

fn seconds(t: f64) -> Duration {
    Duration::from_secs_f64(t.max(0.0))
}

// --------------------------------------------------------------------------------- the channel

async fn read_exactly(r: &mut OwnedReadHalf, n: usize) -> Result<Vec<u8>> {
    let mut buf = vec![0u8; n];
    let mut got = 0;
    while got < n {
        let k = r.read(&mut buf[got..]).await.map_err(|e| io_error(&e))?;
        if k == 0 {
            return Err(PyError::new(
                "IncompleteReadError",
                format!("{got} bytes read on a total of {n} expected bytes"),
            ));
        }
        got += k;
    }
    Ok(buf)
}

async fn read_frame(r: &mut OwnedReadHalf) -> Result<Vec<u8>> {
    let head = read_exactly(r, 2).await?;
    read_exactly(r, usize::from(u16::from_be_bytes([head[0], head[1]]))).await
}

fn frame(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len() + 2);
    out.extend_from_slice(&(b.len() as u16).to_be_bytes());
    out.extend_from_slice(b);
    out
}

/// `json.dumps(obj, ensure_ascii=False, separators=(",", ":"))`: what goes on the wire.
pub fn wire_json(obj: &Py) -> Result<String> {
    pycompat::json_dumps_opts(
        obj,
        &pycompat::JsonOpts {
            ensure_ascii: false,
            separators: Some((",", ":")),
            ..pycompat::JsonOpts::default()
        },
    )
    .map_err(|e| PyError::parse(&e, "TypeError"))
}

struct Reader {
    half: Option<OwnedReadHalf>,
    buf: Vec<u8>,
}

/// One connection to a node, after the handshake.
pub struct Channel {
    reader: Mutex<Reader>,
    writer: Mutex<Option<OwnedWriteHalf>>,
    noise: StdMutex<snow::TransportState>,
    /// The other node's static key.
    pub remote: [u8; 32],
}

impl Channel {
    pub fn remote_id(&self) -> String {
        node_id(&self.remote)
    }

    pub async fn send(&self, obj: &Py) -> Result<()> {
        let data = wire_json(obj)?.into_bytes();
        if data.len() > MAX_MESSAGE {
            return Err(peer_error("message too large"));
        }
        let mut payload = Vec::with_capacity(data.len() + 4);
        payload.extend_from_slice(&(data.len() as u32).to_be_bytes());
        payload.extend_from_slice(&data);
        let mut w = self.writer.lock().await;
        let Some(half) = w.as_mut() else {
            return Err(PyError::new("ConnectionResetError", "Connection lost"));
        };
        let mut ct = vec![0u8; MAX_NOISE + 16];
        for chunk in payload.chunks(MAX_NOISE) {
            let n = lock(&self.noise)
                .write_message(chunk, &mut ct)
                .map_err(noise_error)?;
            half.write_all(&frame(&ct[..n]))
                .await
                .map_err(|e| io_error(&e))?;
        }
        half.flush().await.map_err(|e| io_error(&e))
    }

    /// The next message: a JSON value (a dict, as the nodes send them).
    pub async fn recv(&self) -> Result<Py> {
        let mut r = self.reader.lock().await;
        loop {
            if r.buf.len() >= 4 {
                let n = u32::from_be_bytes([r.buf[0], r.buf[1], r.buf[2], r.buf[3]]) as usize;
                if n > MAX_MESSAGE {
                    return Err(peer_error("message too large"));
                }
                if r.buf.len() >= 4 + n {
                    let data: Vec<u8> = r.buf.drain(..4 + n).skip(4).collect();
                    let text = String::from_utf8(data)
                        .map_err(|e| PyError::new("UnicodeDecodeError", e.to_string()))?;
                    return pycompat::json_loads(&text)
                        .map_err(|e| PyError::parse(&e, "JSONDecodeError"));
                }
            }
            let Some(half) = r.half.as_mut() else {
                return Err(PyError::new(
                    "IncompleteReadError",
                    "0 bytes read on a total of 2 expected bytes",
                ));
            };
            let f = read_frame(half).await?;
            let mut pt = vec![0u8; f.len()];
            let k = lock(&self.noise)
                .read_message(&f, &mut pt)
                .map_err(noise_error)?;
            r.buf.extend_from_slice(&pt[..k]);
        }
    }

    /// The connection closed (both ways). Wait for whoever is reading to stop first.
    pub async fn close(&self) {
        if let Some(mut w) = self.writer.lock().await.take() {
            let _ = w.shutdown().await;
        }
        if let Ok(mut r) = self.reader.try_lock() {
            r.half = None;
        }
    }

    /// The reading half dropped (after the reader stopped): the socket goes once both are gone.
    async fn drop_reader(&self) {
        self.reader.lock().await.half = None;
    }
}

/// The handshake, as initiator or responder, in `timeout` seconds.
pub async fn handshake(
    stream: TcpStream,
    ident: &Identity,
    initiator: bool,
    timeout: f64,
) -> Result<Channel> {
    let (mut rd, mut wr) = stream.into_split();
    let params: snow::params::NoiseParams = PROTOCOL.parse().map_err(noise_error)?;
    let builder = snow::Builder::new(params)
        .local_private_key(&ident.private)
        .map_err(noise_error)?
        .prologue(PROLOGUE)
        .map_err(noise_error)?;
    let mut hs = if initiator {
        builder.build_initiator()
    } else {
        builder.build_responder()
    }
    .map_err(noise_error)?;
    let run = async {
        let mut buf = vec![0u8; 65535];
        let mut say = async |hs: &mut snow::HandshakeState, wr: &mut OwnedWriteHalf| {
            let n = hs.write_message(&[], &mut buf).map_err(noise_error)?;
            wr.write_all(&frame(&buf[..n]))
                .await
                .map_err(|e| io_error(&e))?;
            wr.flush().await.map_err(|e| io_error(&e))
        };
        let hear = async |hs: &mut snow::HandshakeState, rd: &mut OwnedReadHalf| {
            let m = read_frame(rd).await?;
            let mut payload = vec![0u8; m.len()];
            hs.read_message(&m, &mut payload).map_err(noise_error)?;
            Ok::<(), PyError>(())
        };
        if initiator {
            say(&mut hs, &mut wr).await?; // -> e
            hear(&mut hs, &mut rd).await?; // <- e, ee, s, es
            say(&mut hs, &mut wr).await?; // -> s, se
        } else {
            hear(&mut hs, &mut rd).await?;
            say(&mut hs, &mut wr).await?;
            hear(&mut hs, &mut rd).await?; // <- s, se: the last read finishes the handshake
        }
        Ok::<(), PyError>(())
    };
    tokio::time::timeout(seconds(timeout), run)
        .await
        .map_err(|_| timeout_error())??;
    let remote: Option<[u8; 32]> = hs.get_remote_static().and_then(|r| r.try_into().ok());
    let (true, Some(remote)) = (hs.is_handshake_finished(), remote) else {
        return Err(peer_error("handshake didn't finish"));
    };
    let noise = hs.into_transport_mode().map_err(noise_error)?;
    Ok(Channel {
        reader: Mutex::new(Reader {
            half: Some(rd),
            buf: Vec::new(),
        }),
        writer: Mutex::new(Some(wr)),
        noise: StdMutex::new(noise),
        remote,
    })
}

fn rpartition(s: &str, sep: char) -> (&str, bool, &str) {
    match s.rfind(sep) {
        Some(i) => (&s[..i], true, &s[i + sep.len_utf8()..]),
        None => ("", false, s),
    }
}

/// `text.strip("[]")`.
fn unbracket(s: &str) -> &str {
    s.trim_matches(|c| c == '[' || c == ']')
}

/// `int(text)` of a port as Python reads it.
fn port_of(text: &str) -> Result<i64> {
    let n = pycompat::int_from_str(text).map_err(|e| PyError::parse(&e, "ValueError"))?;
    num_traits::ToPrimitive::to_i64(&n)
        .ok_or_else(|| PyError::new("OverflowError", "Python int too large to convert to C int"))
}

/// A TCP connection to `host:port` the way asyncio.open_connection makes one: every address the
/// name has, one after another.
async fn open(host: &str, port: i64) -> Result<TcpStream> {
    let Ok(port) = u16::try_from(port) else {
        return Err(PyError::new("OverflowError", "port must be 0-65535."));
    };
    // a machine on the mesh: through this machine's tunnel (ADR-102)
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>()
        && fusion_mesh::tunnel::reaches(ip)
    {
        let at = SocketAddr::from((ip, port));
        return crate::meshlink::dial(ip, port, std::time::Duration::from_secs(8))
            .await
            .map_err(|e| connect_error(&e, &at));
    }
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| {
            let text = strerror(&e);
            let text = text
                .strip_prefix("failed to lookup address information: ")
                .unwrap_or(&text)
                .to_string();
            PyError::new("gaierror", format!("[Errno -2] {text}"))
        })?
        .collect();
    let mut errors: Vec<PyError> = Vec::new();
    for a in &addrs {
        match TcpStream::connect(a).await {
            Ok(s) => return Ok(s),
            Err(e) => errors.push(connect_error(&e, a)),
        }
    }
    match errors.len() {
        0 => Err(PyError::new(
            "OSError",
            format!("getaddrinfo() returned empty list for {host}"),
        )),
        1 => Err(errors.remove(0)),
        _ if errors.iter().all(|e| e.message == errors[0].message) => Err(errors.remove(0)),
        _ => Err(PyError::new(
            "OSError",
            format!(
                "Multiple exceptions: {}",
                errors
                    .iter()
                    .map(|e| e.message.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )),
    }
}

/// A channel to a node at `address` (host:port): connected in `timeout` seconds, the handshake in 15.
pub async fn connect(address: &str, ident: &Identity, timeout: f64) -> Result<Channel> {
    let (host, _, port) = rpartition(address, ':');
    let port = port_of(port)?;
    let stream = tokio::time::timeout(seconds(timeout), open(unbracket(host), port))
        .await
        .map_err(|_| timeout_error())??;
    handshake(stream, ident, true, 15.0).await
}

/// `parse_address(addr, default_port)`: (host, port) of `host:port`, `[v6]:port` or a bare host.
pub fn parse_address(addr: &str, default_port: i64) -> (String, i64) {
    let (host, sep, port) = rpartition(addr, ':');
    let digits = !port.is_empty() && pycompat::str_is_digit(port);
    if !sep || !digits || (host.contains(':') && !host.starts_with('[')) {
        return (unbracket(addr).to_string(), default_port);
    }
    match port_of(port) {
        Ok(p) => (unbracket(host).to_string(), p),
        Err(_) => (unbracket(addr).to_string(), default_port),
    }
}

// --------------------------------------------------------------------------------- sessions

/// What answers the other side's requests.
pub type Handler = Arc<dyn Fn(Dict) -> BoxFuture<Result<Dict>> + Send + Sync>;

/// A flag with waiters: `asyncio.Event`.
#[derive(Default)]
pub struct Event {
    flag: AtomicBool,
    notify: Notify,
}

impl Event {
    pub fn set(&self) {
        self.flag.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn clear(&self) {
        self.flag.store(false, Ordering::SeqCst);
    }

    pub fn is_set(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    pub async fn wait(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_set() {
                return;
            }
            notified.await;
        }
    }
}

type Pending = Arc<StdMutex<HashMap<i64, oneshot::Sender<Option<Dict>>>>>;
/// A stream's pieces as they come (None: it ended).
pub type StreamRx = tokio::sync::mpsc::UnboundedReceiver<Option<Vec<u8>>>;
type Streams = Arc<StdMutex<HashMap<i64, tokio::sync::mpsc::UnboundedSender<Option<Vec<u8>>>>>>;

/// A running channel: requests from the other side go to the handler; `request()` sends ours and
/// waits for the answer.
pub struct Session {
    pub ch: Arc<Channel>,
    handler: Handler,
    pending: Pending,
    ids: AtomicI64,
    task: StdMutex<Option<JoinHandle<()>>>,
    pub closed: Arc<Event>,
    /// The last request sent (what a timeout was waiting for).
    pub last_asked: StdMutex<String>,
    /// Byte streams over this session (ADR-100: a sandbox's port reached from another node): `{"s": id, "d":
    /// base64}` pieces and `{"s": id, "end": true}`, alongside the requests. Older nodes ignore them.
    streams: Streams,
    stream_ids: AtomicI64,
    /// Who is in charge, where the other side is a node ([`crate::turn`]), and that node's id.
    turns: Option<(Arc<Turns>, String)>,
}

fn int_of(v: &Py) -> Option<i64> {
    match v {
        Py::Int(i) => num_traits::ToPrimitive::to_i64(i),
        Py::Bool(b) => Some(i64::from(*b)),
        Py::Float(f) if f.fract() == 0.0 => Some(*f as i64),
        _ => None,
    }
}

fn finish(pending: &Pending, closed: &Event, streams: &Streams) {
    closed.set();
    for (_, tx) in lock(pending).drain() {
        let _ = tx.send(None);
    }
    for (_, tx) in lock(streams).drain() {
        let _ = tx.send(None);
    }
}

fn stream_piece(streams: &Streams, msg: &Dict, id: i64) {
    let ended = msg.get_str("end").is_some_and(Py::truthy);
    let data = msg
        .get_str("d")
        .and_then(Py::str_value)
        .and_then(|t| base64::Engine::decode(&base64::engine::general_purpose::STANDARD, t).ok());
    let mut g = lock(streams);
    if let Some(tx) = g.get(&id) {
        if let Some(b) = data {
            let _ = tx.send(Some(b));
        }
        if ended {
            let _ = tx.send(None);
            g.remove(&id);
        }
    }
}

impl Session {
    pub fn new(ch: Arc<Channel>, handler: Handler) -> Arc<Session> {
        Session::with(ch, handler, None)
    }

    /// A session with a node: each message says who is in charge, and one from a computer that another one replaced
    /// is refused.
    pub fn with(
        ch: Arc<Channel>,
        handler: Handler,
        turns: Option<(Arc<Turns>, String)>,
    ) -> Arc<Session> {
        Arc::new(Session {
            ch,
            handler,
            pending: Arc::default(),
            ids: AtomicI64::new(1),
            task: StdMutex::new(None),
            closed: Arc::default(),
            last_asked: StdMutex::new(String::new()),
            streams: Arc::default(),
            stream_ids: AtomicI64::new(1),
            turns,
        })
    }

    /// The reading loop started.
    pub fn start(self: &Arc<Self>) -> Arc<Self> {
        let (ch, handler, pending, closed, streams) = (
            self.ch.clone(),
            self.handler.clone(),
            self.pending.clone(),
            self.closed.clone(),
            self.streams.clone(),
        );
        let turns = self.turns.clone();
        let task = tokio::spawn(async move {
            while let Ok(Py::Dict(msg)) = ch.recv().await {
                if let Some(id) = msg.get_str("s").and_then(int_of) {
                    stream_piece(&streams, &msg, id);
                } else if let Some(re) = msg.get_str("re") {
                    let tx = int_of(re).and_then(|id| lock(&pending).remove(&id));
                    let heard = turns.as_ref().map_or(Ok(()), |(t, n)| t.hear(n, &msg));
                    if let Some(tx) = tx {
                        let _ = tx.send(Some(heard.err().unwrap_or(msg)));
                    }
                } else if let Some(rid) = msg.get_str("rid").cloned() {
                    let heard = turns.as_ref().map_or(Ok(()), |(t, n)| t.hear(n, &msg));
                    let (ch, handler, turns) = (ch.clone(), handler.clone(), turns.clone());
                    tokio::spawn(async move {
                        let out = match heard {
                            Ok(()) => handler(msg).await,
                            Err(no) => Ok(no),
                        };
                        let mut out = match out {
                            Ok(d) => d,
                            Err(e) => {
                                let mut d = Dict::new();
                                d.insert(Py::Str("error".into()), Py::Str(described(&e)));
                                d
                            }
                        };
                        if let Some((t, _)) = &turns {
                            t.mark(&mut out);
                        }
                        out.insert(Py::Str("re".into()), rid);
                        let _ = ch.send(&Py::Dict(out)).await;
                    });
                }
            }
            finish(&pending, &closed, &streams);
        });
        *lock(&self.task) = Some(task);
        self.clone()
    }

    /// One request to the other node, answered in `timeout` seconds.
    pub async fn request(&self, msg: Dict, timeout: f64) -> Result<Dict> {
        let rid = self.ids.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        lock(&self.pending).insert(rid, tx);
        let t = msg.get_str("t").cloned().unwrap_or(Py::None).repr();
        *lock(&self.last_asked) = format!("asked {t}, waited {timeout:.0} s");
        let mut msg = msg;
        msg.insert(Py::Str("rid".into()), Py::Int(rid.into()));
        if let Some((t, _)) = &self.turns {
            t.mark(&mut msg);
        }
        if let Err(e) = self.ch.send(&Py::Dict(msg)).await {
            lock(&self.pending).remove(&rid);
            return Err(e);
        }
        let got = tokio::time::timeout(seconds(timeout), rx).await;
        lock(&self.pending).remove(&rid);
        match got {
            Err(_) => Err(PyError::new(
                "TimeoutError",
                format!("no answer to {t} in {timeout:.0} s"),
            )),
            Ok(Ok(Some(out))) => match out.get_str("error") {
                Some(e) if e.truthy() => Err(peer_error(e.to_str())),
                _ => Ok(out),
            },
            Ok(_) => Err(peer_error("the other node went away")),
        }
    }

    pub fn last_asked(&self) -> String {
        lock(&self.last_asked).clone()
    }

    pub async fn close(&self) {
        let task = lock(&self.task).take();
        self.ch.close().await;
        if let Some(t) = task {
            t.abort();
            let _ = t.await;
        }
        self.ch.drop_reader().await;
        finish(&self.pending, &self.closed, &self.streams);
    }

    /// A new stream id (only the side that asks opens streams).
    pub fn new_stream_id(&self) -> i64 {
        self.stream_ids.fetch_add(2, Ordering::SeqCst)
    }

    /// Receive stream `id`'s pieces from now on.
    pub fn open_stream(&self, id: i64) -> StreamRx {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        lock(&self.streams).insert(id, tx);
        rx
    }

    /// Stop receiving stream `id`.
    pub fn forget_stream(&self, id: i64) {
        lock(&self.streams).remove(&id);
    }

    /// A piece of stream `id` to the other side.
    pub async fn stream_send(&self, id: i64, data: &[u8]) -> Result<()> {
        let mut d = Dict::new();
        d.insert(Py::Str("s".into()), Py::Int(id.into()));
        d.insert(
            Py::Str("d".into()),
            Py::Str(base64::Engine::encode(
                &base64::engine::general_purpose::STANDARD,
                data,
            )),
        );
        self.ch.send(&Py::Dict(d)).await
    }

    /// Stream `id` ended on this side.
    pub async fn stream_end(&self, id: i64) -> Result<()> {
        let mut d = Dict::new();
        d.insert(Py::Str("s".into()), Py::Int(id.into()));
        d.insert(Py::Str("end".into()), Py::Bool(true));
        self.ch.send(&Py::Dict(d)).await
    }
}

/// A listening node: stop it with `close()`.
pub struct Server {
    task: JoinHandle<()>,
    pub port: u16,
}

impl Server {
    pub fn close(&self) {
        self.task.abort();
    }
}

pub type Trusted = Arc<dyn Fn([u8; 32]) -> BoxFuture<bool> + Send + Sync>;
pub type OnSession = Arc<dyn Fn(Arc<Channel>) -> BoxFuture<()> + Send + Sync>;

fn bind_error(e: &std::io::Error, host: &str, port: u16) -> PyError {
    let n = e.raw_os_error().unwrap_or(0);
    PyError::new(
        "OSError",
        format!(
            "[Errno {n}] error while attempting to bind on address ('{host}', {port}): {}",
            pycompat::lower(&strerror(e))
        ),
    )
}

/// Listen for nodes: after the handshake, a key that isn't trusted is dropped.
pub async fn serve(
    host: &str,
    port: u16,
    ident: Arc<Identity>,
    trusted: Trusted,
    on_session: OnSession,
) -> Result<Server> {
    let listener = TcpListener::bind((host, port))
        .await
        .map_err(|e| bind_error(&e, host, port))?;
    let port = listener.local_addr().map_err(|e| io_error(&e))?.port();
    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            };
            let (ident, trusted, on_session) = (ident.clone(), trusted.clone(), on_session.clone());
            tokio::spawn(async move {
                let Ok(ch) = handshake(stream, &ident, false, 15.0).await else {
                    return;
                };
                let ch = Arc::new(ch);
                if !trusted(ch.remote).await {
                    ch.close().await;
                    ch.drop_reader().await;
                    return;
                }
                on_session(ch.clone()).await;
                ch.close().await;
                ch.drop_reader().await;
            });
        }
    });
    Ok(Server { task, port })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_keys() {
        // RFC 7748's test vector: Alice's key pair.
        let private =
            from_hex("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a").unwrap();
        assert_eq!(
            hex(&public_key(&private).unwrap()),
            "8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a"
        );
        let id = Identity::new(private).unwrap().id;
        assert_eq!(id.len(), 55);
        assert_eq!(id.matches('-').count(), 6);
        assert!(public_key(&[1, 2, 3]).is_err());
    }

    #[test]
    fn addresses() {
        assert_eq!(parse_address("10.0.0.5", 8790), ("10.0.0.5".into(), 8790));
        assert_eq!(
            parse_address("10.0.0.5:9000", 8790),
            ("10.0.0.5".into(), 9000)
        );
        assert_eq!(
            parse_address("[fe80::1]:9000", 8790),
            ("fe80::1".into(), 9000)
        );
        assert_eq!(parse_address("fe80::1", 8790), ("fe80::1".into(), 8790));
        assert_eq!(parse_address("host:x", 8790), ("host:x".into(), 8790));
    }

    #[tokio::test]
    async fn two_sessions_both_ways() {
        let dir = std::env::temp_dir().join(format!("pytts-peer-{}", std::process::id()));
        let a = Arc::new(Identity::load(&dir.join("a")).unwrap());
        let b = Arc::new(Identity::load(&dir.join("b")).unwrap());
        assert_eq!(Identity::load(&dir.join("a")).unwrap().pubkey(), a.pubkey());
        let echo: Handler = Arc::new(|m: Dict| {
            Box::pin(async move {
                let mut d = Dict::new();
                d.insert(
                    Py::Str("echo".into()),
                    m.get_str("x").cloned().unwrap_or(Py::None),
                );
                let big = m.get_str("big").is_some_and(Py::truthy);
                d.insert(
                    Py::Str("big".into()),
                    Py::Str(if big {
                        "y".repeat(300_000)
                    } else {
                        String::new()
                    }),
                );
                Ok(d)
            })
        });
        let pa = a.public;
        let (tx, rx) = tokio::sync::oneshot::channel::<Arc<Session>>();
        let tx = Arc::new(StdMutex::new(Some(tx)));
        let echo2 = echo.clone();
        let server = serve(
            "127.0.0.1",
            0,
            b.clone(),
            Arc::new(move |k| Box::pin(async move { k == pa })),
            Arc::new(move |ch| {
                let s = Session::new(ch, echo2.clone()).start();
                if let Some(tx) = lock(&tx).take() {
                    let _ = tx.send(s.clone());
                }
                Box::pin(async move { s.closed.wait().await })
            }),
        )
        .await
        .unwrap();
        let ch = Arc::new(
            connect(&format!("127.0.0.1:{}", server.port), &a, 8.0)
                .await
                .unwrap(),
        );
        assert_eq!(ch.remote, b.public);
        let s = Session::new(ch, echo.clone()).start();
        let mut m = Dict::new();
        m.insert(Py::Str("x".into()), Py::Int(1.into()));
        m.insert(Py::Str("big".into()), Py::Bool(true));
        let r = s.request(m, 20.0).await.unwrap();
        assert_eq!(r.get_str("echo"), Some(&Py::Int(1.into())));
        assert_eq!(r.get_str("big").map(|v| v.to_str().len()), Some(300_000));
        let theirs = rx.await.unwrap();
        let mut m = Dict::new();
        m.insert(Py::Str("x".into()), Py::Int(2.into()));
        let r = theirs.request(m, 20.0).await.unwrap();
        assert_eq!(r.get_str("echo"), Some(&Py::Int(2.into())));
        s.close().await;
        // a key it wasn't given: dropped after the handshake
        let c = Identity::load(&dir.join("c")).unwrap();
        let ch = Arc::new(
            connect(&format!("127.0.0.1:{}", server.port), &c, 8.0)
                .await
                .unwrap(),
        );
        let s = Session::new(ch, echo).start();
        assert!(s.request(Dict::new(), 3.0).await.is_err());
        server.close();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
