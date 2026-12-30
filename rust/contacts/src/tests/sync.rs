//! A server in memory that does what CardDAV servers do: versions, sync tokens, 412.

use std::cell::RefCell;
use std::collections::BTreeMap;

use pycompat::Py;
use serde_json::{Value, json};

use super::{Home, home, run, vcard};
use crate::sync::{Changes, Did, Remote, Sent, Trouble, book};

#[derive(Default)]
struct Server {
    cards: RefCell<BTreeMap<String, (u32, String)>>,
    log: RefCell<Vec<(u32, String)>>,
    n: RefCell<u32>,
    /// It never says a new version after a write.
    quiet: bool,
    /// It has no tokens.
    plain: bool,
    refuses: RefCell<Option<String>>,
    offline: RefCell<bool>,
    puts: RefCell<u32>,
}

impl Server {
    fn set(&self, href: &str, text: &str) -> u32 {
        *self.n.borrow_mut() += 1;
        let n = *self.n.borrow();
        self.cards
            .borrow_mut()
            .insert(href.into(), (n, text.into()));
        self.log.borrow_mut().push((n, href.into()));
        n
    }
    fn drop(&self, href: &str) {
        *self.n.borrow_mut() += 1;
        self.cards.borrow_mut().remove(href);
        self.log.borrow_mut().push((*self.n.borrow(), href.into()));
    }
    fn text(&self, uid: &str) -> String {
        self.cards
            .borrow()
            .values()
            .find(|c| c.1.contains(&format!("UID:{uid}")))
            .map(|c| c.1.clone())
            .unwrap_or_default()
    }
    fn edit(&self, uid: &str, from: &str, to: &str) {
        let (href, text) = self
            .cards
            .borrow()
            .iter()
            .find(|(_, c)| c.1.contains(&format!("UID:{uid}")))
            .map(|(h, c)| (h.clone(), c.1.clone()))
            .unwrap();
        assert!(text.contains(from), "{text}");
        self.set(&href, &text.replace(from, to));
    }
}

impl Remote for Server {
    fn changes(&self, token: Option<&str>) -> Result<Changes, Trouble> {
        if *self.offline.borrow() {
            return Err(Trouble::Offline("can’t reach dav.example".into()));
        }
        let cards = self.cards.borrow();
        let since = token
            .and_then(|t| t.parse::<u32>().ok())
            .filter(|_| !self.plain);
        let v = |h: &String| cards.get(h).map(|c| (h.clone(), c.0.to_string()));
        Ok(match since {
            None => Changes {
                changed: cards.keys().filter_map(v).collect(),
                whole: true,
                token: (!self.plain).then(|| self.n.borrow().to_string()),
                gone: Vec::new(),
            },
            Some(s) => {
                let mut hrefs: Vec<String> = self
                    .log
                    .borrow()
                    .iter()
                    .filter(|(n, _)| *n > s)
                    .map(|(_, h)| h.clone())
                    .collect();
                hrefs.sort();
                hrefs.dedup();
                Changes {
                    changed: hrefs.iter().filter_map(v).collect(),
                    gone: hrefs
                        .iter()
                        .filter(|h| !cards.contains_key(*h))
                        .cloned()
                        .collect(),
                    token: Some(self.n.borrow().to_string()),
                    whole: false,
                }
            }
        })
    }
    fn get(&self, hrefs: &[String]) -> Result<Vec<Sent>, Trouble> {
        let c = self.cards.borrow();
        Ok(hrefs
            .iter()
            .filter_map(|h| c.get(h).map(|(n, t)| (h.clone(), n.to_string(), t.clone())))
            .collect())
    }
    fn place(&self, uid: &str) -> Result<String, Trouble> {
        Ok(format!("/book/{uid}.vcf"))
    }
    fn put(&self, href: &str, text: &str, over: Option<&str>) -> Result<Option<String>, Trouble> {
        *self.puts.borrow_mut() += 1;
        if let Some(r) = self
            .refuses
            .borrow()
            .as_ref()
            .filter(|r| text.contains(r.as_str()))
        {
            return Err(Trouble::Refused(format!("no {r} here")));
        }
        let there = self.cards.borrow().get(href).map(|c| c.0.to_string());
        match (over, there) {
            (Some(_), None) => return Err(Trouble::Missing),
            (None, Some(_)) => return Err(Trouble::Changed),
            (Some(a), Some(b)) if a != b => return Err(Trouble::Changed),
            _ => {}
        }
        let text = if self.quiet {
            text.replace("END:VCARD", "X-SERVER:was here\r\nEND:VCARD")
        } else {
            text.into()
        };
        let n = self.set(href, &text);
        Ok((!self.quiet).then(|| n.to_string()))
    }
    fn delete(&self, href: &str, version: Option<&str>) -> Result<(), Trouble> {
        let there = self.cards.borrow().get(href).map(|c| c.0.to_string());
        match there {
            None => Err(Trouble::Missing),
            Some(t) if version.is_some_and(|v| v != t) => Err(Trouble::Changed),
            Some(_) => {
                self.drop(href);
                Ok(())
            }
        }
    }
}

fn connected(h: &Home) {
    let st = h.st();
    crate::store::own_book(&st).unwrap();
    run(
        &st,
        "INSERT INTO contact_books(id, name, account, url, main, created) VALUES ('b', 'Work', 'acc', '/book/', 1, 1)",
        &[],
    );
    run(
        &st,
        "UPDATE contact_books SET main = 0 WHERE id = 'own'",
        &[],
    );
}

fn sync(h: &Home, s: &Server) -> Did {
    let d = book(&h.st(), "b", s).unwrap();
    // a second time does nothing: nothing goes round and round
    let puts = *s.puts.borrow();
    let again = book(&h.st(), "b", s).unwrap();
    assert_eq!((again.sent, again.came, again.went), (0, 0, 0));
    assert_eq!(*s.puts.borrow() - puts, again.refused as u32);
    d
}

fn save(h: &Home, name: &str, f: impl Fn(&mut Value)) {
    let v = h.one(name);
    let mut d = v["details"].clone();
    f(&mut d);
    h.yes("PUT /api/contacts/{id}", v["ref"].as_str().unwrap(), d);
}

#[test]
fn both_ways() {
    for (quiet, plain) in [(false, false), (true, false), (false, true)] {
        let h = home();
        let s = Server {
            quiet,
            plain,
            ..Server::default()
        };
        connected(&h);
        s.set(
            "/book/a.vcf",
            &vcard("Hina", &["TEL:0400000001", "X-ODD:kept", "UID:a"]),
        );
        s.set(
            "/book/b.vcf",
            &vcard("Omar Rivers", &["BDAY:1990-04-03", "UID:b"]),
        );
        assert_eq!(sync(&h, &s).came, 2);
        assert_eq!(h.names(), ["Hina", "Omar Rivers"]);
        assert_eq!(h.birthday("Omar Rivers").as_deref(), Some("1990-04-03"));
        assert_eq!(*s.puts.borrow(), 0, "connecting changes nothing there");
        // changed here, made here, deleted here
        save(&h, "Hina", |d| d["job"] = json!("Baker"));
        h.yes("POST /api/contacts", "", json!({"name": "Lena Rivers"}));
        assert_eq!(sync(&h, &s).sent, 2);
        assert!(
            s.text("a").contains("TITLE:Baker") && s.text("a").contains("X-ODD:kept"),
            "{}",
            s.text("a")
        );
        assert_eq!(s.cards.borrow().len(), 3);
        // changed there, made there, deleted there
        s.edit("a", "0400000001", "0400000002");
        s.set("/book/z.vcf", &vcard("Zed Reed", &["UID:z"]));
        s.drop("/book/b.vcf");
        let d = sync(&h, &s);
        assert_eq!((d.came, d.went), (2, 1));
        assert_eq!(h.names(), ["Hina", "Lena Rivers", "Zed Reed"]);
        assert_eq!(h.one("Hina")["phone"], "0400000002");
        // what was deleted there can be put back, and goes there again
        let gone = h.yes("GET /api/contacts/deleted", "", Value::Null);
        assert_eq!(gone["items"][0]["gone_by"], "server");
        h.yes(
            "POST /api/contacts/restore",
            "",
            json!({"cards": [gone["items"][0]["id"]]}),
        );
        sync(&h, &s);
        assert!(s.text("b").contains("Omar Rivers"));
        h.yes(
            "POST /api/contacts/delete",
            "",
            json!({"refs": [h.one("Zed Reed")["ref"]]}),
        );
        sync(&h, &s);
        assert_eq!(s.text("z"), "");
    }
}

#[test]
fn two_changes_at_once() {
    let h = home();
    let s = Server::default();
    connected(&h);
    s.set(
        "/book/a.vcf",
        &vcard("Hina", &["TEL:0400000001", "NOTE:old", "UID:a"]),
    );
    s.set(
        "/book/b.vcf",
        &vcard("Omar Rivers", &["TITLE:Doctor", "UID:b"]),
    );
    s.set("/book/c.vcf", &vcard("Ada Reed", &["UID:c"]));
    sync(&h, &s);
    save(&h, "Hina", |d| d["job"] = json!("Baker"));
    s.edit("a", "TEL:0400000001", "TEL:0400000002");
    // deleted here and changed there: what was written stays. Deleted there and changed here: the same.
    h.yes(
        "POST /api/contacts/delete",
        "",
        json!({"refs": [h.one("Omar Rivers")["ref"]]}),
    );
    s.edit("b", "Doctor", "Surgeon");
    save(&h, "Ada Reed", |d| d["job"] = json!("Pilot"));
    s.drop("/book/c.vcf");
    sync(&h, &s);
    let a = h.one("Hina");
    assert_eq!(
        (a["job"].as_str(), a["phone"].as_str()),
        (Some("Baker"), Some("0400000002"))
    );
    assert!(s.text("a").contains("Baker") && s.text("a").contains("0400000002"));
    assert_eq!(h.one("Omar Rivers")["job"], "Surgeon");
    assert!(s.text("c").contains("Pilot"));
}

#[test]
fn a_person_changed_in_fusion_changes_on_the_phone() {
    let h = home();
    let s = Server::default();
    connected(&h);
    s.set("/book/a.vcf", &vcard("Omar Rivers", &["UID:a"]));
    sync(&h, &s);
    h.st().rename_voice("Omar Rivers", "Omar Reed").unwrap();
    crate::settle::every(&h.st()).unwrap();
    sync(&h, &s);
    assert!(s.text("a").contains("FN:Omar Reed"));
    // and the other way
    s.edit("a", "FN:Omar Reed", "FN:Omar Moss");
    sync(&h, &s);
    assert_eq!(h.names(), ["Omar Moss"]);
}

#[test]
fn trouble_is_said_and_nothing_is_lost() {
    let h = home();
    let s = Server::default();
    connected(&h);
    h.yes("POST /api/contacts", "", json!({"name": "Omar Rivers"}));
    h.yes("POST /api/contacts", "", json!({"name": "Lena Rivers"}));
    *s.offline.borrow_mut() = true;
    // (what could go went; the rest is said)
    assert!(matches!(book(&h.st(), "b", &s), Err(Trouble::Offline(_))));
    let b = &crate::store::books(&h.st()).unwrap()[1];
    assert_eq!(b.error.as_deref(), Some("can’t reach dav.example"));
    *s.offline.borrow_mut() = false;
    *s.refuses.borrow_mut() = Some("Zed".into());
    h.yes("POST /api/contacts", "", json!({"name": "Zed Reed"}));
    h.yes("POST /api/contacts", "", json!({"name": "Ada Reed"}));
    let d = sync(&h, &s);
    assert_eq!((d.sent, d.refused), (1, 1));
    assert_eq!(h.one("Zed Reed")["error"], "no Zed here");
    assert_eq!(s.cards.borrow().len(), 3);
    // a book that can only be read is only read
    run(
        &h.st(),
        "UPDATE contact_books SET writable = 0 WHERE id = ?",
        &[Py::Str("b".into())],
    );
    let (st, v) = h.ask(
        "POST /api/contacts/delete",
        "",
        &[],
        json!({"refs": [h.one("Ada Reed")["ref"]]}),
    );
    assert_eq!(st, 400, "{v}");
    // what's added to someone in it is kept in Fusion's own
    save(&h, "Ada Reed", |d| d["job"] = json!("Pilot"));
    let v = h.one("Ada Reed");
    assert_eq!(
        (v["job"].as_str(), v["cards"].as_array().unwrap().len()),
        (Some("Pilot"), 2)
    );
}
