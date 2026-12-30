//! People, their days and relationships, calendars, to-dos and documents.

use std::collections::{BTreeMap, HashSet};

use fusion_calendar::store as calendars;
use fusion_contacts::store as contacts;
use fusion_crypt::door;
use fusion_papers::{days, family, hidden, store as papers};
use serde_json::Value;

use crate::out::Go;
use crate::{Ctx, sql};

/// A value as vCard and iCalendar write it.
fn escaped(t: &str) -> String {
    t.replace('\\', "\\\\")
        .replace(',', "\\,")
        .replace(';', "\\;")
        .replace("\r\n", "\\n")
        .replace(['\n', '\r'], "\\n")
}

/// A line, folded at 75 bytes as both formats ask.
fn line(out: &mut String, l: &str) {
    let mut n = 0;
    for ch in l.chars() {
        if n + ch.len_utf8() > 74 {
            out.push_str("\r\n ");
            n = 1;
        }
        out.push(ch);
        n += ch.len_utf8();
    }
    out.push_str("\r\n");
}

/// One person as a card: vCard 3.0, which iCloud, Google and older phones all read.
fn card(name: &str, emails: &[String], birthday: Option<&str>) -> String {
    let mut out = String::new();
    // the last word as the family name, as contacts apps guess it too
    let (first, last) = name.rsplit_once(' ').unwrap_or((name, ""));
    line(&mut out, "BEGIN:VCARD");
    line(&mut out, "VERSION:3.0");
    line(&mut out, &format!("FN:{}", escaped(name)));
    line(
        &mut out,
        &format!("N:{};{};;;", escaped(last), escaped(first)),
    );
    for e in emails {
        line(&mut out, &format!("EMAIL;TYPE=INTERNET:{}", escaped(e)));
    }
    if let Some(b) = birthday {
        line(&mut out, &format!("BDAY:{b}"));
    }
    line(&mut out, "END:VCARD");
    out
}

pub fn people(c: &mut Ctx) -> Go<usize> {
    let named = sql::all(
        &c.st,
        "SELECT id, name FROM voices WHERE COALESCE(auto, 0) = 0 ORDER BY name COLLATE NOCASE",
        &[],
    )?;
    let mut emails: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    if c.has_table("mail_addresses") {
        for r in sql::all(
            &c.st,
            "SELECT voice_id, address FROM mail_addresses WHERE voice_id IS NOT NULL ORDER BY messages DESC, address",
            &[],
        )? {
            if let Some(v) = sql::int(&r, "voice_id") {
                emails.entry(v).or_default().push(sql::text(&r, "address"));
            }
        }
    }
    let mut birthdays: BTreeMap<String, String> = BTreeMap::new();
    let mut rows = vec![sql::row(["person", "day", "what", "note"])];
    for d in days::list(&c.st, &days::Filter::default())? {
        let of = |k: &str| d[k].as_str().unwrap_or_default().to_string();
        if d["kind"] == "birthday" {
            birthdays.insert(of("person"), of("date"));
        }
        rows.push(vec![of("person"), of("date"), of("title"), of("note")]);
    }
    if rows.len() > 1 {
        c.out.put("People/days.csv", sql::csv(&rows))?;
    }
    // everyone who has a card, with all it has; then those Fusion knows only by name
    let carded = contacts::keys(&c.st, &contacts::Filter::default())?;
    let mut cards = fusion_contacts::files::export(&c.st, &carded)?;
    let carded: HashSet<String> = carded.into_iter().collect();
    let mut n = carded.len();
    for p in &named {
        if sql::int(p, "id").is_some_and(|i| carded.contains(&format!("v{i}"))) {
            continue;
        }
        n += 1;
        let name = sql::text(p, "name");
        let own = sql::int(p, "id").and_then(|i| emails.get(&i));
        cards.push_str(&card(
            &name,
            own.map(Vec::as_slice).unwrap_or_default(),
            birthdays.get(&name).map(String::as_str),
        ));
    }
    if n > 0 {
        c.out.put("People/contacts.vcf", cards)?;
    }
    let ties = family::read(&c.st, &[], None)?;
    let mut rows = vec![sql::row(["person", "is", "of"])];
    for t in ties["ties"].as_array().into_iter().flatten() {
        let of = |k: &str| t[k].as_str().unwrap_or_default().to_string();
        rows.push(vec![of("src_name"), of("src_word"), of("dst_name")]);
        rows.push(vec![of("dst_name"), of("dst_word"), of("src_name")]);
    }
    if rows.len() > 1 {
        c.out.put("People/relationships.csv", sql::csv(&rows))?;
    }
    if c.has_table("mail_addresses") {
        sql::table(
            c,
            "People/email addresses.csv",
            "SELECT a.address, a.name, v.name AS person, a.messages, {day:a.first_seen} AS first_seen, \
             {day:a.last_seen} AS last_seen FROM mail_addresses a LEFT JOIN voices v ON v.id = a.voice_id \
             ORDER BY a.messages DESC, a.address",
            &[],
        )?;
    }
    if c.has_table("resource_people") {
        sql::table(
            c,
            "People/what's about them.csv",
            "SELECT v.name AS person, COALESCE(NULLIF(r.title, ''), r.name) AS title, r.kind, \
             CASE WHEN r.media_id IS NULL THEN 'x' || r.id ELSE 'm' || r.media_id END AS file \
             FROM resource_people p JOIN voices v ON v.id = p.voice_id JOIN resources r ON r.id = p.resource_id \
             ORDER BY v.name COLLATE NOCASE, title",
            &[],
        )?;
    }
    Ok(n)
}

pub fn calendar(c: &mut Ctx) -> Go<usize> {
    let mut n = 0;
    let zone = fusion_calendar::zone::here();
    for cal in calendars::list(&c.home)? {
        let text = if cal.writes() {
            fusion_calendar::items::export(&c.home, &cal.id, zone)
        } else {
            // one that's only read: as whoever keeps it wrote it (birthdays and to-dos are in files of their own)
            let at = calendars::folder(&c.home).join(format!("{}.ics", cal.id));
            match door::read_to_string(&at) {
                Ok(t) => Ok(t),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    fusion_calendar::items::export(&c.home, &cal.id, zone)
                }
                Err(e) => Err(format!("It couldn't be read: {e}")),
            }
        };
        match text {
            Ok(t) if t.contains("BEGIN:VEVENT") => {
                c.out.put(
                    format!("Calendar/{}.ics", crate::files::tame(&slash(&cal.name))),
                    t,
                )?;
                n += 1;
            }
            Ok(_) => {}
            Err(e) => c.out.miss(format!("The calendar {}", cal.name), e),
        }
    }
    Ok(n)
}

/// A name that's one folder or file: no slash.
pub fn slash(name: &str) -> String {
    name.replace('/', "-")
}

pub fn todos(c: &mut Ctx) -> Go<usize> {
    if !c.has_table("todos") {
        return Ok(0);
    }
    let homes = c.has_table("homes");
    let (name, join) = if homes {
        ("h.name", "LEFT JOIN homes h ON h.id = t.home_id")
    } else {
        ("NULL", "")
    };
    let q = format!(
        "SELECT t.uid, t.text, {name} AS project, t.due, {{day:t.done}} AS done, {{day:t.created}} AS created, \
         {{day:t.updated}} AS updated FROM todos t {join} WHERE t.deleted IS NULL ORDER BY t.created, t.id"
    );
    let n = sql::table(c, "To-dos/todos.csv", &q, &[])?;
    if n == 0 {
        return Ok(0);
    }
    let mut out = String::new();
    line(&mut out, "BEGIN:VCALENDAR");
    line(&mut out, "VERSION:2.0");
    line(&mut out, "PRODID:-//Fusion//Export//EN");
    for t in sql::all(&c.st, &q, &[])? {
        // 2026-12-30T10:00:00Z as 20261230T100000Z
        let at = |k: &str| sql::text(&t, k).replace(['-', ':'], "");
        line(&mut out, "BEGIN:VTODO");
        line(&mut out, &format!("UID:{}", escaped(&sql::text(&t, "uid"))));
        line(&mut out, &format!("DTSTAMP:{}", at("updated")));
        line(&mut out, &format!("CREATED:{}", at("created")));
        line(
            &mut out,
            &format!("SUMMARY:{}", escaped(&sql::text(&t, "text"))),
        );
        if !at("due").is_empty() {
            line(&mut out, &format!("DUE;VALUE=DATE:{}", at("due")));
        }
        if !sql::text(&t, "project").is_empty() {
            line(
                &mut out,
                &format!("CATEGORIES:{}", escaped(&sql::text(&t, "project"))),
            );
        }
        if at("done").is_empty() {
            line(&mut out, "STATUS:NEEDS-ACTION");
        } else {
            line(&mut out, "STATUS:COMPLETED");
            line(&mut out, &format!("COMPLETED:{}", at("done")));
        }
        line(&mut out, "END:VTODO");
    }
    line(&mut out, "END:VCALENDAR");
    c.out.put("To-dos/todos.ics", out)?;
    Ok(n)
}

pub fn documents(c: &mut Ctx) -> Go<usize> {
    let all = papers::list(
        &c.st,
        &papers::Filter {
            state: Some("filed".into()),
            ..papers::Filter::default()
        },
    )?;
    let mut rows = vec![sql::row([
        "title", "people", "category", "kind", "expires", "replaced", "note", "file",
    ])];
    let mut fields = vec![sql::row(["title", "people", "field", "value", "file"])];
    for p in &all {
        let of = |k: &str| {
            p.get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let who = p
            .get("people")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("; ");
        let id = p.get("id").and_then(Value::as_i64).unwrap_or(0);
        let r = match p.get("media_id").and_then(Value::as_i64) {
            Some(m) => format!("m{m}"),
            None => format!("x{id}"),
        };
        let file = c.place(&r);
        let old = p.get("old").and_then(Value::as_bool).unwrap_or(false);
        rows.push(vec![
            of("title"),
            who.clone(),
            of("section_name"),
            of("type_name"),
            of("expires"),
            if old { "yes".into() } else { String::new() },
            of("note"),
            file.clone(),
        ]);
        for (label, value, _) in hidden::taken_away(&c.st, id)? {
            fields.push(vec![of("title"), who.clone(), label, value, file.clone()]);
        }
    }
    if all.is_empty() {
        return Ok(0);
    }
    c.out.put("Documents/documents.csv", sql::csv(&rows))?;
    if fields.len() > 1 {
        c.out
            .put("Documents/what they say.csv", sql::csv(&fields))?;
    }
    Ok(all.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_are_as_the_standard_says() {
        let c = card(
            "Ana de la Cruz; MD",
            &["ana@example.org".into()],
            Some("1980-03-02"),
        );
        assert_eq!(
            c,
            "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ana de la Cruz\\; MD\r\nN:MD;Ana de la Cruz\\;;;;\r\n\
             EMAIL;TYPE=INTERNET:ana@example.org\r\nBDAY:1980-03-02\r\nEND:VCARD\r\n"
        );
    }

    #[test]
    fn long_lines_fold_between_letters() {
        let mut out = String::new();
        line(&mut out, &format!("SUMMARY:{}", "é".repeat(100)));
        assert!(out.lines().all(|l| l.len() <= 75), "{out}");
        assert_eq!(
            out.replace("\r\n ", "").trim_end(),
            format!("SUMMARY:{}", "é".repeat(100))
        );
    }
}
