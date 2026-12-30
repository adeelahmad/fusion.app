//! The mail page's side (ADR-196), over a mailbox in memory: folders brought in, what a person does shown at once and
//! told to the server, Undo, what happened on the server taken over, search, contacts and drafts. Invented mail only.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use anyhow::{Result, bail};
use fusion_catalogue::Store;
use fusion_reads::api::{Api, Request};
use serde_json::{Value, json};

use crate::hands::{Round, Turn};
use crate::imap::{Folder, Head, Opened, Seen, Server};
use crate::settings::{self, Account, MailSettings};
use crate::tests::{Dir, call, dir, fixture};

struct Kept {
    uid: u32,
    read: bool,
    starred: bool,
    raw: Vec<u8>,
}

struct Box_ {
    name: &'static str,
    special: Option<&'static str>,
    next: u32,
    has: Vec<Kept>,
}

/// An account in memory.
struct Memory {
    boxes: Vec<Box_>,
    open: usize,
    refuses: bool,
}

impl Memory {
    fn new() -> Self {
        let f = |name, special| Box_ {
            name,
            special,
            next: 1,
            has: Vec::new(),
        };
        Self {
            boxes: vec![
                f("INBOX", None),
                f("Sent", Some("sent")),
                f("Drafts", Some("drafts")),
                f("Archive", Some("archive")),
                f("Trash", Some("trash")),
                f("Junk", Some("junk")),
                f("Garden", None),
            ],
            open: 0,
            refuses: false,
        }
    }

    fn at(&mut self, name: &str) -> Result<&mut Box_> {
        self.boxes
            .iter_mut()
            .find(|b| b.name == name)
            .ok_or_else(|| anyhow::anyhow!("no folder {name}"))
    }

    fn put(&mut self, name: &str, raw: &str, read: bool) {
        let b = self.at(name).unwrap();
        b.has.push(Kept {
            uid: b.next,
            read,
            starred: false,
            raw: raw.replace('\n', "\r\n").into_bytes(),
        });
        b.next += 1;
    }

    fn holds(&self, name: &str) -> Vec<String> {
        let b = self.boxes.iter().find(|b| b.name == name).unwrap();
        b.has
            .iter()
            .map(|m| {
                crate::parse::parse(&m.raw)
                    .unwrap()
                    .message_id
                    .unwrap_or_default()
            })
            .collect()
    }

    fn one(&mut self, uid: u32) -> Result<&mut Kept> {
        self.boxes[self.open]
            .has
            .iter_mut()
            .find(|m| m.uid == uid)
            .ok_or_else(|| anyhow::anyhow!("no message {uid}"))
    }

    fn stands(b: &Box_) -> Opened {
        Opened {
            uid_validity: 7,
            uid_next: Some(b.next),
            messages: b.has.len() as u32,
            unseen: Some(b.has.iter().filter(|m| !m.read).count() as u32),
        }
    }
}

impl Server for Memory {
    fn list(&mut self) -> Result<Vec<Folder>> {
        Ok(self
            .boxes
            .iter()
            .map(|b| Folder {
                name: b.name.into(),
                shown: b.name.into(),
                special: b.special,
            })
            .collect())
    }

    fn look(&mut self, folder: &str) -> Result<Opened> {
        Ok(Self::stands(self.at(folder)?))
    }

    fn open(&mut self, folder: &str) -> Result<Opened> {
        self.open = self
            .boxes
            .iter()
            .position(|b| b.name == folder)
            .ok_or_else(|| anyhow::anyhow!("no folder {folder}"))?;
        Ok(Self::stands(&self.boxes[self.open]))
    }

    fn marks(&mut self, first: u32) -> Result<Vec<Seen>> {
        Ok(self.boxes[self.open]
            .has
            .iter()
            .filter(|m| m.uid >= first)
            .map(|m| Seen {
                uid: m.uid,
                read: m.read,
                starred: m.starred,
                deleted: false,
            })
            .collect())
    }

    fn heads(&mut self, uids: &[u32]) -> Result<Vec<Head>> {
        Ok(self.boxes[self.open]
            .has
            .iter()
            .filter(|m| uids.contains(&m.uid))
            .map(|m| {
                let end = m.raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
                Head {
                    uid: m.uid,
                    size: m.raw.len() as u64,
                    headers: m.raw[..end + 4].to_vec(),
                }
            })
            .collect())
    }

    fn message(&mut self, uid: u32) -> Result<Option<Vec<u8>>> {
        Ok(self.one(uid).ok().map(|m| m.raw.clone()))
    }

    fn find(&mut self, message_id: &str) -> Result<Option<u32>> {
        Ok(self.boxes[self.open]
            .has
            .iter()
            .rev()
            .find(|m| String::from_utf8_lossy(&m.raw).contains(&format!("<{message_id}>")))
            .map(|m| m.uid))
    }

    fn mark(&mut self, uid: u32, mark: &str, on: bool) -> Result<()> {
        let m = self.one(uid)?;
        match mark {
            "\\Seen" => m.read = on,
            _ => m.starred = on,
        }
        Ok(())
    }

    fn put_in(&mut self, uid: u32, folder: &str) -> Result<()> {
        if self.refuses {
            bail!("NO not today");
        }
        self.one(uid)?;
        let from = &mut self.boxes[self.open].has;
        let i = from.iter().position(|m| m.uid == uid).unwrap();
        let mut m = from.remove(i);
        let to = self.at(folder)?;
        m.uid = to.next;
        to.next += 1;
        to.has.push(m);
        Ok(())
    }

    fn remove(&mut self, uid: u32) -> Result<()> {
        self.one(uid)?;
        self.boxes[self.open].has.retain(|m| m.uid != uid);
        Ok(())
    }

    fn keep(&mut self, folder: &str, raw: &[u8]) -> Result<()> {
        self.put(
            folder,
            &String::from_utf8_lossy(raw).replace("\r\n", "\n"),
            true,
        );
        Ok(())
    }
}

fn mail(id: &str, from: &str, to: &str, subject: &str, more: &str, body: &str) -> String {
    format!(
        "From: {from}\nTo: {to}\nSubject: {subject}\nMessage-ID: <{id}@example.com>\n\
         Date: Mon, 5 Oct 2026 10:00:00 +0000\n{more}Content-Type: text/plain; charset=utf-8\n\n{body}\n"
    )
}

const ME: &str = "John Doe <john@example.com>";

struct Home {
    _d: Dir,
    home: std::path::PathBuf,
    api: Arc<Api>,
    st: Arc<Store>,
    a: Account,
    there: Memory,
}

impl Home {
    fn new(name: &str) -> Self {
        let d = dir(name);
        let (home, api) = fixture(&d);
        let a = Account {
            id: "john".into(),
            user: "john@example.com".into(),
            host: "imap.example.com".into(),
            whole: true,
            enabled: false,
            ..Account::default()
        };
        settings::save(
            &home,
            &MailSettings {
                accounts: vec![a.clone()],
                ..MailSettings::default()
            },
        )
        .unwrap();
        settings::set_secret(&home, "john", Some("not a real one")).unwrap();
        // (the watcher has looked at the inbox: everything up to 1000 is old)
        crate::imap::WatchState::new("imap.example.com", "john@example.com", "INBOX", 7, 1000)
            .save(&a.dir(&home).join("state.json"))
            .unwrap();
        let st = api.store().unwrap();
        crate::people::ensure(&st).unwrap();
        let mut there = Memory::new();
        there.put(
            "INBOX",
            &mail(
                "plan",
                "Foo Bar <foo@example.org>",
                ME,
                "Garden plan",
                "",
                "Shall we plant beans on Saturday?",
            ),
            false,
        );
        there.put(
            "INBOX",
            &mail(
                "news",
                "Seeds Weekly <news@seeds.example>",
                ME,
                "Ten seeds for autumn",
                "List-Unsubscribe: <https://seeds.example/off>\nPrecedence: bulk\n",
                "This week: kale.",
            ),
            true,
        );
        there.put(
            "Sent",
            &mail(
                "answer",
                ME,
                "Foo Bar <foo@example.org>",
                "Re: Garden plan",
                "In-Reply-To: <plan@example.com>\nReferences: <plan@example.com>\n",
                "Yes, beans.",
            ),
            true,
        );
        there.put(
            "Junk",
            &mail("win", "x@spam.example", ME, "You won", "", "Click"),
            false,
        );
        Self {
            _d: d,
            home,
            api,
            st,
            a,
            there,
        }
    }

    fn round(&mut self) {
        // (as if it had been a while since the last look)
        fusion_reads::db::exec(&self.st, "UPDATE mail_folders SET looked_all = 0", &[]).ok();
        fusion_reads::db::commit(&self.st).unwrap();
        let stop = AtomicBool::new(false);
        let mut r = Round {
            api: &self.api,
            st: &self.st,
            a: &self.a,
            home: &self.home,
            stop: &stop,
            opened: None,
        };
        // (another test may be taking mail for an account called the same)
        let mut turn = Turn::Busy;
        for _ in 0..200 {
            turn = r.go(&mut self.there).unwrap();
            if turn != Turn::Busy {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(turn, Turn::Done);
    }

    fn get(&self, route: &str, query: &[(&str, &str)]) -> Value {
        let req = Request {
            method: "GET".into(),
            params: Default::default(),
            query: query
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            headers: Vec::new(),
            body: Vec::new(),
            scheme: "http".into(),
        };
        match crate::api::route(&self.api, route, &req).unwrap().unwrap() {
            fusion_reads::api::Reply::Json { body, .. } => pycompat::to_json(&body),
            _ => panic!("not JSON"),
        }
    }

    /// The subjects in a view.
    fn view(&self, query: &[(&str, &str)]) -> Vec<String> {
        let v = self.get("GET /api/mail/box", query);
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["subject"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    fn id(&self, subject: &str) -> i64 {
        let v = self.get("GET /api/mail/box", &[("view", "anywhere")]);
        let found = v["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["subject"] == subject);
        found.unwrap_or_else(|| panic!("{subject}: {v}"))["id"]
            .as_i64()
            .unwrap()
    }

    fn act(&self, body: Value) -> Value {
        let (status, v) = call(&self.api, "POST /api/mail/act", &[], body);
        assert_eq!(status, 200, "{v}");
        v
    }
}

#[test]
fn a_whole_mailbox_is_shown_by_folder_and_searched() {
    let mut h = Home::new("client-views");
    h.round();
    assert_eq!(h.view(&[("tab", "primary")]), ["Garden plan"]);
    assert_eq!(h.view(&[("tab", "mailings")]), ["Ten seeds for autumn"]);
    // the whole conversation under its first subject
    assert_eq!(h.view(&[("view", "sent")]), ["Garden plan"]);
    assert_eq!(h.view(&[("view", "spam")]), ["You won"]);
    assert_eq!(h.view(&[("view", "archive")]).len(), 2);
    assert_eq!(
        h.view(&[("view", "archive"), ("q", "beans")]),
        ["Garden plan"]
    );
    assert_eq!(
        h.view(&[("view", "archive"), ("q", "from:foo is:unread")]),
        ["Garden plan"]
    );
    assert!(
        h.view(&[("view", "archive"), ("q", "from:foo kale")])
            .is_empty()
    );
    let b = h.get("GET /api/mail/boxes", &[]);
    assert_eq!(b["unread"], json!({"primary": 1, "mailings": 0}), "{b}");
    // who was written to comes first; the machine that sends to everyone isn't offered
    let c = h.get("GET /api/mail/contacts", &[("q", "fo")]);
    assert_eq!(
        c["people"],
        json!([{"address": "foo@example.org", "name": "Foo Bar"}])
    );
    assert_eq!(
        h.get("GET /api/mail/contacts", &[("q", "seeds")])["people"],
        json!([])
    );
    // a second look changes nothing
    h.round();
    assert_eq!(h.view(&[("view", "anywhere")]).len(), 3);
}

#[test]
fn what_a_person_does_shows_at_once_and_reaches_the_server_and_can_be_undone() {
    let mut h = Home::new("client-acts");
    h.round();
    let plan = h.id("Garden plan");
    let done = h.act(json!({"do": "archive", "ids": [plan], "whole": true}));
    assert!(h.view(&[("tab", "primary")]).is_empty());
    assert!(
        h.view(&[("view", "archive")])
            .contains(&"Garden plan".to_string())
    );
    // undone before the server heard: it hears nothing
    h.act(json!({"undo": done["undo"]}));
    assert_eq!(h.view(&[("tab", "primary")]), ["Garden plan"]);
    h.round();
    assert!(
        h.there
            .holds("INBOX")
            .contains(&"plan@example.com".to_string())
    );

    // and undone after: it goes back there too
    let done = h.act(json!({"do": "archive", "ids": [plan], "whole": true}));
    h.round();
    assert_eq!(h.there.holds("Archive"), ["plan@example.com"]);
    assert!(h.view(&[("tab", "primary")]).is_empty());
    h.act(json!({"undo": done["undo"]}));
    h.round();
    assert!(h.there.holds("Archive").is_empty());
    assert_eq!(h.view(&[("tab", "primary")]), ["Garden plan"]);

    // who they wrote to, by the whole address
    let wrote = |a: &str| crate::boxes::sent_to(&h.st, a).unwrap();
    assert!(wrote("foo@example.org") && wrote(" Foo@Example.org"));
    assert!(!wrote("oo@example.org") && !wrote("f_o@example.org") && !wrote(""));

    h.act(json!({"do": "read", "ids": [plan], "whole": true}));
    h.act(json!({"do": "star", "ids": [plan], "whole": true}));
    assert_eq!(h.view(&[("view", "starred")]), ["Garden plan"]);
    h.round();
    let m = &h.there.boxes[0]
        .has
        .iter()
        .find(|m| m.raw.starts_with(b"From: Foo"))
        .unwrap();
    assert!(
        m.read && m.starred,
        "read {}, starred {}, {:?}",
        m.read,
        m.starred,
        fusion_reads::db::all(&h.st, "SELECT * FROM mail_ops", &[]).unwrap()
    );

    // into the bin, then for good; the sent answer goes along, for it's the whole conversation
    h.act(json!({"do": "trash", "ids": [plan], "whole": true}));
    h.round();
    assert!(
        h.there
            .holds("Trash")
            .contains(&"plan@example.com".to_string())
    );
    assert_eq!(h.view(&[("view", "trash")]), ["Garden plan"]);
    h.act(json!({"do": "delete", "ids": [plan], "whole": true}));
    h.round();
    assert!(
        h.there.holds("Trash").is_empty(),
        "{:?}",
        h.there.holds("Trash")
    );
    assert!(h.view(&[("view", "trash")]).is_empty());
}

#[test]
fn what_happens_elsewhere_is_taken_over_and_a_refusal_puts_it_back() {
    let mut h = Home::new("client-elsewhere");
    h.round();
    // read on a phone, and moved to a folder there
    h.there.open("INBOX").unwrap();
    h.there.mark(1, "\\Seen", true).unwrap();
    h.there.put_in(1, "Garden").unwrap();
    h.round();
    assert!(h.view(&[("tab", "primary")]).is_empty());
    assert_eq!(
        h.view(&[("view", "folder"), ("folder", "Garden")]),
        ["Garden plan"]
    );
    assert_eq!(h.get("GET /api/mail/boxes", &[])["unread"]["primary"], 0);

    h.there.refuses = true;
    let news = h.id("Ten seeds for autumn");
    h.act(json!({"do": "trash", "ids": [news], "whole": true}));
    for _ in 0..6 {
        h.round();
    }
    h.there.refuses = false;
    h.round();
    assert_eq!(h.view(&[("tab", "mailings")]), ["Ten seeds for autumn"]);
}

#[test]
fn a_snoozed_conversation_leaves_and_comes_back() {
    let mut h = Home::new("client-snooze");
    h.round();
    let plan = h.id("Garden plan");
    let soon = fusion_catalogue::clock::time() + 3600.0;
    h.act(json!({"do": "snooze", "ids": [plan], "whole": true, "until": soon}));
    assert!(h.view(&[("tab", "primary")]).is_empty());
    assert_eq!(h.view(&[("view", "snoozed")]), ["Garden plan"]);
    fusion_reads::db::exec(
        &h.st,
        "UPDATE mail_inbox SET snoozed = snoozed - 7200 WHERE snoozed > 0",
        &[],
    )
    .unwrap();
    fusion_reads::db::commit(&h.st).unwrap();
    assert_eq!(h.view(&[("tab", "primary")]), ["Garden plan"]);
    assert!(h.view(&[("view", "snoozed")]).is_empty());
}

#[test]
fn an_answer_is_written_kept_and_taken_back() {
    let mut h = Home::new("client-drafts");
    h.round();
    let plan = h.id("Garden plan");
    let (_, d) = call(
        &h.api,
        "POST /api/mail/drafts",
        &[],
        json!({"mode": "reply", "about": plan}),
    );
    // (the newest of the conversation is John's own answer or Foo's question: both go to Foo)
    assert!(d["to"].as_str().unwrap().contains("foo@example.org"), "{d}");
    assert_eq!(d["subject"], "Re: Garden plan");
    let id = d["id"].to_string();
    let (_, d) = call(
        &h.api,
        "PUT /api/mail/drafts/{id}",
        &[("id", &id)],
        json!({"html": "<div onclick=\"x()\">See <a href=\"/graph/node/v5\">@Foo Bar</a><script>x()</script></div>"}),
    );
    assert_eq!(
        d["html"],
        "<div>See <a href=\"/graph/node/v5\">@Foo Bar</a></div>"
    );
    let (status, s) = call(
        &h.api,
        "POST /api/mail/drafts/{id}/send",
        &[("id", &id)],
        json!({}),
    );
    assert_eq!((status, &s["state"]), (200, &json!("waiting")), "{s}");
    let (_, u) = call(
        &h.api,
        "POST /api/mail/drafts/{id}/unsend",
        &[("id", &id)],
        json!({}),
    );
    assert_eq!(u["state"], "draft");
    call(
        &h.api,
        "DELETE /api/mail/drafts/{id}",
        &[("id", &id)],
        Value::Null,
    );
    assert_eq!(h.get("GET /api/mail/drafts", &[])["drafts"], json!([]));
    // no one to send to
    let (_, d) = call(&h.api, "POST /api/mail/drafts", &[], json!({"mode": "new"}));
    let id = d["id"].to_string();
    let (status, _) = call(
        &h.api,
        "POST /api/mail/drafts/{id}/send",
        &[("id", &id)],
        json!({}),
    );
    assert_eq!(status, 400);
}

#[test]
fn an_attachment_becomes_a_file_of_its_own_once() {
    let mut h = Home::new("client-keep");
    let raw = "From: Foo Bar <foo@example.org>\nTo: john@example.com\nSubject: The lease\nMessage-ID: <lease@example.com>\n\
         Date: Mon, 5 Oct 2026 11:00:00 +0000\nMIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=b\n\n--b\n\
         Content-Type: text/plain\n\nHere it is.\n--b\nContent-Type: text/plain; name=\"lease.txt\"\n\
         Content-Disposition: attachment; filename=\"lease.txt\"\n\nThe flat, from May.\n--b--\n";
    h.there.put("INBOX", raw, false);
    h.round();
    let id = h.id("The lease").to_string();
    let keep = || {
        call(
            &h.api,
            "POST /api/mail/inbox/{id}/files/{n}/keep",
            &[("id", &id), ("n", "1")],
            json!({}),
        )
    };
    let (status, a) = keep();
    assert_eq!(status, 200, "{a}");
    assert_eq!(a["name"], "lease.txt");
    assert_ne!(a["ref"], a["email"]);
    assert_eq!(keep().1["ref"], a["ref"]);
}

impl Home {
    /// New mail as the watcher brings it, `ago` seconds old. Its number.
    fn come(&mut self, id: &str, from: &str, subject: &str, more: &str, ago: i64) -> i64 {
        let when =
            mail_parser::DateTime::from_timestamp(fusion_catalogue::clock::time() as i64 - ago);
        let raw = format!(
            "From: {from}\nTo: {ME}\nSubject: {subject}\nMessage-ID: <{id}@example.com>\nDate: {}\n{more}\nHello.\n",
            when.to_rfc822()
        );
        self.there.put("INBOX", &raw, false);
        let uid = self.there.boxes[0].next - 1;
        let spool = self.home.join("mail/john/spool");
        std::fs::create_dir_all(&spool).unwrap();
        let path = spool.join(format!("{id}.eml"));
        std::fs::write(&path, raw.replace('\n', "\r\n")).unwrap();
        let mut sink = crate::watch::Catalogue {
            api: self.api.clone(),
            account: self.a.clone(),
        };
        let m = crate::imap::SpooledMessage {
            mailbox: "INBOX".into(),
            uid_validity: 7,
            uid,
            stem: id.into(),
            size: raw.len() as u64,
            path: path.clone(),
        };
        crate::imap::MessageSink::deliver(&mut sink, &m).unwrap();
        crate::inbox::known(&self.st, &path.to_string_lossy(), None)
            .unwrap()
            .unwrap()
            .0
    }

    fn does(&self, route: &str, params: &[(&str, &str)], body: Value) -> Value {
        let (status, v) = call(&self.api, route, params, body);
        assert_eq!(status, 200, "{route}: {v}");
        v
    }

    fn sql(&self, q: &str) {
        fusion_reads::db::exec(&self.st, q, &[]).unwrap();
        fusion_reads::db::commit(&self.st).unwrap();
    }
}

#[test]
fn a_rule_is_done_once_to_new_mail_and_to_the_inbox_when_asked() {
    let mut h = Home::new("client-rules");
    h.round();
    let v = h.does(
        "POST /api/mail/rules",
        &[],
        json!({"q": "from:seeds.example", "read": true, "put": "move", "folder": "Garden", "now": true}),
    );
    assert_eq!(v["ran"]["done"], 1, "{v}");
    assert!(h.view(&[("tab", "mailings")]).is_empty());
    // the same rule again isn't two
    h.does(
        "POST /api/mail/rules",
        &[],
        json!({"q": "from:seeds.example", "read": true, "put": "move", "folder": "Garden"}),
    );
    let own = h.get("GET /api/mail/own", &[]);
    assert_eq!(own["rules"].as_array().unwrap().len(), 1, "{own}");

    let id = h.come(
        "kale",
        "Seeds Weekly <news@seeds.example>",
        "Kale again",
        "",
        60,
    );
    let garden = [("view", "folder"), ("folder", "Garden")];
    assert!(h.view(&garden).contains(&"Kale again".to_string()));
    h.round();
    assert!(
        h.there
            .holds("Garden")
            .contains(&"kale@example.com".to_string())
    );
    assert!(h.there.boxes[6].has.iter().all(|m| m.read));

    // put back by hand, it stays
    h.act(json!({"do": "inbox", "ids": [id], "whole": true}));
    let row = crate::inbox::row(&h.st, id).unwrap();
    assert_ne!(*fusion_reads::db::at(&row, "ruled"), pycompat::Py::None);
    assert_eq!(
        crate::rules::arrived(&h.api, id, "INBOX", &h.a),
        crate::rules::Ruled::Stays
    );
    assert!(
        h.view(&[("view", "inbox")])
            .contains(&"Kale again".to_string())
    );
    // old mail brought in isn't touched
    h.come(
        "old",
        "Seeds Weekly <news@seeds.example>",
        "Last year",
        "",
        90 * 86400,
    );
    assert!(
        h.view(&[("view", "inbox")])
            .contains(&"Last year".to_string())
    );

    let n = own["rules"][0]["id"].to_string();
    h.does("DELETE /api/mail/rules/{id}", &[("id", &n)], Value::Null);
    assert_eq!(h.get("GET /api/mail/own", &[])["rules"], json!([]));
    let (status, _) = call(
        &h.api,
        "POST /api/mail/rules",
        &[],
        json!({"q": "", "read": true}),
    );
    assert_eq!(status, 400);
}

#[test]
fn a_muted_conversation_stays_out_of_the_inbox() {
    let mut h = Home::new("client-mute");
    h.round();
    let plan = h.id("Garden plan");
    let done = h.act(json!({"do": "mute", "ids": [plan], "whole": true}));
    assert!(h.view(&[("tab", "primary")]).is_empty());
    assert_eq!(
        h.view(&[("view", "archive"), ("q", "is:muted")]),
        ["Garden plan"]
    );
    let foo = "Foo Bar <foo@example.org>";
    let re = "In-Reply-To: <plan@example.com>\nReferences: <plan@example.com>\n";
    h.come("more", foo, "Re: Garden plan", re, 60);
    assert!(h.view(&[("view", "inbox"), ("q", "garden")]).is_empty());
    // unmuted, the next answer comes
    h.act(json!({"do": "unmute", "ids": [plan], "whole": true}));
    h.come("more2", foo, "Re: Garden plan", re, 30);
    assert_eq!(h.view(&[("tab", "primary")]), ["Garden plan"]);
    // and Undo of a mute takes it all back
    h.act(json!({"undo": done["undo"]}));
    assert!(h.view(&[("view", "archive"), ("q", "is:muted")]).is_empty());
}

#[test]
fn a_letter_nobody_answered_comes_back_until_it_is_answered() {
    let mut h = Home::new("client-nudge");
    h.round();
    let plan = h.id("Garden plan");
    h.act(json!({"do": "archive", "ids": [plan], "whole": true}));
    let sent = |at: &str| {
        h.sql(&format!(
            "UPDATE mail_inbox SET nudge = {at} WHERE message_id LIKE '%answer@example.com%'"
        ));
    };
    let now = fusion_catalogue::clock::time();
    sent(&format!("{}", now + 60.0));
    assert!(h.view(&[("tab", "primary")]).is_empty());
    sent(&format!("{}", now - 60.0));
    let v = h.get("GET /api/mail/box", &[("tab", "primary")]);
    assert_eq!(v["items"][0]["subject"], "Garden plan", "{v}");
    assert!(v["items"][0]["unanswered"].is_number(), "{v}");
    // later, then done with
    let id = v["items"][0]["id"].clone();
    h.act(json!({"do": "snooze", "ids": [id], "whole": true, "until": now + 3600.0}));
    assert!(h.view(&[("tab", "primary")]).is_empty());
    sent(&format!("{}", now - 60.0));
    let done = h.act(json!({"do": "archive", "ids": [id], "whole": true}));
    assert!(h.view(&[("tab", "primary")]).is_empty());
    h.act(json!({"undo": done["undo"]}));
    assert_eq!(h.view(&[("tab", "primary")]), ["Garden plan"]);
    // answered: nothing to say
    let re =
        "In-Reply-To: <answer@example.com>\nReferences: <plan@example.com> <answer@example.com>\n";
    let new = h.come("yes", "Foo Bar <foo@example.org>", "Re: Garden plan", re, 5);
    let v = h.get("GET /api/mail/box", &[("tab", "primary")]);
    assert_eq!(v["items"][0]["unanswered"], Value::Null, "{v}");
    h.act(json!({"do": "archive", "ids": [new]}));
    assert!(h.view(&[("tab", "primary")]).is_empty());
}

#[test]
fn templates_searches_reminders_and_codes_are_kept_and_shown() {
    let mut h = Home::new("client-own");
    h.round();
    let v = h.does(
        "PUT /api/mail/own",
        &[],
        json!({"templates": [{"name": " Thanks ", "subject": "Thank you\nBcc: x@x.example",
                              "html": "<p onclick=\"x()\">Hello {name}</p><script>x()</script>"}],
               "searches": [{"q": "from:foo"}]}),
    );
    assert_eq!(
        v["templates"],
        json!([{"id": 1, "name": "Thanks", "subject": "Thank you Bcc: x@x.example", "html": "<p>Hello {name}</p>"}])
    );
    let b = h.get("GET /api/mail/boxes", &[]);
    assert_eq!(
        b["searches"],
        json!([{"id": 1, "name": "from:foo", "q": "from:foo", "unread": 1}])
    );
    // one list changed leaves the others
    let v = h.does("PUT /api/mail/own", &[], json!({"searches": []}));
    assert_eq!(v["templates"].as_array().unwrap().len(), 1);

    let (_, d) = call(
        &h.api,
        "POST /api/mail/drafts",
        &[],
        json!({"mode": "new", "account": "john"}),
    );
    assert!(d["id"].is_number(), "{d}");
    let id = d["id"].to_string();
    let put = |days: Value| {
        call(
            &h.api,
            "PUT /api/mail/drafts/{id}",
            &[("id", &id)],
            json!({"remind": days}),
        )
    };
    let v = put(json!(4));
    assert_eq!(v.1["remind"], 4, "{v:?}");
    assert_eq!(put(json!(0)).0, 400);
    assert_eq!(put(Value::Null).1["remind"], Value::Null);

    h.come(
        "code",
        "Example Bank <no-reply@bank.example>",
        "Your security code is 482 913",
        "",
        30,
    );
    let code = |h: &Home| {
        let v = h.get(
            "GET /api/mail/box",
            &[("view", "archive"), ("q", "security")],
        );
        v["items"][0]["code"].clone()
    };
    assert_eq!(code(&h), "482913");
    h.sql("UPDATE mail_inbox SET dated = dated - 7200 WHERE code IS NOT NULL");
    assert_eq!(code(&h), Value::Null);
}

#[test]
fn a_rule_whose_model_cant_be_asked_leaves_the_mail_and_says_so() {
    let mut h = Home::new("client-rules-ai");
    h.round();
    let v = h.does(
        "POST /api/mail/rules",
        &[],
        json!({"q": "from:bill.example", "ask": "It asks for money", "by": "gone", "put": "archive"}),
    );
    let n = v["rule"]["id"].to_string();
    // a search beside it goes on working
    h.does(
        "POST /api/mail/rules",
        &[],
        json!({"q": "from:bill.example", "star": true}),
    );
    let bill = h.come("bill", "Bill <hello@bill.example>", "You owe", "", 60);
    let other = h.come("tea", "Tea <hello@tea.example>", "Tea", "", 60);
    let at = |id: i64, k: &str| {
        let row = crate::inbox::row(&h.st, id).unwrap();
        fusion_reads::py::number(fusion_reads::db::at(&row, k)).unwrap_or(0.0)
    };
    // what no model is asked about isn't held up
    assert!(at(other, "ruled") > 0.0);
    for _ in 0..200 {
        if at(bill, "ruled") > 0.0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(at(bill, "ruled") > 0.0);
    assert!(at(bill, "starred") > 0.0);
    assert!(
        h.view(&[("view", "inbox")])
            .contains(&"You owe".to_string())
    );
    let own = h.get("GET /api/mail/own", &[]);
    let why = own["trouble"][n.as_str()].as_str().unwrap_or_default();
    assert!(why.contains("gone"), "{own}");
    // tried without examples, the newest email comes to be sorted by hand
    let v = h.does("POST /api/mail/rules/try", &[], json!({"by": "examples"}));
    assert!(v["emails"][0]["yes"].is_null(), "{v}");
    assert!(v["emails"].as_array().unwrap().len() > 2, "{v}");
}

#[test]
fn a_message_another_app_deletes_right_after_it_moved_goes_here_too() {
    let mut h = Home::new("client-between");
    h.round();
    let id = h.come("moved", "Tea <hello@tea.example>", "Moved and gone", "", 60);
    // moved to the garden here and there, and deleted there before this looked at it
    h.there.boxes[0]
        .has
        .retain(|m| !String::from_utf8_lossy(&m.raw).contains("moved@example.com"));
    h.sql(&format!("DELETE FROM mail_places WHERE inbox_id = {id}"));
    h.sql(&format!(
        "INSERT INTO mail_places(account, folder, uid_validity, uid, inbox_id) VALUES ('{}', 'Garden', 0, -{id}, {id})",
        h.a.id
    ));
    let garden = [("view", "folder"), ("folder", "Garden")];
    assert!(h.view(&garden).contains(&"Moved and gone".to_string()));
    h.round();
    assert!(!h.view(&garden).contains(&"Moved and gone".to_string()));
}
