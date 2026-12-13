//! A stand-in for cloudflared in pytts-mcp's tests: it never reaches Cloudflare. It takes cloudflared's arguments,
//! logs to stderr as cloudflared does, and acts as Cloudflare's edge on a port of this machine:
//! - `tunnel --no-autoupdate --url http://127.0.0.1:<port>`: a quick tunnel, https://fake-<pid>.trycloudflare.com;
//!   every request it takes goes to that address, as the edge sends a quick tunnel's.
//! - `tunnel --no-autoupdate run`, its token in TUNNEL_TOKEN: a named tunnel. Its ingress is the file `ingress`
//!   (lines `hostname service`, `*` for any; read at each request, as cloudflared follows what Cloudflare keeps),
//!   and a request goes where its Host says; with no rule for it, 404.
//!
//! It works in the folder it's called from (the folder of the path it was started as, a link to this program):
//! each run adds a line to `record` (`pid=.. edge=<port> tunnel=<the token's tunnel id> args=..`: never the
//! token's secret); `refuse` holding n: the first n runs are refused by the "edge" and end; `exit_ms` holding n:
//! a run loses its connections and ends after n milliseconds.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn log(level: &str, text: &str) {
    eprintln!("2026-12-02T00:00:00Z {level} {text}");
}

/// Base64 (standard or URL-safe, padded or not).
fn b64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.trim().bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((acc >> bits) & 0xff).ok()?);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The tunnel id in a tunnel token (base64 of `{"a": .., "t": .., "s": ..}`).
fn token_tunnel(token: &str) -> Option<String> {
    let json = String::from_utf8(b64(token)?).ok()?;
    let at = json.find("\"t\":")? + 4;
    let rest = json[at..].trim_start().strip_prefix('"')?;
    Some(rest[..rest.find('"')?].to_string())
}

fn read_number(path: &Path) -> Option<u64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// A header's value in a request's head.
fn header(head: &[u8], name: &str) -> Option<String> {
    let text = String::from_utf8_lossy(head);
    text.lines().skip(1).find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim()
            .eq_ignore_ascii_case(name)
            .then(|| v.trim().to_string())
    })
}

/// Where the ingress sends a request for this host (`http://...` or `http_status:<code>`).
fn ingress(dir: &Path, host: &str) -> String {
    let Ok(rules) = std::fs::read_to_string(dir.join("ingress")) else {
        return "http_status:503".into();
    };
    rules
        .lines()
        .filter_map(|l| l.split_once(' '))
        .find(|(h, _)| *h == "*" || h.eq_ignore_ascii_case(host))
        .map_or_else(|| "http_status:404".into(), |(_, s)| s.trim().to_string())
}

/// One connection to the "edge": its request sent where it goes, the answer back.
fn serve(mut client: TcpStream, dir: &Path, quick: Option<&str>) -> std::io::Result<()> {
    let mut head = Vec::new();
    let mut buf = [0u8; 4096];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 65536 {
        let n = client.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        head.extend_from_slice(&buf[..n]);
    }
    let host = header(&head, "host").unwrap_or_default();
    let host = host.split(':').next().unwrap_or("").to_ascii_lowercase();
    let service = quick.map_or_else(|| ingress(dir, &host), str::to_string);
    let Some(addr) = service.strip_prefix("http://") else {
        let code = service.strip_prefix("http_status:").unwrap_or("502");
        write!(
            client,
            "HTTP/1.1 {code} Fake Edge\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
        )?;
        return Ok(());
    };
    let mut origin = TcpStream::connect(addr.trim_end_matches('/'))?;
    origin.write_all(&head)?;
    let mut from_origin = origin.try_clone()?;
    let mut to_origin = client.try_clone()?;
    let up = std::thread::spawn(move || {
        let _ = std::io::copy(&mut to_origin, &mut origin);
        let _ = origin.shutdown(Shutdown::Write);
    });
    let _ = std::io::copy(&mut from_origin, &mut client);
    let _ = client.shutdown(Shutdown::Both);
    let _ = up.join();
    Ok(())
}

fn main() -> std::io::Result<()> {
    let mut argv = std::env::args();
    let me = PathBuf::from(argv.next().unwrap_or_default());
    let dir = me
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let args: Vec<String> = argv.collect();
    let quick = args
        .windows(2)
        .find(|w| w[0] == "--url")
        .map(|w| w[1].clone());
    let named = args.last().is_some_and(|a| a == "run");
    if args.first().map(String::as_str) != Some("tunnel") || (quick.is_none() && !named) {
        log("ERR", "fake cloudflared: not a tunnel command");
        std::process::exit(2);
    }
    let tunnel = std::env::var("TUNNEL_TOKEN")
        .ok()
        .as_deref()
        .and_then(token_tunnel);
    let edge = TcpListener::bind("127.0.0.1:0")?;
    let port = edge.local_addr()?.port();
    let record = dir.join("record");
    let runs = std::fs::read_to_string(&record).map_or(0, |r| r.lines().count());
    // what this run does is settled before its line is written (a test that sees the line may change the files)
    let refused = read_number(&dir.join("refuse")).is_some_and(|n| (runs as u64) < n);
    let exit_ms = read_number(&dir.join("exit_ms"));
    let pid = std::process::id();
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&record)?;
    writeln!(
        f,
        "pid={pid} edge={port} tunnel={} args={}",
        tunnel.as_deref().unwrap_or("-"),
        args.join(" ")
    )?;
    drop(f);
    if named && tunnel.is_none() {
        log(
            "ERR",
            r#"Couldn't start tunnel error="Provided Tunnel token is not valid.""#,
        );
        std::process::exit(1);
    }
    log(
        "INF",
        &format!(
            "Starting tunnel tunnelID={}",
            tunnel.as_deref().unwrap_or("")
        ),
    );
    if quick.is_some() {
        log(
            "INF",
            "+--------------------------------------------------------------------------------------------+",
        );
        log(
            "INF",
            "|  Your quick Tunnel has been created! Visit it at (it may take some time to be reachable):  |",
        );
        log(
            "INF",
            &format!(
                "|  https://fake-{pid}.trycloudflare.com                                             |"
            ),
        );
        log(
            "INF",
            "+--------------------------------------------------------------------------------------------+",
        );
    }
    if refused {
        log(
            "ERR",
            r#"Register tunnel error from server side error="Unauthorized: Invalid tunnel secret" connIndex=0"#,
        );
        log(
            "ERR",
            r#"Couldn't start tunnel error="Unauthorized: Invalid tunnel secret""#,
        );
        std::process::exit(1);
    }
    for i in 0..2 {
        log(
            "INF",
            &format!(
                "Registered tunnel connection connIndex={i} connection=fake{i} event=0 ip=127.0.0.1 location=fake0{i} protocol=quic"
            ),
        );
    }
    if let Some(ms) = exit_ms {
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            for i in 0..2 {
                log(
                    "ERR",
                    &format!(
                        r#"Serve tunnel error error="the fake edge went away" connIndex={i} event=0"#
                    ),
                );
            }
            std::process::exit(1);
        });
    }
    for stream in edge.incoming() {
        let Ok(stream) = stream else { continue };
        let (dir, quick) = (dir.clone(), quick.clone());
        std::thread::spawn(move || {
            let _ = serve(stream, &dir, quick.as_deref());
        });
    }
    Ok(())
}
