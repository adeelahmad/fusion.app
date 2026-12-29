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
