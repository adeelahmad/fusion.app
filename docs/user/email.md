# Email (IMAP)

Fusion can watch a mailbox. Mail worth keeping becomes an email in your library (its sender and recipients linked to
people, its text searchable, by meaning too), and its attachments become files of their own (recordings are
transcribed as usual). Everyday junk stays out of your library and your graph: it waits in the **Inbox**, dimmed.
Fusion reads without marking anything read, unless you ask.

![Capture › Email: the inbox, with an invoice open](../screenshots/brochure/inbox.jpg)

## What comes in

An email comes into your library when it has:

- a PDF or another document (Word, Pages, OpenDocument, a spreadsheet, slides, RTF, CSV, ePub), a recording, a video
  or a photo (a picture of 200 KB or more; logos and signatures are smaller) attached, or
- someone you know in it: an address you linked to a person (your own address doesn't count), or
- a person's name or a name from your graph (a place, an organisation, a topic) in its subject or text. Mailing lists
  and newsletters count only their attachments and the people you know, not names.

Everything else is **held back**: Fusion keeps the message (and backs it up), but it isn't in search, collections,
datasets or the graph. To take all mail in as before, set **Which mail becomes part of your library** on the account
to **All mail**.

## The Inbox

**Capture › Email** lists your email, newest first, each with why it came in or was held back.

- **Relevant** shows the mail in your library. **All** shows the held-back mail too, dimmed and marked "Held back".
  **Held back** shows only those.
- Emails that answer each other are one line, a **conversation**, with how many messages it has. Pick it to read the
  whole of it, oldest first: what each person wrote, without the older messages they quoted, held-back ones too. It
  works across accounts, folders and old mailbox files, and an email's page in your library shows it as well.
- Pick a message to read it beside the list: who it's from and to, its text and its attachments.
- **Take it in** brings a held-back message into your library (its attachments follow, of the kinds the account takes).
- **Assign to a person**: pick someone or type a new name. The email is then about them, and their page lists it
  under **Resources**, as it lists the recordings they speak in. Assigning a held-back message takes it in first.
  You can assign one email to several people.

A file's own page (a document, a picture) has the same **People** box.

## Bring in old mail

Fusion reads a mailbox file (`.mbox`) with years of mail in it:

- **Gmail**: at takeout.google.com pick only **Mail**; the download has `All mail Including Spam and Trash.mbox`.
- **Apple Mail**: pick a mailbox, then **Mailbox › Export Mailbox**.
- **Thunderbird**: the files in its profile's `Mail` folder; give a copy the ending `.mbox`.

Drop the file on **Capture**, or put it in a watched folder that takes email. Each message goes through the Inbox
like new mail: what's worth keeping becomes part of your library, the rest is held back there. Mail in the bin or in
spam is left out, and an email Fusion already has isn't taken twice, so a newer export of the same mailbox adds only
what's new. To take every message, open the workflow **Old mail (.mbox files)**, make a copy, set **Which become part
of the library** to `all` and run it on the file.

An Outlook message saved as a file (`.msg`) comes in like any other email, its attachments too. (An email attached to
it as an Outlook item is left out.)

## Search for email

**Search › Type › Email** searches only your email: its subject, text and sender. **Documents**, **Pictures**,
**Videos** and **Every file** work the same way; **Recordings** is the usual transcript search.

## Backups

Every message is backed up, held back or not (the backup content **Email**, also taken with **Recordings**). The
copy in the backup starts with lines saying what Fusion knows about it: `X-Fusion-Resource` (its id, such as `x12`),
`X-Fusion-Status` (taken in or held back), `X-Fusion-Why`, `X-Fusion-People` and `X-Fusion-Account`. Any mail program
still opens it. The message on your disk is never changed.

## Add an account

**Capture › Email accounts**: the server, your address and a password, then **Watch this inbox**. Fusion logs in
at once and says if it can't. The password is kept in your computer's own secret store (Keychain on a Mac), never in
Fusion's files.

| Provider | Server | Password |
|---|---|---|
| Gmail | `imap.gmail.com`, TLS | an app password (Google Account › Security › 2-Step Verification › App passwords) |
| iCloud | `imap.mail.me.com`, TLS | an app-specific password (appleid.apple.com › Sign-In and Security) |
| Fastmail | `imap.fastmail.com`, TLS | an app password (Settings › Privacy & Security › Integrations) |
| Microsoft 365, Outlook.com | `outlook.office365.com`, TLS | an OAuth2 token (passwords are switched off there) |
| A server of your own | its name, TLS or STARTTLS | its password; see below for its certificate |

An account that allows no app password can [sign in with Google or Microsoft](email-sign-in.md) instead.

Under **Flows, senders and more**: **Watch more folders** lists the account's folders (labels, on Gmail) so you can
tick others to take mail from. Tick your sent mail to see both sides of a conversation. The first folder is watched as
mail arrives; the others are looked at then too, and every few minutes. An email in two folders comes in once. Also
there: take the mail already there too (else only new mail), mark taken mail as read,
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
`POST /api/mail/accounts/{id}/look` looks for new mail now; `POST /api/mail/accounts/{id}/test` tries the login; an
account's `filter` is `relevant` (the default) or `all`.

`GET /api/mail/inbox?show=relevant|all|held&q=&account=&resource=` lists the Inbox (`relevant` and `held` counts,
each item's `reasons`, `ref` when it's in your library, `people`); `GET /api/mail/inbox/{id}` reads one;
`threads=1` gives one line a conversation (its newest message, `in_thread` how many it has), and
`GET /api/mail/inbox/{id}/thread` the whole conversation. An account's `folders` are the ones watched beside
`mailbox`; `POST /api/mail/accounts/{id}/folders` lists what the server has.
The steps are `email.split` (a mailbox file's messages) and `email.thread` (a conversation as text, for an AI step);
`POST /api/mail/inbox/{id}/import` takes it in (`{"people": ["Ahad"]}` also assigns it).
`GET|PUT /api/resources/{ref}/people` (`{"people": [names]}`) says who any file is about, and
`GET /api/people/{name}/resources` lists a person's files (`how`: `about`, or `in the email` through a linked
address). The decision is ADR-122.

## How it's tested

With invented mail only: a scripted IMAP server in the tests, and (since 2026-12-08) a real Dovecot server with a
self-signed certificate: TLS from the first byte and STARTTLS, a certificate nobody vouched for refused, a wrong
password refused, IDLE waking within seconds of new mail, each message taken once with the server's own UIDs, marked
read and moved to a folder Fusion made. Set `FUSION_TEST_IMAP` to run those against a server (see
`rust/mail/src/tests_real_server.rs`). It hasn't yet been tried with Gmail, iCloud or Microsoft 365 themselves.
