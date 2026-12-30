//! Chats exported from an app, read as a document with a part for each day: WhatsApp's `_chat.txt` (iPhone) and
//! `WhatsApp Chat with ….txt` (Android), and Telegram's `result.json` (one chat, or a whole account's); and the files
//! Fusion keeps from the chat apps it's connected to ([`kept`]). Each line is
//! `09:30 Ada: Hello`, so search, names and Ask read a chat as they read anything else, and its facts say which app,
//! who wrote, how much and between which days.

use std::path::Path;

use serde_json::{Value, json};

use crate::read::{Doc, Format, Meta, Part};

/// One message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    /// Year, month, day, hour, minute, as the export wrote them (the phone's own time).
    pub at: (i64, u32, u32, u32, u32),
    /// None: the app's own line ("Ada added Bob").
    pub from: Option<String>,
    pub text: String,
}

/// A chat.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chat {
    pub app: String,
    pub title: Option<String>,
    /// The email addresses the app gives for its people, by name.
    pub addresses: Vec<(String, String)>,
    pub messages: Vec<Message>,
}

impl Chat {
    /// Its name from the file's, where the app puts it there (`WhatsApp Chat with Ada.txt`).
    pub fn named(mut self, path: &Path) -> Chat {
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if let Some((_, name)) = stem.split_once("WhatsApp Chat with ") {
            self.title = Some(format!("WhatsApp chat with {}", name.trim()));
        }
        self
    }
}

/// Marks an export puts around names and times, which nobody sees.
fn bare(s: &str) -> String {
    s.chars()
        .filter(|c| {
            !matches!(
                c,
                '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{feff}'
            )
        })
        .map(|c| {
            if matches!(c, '\u{a0}' | '\u{202f}') {
                ' '
            } else {
                c
            }
        })
        .collect()
}

/// A WhatsApp line's date and time, as written, and what comes after.
struct Stamp<'a> {
    a: i64,
    b: i64,
    c: i64,
    hour: u32,
    minute: u32,
    half: bool,
    rest: &'a str,
}

fn number(s: &str) -> Option<(i64, &str)> {
    let n = s.bytes().take_while(u8::is_ascii_digit).count();
    if n == 0 || n > 4 {
        return None;
    }
    Some((s[..n].parse().ok()?, &s[n..]))
}

/// `[05/10/2026, 09:30:12] …` or `05/10/2026, 9:30 AM - …`.
fn stamp(line: &str) -> Option<Stamp<'_>> {
    let (inner, bracket) = match line.strip_prefix('[') {
        Some(r) => (r, true),
        None => (line, false),
    };
    let sep = |s: &str| -> Option<usize> { s.starts_with(['/', '.', '-']).then_some(1) };
    let (a, r) = number(inner)?;
    let r = &r[sep(r)?..];
    let (b, r) = number(r)?;
    let r = &r[sep(r)?..];
    let (c, r) = number(r)?;
    let r = r.trim_start_matches([',', '.', ' ']);
    let (hour, r) = number(r)?;
    let r = r.strip_prefix(':').or_else(|| r.strip_prefix('.'))?;
    let (minute, mut r) = number(r)?;
    if let Some(s) = r.strip_prefix(':').and_then(number) {
        r = s.1;
    }
    let mut hour = u32::try_from(hour).ok()?;
    let r = r.trim_start();
    let low: String = r.chars().take(4).collect::<String>().to_lowercase();
    let (half, r) = if low.starts_with("am") || low.starts_with("pm") {
        if low.starts_with('p') && hour < 12 {
            hour += 12;
        } else if low.starts_with('a') && hour == 12 {
            hour = 0;
        }
        (true, &r[2..])
    } else if low == "a.m." || low == "p.m." {
        if low.starts_with('p') && hour < 12 {
            hour += 12;
        } else if low.starts_with('a') && hour == 12 {
            hour = 0;
        }
        (true, &r[4..])
    } else {
        (false, r)
    };
    let r = if bracket {
        r.strip_prefix(']')?.trim_start()
    } else {
        r.trim_start().strip_prefix("- ")?
    };
    let minute = u32::try_from(minute).ok()?;
    (hour < 24 && minute < 60).then_some(Stamp {
        a,
        b,
        c,
        hour,
        minute,
        half,
        rest: r,
    })
}

/// A line as written: its date's three numbers, the hour and minute, who wrote it, and the words.
type RawLine = ((i64, i64, i64), u32, u32, Option<String>, String);

/// The order a file writes its dates in, told from all of them: a number over 12 can only be a day; when none says,
/// the order in which time never runs backwards; else day first, or month first where times say AM and PM and the
/// year has two digits (as US phones write them).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Order {
    Day,
    Month,
    Year,
}

fn date(o: Order, a: i64, b: i64, c: i64) -> Option<(i64, u32, u32)> {
    let (y, m, d) = match o {
        Order::Day => (c, b, a),
        Order::Month => (c, a, b),
        Order::Year => (a, b, c),
    };
    let y = if y < 100 { y + 2000 } else { y };
    let (m, d) = (u32::try_from(m).ok()?, u32::try_from(d).ok()?);
    ((1..=12).contains(&m) && (1..=31).contains(&d) && (1990..2200).contains(&y))
        .then_some((y, m, d))
}

fn order(dates: &[(i64, i64, i64)], half: bool) -> Order {
    if dates.iter().any(|d| d.0 > 31) {
        return Order::Year;
    }
    if dates.iter().any(|d| d.0 > 12) {
        return Order::Day;
    }
    if dates.iter().any(|d| d.1 > 12) {
        return Order::Month;
    }
    let steps_back = |o: Order| {
        dates
            .windows(2)
            .filter(|w| date(o, w[1].0, w[1].1, w[1].2) < date(o, w[0].0, w[0].1, w[0].2))
            .count()
    };
    match steps_back(Order::Day).cmp(&steps_back(Order::Month)) {
        std::cmp::Ordering::Less => Order::Day,
        std::cmp::Ordering::Greater => Order::Month,
        std::cmp::Ordering::Equal if half && dates.iter().all(|d| d.2 < 100) => Order::Month,
        std::cmp::Ordering::Equal => Order::Day,
    }
}

/// A text file as a WhatsApp chat; None when it isn't one (two of its first lines must start as WhatsApp's do).
pub fn whatsapp(text: &str) -> Option<Chat> {
    let mut head = text.lines().filter(|l| !l.trim().is_empty()).take(30);
    let first = bare(head.next()?);
    stamp(first.trim_start())?;
    if text.lines().nth(1).is_some()
        && !head.any(|l| stamp(bare(l).trim_start()).is_some())
        && !first.contains(": ")
    {
        return None;
    }
    let mut raw: Vec<RawLine> = Vec::new();
    let mut half = false;
    for line in text.lines() {
        let line = bare(line);
        if let Some(s) = stamp(line.trim_start()) {
            half |= s.half;
            // a sender's name has no line of its own to end it but ": "; the app's own lines have none
            let (from, body) = match s.rest.split_once(": ") {
                Some((n, b)) if n.chars().count() <= 80 && !n.trim().is_empty() => {
                    (Some(n.trim().trim_start_matches('~').trim().to_string()), b)
                }
                _ => match s.rest.strip_suffix(':') {
                    Some(n) if n.chars().count() <= 80 => (Some(n.trim().to_string()), ""),
                    _ => (None, s.rest),
                },
            };
            raw.push(((s.a, s.b, s.c), s.hour, s.minute, from, body.trim().into()));
        } else if let Some(last) = raw.last_mut() {
            last.4.push('\n');
            last.4.push_str(line.trim_end());
        }
    }
    let dates: Vec<_> = raw.iter().map(|r| r.0).collect();
    let o = order(&dates, half);
    let messages: Vec<Message> = raw
        .into_iter()
        .filter_map(|((a, b, c), h, min, from, text)| {
            let (y, m, d) = date(o, a, b, c)?;
            Some(Message {
                at: (y, m, d, h, min),
                from,
                text: text.trim().to_string(),
            })
        })
        .collect();
    (!messages.is_empty() && messages.iter().any(|m| m.from.is_some())).then_some(Chat {
        app: "WhatsApp".into(),
        title: None,
        addresses: Vec::new(),
        messages,
    })
}

fn telegram_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .map(|p| match p {
                Value::String(s) => s.as_str(),
                other => other["text"].as_str().unwrap_or_default(),
            })
            .collect(),
        _ => String::new(),
    }
}

/// `2026-10-05T09:30…`.
fn moment(d: &str) -> Option<(i64, u32, u32, u32, u32)> {
    let n = |r: std::ops::Range<usize>| d.get(r)?.parse::<u32>().ok();
    Some((
        i64::from(n(0..4)?),
        n(5..7)?,
        n(8..10)?,
        n(11..13)?,
        n(14..16)?,
    ))
}

/// A day of a chat as Fusion keeps it from an app it's connected to (`fusion_mattermost::days` writes them):
/// `{"fusion_chat": 1, "app", "chat", "people": [{"name", "email"}], "messages": [{"at", "from", "text", "reply",
/// "files": [{"name"}]}]}`.
pub fn kept(text: &str) -> Option<Chat> {
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    v["fusion_chat"].as_u64()?;
    let messages: Vec<Message> = v["messages"]
        .as_array()?
        .iter()
        .filter_map(|m| {
            let files = m["files"].as_array().into_iter().flatten();
            let mut said: Vec<String> = files
                .filter_map(|f| f["name"].as_str())
                .map(|n| format!("[{n}]"))
                .collect();
            said.extend(m["text"].as_str().map(str::to_string));
            said.retain(|s| !s.is_empty());
            let reply = if m["reply"] == true { "(reply) " } else { "" };
            Some(Message {
                at: moment(m["at"].as_str()?)?,
                from: m["from"].as_str().map(str::to_string),
                text: format!("{reply}{}", said.join(" ")),
            })
        })
        .collect();
    let (y, m, d, ..) = messages.first()?.at;
    let chat = v["chat"].as_str().unwrap_or("Chat");
    Some(Chat {
        app: v["app"].as_str().unwrap_or_default().to_string(),
        title: Some(format!("{chat}, {}", day_name((y, m, d)))),
        addresses: v["people"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| Some((p["name"].as_str()?.into(), p["email"].as_str()?.into())))
            .collect(),
        messages,
    })
}

fn telegram_chat(v: &Value) -> Option<Chat> {
    let mut messages = Vec::new();
    for m in v["messages"].as_array()? {
        let Some(at) = m["date"].as_str().and_then(moment) else {
            continue;
        };
        let mut text = telegram_text(&m["text"]);
        let kept = |k: &str| {
            m[k].as_str()
                .filter(|s| !s.starts_with('('))
                .and_then(|s| s.rsplit('/').next())
                .map(str::to_string)
        };
        if let Some(f) = kept("photo").or_else(|| kept("file")) {
            text = if text.is_empty() {
                format!("[{f}]")
            } else {
                format!("[{f}] {text}")
            };
        } else if text.is_empty() {
            text = match m["media_type"].as_str() {
                Some(t) => format!("[{}]", t.replace('_', " ")),
                None => match m["action"].as_str() {
                    Some(a) => a.replace('_', " "),
                    None => continue,
                },
            };
        }
        let from = m["from"].as_str().filter(|f| !f.trim().is_empty());
        messages.push(Message {
            at,
            from: from.map(str::to_string),
            text,
        });
    }
    (!messages.is_empty()).then(|| Chat {
        app: "Telegram".into(),
        title: v["name"].as_str().map(str::to_string),
        addresses: Vec::new(),
        messages,
    })
}

/// Telegram Desktop's `result.json`: its chat, or every chat of the account.
pub fn telegram(text: &str) -> Option<Vec<Chat>> {
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let chats: Vec<Chat> = match v["chats"]["list"].as_array() {
        Some(l) => l.iter().filter_map(telegram_chat).collect(),
        None => telegram_chat(&v).into_iter().collect(),
    };
    (!chats.is_empty()).then_some(chats)
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// `5 October 2026`.
fn day_name((y, m, d): (i64, u32, u32)) -> String {
    let month = (m as usize).checked_sub(1).and_then(|m| MONTHS.get(m));
    format!("{d} {} {y}", month.copied().unwrap_or(""))
}

fn seconds(at: (i64, u32, u32, u32, u32)) -> f64 {
    let (y, m, d, h, min) = at;
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * i64::from(m) + 2) / 5 + i64::from(d) - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    (days * 86_400 + i64::from(h) * 3600 + i64::from(min) * 60) as f64
}

/// Chats as a document: a part a day (each named by its day, and by its chat when there are several).
pub fn doc(chats: &[Chat]) -> Doc {
    let mut parts: Vec<Part> = Vec::new();
    let mut people: Vec<(String, usize)> = Vec::new();
    let mut count = 0;
    let mut span: Option<(f64, f64)> = None;
    for c in chats {
        let mut day = None;
        for m in &c.messages {
            let today = (m.at.0, m.at.1, m.at.2);
            if day != Some(today) {
                day = Some(today);
                let name = day_name(today);
                let title = match (&c.title, chats.len()) {
                    (Some(t), 2..) => format!("{t}, {name}"),
                    _ => name,
                };
                parts.push(Part {
                    n: parts.len() as i64 + 1,
                    title: Some(title),
                    level: 1,
                    text: String::new(),
                });
            }
            count += 1;
            let t = seconds(m.at);
            span = Some(span.map_or((t, t), |(a, b)| (a.min(t), b.max(t))));
            if let Some(f) = &m.from {
                match people.iter_mut().find(|p| &p.0 == f) {
                    Some(p) => p.1 += 1,
                    None => people.push((f.clone(), 1)),
                }
            }
            if let Some(p) = parts.last_mut() {
                if !p.text.is_empty() {
                    p.text.push('\n');
                }
                let who = m
                    .from
                    .as_ref()
                    .map(|f| format!("{f}: "))
                    .unwrap_or_default();
                p.text
                    .push_str(&format!("{:02}:{:02} {who}{}", m.at.3, m.at.4, m.text));
            }
        }
    }
    people.sort_by_key(|p| std::cmp::Reverse(p.1));
    let names: Vec<&str> = people.iter().take(200).map(|p| p.0.as_str()).collect();
    let app = chats.first().map_or("", |c| c.app.as_str());
    let title = match chats {
        [one] => one.title.clone().or_else(|| match names.len() {
            0 => None,
            1..=3 => Some(format!("{app} chat: {}", names.join(", "))),
            n => Some(format!(
                "{app} chat: {} and {} more",
                names[..2].join(", "),
                n - 2
            )),
        }),
        _ => Some(format!("{} {app} chats", chats.len())),
    };
    let mut meta = Meta {
        title,
        created: span.map(|s| s.0),
        modified: span.map(|s| s.1),
        ..Meta::default()
    };
    meta.extra.insert(
        "chat".into(),
        json!({"app": app, "people": names, "messages": count, "chats": chats.len(),
               "first": span.map(|s| s.0), "last": span.map(|s| s.1)}),
    );
    let addresses: serde_json::Map<String, Value> = chats
        .iter()
        .flat_map(|c| &c.addresses)
        .map(|(n, a)| (n.clone(), json!(a)))
        .collect();
    if !addresses.is_empty() {
        meta.extra["chat"]["addresses"] = Value::Object(addresses);
    }
    Doc {
        format: Format::Chat,
        meta,
        parts,
    }
}

#[cfg(test)]
mod tests {
    use fusion_resources::model::{is_chat, is_telegram};

    use super::*;

    #[test]
    fn an_iphones_whatsapp_chat() {
        let text = "\u{200e}[25/12/2025, 9:05:01\u{202f}PM] Ada Lovelace: Happy Christmas!\nand a good year\n\
[25/12/2025, 21:06:00] ~ Bob: \u{200e}<attached: 0002-PHOTO.jpg>\n[01/01/2026, 00:01:00] Ada Lovelace: 2026: here at last\n";
        let c = whatsapp(text).unwrap();
        assert_eq!(c.messages.len(), 3);
        assert_eq!(c.messages[0].at, (2025, 12, 25, 21, 5));
        assert_eq!(c.messages[0].text, "Happy Christmas!\nand a good year");
        assert_eq!(c.messages[1].from.as_deref(), Some("Bob"));
        assert_eq!(c.messages[2].text, "2026: here at last");
        let d = doc(&[c]);
        assert_eq!(d.parts.len(), 2);
        assert_eq!(d.parts[1].title.as_deref(), Some("1 January 2026"));
        assert_eq!(d.parts[1].text, "00:01 Ada Lovelace: 2026: here at last");
        let f = d.facts();
        assert_eq!(f["title"], json!("WhatsApp chat: Ada Lovelace, Bob"));
        assert_eq!(f["document"]["chat"]["messages"], json!(3));
        assert_eq!(f["dated"], json!(1_766_696_700.0));
    }

    #[test]
    fn an_androids_chat_and_the_order_of_its_dates() {
        let own = "10/5/26, 9:30 AM - Messages and calls are end-to-end encrypted.\n10/5/26, 9:30 AM - Ada: Hi\n10/14/26, 12:10 AM - Bob: Hello";
        let c = whatsapp(own).unwrap();
        assert_eq!(c.messages[0].from, None);
        assert_eq!(c.messages[2].at, (2026, 10, 14, 0, 10));
        // no number says which is the day: the order in which time goes forward
        let c = whatsapp("03.11.2025, 09:30 - Ada: Hi\n02.12.2025, 09:30 - Bob: Hello").unwrap();
        assert_eq!(c.messages[1].at, (2025, 12, 2, 9, 30));
        let c = whatsapp("2025-11-03, 09:30 - Ada: Hi\n2025-12-02, 09:30 - Bob: Hello").unwrap();
        assert_eq!(c.messages[0].at, (2025, 11, 3, 9, 30));
    }

    #[test]
    fn other_text_is_not_a_chat() {
        assert!(whatsapp("Dear Ada,\nHello: there").is_none());
        assert!(whatsapp("05/10/2026, 09:30 - 10:30 meeting\nminutes follow").is_none());
        assert!(whatsapp("2026-10-05 09:30:01 INFO server: started").is_none());
        assert!(whatsapp("").is_none());
    }

    #[test]
    fn a_day_kept_from_a_connected_app() {
        let day = r#"{
  "fusion_chat": 1, "app": "Mattermost", "server": "Acme", "chat": "Garden", "day": "2026-10-05",
  "people": [{"name": "Ada Lovelace", "email": "ada@example.com"}, {"name": "Builds"}],
  "messages": [{"id": "a", "at": "2026-10-05T09:30", "ms": 1, "from": "Ada Lovelace", "text": "Here", "files": [{"id": "f", "name": "plan.pdf", "kept": null}]},
               {"id": "b", "at": "2026-10-05T09:31", "ms": 2, "from": "Bob", "text": "Thanks", "reply": true}]}"#;
        assert!(is_chat(day.as_bytes()) && !is_chat(br#"{"a": "fusion_chat"}"#));
        let d = doc(&[kept(day).unwrap()]);
        assert_eq!(d.meta.title.as_deref(), Some("Garden, 5 October 2026"));
        assert_eq!(
            d.parts[0].text,
            "09:30 Ada Lovelace: [plan.pdf] Here\n09:31 Bob: (reply) Thanks"
        );
        let c = &d.facts()["document"]["chat"];
        assert_eq!(c["app"], json!("Mattermost"));
        assert_eq!(c["addresses"], json!({"Ada Lovelace": "ada@example.com"}));
        assert!(kept(r#"{"messages": []}"#).is_none());
    }

    #[test]
    fn telegrams_export() {
        let one = r#"{"name": "Ada", "type": "personal_chat", "id": 7, "messages": [
          {"id": 1, "type": "message", "date": "2026-10-05T09:30:00", "from": "Ada", "text": ["See ", {"type": "link", "text": "example.com"}]},
          {"id": 2, "type": "message", "date": "2026-10-05T09:31:00", "from": "Bob", "photo": "photos/a.jpg", "text": "nice"},
          {"id": 3, "type": "service", "date": "2026-10-06T09:31:00", "actor": "Bob", "action": "phone_call", "text": ""}]}"#;
        assert!(is_telegram(one.as_bytes()));
        let d = doc(&telegram(one).unwrap());
        assert_eq!(d.meta.title.as_deref(), Some("Ada"));
        assert_eq!(
            d.parts[0].text,
            "09:30 Ada: See example.com\n09:31 Bob: [a.jpg] nice"
        );
        assert_eq!(d.parts[1].text, "09:31 phone call");
        let all = format!(
            r#"{{"about": "Here is your Telegram data", "chats": {{"list": [{one}, {one}]}}}}"#
        );
        assert!(is_telegram(all.as_bytes()));
        let d = doc(&telegram(&all).unwrap());
        assert_eq!(d.parts.len(), 4);
        assert_eq!(d.parts[0].title.as_deref(), Some("Ada, 5 October 2026"));
        assert!(!is_telegram(br#"{"messages": []}"#));
    }
}
