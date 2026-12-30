//! Contacts from files, and back out: vCard as every address book writes it, and the CSV that Google Contacts and
//! Outlook export. What's there already is added to, never written over, and an import can be taken back.

use std::collections::HashMap;

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_papers::store::{all, i, num, t, text, value_error};
use serde_json::{Value, json};

use crate::details::{self, Address, Details, Field};
use crate::store::{self, Held, cards, run};
use crate::vcard::{self, Card, short};
use crate::who;

/// The contacts in a file, and how many couldn't be read.
pub fn read(raw: &[u8]) -> Result<(Vec<Card>, usize)> {
    let start = raw.get(..raw.len().min(4096)).unwrap_or_default();
    let head = vcard::decoded(start).to_ascii_uppercase();
    if head.contains("BEGIN:VCARD") {
        return Ok(vcard::read(raw));
    }
    if head.starts_with("PK") || head.starts_with("%PDF") || head.contains('\0') {
        return Err(value_error(
            "that isn’t a contacts file. Choose a .vcf file, or a .csv from Google Contacts or Outlook",
        ));
    }
    table(&vcard::decoded(raw))
}

/// A column's name to compare: small letters, `E-mail 1 - Value` as `email 1 value`.
fn column(s: &str) -> String {
    s.to_lowercase()
        .replace("e-mail", "email")
        .replace(['-', '_', '/', ':', '.'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn table(textual: &str) -> Result<(Vec<Card>, usize)> {
    let first = textual.lines().next().unwrap_or("");
    let by = b",;\t"
        .iter()
        .copied()
        .max_by_key(|b| first.bytes().filter(|x| x == b).count())
        .unwrap_or(b',');
    let mut r = csv::ReaderBuilder::new()
        .delimiter(by)
        .flexible(true)
        .from_reader(textual.as_bytes());
    let bad_file = || {
        value_error(
            "no contacts in that file. It needs a first row that names its columns, such as Name, Email and Phone",
        )
    };
    let columns: Vec<String> = r
        .headers()
        .map_err(|_| bad_file())?
        .iter()
        .map(column)
        .collect();
    let knows = |c: &str| {
        matches!(
            c,
            "name"
                | "full name"
                | "first name"
                | "given name"
                | "last name"
                | "family name"
                | "email"
                | "email address"
                | "email 1 value"
                | "phone"
                | "phone 1 value"
                | "mobile phone"
                | "company"
                | "organization name"
        )
    };
    if !columns.iter().any(|c| knows(c)) {
        return Err(bad_file());
    }
    let (mut out, mut bad) = (Vec::new(), 0);
    for row in r.records() {
        let Ok(row) = row else {
            bad += 1;
            continue;
        };
        let at: HashMap<&str, &str> = columns
            .iter()
            .map(String::as_str)
            .zip(row.iter().map(str::trim))
            .filter(|(_, v)| !v.is_empty())
            .collect();
        if at.is_empty() {
            continue;
        }
        match of_row(&at).tidy() {
            Ok(d) => out.push(details::card(&d)),
            Err(_) => bad += 1,
        }
    }
    Ok((out, bad))
}

/// A row of Google's (its older columns too), Outlook's or a plain table.
fn of_row(at: &HashMap<&str, &str>) -> Details {
    let get = |names: &[&str]| -> String {
        names
            .iter()
            .find_map(|n| at.get(n))
            .map(|v| (*v).to_string())
            .unwrap_or_default()
    };
    // Outlook's Title is Mr or Dr, and it says Job Title for the other
    let outlook = at.contains_key("job title") || at.contains_key("business phone");
    let mut d = Details {
        name: get(&["name", "full name", "display name"]),
        prefix: if outlook {
            get(&["title"])
        } else {
            get(&["name prefix"])
        },
        given: get(&["first name", "given name"]),
        middle: get(&["middle name", "additional name"]),
        family: get(&["last name", "family name", "surname"]),
        suffix: get(&["name suffix", "suffix"]),
        nickname: get(&["nickname"]),
        company: get(&[
            "organization name",
            "organization 1 name",
            "company",
            "organization",
        ]),
        department: get(&[
            "organization department",
            "organization 1 department",
            "department",
        ]),
        job: get(&[
            "organization title",
            "organization 1 title",
            "job title",
            "role",
        ]),
        note: get(&["notes", "note"]),
        labels: get(&["labels", "group membership", "categories"])
            .split(" ::: ")
            .flat_map(|l| l.split(';'))
            .map(str::trim)
            // (Google's own groups, such as everyone in My Contacts)
            .filter(|l| !l.is_empty() && !l.starts_with('*'))
            .map(str::to_string)
            .collect(),
        ..Details::default()
    };
    let day = get(&["birthday", "date of birth"]);
    match day_of(&day) {
        Some(x) => d.birthday = x,
        None if !day.is_empty() && day != "0/0/00" => {
            // (03/04/1990 is two days: it's kept in words, for the owner to say)
            d.note = format!("{}\nBirthday: {day}", d.note).trim().to_string();
        }
        None => {}
    }
    let mut add = |kind: &str, label: &str, value: String, address: Option<Address>| {
        let label = label.trim_start_matches('*').trim();
        let label = match label.to_lowercase().as_str() {
            "home" | "work" | "mobile" | "main" | "other" | "pager" => label.to_lowercase(),
            "homefax" | "home fax" => "home fax".into(),
            "workfax" | "work fax" => "work fax".into(),
            _ => label.to_string(),
        };
        for v in value
            .split(" ::: ")
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            d.fields.push(Field {
                kind: kind.into(),
                label: label.clone(),
                value: v.into(),
                address: address.clone(),
                ..Field::default()
            });
        }
    };
    for n in 1..=20 {
        for (kind, word) in [
            ("email", "email"),
            ("phone", "phone"),
            ("link", "website"),
            ("relation", "relation"),
        ] {
            let l = get(&[&format!("{word} {n} label"), &format!("{word} {n} type")]);
            add(kind, &l, get(&[&format!("{word} {n} value")]), None);
        }
        let l = get(&[&format!("event {n} label"), &format!("event {n} type")]);
        if let Some(x) = day_of(&get(&[&format!("event {n} value")])) {
            add(
                "date",
                if l.is_empty() { "anniversary" } else { &l },
                x,
                None,
            );
        }
        let l = get(&[&format!("im {n} service"), &format!("im {n} label")]);
        add("chat", &l, get(&[&format!("im {n} value")]), None);
        let a = |k: &str| get(&[&format!("address {n} {k}")]);
        let street = [a("street"), a("extended address"), a("po box")]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let mut one = Address {
            street,
            city: a("city"),
            region: a("region"),
            postcode: a("postal code"),
            country: a("country"),
        };
        if one == Address::default() {
            one.street = a("formatted");
        }
        if one != Address::default() {
            let l = get(&[&format!("address {n} label"), &format!("address {n} type")]);
            add("address", &l, "address".into(), Some(one));
        }
    }
    for (c, kind, label) in [
        ("email", "email", ""),
        ("email address", "email", ""),
        ("email 2 address", "email", ""),
        ("email 3 address", "email", ""),
        ("phone", "phone", ""),
        ("phone number", "phone", ""),
        ("mobile", "phone", "mobile"),
        ("mobile phone", "phone", "mobile"),
        ("primary phone", "phone", "main"),
        ("home phone", "phone", "home"),
        ("home phone 2", "phone", "home"),
        ("business phone", "phone", "work"),
        ("business phone 2", "phone", "work"),
        ("company main phone", "phone", "work"),
        ("car phone", "phone", "Car"),
        ("other phone", "phone", "other"),
        ("pager", "phone", "pager"),
        ("home fax", "phone", "home fax"),
        ("business fax", "phone", "work fax"),
        ("other fax", "phone", "fax"),
        ("web page", "link", ""),
        ("website", "link", ""),
        ("personal web page", "link", "home"),
        ("spouse", "relation", "Spouse"),
        ("children", "relation", "Child"),
        ("manager's name", "relation", "Manager"),
        ("assistant's name", "relation", "Assistant"),
    ] {
        add(kind, label, get(&[c]), None);
    }
    if let Some(x) = day_of(&get(&["anniversary"])) {
        add("date", "anniversary", x, None);
    }
    for (c, label) in [
        ("home", "home"),
        ("business", "work"),
        ("other", "other"),
        ("", ""),
    ] {
        let a = |k: &str| get(&[format!("{c} {k}").trim()]);
        let one = Address {
            street: [
                a("street"),
                a("street 2"),
                a("street 3"),
                if c.is_empty() {
                    a("address")
                } else {
                    String::new()
                },
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
            city: a("city"),
            region: a("state"),
            postcode: a("postal code"),
            country: [a("country region"), a("country")]
                .into_iter()
                .find(|s| !s.is_empty())
                .unwrap_or_default(),
        };
        // (a country alone is what Outlook writes for everyone)
        if !one.street.is_empty() || !one.city.is_empty() {
            add("address", label, "address".into(), Some(one));
        }
    }
    // an address written as someone's email that isn't one stays, in the note
    let (fields, odd): (Vec<Field>, Vec<Field>) =
        std::mem::take(&mut d.fields).into_iter().partition(|f| {
            f.kind != "email" || f.value.contains('@') && !f.value.contains(char::is_whitespace)
        });
    d.fields = fields;
    for f in odd {
        d.note = format!("{}\nEmail: {}", d.note, f.value).trim().to_string();
    }
    d
}

/// A day in a table: `1990-04-03`, ` --04-03`, `3 April 1990`, or numbers that can only be one day.
fn day_of(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let say = |y: Option<i64>, m: i64, d: i64| {
        y.map_or(format!("--{m:02}-{d:02}"), |y| {
            format!("{y:04}-{m:02}-{d:02}")
        })
    };
    let n: Vec<i64> = s
        .split(['/', '.'])
        .filter_map(|p| p.trim().parse().ok())
        .collect();
    if let [a, b, y] = n[..] {
        let (m, d) = match (a, b) {
            (a, b) if a > 12 && b <= 12 => (b, a),
            (a, b) if b > 12 && a <= 12 => (a, b),
            (a, b) if a == b => (a, b),
            _ => return None,
        };
        return (y > 1000)
            .then(|| say(Some(y), m, d))
            .filter(|x| fusion_papers::days::parse(x).is_some());
    }
    fusion_papers::days::parse(s).map(|(y, m, d)| say(y, m, d))
}

/// What reading a file in did.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Read {
    pub added: usize,
    /// Were there, and had something added to them.
    pub filled: usize,
    /// Were there already, all of it.
    pub same: usize,
    pub failed: usize,
    pub batch: String,
}

impl Read {
    pub fn json(&self) -> Value {
        json!({"added": self.added, "filled": self.filled, "same": self.same, "failed": self.failed, "batch": self.batch})
    }
}

fn without_uid(c: &Card) -> Card {
    let mut c = c.clone();
    c.set("UID", None);
    c
}

/// The card in this book that this one is again: the same uid, the same words, or a shared address or number and a
/// name that agrees.
fn there(st: &Store, card: &Card, book: &str) -> Result<Option<Held>> {
    let uid = card.say("UID");
    if !uid.is_empty()
        && let Some(h) = cards(st, "c.book = ? AND c.uid = ?", &[t(book), t(&uid)])?.pop()
    {
        return Ok(Some(h));
    }
    let d = Details::of(card);
    for (kind, vals) in [("email", d.emails()), ("phone", d.phones())] {
        for v in vals {
            let same = cards(
                st,
                "c.book = ? AND c.gone IS NULL AND c.id IN (SELECT card_id FROM contact_values WHERE kind = ? AND value = ?)",
                &[t(book), t(kind), t(&v)],
            )?
            .into_iter()
            .find(|h| who::agree(&Details::of(&h.card).name, &d.name));
            if same.is_some() {
                return Ok(same);
            }
        }
    }
    let mine = without_uid(card);
    Ok(cards(
        st,
        "c.book = ? AND c.gone IS NULL AND c.name = ?",
        &[t(book), t(&d.name)],
    )?
    .into_iter()
    .find(|h| without_uid(&h.card).same_as(&mine)))
}

/// Cards read in: into `book` (the owner's main one when it isn't said), each with `label` when there's one.
pub fn import(
    st: &Store,
    given: Vec<Card>,
    book: Option<&str>,
    label: Option<&str>,
) -> Result<Read> {
    let book = store::book_for(st, book)?.id;
    crate::settle::every(st)?;
    let mut out = Read {
        batch: short(&store::new_uid()),
        ..Read::default()
    };
    for mut card in given {
        if let Some(l) = label.map(str::trim).filter(|l| !l.is_empty()) {
            let was = Details::of(&card);
            let mut to = was.clone();
            if !to.labels.iter().any(|x| x == l) {
                to.labels.push(l.into());
            }
            details::apply(&mut card, &was, &to, true);
        }
        let blank = card.find("FN").is_none();
        if blank && !store::is_group(&card) {
            // every card has a name: other apps don't take one without
            let was = Details::of(&card);
            if was.name.is_empty() {
                out.failed += 1;
                continue;
            }
            card.set(
                "FN",
                Some(vcard::Line::new("FN", &[], &vcard::escaped(&was.name))),
            );
        }
        match there(st, &card, &book)? {
            Some(h) if h.gone.is_some() => {
                store::restore(st, &[h.id])?;
                let mut now = h.card.clone();
                if vcard::fill(&mut now, &card) {
                    store::write(st, h.id, &now, true)?;
                }
                run(
                    st,
                    "UPDATE contact_cards SET batch = ? WHERE id = ?",
                    &[t(&out.batch), i(h.id)],
                )?;
                out.added += 1;
            }
            Some(h) => {
                let mut now = h.card.clone();
                if vcard::fill(&mut now, &card) {
                    run(
                        st,
                        "INSERT OR IGNORE INTO contact_filled(batch, card_id, was) VALUES (?, ?, ?)",
                        &[t(&out.batch), i(h.id), t(&h.card.text())],
                    )?;
                    store::write(st, h.id, &now, true)?;
                    who::addresses(st, h.id)?;
                    crate::settle::card(st, h.id)?;
                    out.filled += 1;
                } else {
                    out.same += 1;
                }
            }
            None => {
                let id = store::place(st, &mut card, &book, Some(&out.batch))?;
                crate::settle::card(st, id)?;
                out.added += usize::from(!store::is_group(&card));
            }
        }
    }
    Ok(out)
}

/// An import taken back: what it added goes, and what it added to is as it was, unless it was changed since.
pub fn undo(st: &Store, batch: &str) -> Result<usize> {
    if !crate::schema::here(st)? {
        return Ok(0);
    }
    let ids: Vec<i64> = all(
        st,
        "SELECT id FROM contact_cards WHERE batch = ? AND gone IS NULL",
        &[t(batch)],
    )?
    .iter()
    .filter_map(|r| num(r, "id"))
    .collect();
    // (taken back, not deleted: they aren't offered to be put back)
    store::drop_cards(st, &ids, "undo", true)?;
    let mut n = ids.len();
    for r in all(
        st,
        "SELECT f.card_id, f.was FROM contact_filled f JOIN contact_cards c ON c.id = f.card_id \
         WHERE f.batch = ? AND c.gone IS NULL",
        &[t(batch)],
    )? {
        let (Some(id), Some(was)) = (num(&r, "card_id"), Card::parse(text(&r, "was"))) else {
            continue;
        };
        store::write(st, id, &was, true)?;
        crate::settle::card(st, id)?;
        n += 1;
    }
    run(
        st,
        "DELETE FROM contact_filled WHERE batch = ?",
        &[t(batch)],
    )?;
    Ok(n)
}

/// These contacts as one vCard file: one card each, with everything any of its cards has.
pub fn export(st: &Store, keys: &[String]) -> Result<String> {
    let mut out = String::new();
    for k in keys {
        let mut held = store::of(st, k)?.into_iter();
        let Some(first) = held.next() else { continue };
        let mut card = first.card;
        for h in held {
            vcard::fill(&mut card, &h.card);
        }
        out.push_str(&card.text());
    }
    Ok(out)
}
