//! Add a phone in one QR (ADR-080, amended 2026-12-14).
//!
//! [`start`] turns the mesh on if it's off, names the phone and opens a small join server of its own on every network
//! interface, on a port the system picks, for one link: `http://<home address>:<port>/join/<token>`. The phone's
//! camera opens that page; it links to Mobile Nebula in the app stores and serves `fusion.yml`, a whole Nebula site
//! (certificate, CA, private key and lighthouse inline) that Mobile Nebula 0.8.1+ imports with Add site › From file.
//!
//! The private key goes over the home network once, in plain HTTP, because the phone can't trust anything of
//! Fusion's yet. So: the token is 128 random bits; the key and certificate are made only when the file is
//! downloaded, and Fusion doesn't keep the key; the link works once and for [`LIFE`] seconds; the server answers
//! nothing but that link and closes once it's used, expired, cancelled or replaced. Settings › Mesh shows when the
//! phone joined, so a download that wasn't the owner's is seen, and the device is revoked in one click.

use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream, UdpSocket};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{Value, json};

use crate::enroll;
use crate::mesh::{self, Device, Done, Problem};

/// How long a link works, in seconds.
pub const LIFE: i64 = 600;

/// Mobile Nebula in the stores (DefinedNet/mobile_nebula's README).
pub const APP_STORE: &str = "https://apps.apple.com/app/mobile-nebula/id1509587936";
pub const PLAY_STORE: &str =
    "https://play.google.com/store/apps/details?id=net.defined.mobile_nebula";

/// The one link there is at a time.
#[derive(Clone, Debug, Default)]
struct Link {
    /// Each new link counts up; a join server whose number isn't the current one stops.
    number: u64,
    token: String,
    name: String,
    url: String,
    expires: i64,
    /// waiting, joined, expired or cancelled
    state: String,
    device: Option<String>,
    joined_at: Option<i64>,
}

static LINK: Mutex<Option<Link>> = Mutex::new(None);

fn with_link<T>(f: impl FnOnce(&mut Option<Link>) -> T) -> T {
    let mut g = LINK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f(&mut g)
}

fn now() -> i64 {
    crate::api::now()
}

/// This computer's address on the home network: the one the system would send from to reach the internet. A UDP
/// "connect" sends nothing; it only picks the route.
pub fn home_address() -> Option<IpAddr> {
    let sock = UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    // TEST-NET-1 (RFC 5737): never answered, only routed
    sock.connect(("192.0.2.1", 9)).ok()?;
    let ip = sock.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

/// The next free default name: Phone, Phone 2, Phone 3...
pub fn next_name(devices: &[Device]) -> String {
    let taken = |n: &str| devices.iter().any(|d| d.name.eq_ignore_ascii_case(n));
    if !taken("Phone") {
        return "Phone".into();
    }
    (2..)
        .map(|i| format!("Phone {i}"))
        .find(|n| !taken(n))
        .unwrap_or_else(|| "Phone".into())
}

fn token() -> Done<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b)
        .map_err(|e| Problem::server(format!("can't make a random link: {e}")))?;
    Ok(hex::encode(b))
}

/// The link as Settings › Mesh shows it.
fn view(l: Option<&Link>, now: i64) -> Done<Value> {
    let Some(l) = l else {
        return Ok(json!({"state": "none"}));
    };
    let waiting = l.state == "waiting" && now < l.expires;
    let state = if l.state == "waiting" && !waiting {
        "expired"
    } else {
        l.state.as_str()
    };
    Ok(json!({
        "state": state,
        "name": l.name,
        "url": if waiting { json!(l.url) } else { Value::Null },
        "qr": if waiting { json!(enroll::qr_svg(&l.url)?) } else { Value::Null },
        "expires": l.expires,
        "seconds_left": (l.expires - now).max(0),
        "device": l.device,
        "joined_at": l.joined_at,
        "app_store": APP_STORE,
        "play_store": PLAY_STORE,
    }))
}

/// `GET /api/mesh/phone`: the link, if there is one.
pub fn status(now: i64) -> Done<Value> {
    with_link(|l| view(l.as_ref(), now))
}

/// `DELETE /api/mesh/phone`: stop the link now (its server closes within a moment).
pub fn cancel(now: i64) -> Done<Value> {
    with_link(|l| {
        if let Some(x) = l.as_mut()
            && x.state == "waiting"
        {
            x.state = "cancelled".into();
        }
        view(l.as_ref(), now)
    })
}

/// `POST /api/mesh/phone`: turn the mesh on if it's off, name the phone (`name`, else Phone, Phone 2...) and open
/// a one-time join link. A link that was still waiting stops.
pub fn start(home: &Path, name: Option<&str>, now: i64) -> Done<Value> {
    let s = mesh::load(home)?;
    if s.ca.is_none() && s.member.is_some() {
        return Err(Problem::bad(
            "This computer is part of another Fusion's mesh. Add the phone on that Fusion instead.",
        ));
    }
    if !s.settings.enabled {
        mesh::enable(home, true, now)?;
    }
    let s = mesh::load(home)?;
    let name = match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => n.to_string(),
        None => next_name(&s.devices),
    };
    let ip = home_address().ok_or_else(|| {
        Problem::server(
            "Fusion couldn't find this computer's address on your home network. Connect to Wi-Fi or a cable, then try again.",
        )
    })?;
    let listener = TcpListener::bind(("0.0.0.0", 0))
        .map_err(|e| Problem::server(format!("Fusion couldn't open the join page: {e}")))?;
    let port = listener
        .local_addr()
        .map_err(|e| Problem::server(format!("Fusion couldn't open the join page: {e}")))?
        .port();
    let token = token()?;
    let host = match ip {
        IpAddr::V4(v4) => format!("{v4}:{port}"),
        IpAddr::V6(v6) => format!("[{v6}]:{port}"),
    };
    let url = format!("http://{host}/join/{token}");
    let number = with_link(|l| {
        let number = l.as_ref().map_or(1, |x| x.number + 1);
        *l = Some(Link {
            number,
            token,
            name,
            url,
            expires: now + LIFE,
            state: "waiting".into(),
            device: None,
            joined_at: None,
        });
        number
    });
    let home = home.to_path_buf();
    std::thread::Builder::new()
        .name("mesh-join".into())
        .spawn(move || serve(&listener, &home, number))
        .map_err(|e| Problem::server(format!("Fusion couldn't open the join page: {e}")))?;
    status(now)
}

/// The link this server is for, while it still waits; None once it's used, expired, cancelled or replaced.
fn live(number: u64) -> Option<Link> {
    with_link(|l| {
        let x = l.as_mut()?;
        if x.number != number || x.state != "waiting" {
            return None;
        }
        if now() >= x.expires {
            x.state = "expired".into();
            return None;
        }
        Some(x.clone())
    })
}

fn serve(listener: &TcpListener, home: &Path, number: u64) {
    if listener.set_nonblocking(true).is_err() {
        return;
    }
    while let Some(link) = live(number) {
        match listener.accept() {
            Ok((stream, _)) => {
                // one at a time, each with short timeouts: a phone asks for two things
                let _ = answer(stream, home, &link);
            }
            Err(_) => std::thread::sleep(Duration::from_millis(150)),
        }
    }
    // the listener drops here: the port closes
}

/// Equal, in time that doesn't depend on where they differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

struct Asked {
    method: String,
    path: String,
    host: Option<String>,
}

fn read_head(stream: &mut TcpStream) -> Option<Asked> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        if buf.len() > 8192 {
            return None;
        }
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_string();
    let path = first.next()?.to_string();
    let host = lines
        .take_while(|l| !l.is_empty())
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("host"))
        .map(|(_, v)| v.trim().to_string());
    Some(Asked { method, path, host })
}

fn send(
    stream: &mut TcpStream,
    status: &str,
    kind: &str,
    extra: &str,
    body: &[u8],
    head_only: bool,
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         Referrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n{extra}\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    if !head_only {
        stream.write_all(body)?;
    }
    stream.flush()
}

const GONE: &str = "This link isn't valid any more. In Fusion, open Settings › Mesh and press Add a phone for a new one.\n";

fn answer(mut stream: TcpStream, home: &Path, link: &Link) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let Some(asked) = read_head(&mut stream) else {
        return Ok(());
    };
    let text = "text/plain; charset=utf-8";
    let head_only = asked.method == "HEAD";
    if asked.method != "GET" && !head_only {
        return send(&mut stream, "405 Method Not Allowed", text, "", b"", false);
    }
    let path = asked.path.split('?').next().unwrap_or_default();
    let rest = path.strip_prefix("/join/").unwrap_or_default();
    let (tok, file) = match rest.split_once('/') {
        Some((t, f)) => (t, Some(f)),
        None => (rest, None),
    };
    if !same(tok, &link.token) {
        return send(
            &mut stream,
            "404 Not Found",
            text,
            "",
            GONE.as_bytes(),
            head_only,
        );
    }
    match file {
        None | Some("") => {
            let page = join_page(link);
            send(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                "Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; img-src data:\r\n",
                page.as_bytes(),
                head_only,
            )
        }
        Some("fusion.yml") if head_only => {
            send(&mut stream, "200 OK", "application/x-yaml", "", b"", true)
        }
        Some("fusion.yml") => match site_file(home, link, asked.host.as_deref()) {
            // used, whether or not the phone got all of it: a new link is one click away
            Ok(yml) => send(
                &mut stream,
                "200 OK",
                "application/x-yaml",
                "Content-Disposition: attachment; filename=\"fusion.yml\"\r\n",
                yml.as_bytes(),
                false,
            ),
            Err(p) => send(
                &mut stream,
                "500 Internal Server Error",
                text,
                "",
                format!("Fusion couldn't make the site file: {}\n", p.message).as_bytes(),
                false,
            ),
        },
        Some(_) => send(
            &mut stream,
            "404 Not Found",
            text,
            "",
            GONE.as_bytes(),
            head_only,
        ),
    }
}

/// Sign the phone (Fusion makes its key) and write its site; marks the link used. The lighthouse is reached at
/// the public addresses set in Settings › Mesh, then at the home address the phone just used.
fn site_file(home: &Path, link: &Link, host: Option<&str>) -> Done<String> {
    // claim the link first, so two downloads at once can't both get a key
    let claimed = with_link(|l| match l.as_mut() {
        Some(x) if x.number == link.number && x.state == "waiting" => {
            x.state = "joining".into();
            true
        }
        _ => false,
    });
    if !claimed {
        return Err(Problem::bad("this link was used already"));
    }
    let made = (|| {
        let s = mesh::load(home)?;
        let name = if s
            .devices
            .iter()
            .any(|d| d.name.eq_ignore_ascii_case(&link.name))
        {
            next_name(&s.devices)
        } else {
            link.name.clone()
        };
        let added = mesh::add_device(home, &name, "phone", None, now())?;
        let s = mesh::load(home)?;
        let mut reach = s.settings.public_addresses.clone();
        for a in enroll::lighthouse_addresses(&s, host)
            .into_iter()
            .chain(home_address().map(|ip| match ip {
                IpAddr::V4(v4) => format!("{v4}:{}", s.settings.port),
                IpAddr::V6(v6) => format!("[{v6}]:{}", s.settings.port),
            }))
        {
            if !reach.contains(&a) {
                reach.push(a);
            }
        }
        let yml = enroll::nebula_config_reaching(
            &s,
            &added.device,
            added.private_key_pem.as_deref(),
            &reach,
        )?;
        Ok::<_, Problem>((added.device.id, yml))
    })();
    with_link(|l| {
        if let Some(x) = l.as_mut()
            && x.number == link.number
        {
            match &made {
                Ok((id, _)) => {
                    x.state = "joined".into();
                    x.device = Some(id.clone());
                    x.joined_at = Some(now());
                }
                // nothing was handed out: the link can be tried again
                Err(_) => x.state = "waiting".into(),
            }
        }
    });
    made.map(|(_, y)| y)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The page the phone's camera opens.
fn join_page(link: &Link) -> String {
    let file = format!("{}/fusion.yml", escape(&link.url));
    let name = escape(&link.name);
    format!(
        r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex">
<title>Join Fusion's mesh</title>
<style>
:root{{color-scheme:light dark;--a:#4f46e5}}
body{{font:17px/1.45 -apple-system,system-ui,sans-serif;margin:0;padding:24px 20px 40px;max-width:520px;margin-inline:auto}}
h1{{font-size:24px;margin:0 0 4px}} p.sub{{margin:0 0 20px;opacity:.75}}
ol{{padding-left:22px}} li{{margin:0 0 18px}}
a.btn{{display:block;text-align:center;padding:14px;border-radius:12px;background:var(--a);color:#fff;text-decoration:none;font-weight:600;margin:8px 0}}
a.alt{{background:transparent;color:var(--a);border:1.5px solid var(--a)}}
.note{{font-size:14px;opacity:.75}}
</style></head><body>
<h1>Join Fusion's mesh</h1>
<p class="sub">This phone will be called <b>{name}</b>. This page works once and for 10 minutes.</p>
<ol>
<li><b>Get Mobile Nebula</b> (free, version 0.8.1 or newer).
<a class="btn alt" href="{APP_STORE}">App Store (iPhone, iPad)</a>
<a class="btn alt" href="{PLAY_STORE}">Google Play (Android)</a>
Already have it? Go to step 2.</li>
<li><b>Download the Fusion site.</b>
<a class="btn" href="{file}" download="fusion.yml">Download Fusion site</a>
<span class="note">It holds this phone's private key: the link stops working once it's downloaded.</span></li>
<li><b>In Mobile Nebula:</b> tap <b>+</b>, then <b>From file</b>, and pick <b>fusion.yml</b>. Type a name, like Fusion, tap <b>Save</b>, turn the site on and allow the VPN.</li>
</ol>
<p class="note">Then open Fusion on this phone at its mesh address, shown in Settings › Mesh on your computer.</p>
</body></html>
"#
    )
}

/// Tests: make the current link's time run out.
#[cfg(test)]
fn run_out() {
    with_link(|l| {
        if let Some(x) = l.as_mut() {
            x.expires = 0;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(port: u16, path: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    fn port_of(url: &str) -> u16 {
        url.split(':')
            .nth(2)
            .unwrap()
            .split('/')
            .next()
            .unwrap()
            .parse()
            .unwrap()
    }

    #[test]
    fn names_count_up() {
        let d = |n: &str| Device {
            name: n.into(),
            ..Device::default()
        };
        assert_eq!(next_name(&[]), "Phone");
        assert_eq!(next_name(&[d("phone")]), "Phone 2");
        assert_eq!(next_name(&[d("Phone"), d("Phone 2")]), "Phone 3");
    }

    #[test]
    fn one_link_once_then_closed() {
        if home_address().is_none() {
            // no network here: start refuses, as the message says
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let now = crate::api::now();
        let v = start(home, None, now).unwrap();
        assert_eq!(v["state"], "waiting");
        assert_eq!(v["name"], "Phone");
        assert!(
            mesh::load(home).unwrap().settings.enabled,
            "the mesh is turned on"
        );
        let url = v["url"].as_str().unwrap().to_string();
        let port = port_of(&url);
        let token = url.rsplit('/').next().unwrap().to_string();

        assert!(get(port, "/join/0000").starts_with("HTTP/1.1 404"));
        assert!(get(port, "/").starts_with("HTTP/1.1 404"));
        let page = get(port, &format!("/join/{token}"));
        assert!(page.starts_with("HTTP/1.1 200"), "{page}");
        assert!(page.contains("fusion.yml") && page.contains(APP_STORE));
        // nothing is made until the file is downloaded
        assert_eq!(mesh::load(home).unwrap().devices.len(), 1);

        let yml = get(port, &format!("/join/{token}/fusion.yml"));
        assert!(yml.starts_with("HTTP/1.1 200"), "{yml}");
        assert!(yml.contains("attachment; filename=\"fusion.yml\""));
        assert!(yml.contains("  key: |\n") && yml.contains("PRIVATE KEY"));
        assert!(yml.contains("  ca: |\n") && yml.contains("  cert: |\n"));
        assert!(yml.contains(":4242\""), "a lighthouse address: {yml}");
        let s = mesh::load(home).unwrap();
        assert_eq!(s.devices.len(), 2);
        assert!(
            s.devices
                .iter()
                .any(|d| d.name == "Phone" && d.kind == "phone")
        );

        let st = status(crate::api::now()).unwrap();
        assert_eq!(st["state"], "joined");
        assert!(st["url"].is_null());
        // used: the server stops answering
        std::thread::sleep(Duration::from_millis(600));
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err());

        // a link whose time ran out answers nothing and closes
        let v = start(home, None, crate::api::now()).unwrap();
        assert_eq!(v["name"], "Phone 2");
        let port = port_of(v["url"].as_str().unwrap());
        run_out();
        assert_eq!(status(crate::api::now()).unwrap()["state"], "expired");
        std::thread::sleep(Duration::from_millis(600));
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
        assert_eq!(mesh::load(home).unwrap().devices.len(), 2);

        // a second link, cancelled, closes too
        let v = start(home, Some("Sam's phone"), crate::api::now()).unwrap();
        assert_eq!(v["name"], "Sam's phone");
        let port = port_of(v["url"].as_str().unwrap());
        assert_eq!(cancel(crate::api::now()).unwrap()["state"], "cancelled");
        std::thread::sleep(Duration::from_millis(600));
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
    }
}
