use super::config::{Credential, ImapConfig, TlsMode};
use super::watcher::{Mailbox, MailboxStatus};
use anyhow::{Context, Result, anyhow, bail};
use imap::extensions::idle::{SetReadTimeout, stop_on_any};
use rustls::pki_types::{CertificateDer, ServerName, pem::PemObject};
use std::{
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs},
    path::Path,
    sync::Arc,
    time::Duration,
};

type TlsStream = rustls::StreamOwned<rustls::ClientConnection, TcpStream>;

/// A plain or TLS socket that never blocks forever: clearing the read timeout (as
/// IDLE does when it finishes) restores the configured I/O timeout instead.
pub struct ImapStream {
    inner: Inner,
    io_timeout: Duration,
}

enum Inner {
    Plain(TcpStream),
    Tls(Box<TlsStream>),
}

impl ImapStream {
    fn tcp(&self) -> &TcpStream {
        match &self.inner {
            Inner::Plain(tcp) => tcp,
            Inner::Tls(tls) => &tls.sock,
        }
    }
}

impl Read for ImapStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match &mut self.inner {
            Inner::Plain(s) => s.read(buf),
            Inner::Tls(s) => s.read(buf),
        }
    }
}

impl Write for ImapStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match &mut self.inner {
            Inner::Plain(s) => s.write(buf),
            Inner::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match &mut self.inner {
            Inner::Plain(s) => s.flush(),
            Inner::Tls(s) => s.flush(),
        }
    }
}

impl SetReadTimeout for ImapStream {
    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> imap::Result<()> {
        self.tcp()
            .set_read_timeout(Some(timeout.unwrap_or(self.io_timeout)))
            .map_err(imap::Error::Io)
    }
}

/// A logged-in IMAP session watching one mailbox.
pub struct ImapMailbox {
    session: imap::Session<ImapStream>,
    mailbox: String,
    search: Option<String>,
    idle: bool,
    can_move: bool,
    uidplus: bool,
}

impl ImapMailbox {
    /// The account's folders (its labels, on Gmail) that can be opened, as the server names them.
    pub fn folders(&mut self) -> Result<Vec<Folder>> {
        let names = self
            .session
            .list(Some(""), Some("*"))
            .context("list the account's folders")?;
        let mut out: Vec<Folder> = names
            .iter()
            .filter(|n| {
                !n.attributes().iter().any(|a| {
                    matches!(a, imap_proto::NameAttribute::NoSelect)
                        || format!("{a:?}").contains("NonExistent")
                })
            })
            .map(|n| Folder {
                name: n.name().to_string(),
                shown: utf7(n.name()),
                special: n.attributes().iter().find_map(special),
            })
            .collect();
        out.sort_by_key(|f| {
            (
                !f.name.eq_ignore_ascii_case("INBOX"),
                f.shown.to_lowercase(),
            )
        });
        Ok(out)
    }

    /// Whether the server tells of new mail as it comes (IDLE); else [`Mailbox::wait`] only sleeps.
    pub fn has_idle(&self) -> bool {
        self.idle
    }
}

/// A folder of an account.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Folder {
    /// As the server names it, which is what it's opened by.
    pub name: String,
    /// The same in plain letters (IMAP writes others in its own UTF-7).
    pub shown: String,
    /// What it's for, when the server says (RFC 6154).
    pub special: Option<&'static str>,
}

fn special(a: &imap_proto::NameAttribute<'_>) -> Option<&'static str> {
    use imap_proto::NameAttribute as A;
    Some(match a {
        A::All => "all",
        A::Archive => "archive",
        A::Drafts => "drafts",
        A::Flagged => "flagged",
        A::Junk => "junk",
        A::Sent => "sent",
        A::Trash => "trash",
        _ => return None,
    })
}

/// IMAP's modified UTF-7 (RFC 3501, 5.1.3) read: `&-` is `&`, `&<base64 of UTF-16>-` the letters. A name that isn't
/// good UTF-7 is left as it is.
pub fn utf7(name: &str) -> String {
    fn letters(b64: &str) -> Option<String> {
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+,";
        let (mut bits, mut have, mut bytes) = (0u32, 0, Vec::new());
        for c in b64.bytes() {
            let v = ALPHABET.iter().position(|a| *a == c)?;
            bits = (bits << 6) | u32::try_from(v).ok()?;
            have += 6;
            if have >= 8 {
                have -= 8;
                bytes.push(u8::try_from((bits >> have) & 0xff).ok()?);
            }
        }
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| u16::from_be_bytes(*p))
            .collect();
        String::from_utf16(&units).ok()
    }
    let mut out = String::new();
    let mut rest = name;
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        let Some((code, more)) = after.split_once('-') else {
            return name.to_string();
        };
        if code.is_empty() {
            out.push('&');
        } else {
            match letters(code) {
                Some(l) => out.push_str(&l),
                None => return name.to_string(),
            }
        }
        rest = more;
    }
    out.push_str(rest);
    out
}

/// Connect, secure, log in and probe server capabilities.
pub fn connect(config: &ImapConfig) -> Result<ImapMailbox> {
    config.validate()?;
    let tcp = open_tcp(&config.host, config.port, config.io_timeout)?;
    let tls = || tls_config(config.ca_file.as_deref());
    let stream = |inner| ImapStream {
        inner,
        io_timeout: config.io_timeout,
    };
    let client = match config.tls {
        TlsMode::None => {
            let mut client = imap::Client::new(stream(Inner::Plain(tcp)));
            client.read_greeting().context("read IMAP greeting")?;
            client
        }
        TlsMode::Implicit => {
            let mut client =
                imap::Client::new(stream(Inner::Tls(handshake(tcp, &config.host, tls()?)?)));
            client.read_greeting().context("read IMAP greeting")?;
            client
        }
        TlsMode::StartTls => {
            let tcp = starttls(tcp).with_context(|| format!("STARTTLS with {}", config.host))?;
            // The greeting was consumed before the upgrade; none follows the handshake.
            imap::Client::new(stream(Inner::Tls(handshake(tcp, &config.host, tls()?)?)))
        }
    };
    let secret = config.credential.secret()?;
    let login = match config.credential {
        Credential::Password(_) => client.login(&config.user, &secret),
        Credential::OAuth2Token(_) | Credential::OAuth2TokenFile(_) | Credential::SignIn { .. } => {
            client.authenticate(
                "XOAUTH2",
                &XOAuth2 {
                    user: &config.user,
                    token: &secret,
                },
            )
        }
    };
    let mut session = login
        .map_err(|(e, _)| anyhow!(e))
        .with_context(|| format!("IMAP login as {} on {}", config.user, config.host))?;
    let caps = session.capabilities().context("IMAP CAPABILITY")?;
    Ok(ImapMailbox {
        idle: caps.has_str("IDLE"),
        can_move: caps.has_str("MOVE"),
        uidplus: caps.has_str("UIDPLUS"),
        session,
        mailbox: config.mailbox.clone(),
        search: config.search.clone(),
    })
}

/// SASL XOAUTH2 as used by Gmail and Microsoft 365.
struct XOAuth2<'a> {
    user: &'a str,
    token: &'a str,
}

impl imap::Authenticator for XOAuth2<'_> {
    type Response = String;

    fn process(&self, challenge: &[u8]) -> String {
        if challenge.is_empty() {
            format!("user={}\x01auth=Bearer {}\x01\x01", self.user, self.token)
        } else {
            // A non-empty challenge carries the server's JSON error; an empty reply
            // ends the exchange so the server can send its tagged NO.
            String::new()
        }
    }
}

fn open_tcp(host: &str, port: u16, timeout: Duration) -> Result<TcpStream> {
    let addrs = (host, port)
        .to_socket_addrs()
        .with_context(|| format!("resolve {host}"))?;
    let mut last = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(tcp) => {
                tcp.set_read_timeout(Some(timeout))?;
                tcp.set_write_timeout(Some(timeout))?;
                keep_alive(&tcp);
                return Ok(tcp);
            }
            Err(e) => last = Some(e),
        }
    }
    Err(match last {
        Some(e) => anyhow!(e).context(format!("connect to {host}:{port}")),
        None => anyhow!("{host} resolved to no addresses"),
    })
}

/// TCP keepalive probes on a connection that sits quiet in IDLE for minutes, so a home router or firewall that forgets
/// quiet connections keeps this one, and a server that went away is noticed (2026-12-14: Gmail's connection was found
/// closed only at the next SELECT). Best effort: a system that refuses it still works, as before.
fn keep_alive(tcp: &TcpStream) {
    let probes = socket2::TcpKeepalive::new()
        .with_time(Duration::from_secs(60))
        .with_interval(Duration::from_secs(20));
    let _ = socket2::SockRef::from(tcp).set_tcp_keepalive(&probes);
}

/// Whether an error says the connection itself is gone (the server hung up, with or without TLS's close_notify, said
/// BYE, reset it, or stopped answering), as against a refusal (a wrong password, a folder that isn't there). A
/// connection that's gone is opened again; Gmail and home routers close connections that sit in IDLE, and a computer
/// that slept wakes with a dead one.
pub fn is_dropped(e: &anyhow::Error) -> bool {
    fn io(e: &std::io::Error) -> bool {
        use std::io::ErrorKind::*;
        matches!(
            e.kind(),
            UnexpectedEof
                | ConnectionReset
                | ConnectionAborted
                | BrokenPipe
                | NotConnected
                | TimedOut
                | WouldBlock
        )
    }
    e.chain().any(|c| {
        if let Some(err) = c.downcast_ref::<imap::Error>() {
            return match err {
                imap::Error::ConnectionLost | imap::Error::Bye(_) => true,
                imap::Error::Io(e) => io(e),
                _ => false,
            };
        }
        c.downcast_ref::<std::io::Error>().is_some_and(io)
    })
}

/// Run the plaintext half of STARTTLS by hand: greeting, `STARTTLS`, tagged `OK`.
/// Reading byte by byte guarantees nothing past the `OK` line is buffered, so the TLS
/// handshake starts on a clean socket.
fn starttls(mut tcp: TcpStream) -> Result<TcpStream> {
    let greeting = read_line(&mut tcp)?;
    if !greeting.starts_with("* OK") {
        bail!("unexpected greeting: {}", greeting.trim_end());
    }
    tcp.write_all(b"s0 STARTTLS\r\n")?;
    loop {
        let line = read_line(&mut tcp)?;
        if line.starts_with("* ") {
            continue;
        }
        if line.starts_with("s0 OK") {
            return Ok(tcp);
        }
        bail!("server refused STARTTLS: {}", line.trim_end());
    }
}

fn read_line(tcp: &mut TcpStream) -> Result<String> {
    const MAX_LINE: usize = 8192;
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while !line.ends_with(b"\n") {
        if tcp.read(&mut byte)? == 0 {
            bail!("connection closed");
        }
        line.push(byte[0]);
        if line.len() > MAX_LINE {
            bail!("response line longer than {MAX_LINE} bytes");
        }
    }
    Ok(String::from_utf8_lossy(&line).into_owned())
}

fn tls_config(ca_file: Option<&Path>) -> Result<Arc<rustls::ClientConfig>> {
    let mut roots = rustls::RootCertStore::empty();
    roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    let mut pinned = Vec::new();
    if let Some(path) = ca_file {
        for cert in CertificateDer::pem_file_iter(path)
            .with_context(|| format!("read the certificate file {}", path.display()))?
        {
            let cert =
                cert.with_context(|| format!("parse the certificate file {}", path.display()))?;
            pinned.push(cert.clone());
            roots
                .add(cert)
                .with_context(|| format!("trust the certificate file {}", path.display()))?;
        }
    }
    if roots.is_empty() {
        bail!(
            "no trusted root certificates found on this computer; give the account a certificate file"
        );
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?;
    if pinned.is_empty() {
        return Ok(Arc::new(
            builder.with_root_certificates(roots).with_no_client_auth(),
        ));
    }
    let inner =
        rustls::client::WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider)
            .build()
            .context("set up certificate checks")?;
    Ok(Arc::new(
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pinned { inner, pinned }))
            .with_no_client_auth(),
    ))
}

/// The usual checks, and besides them the server's own certificate when it's one the account's certificate file
/// holds, exactly (2026-12-08). A server of your own often has a self-signed certificate made with
/// `openssl req -x509`, which marks it a CA; the usual checks refuse a CA as a server's certificate
/// (`CaUsedAsEndEntity`), so the file the owner gave for it wouldn't do. Only the very certificate in the file is
/// taken this way, and the handshake's signatures are still checked against it.
#[derive(Debug)]
struct Pinned {
    inner: Arc<rustls::client::WebPkiServerVerifier>,
    pinned: Vec<CertificateDer<'static>>,
}

impl rustls::client::danger::ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: rustls::pki_types::UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        match self.inner.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        ) {
            Ok(v) => Ok(v),
            Err(_)
                if self
                    .pinned
                    .iter()
                    .any(|p| p.as_ref() == end_entity.as_ref()) =>
            {
                Ok(rustls::client::danger::ServerCertVerified::assertion())
            }
            Err(e) => Err(e),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

/// What's wrong with a server's certificate, in words, when that's why a connection failed.
fn vouched(e: &std::io::Error) -> Option<&'static str> {
    use rustls::CertificateError as C;
    let rustls::Error::InvalidCertificate(why) = e.get_ref()?.downcast_ref::<rustls::Error>()?
    else {
        return None;
    };
    Some(match why {
        C::UnknownIssuer => {
            "isn't one this computer trusts. If the server is your own, give its certificate file under \
             \"Server and password\". If it isn't, don't go on: somebody may be in between."
        }
        C::Expired | C::ExpiredContext { .. } => {
            "has run out. Whoever runs the server has to renew it."
        }
        C::NotValidForName | C::NotValidForNameContext { .. } => {
            "is for another name. Check the server's name."
        }
        _ => return None,
    })
}

/// Complete the handshake up front so certificate problems surface as connection errors.
fn handshake(
    tcp: TcpStream,
    host: &str,
    config: Arc<rustls::ClientConfig>,
) -> Result<Box<TlsStream>> {
    let name = ServerName::try_from(host.to_string())
        .with_context(|| format!("{host} is not a valid TLS server name"))?;
    let conn = rustls::ClientConnection::new(config, name)?;
    let mut tls = Box::new(rustls::StreamOwned::new(conn, tcp));
    while tls.conn.is_handshaking() {
        tls.conn
            .complete_io(&mut tls.sock)
            .map_err(|e| match vouched(&e) {
                Some(why) => anyhow!("{host}'s certificate {why}"),
                None => anyhow::Error::new(e).context(format!("TLS handshake with {host}")),
            })?;
    }
    Ok(tls)
}

impl ImapMailbox {
    /// Put a message in the watched folder, as another mail client would (the real-server test only).
    #[cfg(test)]
    pub(crate) fn append(&mut self, raw: &[u8]) -> Result<()> {
        self.session
            .append(&self.mailbox, raw)
            .finish()
            .context("IMAP APPEND")?;
        Ok(())
    }

    /// `put` a message in `folder`, making the folder when it isn't there.
    fn put_in_folder(
        &mut self,
        folder: &str,
        put: impl Fn(&mut imap::Session<ImapStream>) -> imap::Result<()>,
    ) -> Result<()> {
        if let Err(e) = put(&mut self.session) {
            let text = e.to_string();
            if !(text.contains("TRYCREATE") || text.contains("exist")) {
                return Err(e.into());
            }
            self.session
                .create(folder)
                .with_context(|| format!("make the folder {folder:?}"))?;
            put(&mut self.session)?;
        }
        Ok(())
    }
}

/// A folder as it's opened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Opened {
    pub uid_validity: u32,
    pub uid_next: Option<u32>,
    pub messages: u32,
    pub unseen: Option<u32>,
}

/// A message's marks on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub uid: u32,
    pub read: bool,
    pub starred: bool,
    /// Marked to be removed: as good as gone.
    pub deleted: bool,
}

/// Enough of a message to know whether it's here already.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    pub uid: u32,
    pub size: u64,
    /// Its From, Subject and Message-ID headers.
    pub headers: Vec<u8>,
}

/// What a mail client asks of the server beyond watching one folder ([`Mailbox`]): any folder opened, its messages'
/// marks read and changed, messages moved and put there. Folders are named as the server names them. Tests have an
/// account in memory.
pub trait Server {
    fn list(&mut self) -> Result<Vec<Folder>>;
    /// How a folder stands, without opening it.
    fn look(&mut self, folder: &str) -> Result<Opened>;
    fn open(&mut self, folder: &str) -> Result<Opened>;
    /// The open folder's messages from `first` on, and their marks.
    fn marks(&mut self, first: u32) -> Result<Vec<Seen>>;
    fn heads(&mut self, uids: &[u32]) -> Result<Vec<Head>>;
    /// The whole message, without marking it read.
    fn message(&mut self, uid: u32) -> Result<Option<Vec<u8>>>;
    /// Where the open folder has the message with this Message-ID (the newest, when it's there twice).
    fn find(&mut self, message_id: &str) -> Result<Option<u32>>;
    /// `mark` (`\\Seen`, `\\Flagged`) set or taken off.
    fn mark(&mut self, uid: u32, mark: &str, on: bool) -> Result<()>;
    fn put_in(&mut self, uid: u32, folder: &str) -> Result<()>;
    /// Removed from the open folder for good.
    fn remove(&mut self, uid: u32) -> Result<()>;
    /// A sent message kept in `folder`, read.
    fn keep(&mut self, folder: &str, raw: &[u8]) -> Result<()>;
}

impl Server for ImapMailbox {
    fn list(&mut self) -> Result<Vec<Folder>> {
        self.folders()
    }

    fn look(&mut self, folder: &str) -> Result<Opened> {
        let m = self
            .session
            .status(folder, "(MESSAGES UIDNEXT UIDVALIDITY UNSEEN)")
            .with_context(|| format!("look at {folder:?}"))?;
        Ok(Opened {
            uid_validity: m.uid_validity.unwrap_or(0),
            uid_next: m.uid_next,
            messages: m.exists,
            unseen: m.unseen,
        })
    }

    fn open(&mut self, folder: &str) -> Result<Opened> {
        let m = self
            .session
            .select(folder)
            .with_context(|| format!("open {folder:?}"))?;
        Ok(Opened {
            uid_validity: m
                .uid_validity
                .context("server did not report UIDVALIDITY")?,
            uid_next: m.uid_next,
            messages: m.exists,
            unseen: None,
        })
    }

    fn marks(&mut self, first: u32) -> Result<Vec<Seen>> {
        let got = self
            .session
            .uid_fetch(format!("{}:*", first.max(1)), "FLAGS")
            .context("read the messages' marks")?;
        Ok(got
            .iter()
            .filter_map(|f| {
                let uid = f.uid.filter(|u| *u >= first)?;
                let has = |x: &imap::types::Flag<'_>| f.flags().contains(x);
                Some(Seen {
                    uid,
                    read: has(&imap::types::Flag::Seen),
                    starred: has(&imap::types::Flag::Flagged),
                    deleted: has(&imap::types::Flag::Deleted),
                })
            })
            .collect())
    }

    fn heads(&mut self, uids: &[u32]) -> Result<Vec<Head>> {
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let set: Vec<String> = uids.iter().map(u32::to_string).collect();
        let got = self
            .session
            .uid_fetch(
                set.join(","),
                "(RFC822.SIZE BODY.PEEK[HEADER.FIELDS (MESSAGE-ID FROM SUBJECT)])",
            )
            .context("read the messages' headers")?;
        Ok(got
            .iter()
            .filter_map(|f| {
                Some(Head {
                    uid: f.uid?,
                    size: f.size.map_or(0, u64::from),
                    headers: f.header().unwrap_or_default().to_vec(),
                })
            })
            .collect())
    }

    fn message(&mut self, uid: u32) -> Result<Option<Vec<u8>>> {
        Mailbox::fetch(self, uid)
    }

    fn find(&mut self, message_id: &str) -> Result<Option<u32>> {
        let id: String = message_id
            .chars()
            .filter(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\\' | '<' | '>'))
            .collect();
        if id.is_empty() {
            return Ok(None);
        }
        let got = self
            .session
            .uid_search(format!("HEADER MESSAGE-ID \"<{id}>\""))
            .context("find a message by its Message-ID")?;
        Ok(got.into_iter().max())
    }

    fn mark(&mut self, uid: u32, mark: &str, on: bool) -> Result<()> {
        let sign = if on { '+' } else { '-' };
        self.session
            .uid_store(uid.to_string(), format!("{sign}FLAGS.SILENT ({mark})"))?;
        Ok(())
    }

    fn put_in(&mut self, uid: u32, folder: &str) -> Result<()> {
        Mailbox::move_to(self, uid, folder)
    }

    fn remove(&mut self, uid: u32) -> Result<()> {
        self.session
            .uid_store(uid.to_string(), "+FLAGS.SILENT (\\Deleted)")?;
        if self.uidplus {
            self.session.uid_expunge(uid.to_string())?;
        }
        Ok(())
    }

    fn keep(&mut self, folder: &str, raw: &[u8]) -> Result<()> {
        self.put_in_folder(folder, |s| {
            s.append(folder, raw)
                .flag(imap::types::Flag::Seen)
                .finish()
                .map(|_| ())
        })
        .with_context(|| format!("keep the sent message in {folder:?}"))
    }
}

impl Mailbox for ImapMailbox {
    fn status(&mut self) -> Result<MailboxStatus> {
        let selected = self
            .session
            .select(&self.mailbox)
            .with_context(|| format!("select mailbox {:?}", self.mailbox))?;
        Ok(MailboxStatus {
            uid_validity: selected
                .uid_validity
                .context("server did not report UIDVALIDITY")?,
            uid_next: selected.uid_next,
        })
    }

    fn uids_after(&mut self, last_uid: u32) -> Result<Vec<u32>> {
        let mut query = format!("UID {}:*", last_uid.saturating_add(1));
        if let Some(search) = &self.search {
            query.push(' ');
            query.push_str(search);
        }
        let found = self
            .session
            .uid_search(&query)
            .with_context(|| format!("UID SEARCH {query}"))?;
        // `n:*` always matches the highest UID, even when it is below n.
        let mut uids: Vec<u32> = found.into_iter().filter(|uid| *uid > last_uid).collect();
        uids.sort_unstable();
        Ok(uids)
    }

    fn size(&mut self, uid: u32) -> Result<Option<u64>> {
        let fetches = self
            .session
            .uid_fetch(uid.to_string(), "RFC822.SIZE")
            .with_context(|| format!("fetch size of uid {uid}"))?;
        Ok(fetches
            .iter()
            .find(|f| f.uid == Some(uid))
            .map(|f| f.size.map_or(0, u64::from)))
    }

    fn fetch(&mut self, uid: u32) -> Result<Option<Vec<u8>>> {
        let fetches = self
            .session
            .uid_fetch(uid.to_string(), "BODY.PEEK[]")
            .with_context(|| format!("fetch uid {uid}"))?;
        Ok(fetches
            .iter()
            .find(|f| f.uid == Some(uid))
            .and_then(|f| f.body())
            .map(<[u8]>::to_vec))
    }

    fn mark_seen(&mut self, uid: u32) -> Result<()> {
        self.session
            .uid_store(uid.to_string(), "+FLAGS.SILENT (\\Seen)")
            .with_context(|| format!("mark uid {uid} seen"))?;
        Ok(())
    }

    fn move_to(&mut self, uid: u32, folder: &str) -> Result<()> {
        let set = uid.to_string();
        // a folder that isn't there yet is made, once (RFC 3501's [TRYCREATE]; found against Dovecot, 2026-12-08)
        let can_move = self.can_move;
        self.put_in_folder(folder, |s| {
            if can_move {
                s.uid_mv(&set, folder)
            } else {
                s.uid_copy(&set, folder)
            }
        })?;
        if self.can_move {
            return Ok(());
        }
        self.session.uid_store(&set, "+FLAGS.SILENT (\\Deleted)")?;
        // Without UIDPLUS, a plain EXPUNGE could remove other clients' deleted mail,
        // so the original stays flagged \Deleted until the user's client expunges it.
        if self.uidplus {
            self.session.uid_expunge(&set)?;
        }
        Ok(())
    }

    fn wait(&mut self, timeout: Duration) -> Result<()> {
        if self.idle {
            self.session
                .idle()
                .timeout(timeout)
                .keepalive(false)
                .wait_while(stop_on_any)
                .context("IMAP IDLE")?;
        } else {
            std::thread::sleep(timeout);
        }
        Ok(())
    }
}

impl Drop for ImapMailbox {
    fn drop(&mut self) {
        let _ = self.session.logout();
    }
}
