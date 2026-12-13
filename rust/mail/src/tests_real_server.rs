//! Against a real IMAP server (Dovecot or any other), with an invented mailbox: skipped unless
//! `FUSION_TEST_IMAP` is set, as `host:implicit-port:starttls-port:user:password:ca.pem` (a CA file for a
//! server with a self-signed certificate). What the scripted server in `tests.rs` can't show: real TLS, both
//! ways (from the first byte and STARTTLS), a certificate refused when it isn't trusted, IDLE waking when mail
//! comes, UIDs as a real server hands them out, and marking read and moving on the server.
//!
//! ```sh
//! FUSION_TEST_IMAP='localhost:10993:10143:ada@example.test:invented-pass:/path/cert.pem' \
//!   cargo test --release tests_real_server -- --nocapture
//! ```

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::imap::{Credential, ImapConfig, Mailbox, TlsMode, connect};

struct Real {
    host: String,
    implicit: u16,
    starttls: u16,
    user: String,
    password: String,
    ca: String,
}

/// The tests share one real mailbox, so they take turns (one's new mail would be another's surprise).
static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn real() -> Option<Real> {
    let v = std::env::var("FUSION_TEST_IMAP").ok()?;
    let p: Vec<&str> = v.splitn(6, ':').collect();
    if p.len() != 6 {
        eprintln!("FUSION_TEST_IMAP must be host:implicit-port:starttls-port:user:password:ca.pem");
        return None;
    }
    Some(Real {
        host: p[0].into(),
        implicit: p[1].parse().ok()?,
        starttls: p[2].parse().ok()?,
        user: p[3].into(),
        password: p[4].into(),
        ca: p[5].into(),
    })
}

fn config(r: &Real, tls: TlsMode, mailbox: &str, ca: bool) -> ImapConfig {
    ImapConfig {
        host: r.host.clone(),
        port: if tls == TlsMode::Implicit {
            r.implicit
        } else {
            r.starttls
        },
        tls,
        user: r.user.clone(),
        credential: Credential::Password(r.password.clone()),
        mailbox: mailbox.into(),
        search: None,
        ca_file: ca.then(|| r.ca.clone().into()),
        io_timeout: Duration::from_secs(20),
    }
}

fn message(n: u32, subject: &str) -> Vec<u8> {
    format!(
        "From: \"Ada Lovelace\" <ada@example.com>\r\nTo: charles@example.com\r\nSubject: {subject}\r\n\
         Date: Mon, 5 Oct 2026 09:30:00 +0000\r\nMessage-ID: <real-{n}-{}@example.com>\r\n\r\nBody {n}.\r\n",
        std::process::id()
    )
    .into_bytes()
}

#[test]
fn both_tls_ways_log_in_and_an_untrusted_certificate_is_refused() {
    let Some(r) = real() else { return };
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for tls in [TlsMode::Implicit, TlsMode::StartTls] {
        let mut mb =
            connect(&config(&r, tls, "INBOX", true)).unwrap_or_else(|e| panic!("{tls:?}: {e:#}"));
        let st = mb.status().unwrap();
        assert!(st.uid_validity > 0, "{tls:?}");
        assert!(mb.has_idle(), "Dovecot offers IDLE");
        // a self-signed certificate the system doesn't trust is refused, saying so
        let err = connect(&config(&r, tls, "INBOX", false))
            .err()
            .unwrap_or_else(|| panic!("{tls:?} trusted a certificate nobody vouched for"));
        let text = format!("{err:#}");
        assert!(
            text.contains("certificate")
                || text.contains("Certificate")
                || text.contains("UnknownIssuer"),
            "{tls:?}: {text}"
        );
    }
    // a wrong password is a login failure
    let mut bad = config(&r, TlsMode::Implicit, "INBOX", true);
    bad.credential = Credential::Password("not-it".into());
    let err = format!("{:#}", connect(&bad).err().expect("wrong password let in"));
    assert!(err.contains("login"), "{err}");
}

#[test]
fn idle_wakes_when_mail_comes() {
    let Some(r) = real() else { return };
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let folder = "INBOX".to_string();
    let mut watcher = connect(&config(&r, TlsMode::Implicit, &folder, true)).unwrap();
    watcher.status().unwrap();
    let cfg = config(&r, TlsMode::StartTls, &folder, true);
    let sender = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1500));
        let mut other = connect(&cfg).unwrap();
        other.append(&message(1, "idle wake")).unwrap();
    });
    let started = Instant::now();
    watcher.wait(Duration::from_secs(25)).unwrap();
    let waited = started.elapsed();
    sender.join().unwrap();
    assert!(
        waited < Duration::from_secs(10) && waited >= Duration::from_millis(1000),
        "IDLE returned after {waited:?}"
    );
}

/// The whole account through `/api/mail`: set up with the CA file, mail already there left alone, new mail
/// taken once each with the UIDs the server gave, marked read and moved when asked, on the server itself.
#[test]
fn an_account_on_a_real_server_takes_new_mail_once() {
    let Some(r) = real() else { return };
    let _turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let d = super::tests::dir("real");
    let (_home, api) = super::tests::fixture(&d);

    // something already in the box, before the account exists: left alone (no backfill)
    let mut other = connect(&config(&r, TlsMode::Implicit, "INBOX", true)).unwrap();
    other.append(&message(10, "already there")).unwrap();
    let before = other.status().unwrap();

    let (status, added) = super::tests::call(
        &api,
        "POST /api/mail/accounts",
        &[],
        json!({"id": "real", "host": r.host, "port": r.implicit, "tls": "implicit", "user": r.user,
               "secret": r.password, "ca_file": r.ca, "mark_seen": true, "move_to": "Taken",
               "flows": {"transcription": false}}),
    );
    assert_eq!(status, 200, "{added}");
    assert_eq!(added["test"]["ok"], json!(true), "{added}");

    let look = |api| {
        let (s, v) = super::tests::call(
            api,
            "POST /api/mail/accounts/{id}/look",
            &[("id", "real")],
            Value::Null,
        );
        assert_eq!(s, 200, "{v}");
        v["taken"].as_i64().unwrap_or(-1)
    };
    assert_eq!(look(&api), 0, "mail from before the account was taken");

    other.append(&message(11, "first new")).unwrap();
    other.append(&message(12, "second new")).unwrap();
    assert_eq!(look(&api), 2);
    assert_eq!(look(&api), 0, "taken twice");

    let st = api.store().unwrap();
    let rows = fusion_reads::db::all(
        &st,
        "SELECT url FROM resources WHERE watch_path = 'imap:real' ORDER BY id",
        &[],
    )
    .unwrap();
    let urls: Vec<String> = rows
        .iter()
        .map(|row| fusion_reads::db::at(row, "url").to_str())
        .collect();
    let next = before.uid_next.unwrap_or(0);
    assert_eq!(urls.len(), 2, "{urls:?}");
    for (i, url) in urls.iter().enumerate() {
        let want = format!(
            ";UIDVALIDITY={}/;UID={}",
            before.uid_validity,
            next + i as u32
        );
        assert!(url.ends_with(&want), "{url} lacks {want}");
    }

    // on the server: the two new ones moved to Taken (and read); the old one still in INBOX
    let mut taken = connect(&config(&r, TlsMode::Implicit, "Taken", true)).unwrap();
    taken.status().unwrap();
    let in_taken = taken.uids_after(0).unwrap();
    assert!(in_taken.len() >= 2, "{in_taken:?}");
    let mut inbox = connect(&config(&r, TlsMode::Implicit, "INBOX", true)).unwrap();
    inbox.status().unwrap();
    let left = inbox.uids_after(next.saturating_sub(1)).unwrap();
    assert!(left.is_empty(), "new mail not moved: {left:?}");
}
