//! IMAP (ported from the owner's anytopdf-imap, MIT/Apache-2.0): a mailbox watched for new messages, each fetched
//! once (`BODY.PEEK[]`, so it stays unread), spooled as a raw `.eml` file and handed to a [`MessageSink`]. Progress is
//! kept per UIDVALIDITY in a state file written atomically, so a restart, a crash or a dropped connection never takes
//! a message twice or skips one; a message that fails is tried again, then parked. IDLE when the server has it,
//! polling when not; TLS (implicit or STARTTLS) with rustls, plain text only to this computer; LOGIN or XOAUTH2; an
//! optional sender allow-list with a DMARC check.
//!
//! No MIME parsing here: [`crate::parse`] does that, in the flow.

mod config;
mod sender;
mod state;
mod transport;
mod watcher;

pub use config::{Credential, ImapConfig, TlsMode, is_loopback_host, read_password};
pub use sender::{SenderPolicy, vouched};
pub use state::{STATE_SCHEMA, WatchState};
pub use transport::{Folder, Head, ImapMailbox, Opened, Seen, Server, connect, is_dropped, utf7};
pub use watcher::{
    Delivery, Mailbox, MailboxStatus, MessageSink, PassReport, Reconnect, Retry, SpooledMessage,
    WatchOptions, Watcher, message_stem, write_atomic,
};
