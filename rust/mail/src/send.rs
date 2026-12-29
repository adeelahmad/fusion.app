//! An email to yourself: what a workflow or the Make page made, sent from one of the watched accounts to that same
//! account's address, and to nowhere else. There is no way to name another recipient here, on purpose: a workflow
//! that runs by itself must not write to other people in the person's name.
//!
//! The account's own password is used, over TLS, with the provider's server for sending (worked out from the one for
//! reading, or `smtp` when the person gave it).

use std::path::Path;
use std::time::Duration;

use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::transport::smtp::client::{Certificate, Tls, TlsParameters};
use lettre::{Message, SmtpTransport, Transport};

use crate::imap::is_loopback_host;
use crate::settings::{self, Account};

/// The most that goes with one email: what the usual providers take.
pub const MOST_BYTES: usize = 18 << 20;

/// What's sent.
#[derive(Clone, Debug, Default)]
pub struct Letter {
    pub subject: String,
    pub text: String,
    pub files: Vec<Enclosed>,
    /// The same id every time the same thing is sent, so a second try is seen as the first again.
    pub id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Enclosed {
    pub name: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// How the connection is protected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Secure {
    Implicit,
    StartTls,
    /// Only to this computer.
    None,
}

/// The server an account sends through: the one given, else the provider's.
pub fn server(a: &Account) -> (String, u16, Secure) {
    let given = a.smtp.trim();
    let read = a.host.trim().to_ascii_lowercase();
    let (host, port) = if given.is_empty() {
        match read.as_str() {
            "outlook.office365.com" | "imap-mail.outlook.com" => {
                ("smtp.office365.com".to_string(), 587)
            }
            "imap.mail.me.com" => ("smtp.mail.me.com".into(), 587),
            h if h.starts_with("imap.") => (h.replacen("imap.", "smtp.", 1), 465),
            h => (h.to_string(), 465),
        }
    } else {
        match given.rsplit_once(':') {
            Some((h, p)) if !h.contains(':') || h.ends_with(']') => {
                (h.to_string(), p.parse().unwrap_or(465))
            }
            _ => (given.to_string(), 465),
        }
    };
    let secure = if is_loopback_host(&host) && a.tls == "none" {
        Secure::None
    } else if port == 465 {
        Secure::Implicit
    } else {
        Secure::StartTls
    };
    (host, port, secure)
}

/// The account's own address, which is where the email goes.
pub fn address(a: &Account) -> Result<Mailbox, String> {
    a.user.trim().parse().map_err(|_| {
        format!(
            "{} signs in as {:?}, which isn't an email address, so Fusion can't tell where to send.",
            a.label(),
            a.user
        )
    })
}

fn message(a: &Account, l: &Letter) -> Result<Message, String> {
    let to = address(a)?;
    let size: usize = l.files.iter().map(|f| f.bytes.len()).sum();
    if size > MOST_BYTES {
        return Err(format!(
            "What goes with this email is {} MB, and mail servers take about {}. Send it without the file.",
            size >> 20,
            MOST_BYTES >> 20
        ));
    }
    let subject: String = l
        .subject
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(300)
        .collect();
    let mut m = Message::builder()
        .from(Mailbox::new(Some("Fusion".into()), to.email.clone()))
        .to(to)
        .subject(subject.trim());
    if let Some(id) = &l.id {
        m = m.message_id(Some(format!("<{id}@fusion.local>")));
    }
    let made = if l.files.is_empty() {
        m.singlepart(SinglePart::plain(l.text.clone()))
    } else {
        let mut parts = MultiPart::mixed().singlepart(SinglePart::plain(l.text.clone()));
        for f in &l.files {
            let kind = ContentType::parse(&f.mime).unwrap_or(ContentType::TEXT_PLAIN);
            parts = parts.singlepart(Attachment::new(f.name.clone()).body(f.bytes.clone(), kind));
        }
        m.multipart(parts)
    };
    made.map_err(|e| format!("the email can't be written: {e}"))
}

/// The account that sends: the one named, else the first that's on and can.
pub fn account(home: &Path, id: Option<&str>) -> Result<Account, String> {
    let s = settings::load(home);
    match id.map(str::trim).filter(|i| !i.is_empty()) {
        Some(i) => settings::find(&s, i)
            .cloned()
            .ok_or_else(|| format!("there's no email account called {i}")),
        None => s
            .accounts
            .into_iter()
            .find(|a| a.enabled && address(a).is_ok() && settings::has_secret(home, &a.id))
            .ok_or_else(|| {
                "Add an email account in Settings › Email accounts first: Fusion sends from it, to its own address."
                    .to_string()
            }),
    }
}

/// Where an account's mail is handed over: the connection to use, and the server's name.
pub fn transport(home: &Path, a: &Account) -> Result<(SmtpTransport, String), String> {
    let secret = settings::secret(home, &a.id).ok_or_else(|| {
        format!(
            "{} has no password kept. Add it in Settings › Email accounts.",
            a.label()
        )
    })?;
    let secret = match crate::signin::of_handle(&secret) {
        Some((home, id)) => crate::signin::token(&home, &id)?,
        None => secret,
    };
    let (host, port, secure) = server(a);
    let tls = |host: &str| -> Result<TlsParameters, String> {
        let mut p = TlsParameters::builder(host.to_string());
        if let Some(f) = a.ca_file.as_deref().filter(|f| !f.is_empty()) {
            let pem = std::fs::read(f).map_err(|e| format!("the certificates in {f}: {e}"))?;
            // (every certificate in the file, one or many)
            p = p.add_root_certificate(
                Certificate::from_pem(&pem).map_err(|e| format!("the certificates in {f}: {e}"))?,
            );
        }
        p.build().map_err(|e| format!("TLS to {host}: {e}"))
    };
    let how = match secure {
        Secure::Implicit => Tls::Wrapper(tls(&host)?),
        Secure::StartTls => Tls::Required(tls(&host)?),
        Secure::None => Tls::None,
    };
    let by = if a.auth == "oauth2" {
        vec![Mechanism::Xoauth2]
    } else {
        vec![Mechanism::Plain, Mechanism::Login]
    };
    let t = SmtpTransport::builder_dangerous(&host)
        .port(port)
        .tls(how)
        .timeout(Some(Duration::from_secs(60)))
        .credentials(Credentials::new(a.user.trim().to_string(), secret))
        .authentication(by)
        .build();
    Ok((t, host))
}

/// What the server said, in words.
pub fn refusal(host: &str, e: &lettre::transport::smtp::Error) -> String {
    if e.is_permanent() {
        format!("{host} refused the email: {e}. Gmail, iCloud and Yahoo need an app password.")
    } else {
        format!("{host} can't be reached to send: {e}")
    }
}

/// Sends `l` from `a` to `a`'s own address, and says which that is.
pub fn to_yourself(home: &Path, a: &Account, l: &Letter) -> Result<String, String> {
    let email = message(a, l)?;
    let (t, host) = transport(home, a)?;
    t.send(&email).map_err(|e| refusal(&host, &e))?;
    Ok(a.user.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    fn acc(host: &str) -> Account {
        Account {
            id: "me".into(),
            host: host.into(),
            user: "me@example.com".into(),
            ..Account::default()
        }
    }

    #[test]
    fn the_server_for_sending_follows_the_one_for_reading() {
        let of = |h: &str| server(&acc(h));
        assert_eq!(
            of("imap.gmail.com"),
            ("smtp.gmail.com".into(), 465, Secure::Implicit)
        );
        assert_eq!(
            of("outlook.office365.com"),
            ("smtp.office365.com".into(), 587, Secure::StartTls)
        );
        assert_eq!(
            of("mail.example.org"),
            ("mail.example.org".into(), 465, Secure::Implicit)
        );
        let mut a = acc("imap.example.org");
        a.smtp = "send.example.org:587".into();
        assert_eq!(
            server(&a),
            ("send.example.org".into(), 587, Secure::StartTls)
        );
        // without TLS only to this computer
        a.tls = "none".into();
        assert_eq!(server(&a).2, Secure::StartTls);
    }

    #[test]
    fn it_goes_to_your_own_address_with_its_file() {
        let home = tempfile::tempdir().unwrap();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let heard = std::thread::spawn(move || {
            let (s, _) = server.accept().unwrap();
            let mut out = s.try_clone().unwrap();
            let mut said = Vec::new();
            out.write_all(b"220 test\r\n").unwrap();
            let mut body = false;
            for line in BufReader::new(s).lines() {
                let line = line.unwrap();
                said.push(line.clone());
                let answer: &[u8] = match line.as_str() {
                    "." if body => {
                        body = false;
                        b"250 kept\r\n"
                    }
                    _ if body => continue,
                    l if l.starts_with("EHLO") => b"250-test\r\n250 AUTH PLAIN\r\n",
                    l if l.starts_with("AUTH") => b"235 ok\r\n",
                    "DATA" => {
                        body = true;
                        b"354 go\r\n"
                    }
                    "QUIT" => {
                        out.write_all(b"221 bye\r\n").unwrap();
                        break;
                    }
                    _ => b"250 ok\r\n",
                };
                out.write_all(answer).unwrap();
            }
            said
        });
        let mut a = acc("127.0.0.1");
        a.tls = "none".into();
        a.smtp = format!("127.0.0.1:{port}");
        settings::set_secret(home.path(), "me", Some("app password")).unwrap();
        let l = Letter {
            subject: "Your week\r\nBcc: someone@example.org".into(),
            text: "Three things.".into(),
            files: vec![Enclosed {
                name: "week.txt".into(),
                mime: "text/plain".into(),
                bytes: b"file words".to_vec(),
            }],
            id: Some("run-1".into()),
        };
        assert_eq!(to_yourself(home.path(), &a, &l).unwrap(), "me@example.com");
        let said = heard.join().unwrap();
        let to: Vec<&String> = said.iter().filter(|l| l.starts_with("RCPT")).collect();
        assert_eq!(to.len(), 1);
        assert!(to[0].contains("<me@example.com>"));
        assert!(!said.iter().any(|l| l.starts_with("Bcc:")));
        assert!(said.iter().any(|l| l.contains("week.txt")));
        assert!(said.iter().any(|l| l.contains("run-1@fusion.local")));
        let big = Letter {
            files: vec![Enclosed {
                name: "a".into(),
                mime: "text/plain".into(),
                bytes: vec![0; MOST_BYTES + 1],
            }],
            ..Letter::default()
        };
        assert!(to_yourself(home.path(), &a, &big).is_err());
    }
}
