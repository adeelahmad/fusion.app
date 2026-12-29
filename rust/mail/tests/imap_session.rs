//! Drives the real IMAP transport against a small scripted server on loopback.
use anyhow::Result;
use fusion_mail::imap::{
    Credential, Delivery, ImapConfig, Mailbox, MessageSink, SpooledMessage, TlsMode, WatchOptions,
    Watcher, connect, is_dropped,
};
use std::time::Duration;

#[path = "support/fake_server.rs"]
mod fake_server;
use fake_server::{PASSWORD, Shared, TOKEN, USER, serve};

fn config(port: u16, tls: TlsMode) -> ImapConfig {
    ImapConfig {
        host: "127.0.0.1".into(),
        port,
        tls,
        user: USER.into(),
        credential: Credential::Password(PASSWORD.into()),
        mailbox: "INBOX".into(),
        search: None,
        ca_file: None,
        io_timeout: Duration::from_secs(5),
    }
}

#[derive(Default)]
struct Recorder(Vec<(u32, Vec<u8>)>);

impl MessageSink for Recorder {
    fn deliver(&mut self, message: &SpooledMessage) -> Result<Delivery> {
        self.0
            .push((message.uid, fusion_crypt::door::read(&message.path)?));
        Ok(Delivery::default())
    }
}

fn message(subject: &str) -> Vec<u8> {
    format!("From: a@example.com\r\nSubject: {subject}\r\n\r\nhello\r\n").into_bytes()
}

#[test]
fn watcher_fetches_new_messages_over_imap_once_each() {
    let shared = Shared::default();
    shared.lock().unwrap().messages.insert(3, message("three"));
    shared.lock().unwrap().messages.insert(8, message("eight"));
    let port = serve(shared.clone());
    let dir = tempfile::tempdir().unwrap();
    let watcher = Watcher::new(
        "127.0.0.1",
        "user",
        "INBOX",
        WatchOptions {
            state_dir: dir.path().to_path_buf(),
            backfill: true,
            max_message_bytes: 1 << 20,
            max_attempts: 3,
            mark_seen: true,
            move_to: None,
            keep_eml: false,
            senders: Default::default(),
            quiet: true,
        },
    );
    let mut sink = Recorder::default();
    let mut mailbox = connect(&config(port, TlsMode::None)).unwrap();
    let report = watcher.poll_once(&mut mailbox, &mut sink).unwrap();
    assert_eq!(report.delivered, vec![3, 8]);
    assert_eq!(sink.0[0].1, message("three"));

    // `UID 9:*` still matches UID 8 on the server; it must not be delivered twice.
    let again = watcher.poll_once(&mut mailbox, &mut sink).unwrap();
    assert!(again.delivered.is_empty());
    drop(mailbox);

    let commands = shared.lock().unwrap().commands.clone();
    assert!(commands.iter().any(|c| c == "UID FETCH 3 BODY.PEEK[]"));
    assert!(
        commands
            .iter()
            .any(|c| c.starts_with("UID STORE 8 +FLAGS.SILENT (\\Seen)"))
    );
    assert!(
        !commands
            .iter()
            .any(|c| c.contains("BODY[]") && !c.contains("PEEK"))
    );
}

#[test]
fn wrong_password_is_a_login_error() {
    let port = serve(Shared::default());
    let mut cfg = config(port, TlsMode::None);
    cfg.credential = Credential::Password("nope".into());
    let err = connect(&cfg).err().unwrap();
    assert!(format!("{err:#}").contains("IMAP login as user"), "{err:#}");
}

#[test]
fn starttls_refusal_stops_before_sending_credentials() {
    let shared = Shared::default();
    let port = serve(shared.clone());
    assert!(connect(&config(port, TlsMode::StartTls)).is_err());
    let commands = shared.lock().unwrap().commands.clone();
    assert_eq!(commands, vec!["STARTTLS".to_string()]);
}

#[test]
fn xoauth2_logs_in_with_a_token_and_rejects_a_bad_one() {
    let shared = Shared::default();
    let port = serve(shared.clone());
    let mut cfg = config(port, TlsMode::None);
    cfg.credential = Credential::OAuth2Token(TOKEN.into());
    let mut mailbox = connect(&cfg).unwrap();
    use fusion_mail::imap::Mailbox;
    assert_eq!(mailbox.status().unwrap().uid_validity, 42);
    drop(mailbox);
    assert!(
        shared
            .lock()
            .unwrap()
            .commands
            .iter()
            .all(|c| !c.starts_with("LOGIN"))
    );

    cfg.credential = Credential::OAuth2Token("expired".into());
    let err = connect(&cfg).err().unwrap();
    assert!(format!("{err:#}").contains("IMAP login as user"), "{err:#}");
}

#[test]
fn xoauth2_token_file_is_read_on_each_connection() {
    let port = serve(Shared::default());
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("token");
    std::fs::write(&file, "stale\n").unwrap();
    let mut cfg = config(port, TlsMode::None);
    cfg.credential = Credential::OAuth2TokenFile(file.clone());
    assert!(connect(&cfg).is_err());
    std::fs::write(&file, format!("{TOKEN}\n")).unwrap();
    assert!(connect(&cfg).is_ok());
}

/// A TLS server (a self-signed certificate the account trusts by its certificate file), like imap.gmail.com:993.
fn tls_server(shared: Shared, dir: &std::path::Path) -> (u16, std::path::PathBuf) {
    use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
    use std::sync::Arc;
    let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let pem = dir.join("server.pem");
    std::fs::write(&pem, cert.cert.pem()).unwrap();
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()));
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls = Arc::new(
        rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.cert.der().clone()], key)
            .unwrap(),
    );
    let upgrade: fake_server::Upgrade = Arc::new(move |tcp| {
        let conn = rustls::ServerConnection::new(tls.clone()).unwrap();
        Box::new(rustls::StreamOwned::new(conn, tcp))
    });
    (
        fake_server::serve_with(shared, fake_server::Security::Implicit(upgrade)),
        pem,
    )
}

/// The owner's log (2026-12-14): `select mailbox "INBOX": peer closed connection without sending TLS close_notify`.
/// Gmail hung up on the connection while Fusion waited; it's told apart from a refusal, so the account logs in again
/// at once and quietly, and the new connection works.
#[test]
fn a_server_hanging_up_over_tls_is_a_dropped_connection_and_the_next_login_works() {
    let shared = Shared::default();
    shared.lock().unwrap().messages.insert(1, message("one"));
    let dir = tempfile::tempdir().unwrap();
    let (port, pem) = tls_server(shared.clone(), dir.path());
    let mut cfg = config(port, TlsMode::Implicit);
    cfg.ca_file = Some(pem);

    let mut mailbox = connect(&cfg).unwrap();
    mailbox.status().unwrap();
    shared.lock().unwrap().drop_on = Some("SELECT".into());
    let err = mailbox.status().unwrap_err();
    let text = format!("{err:#}");
    assert!(text.contains("select mailbox \"INBOX\""), "{text}");
    assert!(text.contains("close_notify"), "{text}");
    assert!(is_dropped(&err), "{text}");
    drop(mailbox);

    let mut again = connect(&cfg).unwrap();
    assert_eq!(again.status().unwrap().uid_validity, 42);
}

/// A server that closes the connection while Fusion sits in IDLE: a dropped connection too.
#[test]
fn a_server_hanging_up_during_idle_is_a_dropped_connection() {
    let shared = Shared::default();
    shared.lock().unwrap().idle = true;
    let port = serve(shared.clone());
    let mut mailbox = connect(&config(port, TlsMode::None)).unwrap();
    assert!(mailbox.has_idle());
    mailbox.status().unwrap();
    // an ordinary IDLE that times out, then DONE
    mailbox.wait(Duration::from_millis(300)).unwrap();
    mailbox.status().unwrap();
    shared.lock().unwrap().drop_on = Some("IDLE".into());
    let err = mailbox.wait(Duration::from_secs(5)).unwrap_err();
    assert!(is_dropped(&err), "{err:#}");
}

/// A refusal is not a dropped connection: it's warned about and waits, as before.
#[test]
fn a_refusal_is_not_a_dropped_connection() {
    let port = serve(Shared::default());
    let mut cfg = config(port, TlsMode::None);
    cfg.credential = Credential::Password("nope".into());
    let err = connect(&cfg).err().unwrap();
    assert!(!is_dropped(&err), "{err:#}");
    cfg.port = 1;
    let refused = connect(&cfg).err().unwrap();
    assert!(!is_dropped(&refused), "{refused:#}");
}
