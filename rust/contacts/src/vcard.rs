//! vCards, line by line. A card from another app holds more than Fusion shows (keys, sounds, an app's own lines), and
//! all of it has to go back as it came. So a card is kept as its lines, each with the text it was read from, and a
//! change touches only the lines it is about.
//!
//! A line and what other lines say of it (`item1.TEL` and `item1.X-ABLabel`) are one [`Unit`].

use calcard::vcard::VCardVersion;
use calcard::{Entry, Parser};
use sha2::{Digest, Sha256};

/// How many cards one file can hold.
const MOST: usize = 50_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub group: Option<String>,
    /// In capitals.
    pub name: String,
    /// As written, without the `;` before each.
    pub(crate) params: Vec<String>,
    /// As written: escaped.
    pub value: String,
}

/// A line, and those of the same group.
#[derive(Clone, Debug, PartialEq)]
pub struct Unit(pub Vec<Line>);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub units: Vec<Unit>,
}

/// Some letters and numbers that stand for a text.
pub fn short(s: &str) -> String {
    let d = Sha256::digest(s.as_bytes());
    d.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// A value as it's meant: `\n`, `\,` and `\;` undone.
pub fn plain(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n' | 'N') => out.push('\n'),
            Some('r') => {}
            Some(x) => out.push(x),
            None => out.push('\\'),
        }
    }
    out
}

pub fn escaped(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for c in v.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => {}
            '\\' | ',' | ';' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// A value's parts, cut at `by` where it isn't escaped, each as it's meant.
pub fn parts(v: &str, by: char) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c == by {
            out.push(String::new());
            continue;
        }
        if let Some(last) = out.last_mut() {
            last.push(c);
            if c == '\\'
                && let Some(n) = it.next()
            {
                last.push(n);
            }
        }
    }
    out.iter().map(|p| plain(p)).collect()
}

impl Line {
    pub fn new(name: &str, params: &[&str], value: &str) -> Line {
        Line {
            group: None,
            name: name.into(),
            params: params.iter().map(|p| (*p).to_string()).collect(),
            value: value.into(),
        }
    }

    fn read(s: &str) -> Option<Line> {
        // (a colon in quotes is part of a parameter)
        let (mut quoted, mut cuts, mut colon) = (false, Vec::new(), None);
        for (i, c) in s.char_indices() {
            match c {
                '"' => quoted = !quoted,
                ';' if !quoted => cuts.push(i),
                ':' if !quoted => {
                    colon = Some(i);
                    break;
                }
                _ => {}
            }
        }
        let colon = colon?;
        let mut pieces = Vec::new();
        let mut from = 0;
        for c in cuts {
            pieces.push(&s[from..c]);
            from = c + 1;
        }
        pieces.push(&s[from..colon]);
        let head = pieces.first()?.trim();
        let (group, name) = match head.rsplit_once('.') {
            Some((g, n)) => (Some(g.to_string()), n),
            None => (None, head),
        };
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return None;
        }
        Some(Line {
            group,
            name: name.to_ascii_uppercase(),
            params: pieces[1..]
                .iter()
                .filter(|p| !p.trim().is_empty())
                .map(|p| p.trim().to_string())
                .collect(),
            value: s[colon + 1..].to_string(),
        })
    }

    /// Without its group: two apps can number the same line differently.
    fn bare(&self) -> String {
        let mut s = self.name.clone();
        for p in &self.params {
            s.push(';');
            s.push_str(p);
        }
        s.push(':');
        s.push_str(&self.value);
        s
    }

    /// A parameter's values, in small letters unless it's text: `TYPE=HOME,pref`, `TYPE=HOME;TYPE=pref`, `HOME;pref`.
    pub fn param(&self, name: &str) -> Vec<String> {
        let mut out = Vec::new();
        for p in &self.params {
            let (k, v) = p.split_once('=').unwrap_or(("TYPE", p));
            if k.eq_ignore_ascii_case(name) {
                out.extend(
                    v.split(',')
                        .map(|x| x.trim().trim_matches('"').to_string())
                        .filter(|x| !x.is_empty()),
                );
            }
        }
        out
    }

    pub fn types(&self) -> Vec<String> {
        self.param("TYPE")
            .iter()
            .map(|t| t.to_ascii_lowercase())
            .collect()
    }

    /// The types changed; every other parameter stays.
    pub fn set_types(&mut self, types: &[String]) {
        self.params.retain(|p| {
            p.split_once('=')
                .is_some_and(|(k, _)| !k.eq_ignore_ascii_case("TYPE"))
        });
        for (n, t) in types.iter().enumerate() {
            self.params
                .insert(n, format!("TYPE={}", t.to_ascii_uppercase()));
        }
    }

    pub fn text(&self) -> String {
        plain(&self.value)
    }

    fn write(&self, group: Option<&str>, out: &mut String) {
        let mut s = String::new();
        if let Some(g) = group {
            s.push_str(g);
            s.push('.');
        }
        s.push_str(&self.bare());
        // at most 75 bytes a line, never in the middle of a letter
        let mut n = 0;
        for c in s.chars() {
            if n + c.len_utf8() > 75 {
                out.push_str("\r\n ");
                n = 1;
            }
            out.push(c);
            n += c.len_utf8();
        }
        out.push_str("\r\n");
    }
}

/// Lines that say something of the line they're grouped with.
fn aside(name: &str) -> bool {
    matches!(
        name,
        "X-ABLABEL" | "X-ABADR" | "X-APPLE-SUBLOCALITY" | "X-APPLE-SUBADMINISTRATIVEAREA"
    )
}

impl Unit {
    /// The line it's about.
    pub fn main(&self) -> Option<&Line> {
        self.0.iter().find(|l| !aside(&l.name)).or(self.0.first())
    }

    pub fn main_mut(&mut self) -> Option<&mut Line> {
        let at = self.0.iter().position(|l| !aside(&l.name)).unwrap_or(0);
        self.0.get_mut(at)
    }

    pub fn name(&self) -> &str {
        self.main().map_or("", |l| l.name.as_str())
    }

    /// The owner's or the app's own word for it (`X-ABLabel`).
    pub fn own_label(&self) -> Option<String> {
        let l = self.0.iter().find(|l| l.name == "X-ABLABEL")?.text();
        let l = l.trim();
        let l = l
            .strip_prefix("_$!<")
            .and_then(|x| x.strip_suffix(">!$_"))
            .unwrap_or(l);
        (!l.is_empty()).then(|| l.to_string())
    }

    /// The same for the same lines, whatever group they're in.
    pub fn key(&self) -> String {
        let mut all: Vec<String> = self.0.iter().map(Line::bare).collect();
        all.sort();
        all.join("\n")
    }

    pub fn id(&self) -> String {
        short(&self.key())
    }
}

impl From<Line> for Unit {
    fn from(l: Line) -> Unit {
        Unit(vec![l])
    }
}

/// The cards in a file, and how many couldn't be read.
pub fn read(raw: &[u8]) -> (Vec<Card>, usize) {
    let text = decoded(raw);
    let mut unfolded = String::with_capacity(text.len());
    for l in text.split('\n') {
        let l = l.strip_suffix('\r').unwrap_or(l);
        if let Some(rest) = l.strip_prefix([' ', '\t']) {
            unfolded.push_str(rest);
        } else {
            unfolded.push('\n');
            unfolded.push_str(l);
        }
    }
    let (mut out, mut bad) = (Vec::new(), 0);
    let mut now: Option<Vec<Line>> = None;
    // (old cards: read by the reader that knows them)
    let mut old = false;
    for l in unfolded.split('\n').filter(|l| !l.trim().is_empty()) {
        let up = l.trim().to_ascii_uppercase();
        if up == "BEGIN:VCARD" {
            bad += usize::from(now.is_some());
            now = Some(Vec::new());
        } else if up == "END:VCARD" {
            match now.take() {
                Some(lines) if lines.iter().any(|l| l.name != "VERSION") => {
                    if out.len() < MOST {
                        out.push(Card::of(lines));
                    } else {
                        bad += 1;
                    }
                }
                _ => bad += 1,
            }
        } else if let Some(lines) = &mut now
            && let Some(line) = Line::read(l)
        {
            old |= line.name == "VERSION" && line.value.trim().starts_with('2');
            lines.push(line);
        }
    }
    bad += usize::from(now.is_some());
    if old {
        return newer(&text).map_or((out, bad), |again| (again, bad));
    }
    (out, bad)
}

/// Cards of version 2.1 as 3.0: their letters (`=C3=A9`) and bare parameters read as they were meant.
fn newer(text: &str) -> Option<Vec<Card>> {
    let mut p = Parser::new(text);
    let mut all = String::new();
    // (never more turns than there are lines, whatever the text is)
    for _ in 0..=text.lines().count() {
        match p.entry() {
            Entry::VCard(c) => c.write_to(&mut all, VCardVersion::V3_0).ok()?,
            Entry::Eof => break,
            _ => {}
        }
    }
    let (cards, _) = read(all.as_bytes());
    (!cards.is_empty()).then_some(cards)
}

/// UTF-8, or what older programs wrote: UTF-16 with its mark, or Latin letters a byte each.
pub(crate) fn decoded(raw: &[u8]) -> String {
    let wide = |of: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = raw[2..].as_chunks::<2>().0.iter().map(|b| of(*b)).collect();
        String::from_utf16_lossy(&units)
    };
    if raw.starts_with(&[0xFF, 0xFE]) {
        return wide(u16::from_le_bytes);
    }
    if raw.starts_with(&[0xFE, 0xFF]) {
        return wide(u16::from_be_bytes);
    }
    // (a letter can be cut in two by a fold, so folds are undone before it's checked)
    let mut joined = Vec::with_capacity(raw.len());
    let mut i = 0;
    let body = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    while i < body.len() {
        let rest = &body[i..];
        let fold = match rest {
            [b'\r', b'\n', b' ' | b'\t', ..] => 3,
            [b'\n', b' ' | b'\t', ..] => 2,
            _ => 0,
        };
        if fold > 0 {
            i += fold;
        } else {
            joined.push(body[i]);
            i += 1;
        }
    }
    match String::from_utf8(joined) {
        Ok(s) => s,
        Err(e) => e.as_bytes().iter().map(|b| char::from(*b)).collect(),
    }
}

impl Card {
    fn of(lines: Vec<Line>) -> Card {
        let mut c = Card::default();
        for l in lines {
            let mate = l.group.as_ref().and_then(|g| {
                c.units.iter_mut().find(|u| {
                    u.0.first().is_some_and(|f| {
                        f.group
                            .as_deref()
                            .is_some_and(|x| x.eq_ignore_ascii_case(g))
                    })
                })
            });
            match mate {
                Some(u) => u.0.push(l),
                None => c.units.push(l.into()),
            }
        }
        c
    }

    /// One card, from text Fusion kept.
    pub fn parse(s: &str) -> Option<Card> {
        read(s.as_bytes()).0.into_iter().next()
    }

    pub fn new() -> Card {
        Card {
            units: vec![Line::new("VERSION", &[], "3.0").into()],
        }
    }

    pub fn find(&self, name: &str) -> Option<&Line> {
        self.units.iter().find(|u| u.name() == name)?.main()
    }

    /// What a line says, trimmed; '' when there's none.
    pub fn say(&self, name: &str) -> String {
        self.find(name)
            .map(|l| l.text().trim().to_string())
            .unwrap_or_default()
    }

    /// The one line of this name: changed where it is, added, or (no value) taken away.
    pub fn set(&mut self, name: &str, value: Option<Line>) {
        let at = self.units.iter().position(|u| u.name() == name);
        match (at, value) {
            (Some(at), Some(l)) => {
                if let Some(m) = self.units[at].main_mut() {
                    *m = Line {
                        group: m.group.take(),
                        ..l
                    };
                }
            }
            (None, Some(l)) => self.units.push(l.into()),
            (_, None) => self.units.retain(|u| u.name() != name),
        }
    }

    pub fn v4(&self) -> bool {
        self.say("VERSION").starts_with('4')
    }

    /// The whole card, its version first, its groups numbered so no two are one.
    pub fn text(&self) -> String {
        let mut out = String::from("BEGIN:VCARD\r\n");
        let version = self.say("VERSION");
        out.push_str(&format!(
            "VERSION:{}\r\n",
            if version.is_empty() { "3.0" } else { &version }
        ));
        let mut used: Vec<String> = Vec::new();
        for u in self.units.iter().filter(|u| u.name() != "VERSION") {
            let wants = u.0.iter().find_map(|l| l.group.clone());
            let group = match wants {
                None if u.0.len() < 2 => None,
                Some(g) if !used.contains(&g.to_lowercase()) => Some(g),
                _ => (1..).map(|n| format!("item{n}")).find(|g| {
                    !used.contains(g)
                        && !self.units.iter().any(|u| {
                            u.0.iter().any(|l| {
                                l.group
                                    .as_deref()
                                    .is_some_and(|x| x.eq_ignore_ascii_case(g))
                            })
                        })
                }),
            };
            if let Some(g) = &group {
                used.push(g.to_lowercase());
            }
            for l in &u.0 {
                l.write(group.as_deref(), &mut out);
            }
        }
        out.push_str("END:VCARD\r\n");
        out
    }

    /// What it says, for telling whether two are the same: without its lines' order, or when and by what it was written.
    pub fn same_as(&self, other: &Card) -> bool {
        let of = |c: &Card| {
            let mut k: Vec<String> = c
                .units
                .iter()
                .filter(|u| !stamp(u.name()))
                .map(Unit::key)
                .collect();
            k.sort();
            k
        };
        of(self) == of(other)
    }
}

/// Lines a program writes for itself each time.
fn stamp(name: &str) -> bool {
    matches!(name, "VERSION" | "PRODID" | "REV")
}

/// Lines a card has one of.
fn single(name: &str) -> bool {
    matches!(
        name,
        "FN" | "N"
            | "NICKNAME"
            | "ORG"
            | "TITLE"
            | "ROLE"
            | "NOTE"
            | "BDAY"
            | "ANNIVERSARY"
            | "PHOTO"
            | "KIND"
            | "UID"
            | "X-ABSHOWAS"
            | "CATEGORIES"
            | "GENDER"
    )
}

/// A card changed in two places since `base`: what was changed here, put into what's there now. Where both changed the
/// same single line, what was written here stays.
pub fn merge(base: &Card, mine: &Card, theirs: &Card) -> Card {
    let keys = |c: &Card| -> Vec<String> { c.units.iter().map(Unit::key).collect() };
    let (had, have) = (keys(base), keys(mine));
    let mut out = theirs.clone();
    for u in base.units.iter().filter(|u| !stamp(u.name())) {
        let k = u.key();
        if !have.contains(&k)
            && let Some(at) = out.units.iter().position(|x| x.key() == k)
        {
            out.units.remove(at);
        }
    }
    for u in mine.units.iter().filter(|u| !stamp(u.name())) {
        let k = u.key();
        if had.contains(&k) || out.units.iter().any(|x| x.key() == k) {
            continue;
        }
        let n = u.name().to_string();
        if single(&n) {
            out.units.retain(|x| x.name() != n);
        }
        out.units.push(u.clone());
    }
    out
}

/// What one card has and the other doesn't, added to it; nothing of it is changed. Whether anything was.
pub fn fill(card: &mut Card, from: &Card) -> bool {
    let before = card.units.len();
    for u in from
        .units
        .iter()
        .filter(|u| !stamp(u.name()) && u.name() != "UID")
    {
        let n = u.name();
        let there = if single(n) {
            card.units.iter().any(|x| x.name() == n)
        } else {
            let v = u.main().map(|l| value_key(n, &l.value));
            card.units
                .iter()
                .any(|x| x.name() == n && x.main().map(|l| value_key(n, &l.value)) == v)
        };
        if !there {
            card.units.push(u.clone());
        }
    }
    card.units.len() != before
}

/// The same for two ways of writing one value: a number's digits, an address in small letters.
pub fn value_key(name: &str, value: &str) -> String {
    match name {
        "TEL" => phone_key(&plain(value)),
        _ => plain(value).trim().to_lowercase(),
    }
}

/// A phone number to compare: its last nine digits, so +61 400 000 001 and 0400 000 001 are one.
pub fn phone_key(v: &str) -> String {
    let v = v.trim().to_lowercase();
    let v = v.strip_prefix("tel:").unwrap_or(&v);
    // (an extension isn't part of it)
    let v = v.split([';', 'x', ',']).next().unwrap_or("");
    let d: String = v
        .chars()
        .filter_map(|c| c.to_digit(10).or_else(|| other_digit(c)))
        .filter_map(|d| char::from_digit(d, 10))
        .collect();
    let from = d.len().saturating_sub(9);
    d[from..].to_string()
}

/// Digits as Arabic, Persian and Urdu write them.
fn other_digit(c: char) -> Option<u32> {
    match c {
        '٠'..='٩' => Some(c as u32 - '٠' as u32),
        '۰'..='۹' => Some(c as u32 - '۰' as u32),
        _ => None,
    }
}
