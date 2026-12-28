//! A scripted IMAP server on loopback, shared by the watcher and CLI tests.
//! It speaks just enough IMAP4rev1 for LOGIN, SELECT, UID SEARCH/FETCH/STORE.
#![expect(dead_code, reason = "each test uses part of the scripted server")]
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread,
};

pub const USER: &str = "user";
pub const PASSWORD: &str = "pass word";
pub const TOKEN: &str = "ya29.test-token";

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n =
            chunk.iter().fold(0u32, |acc, b| acc << 8 | u32::from(*b)) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[derive(Default)]
pub struct Server {
    pub messages: BTreeMap<u32, Vec<u8>>,
    pub commands: Vec<String>,
    /// Offer IDLE (`+ idling`, then the tagged OK after `DONE`).
    pub idle: bool,
    /// Hang up, without a word (and without TLS's close_notify), when the next command starting with this comes, as
    /// Gmail does to a connection it has given up on. Taken, so the next connection works.
    pub drop_on: Option<String>,
}

pub type Shared = Arc<Mutex<Server>>;

pub trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

/// Wraps an accepted socket in TLS (supplied by tests that need it).
pub type Upgrade = Arc<dyn Fn(TcpStream) -> Box<dyn Stream> + Send + Sync>;

pub enum Security {
    Plain,
    Implicit(Upgrade),
    StartTls(Upgrade),
}

pub fn serve(shared: Shared) -> u16 {
    serve_with(shared, Security::Plain)
}

pub fn serve_with(shared: Shared, security: Security) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let security = Arc::new(security);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let shared = shared.clone();
            let security = security.clone();
            thread::spawn(move || connection(stream.unwrap(), &shared, &security));
        }
    });
    port
}

fn connection(mut tcp: TcpStream, shared: &Shared, security: &Security) {
    match security {
        Security::Plain => session(Box::new(tcp), shared, true),
        Security::Implicit(upgrade) => session(upgrade(tcp), shared, true),
        Security::StartTls(upgrade) => {
            tcp.write_all(b"* OK [CAPABILITY IMAP4rev1 STARTTLS] fake ready\r\n")
                .unwrap();
            let mut line = Vec::new();
            let mut byte = [0u8; 1];
            while !line.ends_with(b"\n") {
                if tcp.read(&mut byte).unwrap_or(0) == 0 {
                    return;
                }
                line.push(byte[0]);
            }
            let line = String::from_utf8(line).unwrap();
            let (tag, command) = line.trim_end().split_once(' ').unwrap();
            shared.lock().unwrap().commands.push(command.to_string());
            assert_eq!(command, "STARTTLS");
            tcp.write_all(format!("{tag} OK begin TLS\r\n").as_bytes())
                .unwrap();
            session(upgrade(tcp), shared, false);
        }
    }
}

fn session(stream: Box<dyn Stream>, shared: &Shared, greet: bool) {
    let mut reader = BufReader::new(stream);
    if greet {
        reader
            .get_mut()
            .write_all(b"* OK [CAPABILITY IMAP4rev1] fake ready\r\n")
            .unwrap();
        reader.get_mut().flush().unwrap();
    }
    let mut line = String::new();
    while {
        line.clear();
        reader.read_line(&mut line).unwrap_or(0) > 0
    } {
        let (tag, command) = line.trim_end().split_once(' ').unwrap();
        let mut server = shared.lock().unwrap();
        server.commands.push(command.to_string());
        let upper = command.to_ascii_uppercase();
        if server
            .drop_on
            .as_ref()
            .is_some_and(|d| upper.starts_with(d.as_str()))
        {
            server.drop_on = None;
            return;
        }
        let mut reply = Vec::new();
        if upper == "IDLE" && server.idle {
            let out = reader.get_mut();
            let _ = out.write_all(b"+ idling\r\n").and_then(|()| out.flush());
            drop(server);
            let mut done = String::new();
            if reader.read_line(&mut done).unwrap_or(0) == 0 {
                return;
            }
            reply.extend(format!("{tag} OK IDLE done\r\n").bytes());
        } else if upper.starts_with("STARTTLS") {
            reply.extend(format!("{tag} BAD not here\r\n").bytes());
        } else if upper.starts_with("LOGIN") {
            if command == format!("LOGIN \"{USER}\" \"{PASSWORD}\"") {
                reply.extend(format!("{tag} OK logged in\r\n").bytes());
            } else {
                reply.extend(format!("{tag} NO bad credentials\r\n").bytes());
            }
        } else if upper == "AUTHENTICATE XOAUTH2" {
            let expected = base64(format!("user={USER}\x01auth=Bearer {TOKEN}\x01\x01").as_bytes());
            let out = reader.get_mut();
            let _ = out.write_all(b"+ \r\n").and_then(|()| out.flush());
            let mut answer = String::new();
            let _ = reader.read_line(&mut answer);
            if answer.trim_end() == expected {
                reply.extend(format!("{tag} OK authenticated\r\n").bytes());
            } else {
                // Gmail-style JSON error challenge, then NO after the empty reply.
                let out = reader.get_mut();
                let _ = out
                    .write_all(b"+ eyJzdGF0dXMiOiI0MDAifQ==\r\n")
                    .and_then(|()| out.flush());
                let mut empty = String::new();
                let _ = reader.read_line(&mut empty);
                reply.extend(format!("{tag} NO invalid credentials\r\n").bytes());
            }
        } else if upper.starts_with("CAPABILITY") {
            let idle = if server.idle { " IDLE" } else { "" };
            reply.extend(format!("* CAPABILITY IMAP4rev1 UIDPLUS{idle}\r\n{tag} OK\r\n").bytes());
        } else if upper.starts_with("LIST") {
            reply.extend(
                format!(
                    "* LIST (\\HasNoChildren) \"/\" INBOX\r\n* LIST (\\Noselect \\HasChildren) \"/\" \"[Gmail]\"\r\n\
                     * LIST (\\HasNoChildren \\Sent) \"/\" \"[Gmail]/Sent Mail\"\r\n\
                     * LIST (\\HasNoChildren) \"/\" \"Re&AOc-us\"\r\n{tag} OK\r\n"
                )
                .bytes(),
            );
        } else if upper.starts_with("SELECT") {
            let next = server.messages.keys().max().map_or(1, |m| m + 1);
            reply.extend(
                format!(
                    "* {} EXISTS\r\n* OK [UIDVALIDITY 42] ok\r\n* OK [UIDNEXT {next}] ok\r\n{tag} OK [READ-WRITE] selected\r\n",
                    server.messages.len()
                )
                .bytes(),
            );
        } else if let Some(rest) = upper.strip_prefix("UID SEARCH UID ") {
            let start: u32 = rest.split(':').next().unwrap().parse().unwrap();
            // Real servers match the highest UID for `n:*` even when it is below n.
            let mut hits: Vec<u32> = server
                .messages
                .keys()
                .copied()
                .filter(|u| *u >= start)
                .collect();
            if hits.is_empty()
                && let Some(max) = server.messages.keys().max()
            {
                hits.push(*max);
            }
            let list: Vec<String> = hits.iter().map(u32::to_string).collect();
            reply.extend(format!("* SEARCH {}\r\n{tag} OK\r\n", list.join(" ")).bytes());
        } else if let Some(rest) = upper.strip_prefix("UID FETCH ") {
            let (uid, item) = rest.split_once(' ').unwrap();
            let uid: u32 = uid.parse().unwrap();
            if let Some(body) = server.messages.get(&uid) {
                if item == "RFC822.SIZE" {
                    reply.extend(
                        format!("* 1 FETCH (UID {uid} RFC822.SIZE {})\r\n", body.len()).bytes(),
                    );
                } else {
                    reply.extend(
                        format!("* 1 FETCH (UID {uid} BODY[] {{{}}}\r\n", body.len()).bytes(),
                    );
                    reply.extend(body);
                    reply.extend(b")\r\n");
                }
            }
            reply.extend(format!("{tag} OK\r\n").bytes());
        } else if upper.starts_with("UID STORE") {
            reply.extend(format!("{tag} OK\r\n").bytes());
        } else if upper.starts_with("LOGOUT") {
            reply.extend(format!("* BYE\r\n{tag} OK\r\n").bytes());
            let _ = reader.get_mut().write_all(&reply);
            let _ = reader.get_mut().flush();
            return;
        } else {
            reply.extend(format!("{tag} BAD unknown\r\n").bytes());
        }
        let out = reader.get_mut();
        if out.write_all(&reply).and_then(|()| out.flush()).is_err() {
            return;
        }
    }
}
