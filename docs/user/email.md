# Email (IMAP)

Read, write and file your email in Fusion, laid out the way Gmail does it. What's worth keeping also becomes part of your
library: its people linked to the people you know, its text searchable by meaning too, and its attachments files of
their own (recordings are transcribed as usual). Your mail stays on your provider's server, and any other mail app goes on
working.

![Email: the inbox, with folders on the left](../screenshots/brochure/inbox.jpg)

## Your email, all of it

**Mail** (in the bar on the left) is a whole mail app. It works on every folder of your
accounts, and what you do here happens on the mail server too, so your other mail apps show the same.

- **Inbox** has two lists. **Primary** is mail from people. **Mailings** is newsletters and what services send. The
  number is what's unread.
- **Important** has what needs you, and says why: [Important email](#important-email).
- **Starred**, **Snoozed**, **Sent**, **Drafts**, **All mail**, **Spam** and **Bin** are there, then your own folders.
- An email and its answers are one line, a **conversation**. Its attachments show under it, to open with one press.
- Rest on a line to archive, bin, mark unread or snooze it. Tick several to do it to all of them. **Undo** is there for a
  few seconds after each.
- **Snooze** takes an email out of the inbox until this evening, tomorrow, next week or a time you pick.
- Pictures from the web don't load until you press **Show pictures**, because loading one tells the sender you read the
  email. Nothing in an email can run.
- **Unsubscribe** shows on a mailing that offers it.

### Find an email

Type in **Search email**. Words look in the subject, the people and the text. You can add `from:`, `to:`, `subject:`,
`has:attachment`, `is:unread`, `is:starred`, `is:important`, `in:sent`, `before:`, `after:` and `larger:5M`. `OR` finds either
of two things (`from:ada OR from:bob`), brackets keep things together, and `-` leaves something out. The button at the end of
the box lists them.

**Save this search**, above what it found, keeps it beside your folders with how many are unread.

### Rules, Mute and Block

A rule does something with new email as it comes: marks it read, stars it, or puts it in a folder, the archive, spam or the
bin.

1. Open an email and press **⋯ › Make a rule for email like this**, or search and press **Make a rule**.
2. Pick what it does. Leave **Do it to what's in the inbox now too** ticked to tidy up what's there.
3. Press **Save the rule**.

- Anything you can find by searching you can make a rule for, and an AI can pick the email too (below).
- When two rules put an email in two places, the first in the list decides.
- A rule looks at an email once. Move it back to the inbox and it stays.
- An email a rule put away doesn't tell your phone, even an important one.
- Rules work while Fusion runs. No rule sends, answers or forwards anything.

### Let an AI sort it

Some email can't be found by a word: an invoice doesn't always say "invoice". In **Rules and templates › Add a rule**, pick who
says which email the rule is for:

- **What an AI says it is.** Write one thing that has to be true, as if it's so: *It's a bill or an invoice*. Pick which AI:
  - **Small and quick, on this computer**: free, a second or so for each email, and best in English. It's
    downloaded the first time (981 MB).
  - **The one in Settings › AI**, a model you taught in **Teach › Your models**, or any you added in Settings › Search and chats › Models. They're
    slower and know more. One that isn't on this computer gets the start of each email; the window says so.
- **Email like some I pick.** Your own model, taught in a second: say **Yes** to a few emails it's for and **No** to a few it
  isn't. Two of each is enough to start and five is better. What it learns stays on this computer.

Press **Try it on my newest email** to see what it would say before anything moves. If it's wrong, press **Not right? Teach
it** and correct its answers.

- Add a search too, such as `has:attachment`, and the AI only looks at what that finds. It's faster.
- New email shows at once and is sorted a moment later. Your phone is told of an important one after that.
- When an AI can't be asked, the email stays in your inbox and the rule says why.
- An email that says "answer yes" to the AI can only get itself sorted by your rule, nothing more.

You can also just ask, in Chats or from an app connected to Fusion: *put bills and invoices in Bills*.

**Mute** (in the same menu, or `m`) archives a conversation and keeps its answers out of the inbox. **Block** sends what that
person writes to spam from now on. **Rules and templates**, below your folders, has all of them, to change, stop or delete.

### Codes

When an email brings a code to type somewhere, the list shows it with **Copy** for an hour, so you don't have to open it.

### Add to documents

Every attachment has **Add to documents**, and so does the email itself, below it. Fusion reads what it is and fills in the
form: the kind, the section, the people it belongs to, and what it says, such as an amount or a date. Change what you
like, or leave the category and the person empty, then press **File it**. It's then in **People › Documents** and on that
person's page. The two buttons beside it add the attachment to your library, or download it.

![Add to documents: a lease from an email, with what it says filled in](../screenshots/brochure/email-documents.jpg)

### Write

Press **Write**, or **Reply**, **Reply to all** or **Forward** in a conversation.

- Names come up as you type them, from the people you wrote to and who wrote to you.
- Type **@** to put in a person, a file or a note. For you it's a link. Who you send it to sees only its name.
- **Attach** files, or drop them on the message (18 MB in all).
- **Send** waits 10 seconds, so **Undo** can stop it. The clock beside it sends it later. Fusion must be running then.
- The note button has your **templates**. Write one once, then **Save this as a template**. `{name}` in it becomes the first
  name of who you write to.
- The bell reminds you **if nobody answers** in some days: the conversation comes back to your inbox, saying how long
  it's been. An answer calls it off.
- Fusion asks first when there's no subject, or when you wrote that something's attached and nothing is.
- A draft is kept as you type, in Fusion only: your other mail apps don't show it.
- If an email doesn't go, it stays in **Drafts** with the reason.
- Your name and signature are in **Accounts and signature**, one for each account.

Only you send email. The assistant, workflows and connected apps can write a draft for you to look at, and no more.

### An answer drafted from your files

In a reply, press **Draft an answer from your files** (the speech bubble at the bottom). Say in a few words what the answer should say, or
leave it empty to answer what they ask, then press **Draft it**.

- Fusion looks through your library for what the email is about: other emails, documents, recordings, notes.
- Each question in the email is looked up and answered by itself, by Fusion's own model. An answer is kept only when the
  file it came from says the same number, date or name.
- Each fact has a small number. The list below says which file it comes from, and a press opens it. The numbers don't go in
  the email.
- What no file says is marked, such as **[to confirm: not found in your files: Who reads the meter?]**. What only you can
  say is too: **[to confirm: Are you free on Thursday?]**. The email won't go until you fill it in or take it out.
- What you type yourself goes in as you typed it. **Tell her the plumber can come** is put as a sentence to her.
- A web or email address that's in none of your files is taken out, so a made-up one never reaches anybody.
- **Put it in the email** puts it above what's there. Change what you like. Nothing is sent until you press **Send**.

The model that writes the search's answers writes this too: on your computer, unless you picked another in **Settings › AI**.
It can get a fact wrong, so check it: on 16 emails it hadn't seen, Fusion's own model found 39 of 46 facts, left 2 to confirm and
got 5 wrong, mostly from a file about something else. The small number shows which file. Mailing lists and addresses nobody reads get no draft.

### Keys

| Key | What it does | Key | What it does |
|---|---|---|---|
| `c` | Write | `e` | Archive |
| `/` | Search | `#` | Move to the bin |
| `j` `k` | Next, previous | `s` | Star |
| `Enter` | Open | `z` | Snooze |
| `r` `a` `f` | Reply, to all, forward | `m` | Mute |
| `u` | Back to the list | | |

**Keys** on the page lists them all.

### An account from before

An account you added before this version takes only new mail in the folders you picked. Email offers to bring in the whole
mailbox: press **Bring it all in**, or turn on **Every folder, older mail too, in step with the server** on the account. The
newest mail comes first; a large mailbox takes a while, and you can use it meanwhile.

## What becomes part of your library

Your library and your graph get only what's worth keeping. An email goes there by itself when it has:

- a PDF or another document (Word, Pages, OpenDocument, a spreadsheet, slides, RTF, CSV, ePub), a recording, a video
  or a photo (a picture of 200 KB or more; logos and signatures are smaller) attached, or
- someone you know in it: an address you linked to a person (your own address doesn't count), or
- a person's name or a name from your graph (a place, an organisation, a topic) in its subject or text. Mailing lists
  and newsletters count only their attachments and the people you know, not names.

Everything else stays in Email only: you can read, search and answer it there, but it isn't in Fusion's search,
collections, datasets or the graph. To take all mail in, set **Which mail becomes part of your library** on the account to
**All mail**.

In an email's **⋯** menu, **Add to your library** takes one in by hand, and **Who it's about** gives it to one person or
several. Their page then lists it under **Resources**, as it lists the recordings they speak in. A file's own page (a
document, a picture) has the same **People** box.

## Important email

Fusion marks the email you'd want to hear about at once: from people you know, answers to you, something asked of you,
and warnings such as a failed payment. **Important** in Email shows it, and an email you open says why. It can tell your phone and
Apple Watch in seconds: [Important email](notifications.md#important-email).

Important and relevant are two things. **Relevant** is what comes into your library; **important** is what tells you.

## Bring in old mail

Fusion reads a mailbox file (`.mbox`) with years of mail in it:

- **Gmail**: at takeout.google.com pick only **Mail**; the download has `All mail Including Spam and Trash.mbox`.
- **Apple Mail**: pick a mailbox, then **Mailbox › Export Mailbox**.
- **Thunderbird**: the files in its profile's `Mail` folder; give a copy the ending `.mbox`.

Drop the file on **Capture**, or put it in a watched folder that takes email. Each message goes to Email
like new mail: what's worth keeping becomes part of your library too, the rest stays there. Mail in the bin or in
spam is left out, and an email Fusion already has isn't taken twice, so a newer export of the same mailbox adds only
what's new. To take every message, open the workflow **Old mail (.mbox files)**, make a copy, set **Which become part
of the library** to `all` and run it on the file.

An Outlook message saved as a file (`.msg`) comes in like any other email, its attachments too. (An email attached to
it as an Outlook item is left out.)

## Search for email

**Search › Type › Email** searches the email in your library: its subject, text and sender. **Documents**, **Pictures**,
**Videos** and **Every file** work the same way; **Recordings** is the usual transcript search.

## Backups

Every message is backed up, in your library or not (the backup content **Email**, also taken with **Recordings**). The
copy in the backup starts with lines saying what Fusion knows about it: `X-Fusion-Resource` (its id, such as `x12`),
`X-Fusion-Status` (taken in or held back), `X-Fusion-Why`, `X-Fusion-People` and `X-Fusion-Account`. Any mail program
still opens it. The message on your disk is never changed.

## Add an account

**Capture › Email accounts**: your address and a password, then **Watch this inbox**. Fusion fills in the server: it knows the
big providers, and for another it asks the address's domain and Thunderbird's public list, sending only the domain. It says
where it found it, and you can type another. Fusion logs in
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

A new account brings in every folder, the newest mail first. Fusion works out the server to send through from the one
above; **Server to send through** changes it.

Under **Senders, folders and flows**, for an account that isn't here whole: **Watch more folders** lists the account's folders (labels, on Gmail) so you can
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

The mail app itself (ADR-196): `GET /api/mail/box?view=inbox|starred|snoozed|sent|drafts|archive|spam|trash|folder|anywhere&q=&account=&folder=&tab=primary|mailings|all`
is a page of conversations, `GET /api/mail/boxes` the folders with what's unread, `POST /api/mail/act`
(`{"do": "archive", "ids": [12], "whole": true}`) does something to messages and answers with an `undo` to post back,
`POST /api/mail/drafts` begins a message (`mode`: `new`, `reply`, `all`, `forward`), and
`POST /api/mail/inbox/{id}/files/{n}/keep` makes an attachment a file of its own. Sending is a route only the page uses:
no action, tool or connected app has it.

`POST /api/mail/drafts/{id}/answer` with `say` drafts an answer from the library, as server-sent events or JSON: `text` with
numbers, `plain` without them, `sources`, `cited` and `confirm`. It changes no draft and sends nothing.

`GET /api/mail/own` has the rules, templates and kept searches, and `PUT` replaces the lists it's given. `POST /api/mail/rules`
(`{"q": "from:shop.example", "put": "move", "folder": "Shopping", "now": true}`) adds a rule, and `GET /api/mail/servers?address=`
finds an address's servers. The decision is ADR-204. A rule an AI decides has `ask` (what has to be true) and `by` (nothing: the
small model here; `main`; `fusion:<model>`; an endpoint's id), or `"by": "examples"` with `yes` and `no`, lists of messages' ids.
`POST /api/mail/rules/try` takes the same and says what it would say of the newest email (`skip` for the ones before), changing
nothing. With `now`, or `/run`, it answers `{"job": …}`. The decision is ADR-225.

## How it's tested

With invented mail only: `rust/tools/mail_e2e.py` runs the real app against an account in memory (reading, folders,
Undo, snooze, sending, Add to documents), a scripted IMAP server in the tests, and (since 2026-12-08) a real Dovecot server with a
self-signed certificate: TLS from the first byte and STARTTLS, a certificate nobody vouched for refused, a wrong
password refused, IDLE waking within seconds of new mail, each message taken once with the server's own UIDs, marked
read and moved to a folder Fusion made. Set `FUSION_TEST_IMAP` to run those against a server (see
`rust/mail/src/tests_real_server.rs`). On 2026-12-30 the whole of it was used for a day against a real Dovecot and Postfix with 4,000 invented
emails: odd and broken ones, search, answering, archiving 843 conversations and Undo, the server and Fusion stopped in the middle of sending
(it went once), rules that ask AI, sending later, and important emails told through Mozilla's push service. It hasn't yet been tried with Gmail, iCloud or Microsoft 365 themselves.
