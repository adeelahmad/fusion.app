# Email (IMAP)

Fusion can watch a mailbox: each new message becomes an email in your archive (its sender and recipients linked to
people, its text searchable, by meaning too), and its attachments become files of their own (recordings are
transcribed as usual). It reads without marking anything read, unless you ask.

## Add an account

**Settings › Email accounts**: the server, your address and a password, then **Watch this inbox**. Fusion logs in
at once and says if it can't. The password is kept in your computer's own secret store (Keychain on a Mac), never in
Fusion's files.

| Provider | Server | Password |
|---|---|---|
| Gmail | `imap.gmail.com`, TLS | an app password (Google Account › Security › 2-Step Verification › App passwords) |
| iCloud | `imap.mail.me.com`, TLS | an app-specific password (appleid.apple.com › Sign-In and Security) |
| Fastmail | `imap.fastmail.com`, TLS | an app password (Settings › Privacy & Security › Integrations) |
| Microsoft 365, Outlook.com | `outlook.office365.com`, TLS | an OAuth2 token (passwords are switched off there) |
| A server of your own | its name, TLS or STARTTLS | its password; see below for its certificate |

Under **Flows, senders and more**: take the mail already there too (else only new mail), mark taken mail as read,
move it to a folder (made on the server when it isn't there yet), only mail from some senders, extra IMAP search
words, the biggest message to take, and which flows run on its mail.

## A server of your own

If your server's certificate isn't from a public authority (a self-signed one, as `openssl req -x509` makes), give
the account its certificate as a PEM file ("Certificate file"). Fusion then trusts exactly that certificate, as well
as the usual ones. Without it, Fusion refuses the server: it never connects to one it can't check.

## When the connection drops

Gmail, other servers and home routers close a connection that has sat quiet for a while, and a Mac that slept wakes
with a dead one. Fusion keeps the connection alive with TCP keepalive, and when one that was working closes anyway it
logs in again at once (and once more 5 seconds later if the network isn't back yet). The account stays **Watching**,
the log has one info line (`the connection closed (...); logging in again`), and nothing is missed: progress is kept
on disk. Only when it can't log in again does the account show **Can't reach it; trying again**, with a warning in
the log, waiting 5 seconds, then twice as long each time, up to 5 minutes.

If an account keeps showing that, its error says why. Check the server and port (Gmail: `imap.gmail.com`, 993,
TLS), that IMAP is on for the account (Gmail: Settings › Forwarding and POP/IMAP), and that the app password is
current, then **Check** on the account.

## For agents

`/api/mail` lists the accounts; `POST /api/mail/accounts` adds one (`host`, `port`, `tls`: `implicit`, `starttls` or
`none` for this computer only, `user`, `secret`, `ca_file`, `move_to`, `mark_seen`, `backfill`, `kinds`, `flows`);
`POST /api/mail/accounts/{id}/look` looks for new mail now; `POST /api/mail/accounts/{id}/test` tries the login.

## How it's tested

With invented mail only: a scripted IMAP server in the tests, and (since 2026-12-08) a real Dovecot server with a
self-signed certificate: TLS from the first byte and STARTTLS, a certificate nobody vouched for refused, a wrong
password refused, IDLE waking within seconds of new mail, each message taken once with the server's own UIDs, marked
read and moved to a folder Fusion made. Set `FUSION_TEST_IMAP` to run those against a server (see
`rust/mail/src/tests_real_server.rs`). It hasn't yet been tried with Gmail, iCloud or Microsoft 365 themselves.
