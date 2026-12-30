//! Guests of an event the owner asks people to (ADR-228), and what those people are sent: an invitation, what changed
//! in it, or that it's off. iCloud, Google, Fastmail and any server that says it does (`calendar-auto-schedule`) write
//! to guests by themselves as soon as they have the event; for every other calendar Fusion's own email does, with these
//! letters. Each is worked out from an event's text before and after, so any change, a deletion and an Undo all say
//! just what's different to just those it's different for.

use crate::change::{main_of, single, span, which};
use crate::text::{self, Part};
use crate::zone::{self, Tz};

/// The most people one event asks.
pub const MOST: usize = 200;

/// `Ann Lee <ann@example.com>` or `ann@example.com`, as a name (or none) and an address.
pub fn parse(typed: &str) -> Option<(String, String)> {
    let s = typed.trim();
    let (name, address) = match s.strip_suffix('>').and_then(|s| s.rsplit_once('<')) {
        Some((n, a)) => (n.trim(), a.trim()),
        None => ("", s),
    };
    let address = address.to_lowercase();
    let odd = |c: char| c.is_whitespace() || c.is_control() || "<>()[],;:\\\"/?#%".contains(c);
    let (who, host) = address.split_once('@')?;
    if who.is_empty() || host.is_empty() || host.contains('@') || address.contains(odd) {
        return None;
    }
    let name = name
        .strip_prefix('"')
        .and_then(|n| n.strip_suffix('"'))
        .unwrap_or(name)
        .replace("\\\"", "'")
        .chars()
        .filter(|c| !c.is_control() && *c != '"')
        .take(200)
        .collect::<String>();
    let name = name.trim().to_string();
    let same = name.eq_ignore_ascii_case(&address);
    Some((if same { String::new() } else { name }, address))
}

/// The other way.
pub fn said(name: &str, address: &str) -> String {
    let name = name.trim();
    if name.is_empty() || name.eq_ignore_ascii_case(address) {
        return address.into();
    }
    let plain = |c: char| c.is_alphanumeric() || " '’-".contains(c);
    if name.chars().all(plain) {
        format!("{name} <{address}>")
    } else {
        format!("\"{}\" <{address}>", name.replace('"', "'"))
    }
}

/// Whose line it is: an address, in small letters.
pub(crate) fn address(l: &str) -> String {
    let bare = |s: &str| {
        let s = s.trim().to_lowercase();
        s.strip_prefix("mailto:").unwrap_or(&s).to_string()
    };
    // (iCloud names some people by a path of its own, with the address beside it)
    text::param(l, "EMAIL")
        .map(bare)
        .filter(|a| a.contains('@'))
        .unwrap_or_else(|| bare(text::value(l)))
}

/// Who asks people to an event; '' when nobody does.
pub(crate) fn organizer(e: &Part) -> String {
    e.line("ORGANIZER").map(address).unwrap_or_default()
}

/// Everyone who's asked, but whoever asks.
pub(crate) fn of(e: &Part) -> Vec<String> {
    let me = organizer(e);
    e.all("ATTENDEE")
        .map(|l| (text::param(l, "CN").unwrap_or_default(), address(l)))
        .filter(|(_, a)| *a != me)
        .map(|(n, a)| said(n, &a))
        .collect()
}

fn addresses(e: &Part) -> Vec<String> {
    of(e).iter().filter_map(|g| parse(g).map(|g| g.1)).collect()
}

fn line(which: &str, more: &str, who: &(String, String)) -> String {
    let (name, a) = who;
    let cn = if name.is_empty() {
        String::new()
    } else {
        format!(";CN=\"{name}\"")
    };
    format!("{which}{cn}{more}:mailto:{a}")
}

/// Puts who's asked in an event: those there already keep what they answered. `me`: who asks.
pub(crate) fn write(e: &mut Part, now: &[String], me: &str) -> Result<(), String> {
    let now: Vec<(String, String)> = now.iter().filter_map(|g| parse(g)).collect();
    if now.is_empty() {
        e.drop("ATTENDEE");
        e.drop("ORGANIZER");
        return Ok(());
    }
    if let Some(m) = parse(me).filter(|m| m.1 != organizer(e)) {
        // (another of the owner's addresses asks now: the one before isn't a guest of theirs)
        let was = organizer(e);
        e.lines
            .retain(|l| !(text::name(l).eq_ignore_ascii_case("ATTENDEE") && address(l) == was));
        e.set("ORGANIZER", Some(line("ORGANIZER", "", &m)));
    }
    let me = organizer(e);
    if me.is_empty() {
        return Err(
            "An event with guests needs an email address of yours to ask them from.".into(),
        );
    }
    let there = |l: &String| {
        !text::name(l).eq_ignore_ascii_case("ATTENDEE")
            || address(l) == me
            || now.iter().any(|g| g.1 == address(l))
    };
    e.lines.retain(there);
    let have: Vec<String> = e.all("ATTENDEE").map(address).collect();
    for g in now.iter().filter(|g| g.1 != me && !have.contains(&g.1)) {
        e.lines.push(line(
            "ATTENDEE",
            ";ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=TRUE",
            g,
        ));
    }
    Ok(())
}

/// It's at another time now: whoever said yes to the one before is asked again.
pub(crate) fn ask_again(e: &mut Part) {
    let me = organizer(e);
    for l in &mut e.lines {
        if text::name(l).eq_ignore_ascii_case("ATTENDEE") && address(l) != me {
            *l = text::with_param(l, "PARTSTAT", "NEEDS-ACTION");
            *l = text::with_param(l, "RSVP", "TRUE");
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Invited,
    Changed,
    Off,
    /// The owner's own answer to whoever asked them.
    Answer,
}

/// What some people are sent.
#[derive(Clone, Debug)]
pub struct Letter {
    pub kind: Kind,
    pub to: Vec<String>,
    /// Whose address it's from.
    pub from: String,
    pub ics: String,
    pub method: &'static str,
    pub title: String,
    /// "Friday 8 January 2027, 13:00 to 14:00 (Australia/Melbourne)".
    pub when: String,
    pub place: String,
    pub link: String,
    pub notes: String,
}

/// An event as a letter carries it: nothing of the owner's own, such as reminders.
fn outside(e: &Part) -> Part {
    let mut e = e.clone();
    e.parts.clear();
    e.lines.retain(|l| {
        let n = text::name(l).to_uppercase();
        !n.starts_with("X-") && !["CATEGORIES", "ATTACH", "COMMENT", "TRANSP"].contains(&&*n)
    });
    let now = zone::local(Tz::UTC, zone::now()).format("%Y%m%dT%H%M%SZ");
    e.set("DTSTAMP", Some(format!("DTSTAMP:{now}")));
    if e.line("SEQUENCE").is_none() {
        e.lines.push("SEQUENCE:0".into());
    }
    e
}

fn wrap(method: &str, events: Vec<Part>) -> String {
    let mut all = Part::new("VCALENDAR");
    all.lines = vec![
        "VERSION:2.0".into(),
        "PRODID:-//Fusion//Calendar//EN".into(),
        "CALSCALE:GREGORIAN".into(),
        format!("METHOD:{method}"),
    ];
    all.parts = events;
    text::zones(&mut all);
    all.text()
}

fn when(e: &Part, z: Tz) -> String {
    let Some((start, end, days)) = span(e, z) else {
        return String::new();
    };
    let day = |t: i64| zone::local(z, t).format("%A %-d %B %Y").to_string();
    let last = if days { (end - 1).max(start) } else { end };
    let clock = |t: i64| zone::local(z, t).format("%H:%M").to_string();
    let same = zone::local(z, start).date() == zone::local(z, last).date();
    let mut out = match (days, same) {
        (true, true) => day(start),
        (true, false) => format!("{} to {}", day(start), day(last)),
        (false, true) if start == end => format!("{}, {}", day(start), clock(start)),
        (false, true) => format!("{}, {} to {}", day(start), clock(start), clock(end)),
        (false, false) => format!(
            "{}, {} to {}, {}",
            day(start),
            clock(start),
            day(end),
            clock(end)
        ),
    };
    if !days {
        out.push_str(&format!(" ({})", z.name().replace('_', " ")));
    }
    if let Some(o) = crate::change::own_of(e, z).filter(|o| !o.repeats.is_empty()) {
        out.push_str(match o.repeats.as_str() {
            "daily" => ", every day",
            "weekdays" => ", every weekday",
            "weekly" => ", every week",
            "fortnightly" => ", every 2 weeks",
            "monthly" => ", every month",
            "yearly" => ", every year",
            _ => ", and it repeats",
        });
        if o.count > 0 {
            out.push_str(&format!(", {} times", o.count));
        } else if let Some(d) = zone::day(&o.until) {
            out.push_str(&d.format(", until %-d %B %Y").to_string());
        }
    }
    out
}

fn letter(
    kind: Kind,
    method: &'static str,
    to: Vec<String>,
    of: &Part,
    events: Vec<Part>,
    z: Tz,
) -> Letter {
    let link = of.line("URL").map(|l| text::value(l).trim().to_string());
    Letter {
        kind,
        to,
        from: organizer(of),
        ics: wrap(method, events),
        method,
        title: of.words("SUMMARY"),
        when: when(of, z),
        place: of.words("LOCATION"),
        link: link.unwrap_or_default(),
        notes: of.words("DESCRIPTION"),
    }
}

/// What people who are asked can see of an event.
fn seen(e: &Part, z: Tz) -> Vec<String> {
    let mut out = vec![format!("{:?}", span(e, z)), organizer(e)];
    for k in ["SUMMARY", "LOCATION", "DESCRIPTION", "URL", "STATUS"] {
        out.push(e.words(k).trim().to_string());
    }
    for k in ["RRULE", "RDATE"] {
        let mut all: Vec<String> = e.all(k).map(|l| text::value(l).to_uppercase()).collect();
        all.sort();
        out.push(all.join(","));
    }
    out
}

/// An event's text, taken apart: itself, the times of it that are different, and the times it isn't on.
struct Whole {
    main: Part,
    times: Vec<(i64, Part)>,
    not: Vec<i64>,
}

impl Whole {
    fn of(ics: &str, z: Tz) -> Option<Whole> {
        let all = text::parse(ics)?;
        let main = all.parts[main_of(&all)?].clone();
        let times = all.parts.iter().filter(|p| p.name == "VEVENT");
        let times = times
            .filter_map(|p| Some((which(p, z)?, p.clone())))
            .collect();
        let mut not = Vec::new();
        for l in main.all("EXDATE") {
            let zone = text::param(l, "TZID");
            let days = text::value(l).split(',');
            not.extend(days.filter_map(|v| text::moment(v, zone, z)));
        }
        Some(Whole { main, times, not })
    }

    /// How one of its times is; None: it isn't on then.
    fn at(&self, t: i64, z: Tz) -> Option<Part> {
        match self.times.iter().find(|x| x.0 == t) {
            Some((_, p)) => Some(p.clone()),
            None if self.not.contains(&t) => None,
            None => single(&self.main, t, z),
        }
    }

    fn everyone(&self) -> Vec<String> {
        let mut all = addresses(&self.main);
        for (_, p) in &self.times {
            all.extend(addresses(p));
        }
        all.sort();
        all.dedup();
        all
    }
}

fn called_off(e: &Part, to: &[String], more: i64) -> Part {
    let mut e = outside(e);
    let me = organizer(&e);
    e.lines.retain(|l| {
        !text::name(l).eq_ignore_ascii_case("ATTENDEE")
            || address(l) == me
            || to.contains(&address(l))
    });
    let n = e
        .line("SEQUENCE")
        .and_then(|l| text::value(l).trim().parse::<i64>().ok())
        .unwrap_or(0);
    e.set("SEQUENCE", Some(format!("SEQUENCE:{}", n + more)));
    e.set("STATUS", Some("STATUS:CANCELLED".into()));
    e
}

/// What guests are sent when an event goes from `before` to `after` (None: it isn't there).
pub fn letters(before: Option<&str>, after: Option<&str>, z: Tz) -> Vec<Letter> {
    let (b, a) = (
        before.and_then(|t| Whole::of(t, z)),
        after.and_then(|t| Whole::of(t, z)),
    );
    let mut out = Vec::new();
    let Some(a) = a else {
        // (all of it is off)
        if let Some(b) = b {
            let to = b.everyone();
            if !to.is_empty() {
                let e = called_off(&b.main, &to, 1);
                out.push(letter(Kind::Off, "CANCEL", to, &b.main, vec![e], z));
            }
        }
        return out;
    };
    let (is, was) = (
        addresses(&a.main),
        b.as_ref().map(|b| addresses(&b.main)).unwrap_or_default(),
    );
    let knew = b.as_ref().map(Whole::everyone).unwrap_or_default();
    let same = b
        .as_ref()
        .is_some_and(|b| seen(&b.main, z) == seen(&a.main, z));
    let whole = || {
        let mut all = vec![outside(&a.main)];
        all.extend(a.times.iter().map(|(_, p)| outside(p)));
        all
    };
    // the event itself: to those it's new for, those it changed for, and those who aren't asked any more
    let new: Vec<String> = is.iter().filter(|g| !was.contains(g)).cloned().collect();
    if !new.is_empty() {
        out.push(letter(
            Kind::Invited,
            "REQUEST",
            new.clone(),
            &a.main,
            whole(),
            z,
        ));
    }
    let stay: Vec<String> = is.iter().filter(|g| was.contains(g)).cloned().collect();
    if !same && !stay.is_empty() {
        out.push(letter(
            Kind::Changed,
            "REQUEST",
            stay.clone(),
            &a.main,
            whole(),
            z,
        ));
    }
    let left: Vec<String> = was.iter().filter(|g| !is.contains(g)).cloned().collect();
    if let Some(b) = b.as_ref().filter(|_| !left.is_empty()) {
        let e = called_off(&b.main, &left, 1);
        out.push(letter(
            Kind::Off,
            "CANCEL",
            left.clone(),
            &b.main,
            vec![e],
            z,
        ));
    }
    // then the times that are different by themselves, to those who weren't just sent all of it
    let told = |g: &String| new.contains(g) || (!same && stay.contains(g)) || left.contains(g);
    let mut at: Vec<i64> = a.times.iter().map(|t| t.0).chain(a.not.clone()).collect();
    if let Some(b) = &b {
        at.extend(b.times.iter().map(|t| t.0).chain(b.not.clone()));
    }
    at.sort_unstable();
    at.dedup();
    for t in at {
        let now = a.at(t, z);
        let then = b.as_ref().and_then(|b| b.at(t, z));
        let who = |p: &Option<Part>| -> Vec<String> {
            let all = p.as_ref().map(addresses).unwrap_or_default();
            all.into_iter().filter(|g| !told(g)).collect()
        };
        let (is, was) = (who(&now), who(&then));
        if let Some(p) = &now {
            let alike = then.as_ref().is_some_and(|o| seen(o, z) == seen(p, z));
            let (stay, new): (Vec<String>, Vec<String>) =
                is.iter().cloned().partition(|g| was.contains(g));
            if !new.is_empty() {
                let known = new.iter().all(|g| knew.contains(g));
                let kind = if known { Kind::Changed } else { Kind::Invited };
                out.push(letter(kind, "REQUEST", new, p, vec![outside(p)], z));
            }
            if !alike && !stay.is_empty() {
                out.push(letter(
                    Kind::Changed,
                    "REQUEST",
                    stay,
                    p,
                    vec![outside(p)],
                    z,
                ));
            }
        }
        let left: Vec<String> = was.into_iter().filter(|g| !is.contains(g)).collect();
        if let Some(p) = then.filter(|_| !left.is_empty()) {
            let e = called_off(&p, &left, 1);
            out.push(letter(Kind::Off, "CANCEL", left, &p, vec![e], z));
        }
    }
    out
}

/// The owner's answer, for whoever asked: `ics` with it in; `me`: the owner's own addresses.
pub(crate) fn reply(ics: &str, at: Option<i64>, me: &[String], z: Tz) -> Option<Letter> {
    let all = Whole::of(ics, z)?;
    let e = match at {
        Some(t) => all.at(t, z)?,
        None => all.main,
    };
    let to = organizer(&e);
    let mine = e
        .all("ATTENDEE")
        .find(|l| me.contains(&address(l)))?
        .to_string();
    if to.is_empty() || me.contains(&to) {
        return None;
    }
    let mut one = outside(&e);
    one.lines
        .retain(|l| !text::name(l).eq_ignore_ascii_case("ATTENDEE"));
    one.lines.push(mine.clone());
    let mut l = letter(Kind::Answer, "REPLY", vec![to], &e, vec![one], z);
    l.from = address(&mine);
    Some(l)
}

/// What a guest answered, in a letter of theirs.
#[derive(Clone, Debug, PartialEq)]
pub struct Answered {
    pub uid: String,
    pub at: Option<i64>,
    pub who: String,
    /// accepted | declined | tentative
    pub said: String,
}

/// The answers in a letter's calendar. `from`: who sent the letter; nobody answers for anyone else.
pub fn answers(raw: &str, from: &str, z: Tz) -> Vec<Answered> {
    let Some(all) = text::parse(raw).filter(|a| a.words("METHOD").eq_ignore_ascii_case("REPLY"))
    else {
        return Vec::new();
    };
    let events = all.parts.iter().filter(|p| p.name == "VEVENT");
    events
        .filter_map(|e| {
            let l = e
                .all("ATTENDEE")
                .find(|l| address(l).eq_ignore_ascii_case(from.trim()))?;
            let said = text::param(l, "PARTSTAT")?.to_lowercase();
            crate::change::ANSWERS
                .contains(&said.as_str())
                .then(|| Answered {
                    uid: e.words("UID").trim().to_string(),
                    at: which(e, z),
                    who: address(l),
                    said,
                })
        })
        .collect()
}
