//! What a card says, as pages show it and forms change it, and the change put back into the card's lines.

use serde::{Deserialize, Serialize};

use crate::vcard::{Card, Line, Unit, escaped, parts, plain, value_key};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Details {
    pub name: String,
    pub prefix: String,
    pub given: String,
    pub middle: String,
    pub family: String,
    pub suffix: String,
    pub nickname: String,
    pub company: String,
    pub department: String,
    pub job: String,
    pub note: String,
    /// `1990-04-03`, or `--04-03` when the year isn't known.
    pub birthday: String,
    pub labels: Vec<String>,
    /// A company or a place, not a person.
    pub business: bool,
    pub fields: Vec<Field>,
}

/// What there can be several of.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Field {
    /// The lines it's in (one contact can have several cards that say the same).
    pub ids: Vec<String>,
    /// email | phone | address | link | date | relation | chat
    pub kind: String,
    /// home, work, mobile..., or the owner's own word.
    pub label: String,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<Address>,
    /// The one to use first.
    pub first: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Address {
    pub street: String,
    pub city: String,
    pub region: String,
    pub postcode: String,
    pub country: String,
}

impl Address {
    fn line(&self) -> String {
        [
            &self.street,
            &self.city,
            &self.region,
            &self.postcode,
            &self.country,
        ]
        .iter()
        .map(|p| p.trim().replace('\n', ", "))
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
    }
}

pub const KINDS: [&str; 7] = [
    "email", "phone", "address", "link", "date", "relation", "chat",
];

fn kind_of(line: &str) -> Option<&'static str> {
    Some(match line {
        "EMAIL" => "email",
        "TEL" => "phone",
        "ADR" => "address",
        "URL" => "link",
        "ANNIVERSARY" | "X-ANNIVERSARY" | "X-ABDATE" => "date",
        "RELATED" | "X-ABRELATEDNAMES" => "relation",
        "IMPP" | "X-SOCIALPROFILE" | "SOCIALPROFILE" | "X-AIM" | "X-SKYPE" | "X-JABBER"
        | "X-MSN" | "X-ICQ" | "X-YAHOO" | "X-SKYPE-USERNAME" | "X-QQ" => "chat",
        _ => return None,
    })
}

fn label_of(u: &Unit, l: &Line, kind: &str) -> String {
    if let Some(own) = u.own_label() {
        let low = own.to_lowercase();
        return match low.as_str() {
            "home" | "work" | "other" | "school" | "mobile" | "main" | "anniversary"
            | "homepage" => low,
            _ => own,
        };
    }
    if kind == "chat" {
        let service = ["X-SERVICE-TYPE", "SERVICE-TYPE", "TYPE"]
            .iter()
            .find_map(|p| {
                l.param(p).into_iter().find(|t| {
                    !matches!(
                        t.to_lowercase().as_str(),
                        "home" | "work" | "pref" | "other"
                    )
                })
            });
        return service.unwrap_or_else(|| {
            l.name
                .trim_start_matches("X-")
                .trim_end_matches("-USERNAME")
                .to_lowercase()
        });
    }
    if kind == "date" && l.name != "X-ABDATE" {
        return "anniversary".into();
    }
    let t = l.types();
    let has = |x: &str| t.iter().any(|y| y == x);
    if kind == "phone" {
        for (is, label) in [
            (has("fax") && has("home"), "home fax"),
            (has("fax") && has("work"), "work fax"),
            (has("fax"), "fax"),
            (has("pager"), "pager"),
            (has("iphone"), "iPhone"),
            (has("cell") || has("mobile"), "mobile"),
            (has("main") || has("main-number"), "main"),
        ] {
            if is {
                return label.into();
            }
        }
    }
    t.into_iter()
        .find(|x| {
            !matches!(
                x.as_str(),
                "pref"
                    | "internet"
                    | "voice"
                    | "text"
                    | "x400"
                    | "video"
                    | "msg"
                    | "postal"
                    | "parcel"
                    | "dom"
                    | "intl"
            )
        })
        .unwrap_or_default()
}

/// The types a label is written as; None for a word of the owner's own.
fn types_of(kind: &str, label: &str) -> Option<&'static [&'static str]> {
    Some(match (kind, label.trim().to_lowercase().as_str()) {
        (_, "") => &[],
        ("phone", "mobile" | "cell") => &["CELL"],
        ("phone", "home") => &["HOME", "VOICE"],
        ("phone", "work") => &["WORK", "VOICE"],
        ("phone", "main") => &["MAIN"],
        ("phone", "home fax") => &["HOME", "FAX"],
        ("phone", "work fax") => &["WORK", "FAX"],
        ("phone", "fax") => &["FAX"],
        ("phone", "pager") => &["PAGER"],
        ("phone", "iphone") => &["IPHONE", "CELL"],
        ("email" | "address" | "link", "home") => &["HOME"],
        ("email" | "address" | "link", "work") => &["WORK"],
        _ => return None,
    })
}

fn value_of(l: &Line, kind: &str) -> (String, Option<Address>) {
    if kind == "address" {
        let p = parts(&l.value, ';');
        let at = |n: usize| p.get(n).map(|s| s.trim().to_string()).unwrap_or_default();
        // (a box and a flat have parts of their own that nobody else uses: they're said with the street)
        let street = [at(0), at(1), at(2)]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let a = Address {
            street,
            city: at(3),
            region: at(4),
            postcode: at(5),
            country: at(6),
        };
        return (a.line(), Some(a));
    }
    let v = l.text().trim().to_string();
    let v = match kind {
        "phone" => v
            .strip_prefix("tel:")
            .map(|x| x.split(';').next().unwrap_or(x).to_string())
            .unwrap_or(v),
        "email" => v.strip_prefix("mailto:").map(str::to_string).unwrap_or(v),
        "date" => day(l).unwrap_or(v),
        "chat" => {
            let bare = v.strip_prefix("x-apple:").unwrap_or(&v);
            match bare.split_once(':') {
                Some((s, rest)) if !matches!(s, "http" | "https") && !rest.is_empty() => {
                    rest.trim_start_matches('/').to_string()
                }
                _ => bare.to_string(),
            }
        }
        _ => v,
    };
    (v, None)
}

/// The day a line says: `1990-04-03`, or `--04-03`.
fn day(l: &Line) -> Option<String> {
    let v = l.text();
    let v = v.trim();
    let v = v.split(['T', ' ']).next().unwrap_or(v);
    let digits: String = v.chars().filter(char::is_ascii_digit).collect();
    if !v.chars().all(|c| c.is_ascii_digit() || c == '-') {
        return None;
    }
    let (year, m, d) = match (v.starts_with("--"), digits.len()) {
        (true, 4) => ("", &digits[..2], &digits[2..]),
        (false, 8) => (&digits[..4], &digits[4..6], &digits[6..]),
        _ => return None,
    };
    // (Apple writes a year nobody was born in, and says so)
    let none = year.is_empty()
        || year == "1604"
        || year == "0000"
        || l.param("X-APPLE-OMIT-YEAR").iter().any(|y| y == year);
    let given = if none {
        format!("--{m}-{d}")
    } else {
        format!("{year}-{m}-{d}")
    };
    fusion_papers::days::parse(&given).map(|_| given)
}

/// A line that says a day, as address books of this version read it.
fn day_line(name: &str, day: &str, v4: bool) -> Line {
    match (day.strip_prefix("--"), v4) {
        (Some(md), true) => Line::new(name, &[], &format!("--{}", md.replace('-', ""))),
        (Some(md), false) => Line::new(
            name,
            &["X-APPLE-OMIT-YEAR=1604", "VALUE=date"],
            &format!("1604-{md}"),
        ),
        (None, true) => Line::new(name, &[], &day.replace('-', "")),
        (None, false) => Line::new(name, &["VALUE=date"], day),
    }
}

/// What a contact is called when nobody wrote its whole name.
fn whole(d: &Details) -> String {
    let n = [&d.prefix, &d.given, &d.middle, &d.family, &d.suffix]
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if !n.is_empty() {
        return n;
    }
    if !d.nickname.is_empty() {
        return d.nickname.clone();
    }
    if !d.company.is_empty() {
        return d.company.clone();
    }
    ["email", "phone"]
        .iter()
        .find_map(|k| d.fields.iter().find(|f| f.kind == *k))
        .map(|f| f.value.clone())
        .unwrap_or_default()
}

/// A whole name cut in its given and family names: the last word is the family's.
pub(crate) fn cut(name: &str) -> (String, String) {
    match name.trim().rsplit_once(char::is_whitespace) {
        Some((g, f)) => (g.trim().to_string(), f.to_string()),
        None => (name.trim().to_string(), String::new()),
    }
}

impl Details {
    pub fn of(card: &Card) -> Details {
        let mut d = Details {
            name: one_line(&card.say("FN")),
            nickname: card.say("NICKNAME"),
            job: card.say("TITLE"),
            note: card.say("NOTE"),
            birthday: card.find("BDAY").and_then(day).unwrap_or_default(),
            ..Details::default()
        };
        if let Some(n) = card.find("N") {
            let p = parts(&n.value, ';');
            let at = |i: usize| {
                p.get(i)
                    .map(|s| one_line(s).replace(',', " "))
                    .unwrap_or_default()
            };
            (d.family, d.given, d.middle, d.prefix, d.suffix) = (at(0), at(1), at(2), at(3), at(4));
        }
        if let Some(o) = card.find("ORG") {
            let mut p = parts(&o.value, ';').into_iter().map(|s| one_line(&s));
            d.company = p.next().unwrap_or_default();
            d.department = p.filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
        }
        for u in card.units.iter().filter(|u| u.name() == "CATEGORIES") {
            for l in u.main().map(|l| parts(&l.value, ',')).unwrap_or_default() {
                let l = one_line(&l);
                if !l.is_empty() && !d.labels.contains(&l) {
                    d.labels.push(l);
                }
            }
        }
        d.business = card.say("X-ABSHOWAS").eq_ignore_ascii_case("company")
            || matches!(card.say("KIND").to_lowercase().as_str(), "org" | "location");
        for u in &card.units {
            let Some((l, kind)) = u.main().and_then(|l| Some((l, kind_of(&l.name)?))) else {
                continue;
            };
            let (value, address) = value_of(l, kind);
            if value.is_empty() {
                continue;
            }
            d.fields.push(Field {
                ids: vec![u.id()],
                kind: kind.into(),
                label: label_of(u, l, kind),
                value,
                address,
                first: l.types().iter().any(|t| t == "pref")
                    || l.param("PREF").iter().any(|p| p == "1"),
            });
        }
        if d.name.is_empty() {
            d.name = whole(&d);
        }
        // a company with no person's name in it is a company, whether or not the app that made it says so
        d.business |= !d.company.is_empty()
            && d.given.is_empty()
            && d.family.is_empty()
            && d.nickname.is_empty()
            && d.name.eq_ignore_ascii_case(&d.company);
        d
    }

    pub fn all<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = &'a Field> + 'a {
        self.fields.iter().filter(move |f| f.kind == kind)
    }

    /// The addresses it has, in small letters.
    pub fn emails(&self) -> Vec<String> {
        self.all("email")
            .map(|f| f.value.trim().to_lowercase())
            .filter(|v| v.contains('@'))
            .collect()
    }

    /// Its numbers, as they're compared.
    pub fn phones(&self) -> Vec<String> {
        self.all("phone")
            .map(|f| crate::vcard::phone_key(&f.value))
            .filter(|v| v.len() >= 6)
            .collect()
    }

    /// Trimmed, on one line where it has to be, and what's empty left out. Says what's wrong with it.
    pub fn tidy(mut self) -> Result<Details, String> {
        for s in [
            &mut self.name,
            &mut self.prefix,
            &mut self.given,
            &mut self.middle,
            &mut self.family,
            &mut self.suffix,
            &mut self.nickname,
            &mut self.company,
            &mut self.department,
            &mut self.job,
        ] {
            *s = one_line(s);
            if s.chars().count() > 200 {
                return Err("Keep names under 200 characters.".into());
            }
        }
        self.note = self.note.trim().to_string();
        if self.note.chars().count() > 20_000 {
            return Err("Keep the note under 20,000 characters.".into());
        }
        if !self.birthday.trim().is_empty() {
            let (y, m, d) = fusion_papers::days::parse(&self.birthday).ok_or(
                "Write the birthday as 3 April 1990, or 3 April when you don’t know the year.",
            )?;
            self.birthday = y.map_or(format!("--{m:02}-{d:02}"), |y| {
                format!("{y:04}-{m:02}-{d:02}")
            });
        }
        let mut labels: Vec<String> = Vec::new();
        for l in &self.labels {
            let l = one_line(l);
            if !l.is_empty() && !labels.iter().any(|x| x.eq_ignore_ascii_case(&l)) {
                labels.push(l);
            }
        }
        self.labels = labels;
        let mut fields = Vec::new();
        for mut f in self.fields {
            if !KINDS.contains(&f.kind.as_str()) {
                return Err(format!("A detail is one of {}.", KINDS.join(", ")));
            }
            f.label = one_line(&f.label);
            if let Some(a) = &mut f.address {
                a.street = a.street.trim().to_string();
                for s in [&mut a.city, &mut a.region, &mut a.postcode, &mut a.country] {
                    *s = one_line(s);
                }
                f.value = a.line();
            }
            f.value = f.value.trim().to_string();
            if f.value.is_empty() {
                continue;
            }
            if f.kind == "address" && f.address.is_none() {
                f.address = Some(Address {
                    street: f.value.clone(),
                    ..Address::default()
                });
            }
            if f.kind == "email"
                && (!f.value.contains('@') || f.value.contains(char::is_whitespace))
            {
                return Err(format!("“{}” isn’t an email address.", f.value));
            }
            if f.kind == "date" && f.ids.is_empty() {
                let (y, m, d) = fusion_papers::days::parse(&f.value).ok_or(format!(
                    "“{}” isn’t a day. Write it as 3 April 1990.",
                    f.value
                ))?;
                f.value = y.map_or(format!("--{m:02}-{d:02}"), |y| {
                    format!("{y:04}-{m:02}-{d:02}")
                });
            }
            fields.push(f);
        }
        self.fields = fields;
        if self.name.is_empty() {
            // a company with nobody's name is the company
            self.business |= self.given.is_empty()
                && self.family.is_empty()
                && self.nickname.is_empty()
                && !self.company.is_empty();
            self.name = whole(&self);
        }
        if self.name.is_empty() {
            return Err("Give a name, a company, an email address or a phone number.".into());
        }
        if self.given.is_empty() && self.family.is_empty() && !self.business {
            (self.given, self.family) = cut(&self.name);
        }
        Ok(self)
    }
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn text_line(name: &str, v: &str) -> Option<Line> {
    (!v.is_empty()).then(|| Line::new(name, &[], &escaped(v)))
}

/// The lines of a detail, new.
fn unit(f: &Field, v4: bool) -> Unit {
    let name = match f.kind.as_str() {
        "email" => "EMAIL",
        "phone" => "TEL",
        "address" => "ADR",
        "link" => "URL",
        "date" if v4 && f.label.eq_ignore_ascii_case("anniversary") => "ANNIVERSARY",
        "date" => "X-ABDATE",
        "relation" => "X-ABRELATEDNAMES",
        _ => "IMPP",
    };
    let mut l = Line::new(name, &[], "");
    if name == "EMAIL" && !v4 {
        l.set_types(&["INTERNET".into()]);
    }
    if f.kind == "date" {
        l = day_line(name, &f.value, v4);
    } else {
        put_value(&mut l, f);
    }
    let mut u = Unit(vec![l]);
    if name != "ANNIVERSARY" {
        put_label(&mut u, f);
    }
    u
}

fn put_value(l: &mut Line, f: &Field) {
    l.value = match &f.address {
        Some(a) if f.kind == "address" => {
            let mut p = vec![String::new(), String::new()];
            p.extend(
                [&a.street, &a.city, &a.region, &a.postcode, &a.country]
                    .iter()
                    .map(|s| escaped(s)),
            );
            p.join(";")
        }
        // (an address on the web isn't text: its commas stay as they are)
        _ if f.kind == "link" => plain(&f.value).replace('\n', ""),
        _ => escaped(&f.value),
    };
}

fn put_label(u: &mut Unit, f: &Field) {
    let types = types_of(&f.kind, &f.label);
    let Some(l) = u.main_mut() else { return };
    if f.kind == "chat" {
        l.params.retain(|p| {
            let k = p.split_once('=').map_or("TYPE", |(k, _)| k);
            !["TYPE", "SERVICE-TYPE", "X-SERVICE-TYPE"]
                .iter()
                .any(|x| k.eq_ignore_ascii_case(x))
        });
        let service = f.label.replace([';', ':', ',', '"', '='], " ");
        if !service.trim().is_empty() {
            l.params
                .insert(0, format!("X-SERVICE-TYPE={}", service.trim()));
        }
        return;
    }
    let mut kept: Vec<String> = l
        .types()
        .into_iter()
        .filter(|t| matches!(t.as_str(), "internet" | "pref"))
        .collect();
    kept.extend(types.unwrap_or_default().iter().map(|t| t.to_string()));
    l.set_types(&kept);
    let group = l.group.clone();
    u.0.retain(|l| l.name != "X-ABLABEL");
    if types.is_none() {
        let word = match f.label.as_str() {
            "other" => "_$!<Other>!$_".to_string(),
            "school" => "_$!<School>!$_".to_string(),
            "anniversary" => "_$!<Anniversary>!$_".to_string(),
            "homepage" => "_$!<HomePage>!$_".to_string(),
            l => l.to_string(),
        };
        let mut own = Line::new("X-ABLABEL", &[], &escaped(&word));
        own.group = group;
        u.0.push(own);
    }
}

/// `to` put into a card that said `was` (what the whole contact said, over all its cards). Only the lines it changes
/// are touched. `main`: whether what's new goes into this card, or into another one of the contact's.
pub fn apply(card: &mut Card, was: &Details, to: &Details, main: bool) {
    let v4 = card.v4();
    let now = Details::of(card);
    // this card has it (so it follows), or it's the one that new things go into and nothing had it
    let here = |old: &str, new: &str, mine: &str| {
        old != new
            && (mine == old && !old.is_empty() || main && old.is_empty() || main && mine.is_empty())
    };
    let names = |d: &Details| {
        [
            d.name.clone(),
            d.prefix.clone(),
            d.given.clone(),
            d.middle.clone(),
            d.family.clone(),
            d.suffix.clone(),
        ]
    };
    if names(was) != names(to) || card.find("FN").is_none() {
        card.set("FN", text_line("FN", &to.name));
        let n = [&to.family, &to.given, &to.middle, &to.prefix, &to.suffix]
            .map(|s| escaped(s))
            .join(";");
        card.set("N", Some(Line::new("N", &[], &n)));
    }
    if here(&was.nickname, &to.nickname, &now.nickname) {
        card.set("NICKNAME", text_line("NICKNAME", &to.nickname));
    }
    let org = |d: &Details| format!("{};{}", escaped(&d.company), escaped(&d.department));
    if here(
        org(was).trim_matches(';'),
        org(to).trim_matches(';'),
        org(&now).trim_matches(';'),
    ) {
        let v = org(to);
        let v = if to.department.is_empty() {
            v.trim_end_matches(';').to_string()
        } else {
            v
        };
        card.set("ORG", (!v.is_empty()).then(|| Line::new("ORG", &[], &v)));
    }
    if here(&was.job, &to.job, &now.job) {
        card.set("TITLE", text_line("TITLE", &to.job));
    }
    if here(&was.note, &to.note, &now.note) {
        card.set("NOTE", text_line("NOTE", &to.note));
    }
    if here(&was.birthday, &to.birthday, &now.birthday) {
        set_birthday(card, &to.birthday);
    }
    if was.business != to.business {
        if v4 {
            card.set(
                "KIND",
                Some(Line::new(
                    "KIND",
                    &[],
                    if to.business { "org" } else { "individual" },
                )),
            );
        } else {
            card.set(
                "X-ABSHOWAS",
                to.business.then(|| Line::new("X-ABSHOWAS", &[], "COMPANY")),
            );
        }
    }
    if was.labels != to.labels {
        let mut l: Vec<String> = now
            .labels
            .iter()
            .filter(|x| to.labels.contains(x))
            .cloned()
            .collect();
        if main {
            l.extend(
                to.labels
                    .iter()
                    .filter(|x| !was.labels.contains(x))
                    .cloned(),
            );
        }
        let v = l.iter().map(|x| escaped(x)).collect::<Vec<_>>().join(",");
        card.units.retain(|u| u.name() != "CATEGORIES");
        if !v.is_empty() {
            card.units.push(Line::new("CATEGORIES", &[], &v).into());
        }
    }
    for old in &was.fields {
        let new = to
            .fields
            .iter()
            .find(|f| f.ids.iter().any(|i| old.ids.contains(i)));
        if new.is_some_and(|n| {
            n.value == old.value && n.label == old.label && n.address == old.address
        }) {
            continue;
        }
        for id in &old.ids {
            let Some(at) = card.units.iter().position(|u| u.id() == *id) else {
                continue;
            };
            let Some(new) = new else {
                card.units.remove(at);
                continue;
            };
            let u = &mut card.units[at];
            if (new.value != old.value || new.address != old.address)
                && let Some(l) = u.main_mut()
            {
                if new.kind == "date" {
                    // (a day not understood stays as it was written)
                    if let Some((y, m, d)) = fusion_papers::days::parse(&new.value) {
                        let day = y.map_or(format!("--{m:02}-{d:02}"), |y| {
                            format!("{y:04}-{m:02}-{d:02}")
                        });
                        let (group, name) = (l.group.take(), l.name.clone());
                        *l = Line {
                            group,
                            ..day_line(&name, &day, v4)
                        };
                    }
                } else {
                    put_value(l, new);
                }
            }
            if new.label != old.label {
                put_label(u, new);
            }
        }
    }
    if main {
        for f in to.fields.iter().filter(|f| {
            f.ids.is_empty()
                || !was
                    .fields
                    .iter()
                    .any(|o| o.ids.iter().any(|i| f.ids.contains(i)))
        }) {
            card.units.push(unit(f, v4));
        }
    }
}

pub fn set_birthday(card: &mut Card, day: &str) {
    let v4 = card.v4();
    card.set("BDAY", (!day.is_empty()).then(|| day_line("BDAY", day, v4)));
}

/// A new card that says this.
pub fn card(d: &Details) -> Card {
    let mut c = Card::new();
    apply(&mut c, &Details::default(), d, true);
    if d.business && c.find("X-ABSHOWAS").is_none() {
        c.set("X-ABSHOWAS", Some(Line::new("X-ABSHOWAS", &[], "COMPANY")));
    }
    c
}

/// What several cards of one contact say together: the first card's name, and everything any of them has, once.
pub fn together(all: &[Details]) -> Details {
    let mut out = all.first().cloned().unwrap_or_default();
    for d in all.iter().skip(1) {
        for (a, b) in [
            (&mut out.nickname, &d.nickname),
            (&mut out.job, &d.job),
            (&mut out.note, &d.note),
            (&mut out.birthday, &d.birthday),
        ] {
            if a.is_empty() {
                a.clone_from(b);
            }
        }
        if out.company.is_empty() && out.department.is_empty() {
            (out.company, out.department) = (d.company.clone(), d.department.clone());
        }
        for l in &d.labels {
            if !out.labels.contains(l) {
                out.labels.push(l.clone());
            }
        }
        out.fields.extend(d.fields.iter().cloned());
    }
    // the same said twice, by two cards or by one, is said once
    let mut fields: Vec<Field> = Vec::new();
    for f in out.fields {
        let line = if f.kind == "phone" { "TEL" } else { "" };
        let k = value_key(line, &escaped(&f.value));
        match fields
            .iter_mut()
            .find(|x| x.kind == f.kind && !k.is_empty() && value_key(line, &escaped(&x.value)) == k)
        {
            Some(x) => {
                if x.label.is_empty() {
                    x.label.clone_from(&f.label);
                }
                x.first |= f.first;
                x.ids.extend(f.ids);
            }
            None => fields.push(f),
        }
    }
    out.fields = fields;
    out
}
