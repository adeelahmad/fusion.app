//! Contacts: the cards kept, put together by whose they are, changed, taken away and put back.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};

use fusion_catalogue::Store;
use fusion_catalogue::store::Db;
use fusion_config::{PyError, Result};
use fusion_papers::store::{
    Obj, all, i, in_txn, lookup_error, now, num, objs, opt_t, t, text, value_error,
};
use pycompat::Py;
use serde::Serialize;
use serde_json::{Value, json};

use crate::details::{self, Details};
use crate::vcard::{Card, Line, short};
use crate::{schema, settle, who};

/// The address book that's only in Fusion.
pub const OWN: &str = "own";
/// How long a deleted contact can be put back, in days.
pub const KEPT: f64 = 30.0;

/// A card as it's kept.
#[derive(Clone, Debug)]
pub struct Held {
    pub id: i64,
    pub book: String,
    pub uid: String,
    pub voice: Option<i64>,
    pub made: bool,
    pub card: Card,
    pub base: Option<String>,
    pub href: Option<String>,
    pub etag: Option<String>,
    pub dirty: bool,
    pub gone: Option<f64>,
    pub name_card: Option<String>,
    pub name_person: Option<String>,
    pub bday_card: Option<String>,
    pub bday_person: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Book {
    pub id: String,
    pub name: String,
    pub account: Option<String>,
    #[serde(skip)]
    pub url: Option<String>,
    pub writable: bool,
    pub used: bool,
    /// New contacts go here.
    pub main: bool,
    #[serde(skip)]
    pub token: Option<String>,
    #[serde(skip)]
    pub ctag: Option<String>,
    pub checked: Option<f64>,
    pub error: Option<String>,
    pub contacts: i64,
    pub waiting: i64,
}

const HELD: &str = "SELECT c.*, b.name AS book_name, b.writable FROM contact_cards c JOIN contact_books b ON b.id = c.book";

fn opt(o: &Obj, k: &str) -> Option<String> {
    o.get(k).and_then(Value::as_str).map(str::to_string)
}

fn held(o: &Obj) -> Held {
    Held {
        id: num(o, "id").unwrap_or(0),
        book: text(o, "book").into(),
        uid: text(o, "uid").into(),
        voice: num(o, "voice_id"),
        made: num(o, "made") == Some(1),
        card: Card::parse(text(o, "vcard")).unwrap_or_default(),
        base: opt(o, "base"),
        href: opt(o, "href"),
        etag: opt(o, "etag"),
        dirty: num(o, "dirty") == Some(1),
        gone: o.get("gone").and_then(Value::as_f64),
        name_card: opt(o, "name_card"),
        name_person: opt(o, "name_person"),
        bday_card: opt(o, "bday_card"),
        bday_person: opt(o, "bday_person"),
    }
}

pub fn cards(st: &Store, wheres: &str, args: &[Py]) -> Result<Vec<Held>> {
    if !schema::here(st)? {
        return Ok(Vec::new());
    }
    Ok(all(
        st,
        &format!("{HELD} WHERE {wheres} ORDER BY b.writable DESC, b.main DESC, c.id"),
        args,
    )?
    .iter()
    .map(held)
    .collect())
}

/// A new id for a card, as address books have them.
pub fn new_uid() -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    let seed = format!(
        "{:?} {} {} {:?}",
        std::time::SystemTime::now(),
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed),
        std::thread::current().id()
    );
    let s = format!("{}{}", short(&seed), short(&format!("{seed} again")));
    format!(
        "{}-{}-4{}-a{}-{}",
        &s[..8],
        &s[8..12],
        &s[13..16],
        &s[17..20],
        &s[20..32]
    )
}

/// The book that's only in Fusion, made when it isn't there.
pub fn own_book(st: &Store) -> Result<()> {
    schema::ensure(st)?;
    in_txn(st, |db| {
        db.execute(
            "INSERT OR IGNORE INTO contact_books(id, name, main, created) VALUES (?, 'Fusion', \
             (SELECT COUNT(*) = 0 FROM contact_books WHERE main = 1), ?)",
            &[t(OWN), Py::Float(now())],
        )?;
        Ok(())
    })
}

pub fn books(st: &Store) -> Result<Vec<Book>> {
    if !schema::here(st)? {
        return Ok(Vec::new());
    }
    Ok(all(
        st,
        "SELECT b.*, (SELECT COUNT(*) FROM contact_cards c WHERE c.book = b.id AND c.gone IS NULL AND c.grp = 0) AS contacts, \
         (SELECT COUNT(*) FROM contact_cards c WHERE c.book = b.id AND c.dirty = 1) AS waiting \
         FROM contact_books b ORDER BY b.id != 'own', b.account, b.name COLLATE NOCASE",
        &[],
    )?
    .iter()
    .map(|o| Book {
        id: text(o, "id").into(),
        name: text(o, "name").into(),
        account: opt(o, "account"),
        url: opt(o, "url"),
        writable: num(o, "writable") == Some(1),
        used: num(o, "used") == Some(1),
        main: num(o, "main") == Some(1),
        token: opt(o, "token"),
        ctag: opt(o, "ctag"),
        checked: o.get("checked").and_then(Value::as_f64),
        error: opt(o, "error"),
        contacts: num(o, "contacts").unwrap_or(0),
        waiting: if text(o, "id") == OWN { 0 } else { num(o, "waiting").unwrap_or(0) },
    })
    .collect())
}

/// Where a new contact goes: the book given, else the owner's main one.
pub fn book_for(st: &Store, given: Option<&str>) -> Result<Book> {
    own_book(st)?;
    let all = books(st)?;
    let one = match given.filter(|g| !g.is_empty()) {
        Some(g) => all
            .iter()
            .find(|b| b.id == g)
            .ok_or_else(|| lookup_error("that address book isn’t in Fusion any more"))?,
        None => all
            .iter()
            .find(|b| b.main && b.used && b.writable)
            .or(all.iter().find(|b| b.id == OWN))
            .ok_or_else(|| PyError::new("RuntimeError", "there’s no address book: try again"))?,
    };
    if !one.writable || !one.used {
        return Err(value_error(format!("“{}” can only be read", one.name)));
    }
    Ok(one.clone())
}

/// Whether a card is a group's, as Apple's address books and vCard 4 keep them.
pub fn is_group(c: &Card) -> bool {
    c.say("KIND").eq_ignore_ascii_case("group")
        || c.say("X-ADDRESSBOOKSERVER-KIND")
            .eq_ignore_ascii_case("group")
}

/// The picture in a card: what kind it is, and its bytes. A picture somewhere on the web isn't fetched.
pub fn photo(c: &Card) -> Option<(&'static str, Vec<u8>)> {
    use base64::Engine;
    let l = c.find("PHOTO")?;
    let v = l.value.trim();
    let b64 = match v.split_once(";base64,").or(v.split_once("\\;base64\\,")) {
        Some((head, b)) if head.starts_with("data:") => b,
        _ if v.contains("://") || v.starts_with("data:") => return None,
        _ => v,
    };
    let clean: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
    let raw = base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(clean.trim_end_matches('='))
        .ok()?;
    let kind = image_kind(&raw)?;
    Some((kind, raw))
}

/// What a picture is by its first bytes; never a kind that can hold a script.
pub fn image_kind(raw: &[u8]) -> Option<&'static str> {
    match raw {
        [0xFF, 0xD8, 0xFF, ..] => Some("image/jpeg"),
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some("image/webp"),
        _ => None,
    }
}

pub fn set_photo(c: &mut Card, raw: Option<&[u8]>) -> Result<()> {
    use base64::Engine;
    let Some(raw) = raw else {
        c.set("PHOTO", None);
        return Ok(());
    };
    let kind = image_kind(raw)
        .ok_or_else(|| value_error("use a JPEG, PNG, GIF or WebP picture for the photo"))?;
    let b = base64::engine::general_purpose::STANDARD.encode(raw);
    c.set(
        "PHOTO",
        Some(if c.v4() {
            Line::new("PHOTO", &[], &format!("data:{kind};base64,{b}"))
        } else {
            let ty = kind.trim_start_matches("image/").to_uppercase();
            Line::new("PHOTO", &["ENCODING=b", &format!("TYPE={ty}")], &b)
        }),
    );
    Ok(())
}

/// What's written with a card that isn't in it.
#[derive(Clone, Debug, Default)]
pub struct New {
    pub book: String,
    pub voice: Option<i64>,
    pub made: bool,
    pub base: Option<String>,
    pub href: Option<String>,
    pub etag: Option<String>,
    pub dirty: bool,
    pub batch: Option<String>,
}

fn say(card: &Card) -> Result<(Details, String, bool)> {
    let d = Details::of(card);
    let brief = serde_json::to_string(&d)
        .map_err(|e| PyError::new("RuntimeError", format!("the card couldn’t be kept: {e}")))?;
    // (looked at whole only once, here: a picture is most of a card)
    Ok((d, brief, photo(card).is_some()))
}

fn put_values(db: &mut Db, id: i64, d: &Details) -> Result<()> {
    db.execute("DELETE FROM contact_values WHERE card_id = ?", &[i(id)])?;
    for (kind, vals) in [("email", d.emails()), ("phone", d.phones())] {
        for v in vals {
            db.execute(
                "INSERT OR IGNORE INTO contact_values(card_id, kind, value) VALUES (?, ?, ?)",
                &[i(id), t(kind), t(&v)],
            )?;
        }
    }
    Ok(())
}

/// A card kept: its id. (The one of the same uid in this book takes it, if it's there.)
pub fn add(st: &Store, card: &mut Card, n: &New) -> Result<i64> {
    let mut uid = card.say("UID");
    if uid.is_empty() {
        uid = new_uid();
        card.set("UID", Some(Line::new("UID", &[], &uid)));
    }
    let (d, brief, has) = say(card)?;
    in_txn(st, |db| {
        let at = Py::Float(now());
        db.execute(
            "INSERT INTO contact_cards(book, uid, voice_id, made, vcard, base, href, etag, dirty, grp, name, brief, photo, \
             batch, created, updated) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(book, uid) DO UPDATE SET voice_id = excluded.voice_id, made = excluded.made, vcard = excluded.vcard, \
             base = excluded.base, href = excluded.href, etag = excluded.etag, dirty = excluded.dirty, grp = excluded.grp, \
             name = excluded.name, brief = excluded.brief, photo = excluded.photo, batch = excluded.batch, gone = NULL, \
             gone_by = NULL, error = NULL, updated = excluded.updated",
            &[
                t(&n.book),
                t(&uid),
                n.voice.map_or(Py::None, i),
                i(i64::from(n.made)),
                t(&card.text()),
                opt_t(n.base.as_deref()),
                opt_t(n.href.as_deref()),
                opt_t(n.etag.as_deref()),
                i(i64::from(n.dirty)),
                i(i64::from(is_group(card))),
                t(&d.name),
                t(&brief),
                i(i64::from(has)),
                opt_t(n.batch.as_deref()),
                at.clone(),
                at,
            ],
        )?;
        let id = objs(
            db,
            "SELECT id FROM contact_cards WHERE book = ? AND uid = ?",
            &[t(&n.book), t(&uid)],
        )?
        .first()
        .and_then(|r| num(r, "id"))
        .ok_or_else(|| PyError::new("RuntimeError", "the contact wasn’t saved: try again"))?;
        put_values(db, id, &d)?;
        Ok(id)
    })
}

/// A card's lines changed. `mine`: here, so the server is told; else it came from the server.
pub fn write(st: &Store, id: i64, card: &Card, mine: bool) -> Result<()> {
    let (d, brief, has) = say(card)?;
    in_txn(st, |db| {
        db.execute(
            "UPDATE contact_cards SET vcard = ?, name = ?, brief = ?, photo = ?, grp = ?, updated = ?, \
             dirty = CASE WHEN ? AND book != 'own' THEN 1 ELSE dirty END WHERE id = ?",
            &[
                t(&card.text()),
                t(&d.name),
                t(&brief),
                i(i64::from(has)),
                i(i64::from(is_group(card))),
                Py::Float(now()),
                i(i64::from(mine)),
                i(id),
            ],
        )?;
        put_values(db, id, &d)
    })
}

pub fn run(st: &Store, sql: &str, args: &[Py]) -> Result<()> {
    in_txn(st, |db| db.execute(sql, args).map(|_| ()))
}

fn gone_error() -> PyError {
    lookup_error("that contact isn’t in Fusion any more")
}

/// The cards of the contact a request names: `v12` (a person's) or `k34` (one card, or its person's).
pub fn of(st: &Store, key: &str) -> Result<Vec<Held>> {
    let (kind, n) = key.split_at(key.len().min(1));
    let n: i64 = n.parse().map_err(|_| gone_error())?;
    let voice = match kind {
        "v" => Some(n),
        "k" => {
            cards(st, "c.id = ? AND c.gone IS NULL", &[i(n)])?
                .first()
                .ok_or_else(gone_error)?
                .voice
        }
        _ => return Err(gone_error()),
    };
    let out = match voice {
        Some(v) => cards(
            st,
            "c.voice_id = ? AND c.gone IS NULL AND c.grp = 0",
            &[i(v)],
        )?,
        None => cards(st, "c.id = ? AND c.gone IS NULL AND c.grp = 0", &[i(n)])?,
    };
    if out.is_empty() {
        return Err(gone_error());
    }
    Ok(out)
}

pub fn key_of(voice: Option<i64>, card: i64) -> String {
    voice.map_or(format!("k{card}"), |v| format!("v{v}"))
}

pub fn person(st: &Store, voice: i64) -> Result<Option<String>> {
    Ok(
        all(st, "SELECT name FROM voices WHERE id = ?", &[i(voice)])?
            .first()
            .map(|r| text(r, "name").to_string()),
    )
}

/// One contact for lists, put together from its cards' rows.
struct Row {
    key: String,
    person: Option<String>,
    details: Details,
    photo: Option<i64>,
    books: Vec<String>,
    groups: Vec<String>,
    waiting: bool,
    error: Option<String>,
    cards: Vec<i64>,
    updated: f64,
}

/// Which contacts to list.
#[derive(Clone, Debug, Default)]
pub struct Filter {
    pub q: Option<String>,
    pub label: Option<String>,
    pub book: Option<String>,
    pub limit: usize,
    pub offset: usize,
}

/// Every contact there is, by name.
fn rows(st: &Store, wheres: &str, args: &[Py]) -> Result<Vec<Row>> {
    if !schema::here(st)? {
        return Ok(Vec::new());
    }
    let groups = groups(st)?;
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<(Row, Vec<Details>)> = Vec::new();
    for r in all(
        st,
        &format!(
            "SELECT c.id, c.book, c.uid, c.voice_id, c.brief, c.photo, c.dirty, c.error, c.updated, v.name AS person \
             FROM contact_cards c JOIN contact_books b ON b.id = c.book LEFT JOIN voices v ON v.id = c.voice_id \
             WHERE c.gone IS NULL AND c.grp = 0 AND {wheres} ORDER BY b.writable DESC, b.main DESC, c.id"
        ),
        args,
    )? {
        let id = num(&r, "id").unwrap_or(0);
        let key = key_of(num(&r, "voice_id"), id);
        let n = *at.entry(key.clone()).or_insert_with(|| {
            out.push((
                Row {
                    key,
                    person: opt(&r, "person"),
                    details: Details::default(),
                    photo: None,
                    books: Vec::new(),
                    groups: Vec::new(),
                    waiting: false,
                    error: None,
                    cards: Vec::new(),
                    updated: 0.0,
                },
                Vec::new(),
            ));
            out.len() - 1
        });
        let Some((row, ds)) = out.get_mut(n) else {
            continue;
        };
        ds.push(serde_json::from_str(text(&r, "brief")).unwrap_or_default());
        row.cards.push(id);
        if row.photo.is_none() && num(&r, "photo") == Some(1) {
            row.photo = Some(id);
        }
        let book = text(&r, "book").to_string();
        for g in groups
            .get(&(book.clone(), text(&r, "uid").to_string()))
            .into_iter()
            .flatten()
        {
            if !row.groups.contains(g) {
                row.groups.push(g.clone());
            }
        }
        if !row.books.contains(&book) {
            row.books.push(book.clone());
        }
        row.waiting |= num(&r, "dirty") == Some(1) && book != OWN;
        row.error = row.error.take().or(opt(&r, "error"));
        row.updated = row.updated.max(r["updated"].as_f64().unwrap_or(0.0));
    }
    let mut out: Vec<Row> = out
        .into_iter()
        .map(|(mut r, ds)| {
            r.details = details::together(&ds);
            r
        })
        .collect();
    out.sort_by_cached_key(|r| {
        let n = r.shown().to_lowercase();
        // (names that start with a letter first, numbers and signs after)
        (!n.starts_with(char::is_alphabetic), n)
    });
    Ok(out)
}

/// Whose groups' cards name each card: (book, uid) → the groups' names.
fn groups(st: &Store) -> Result<HashMap<(String, String), Vec<String>>> {
    let mut out: HashMap<(String, String), Vec<String>> = HashMap::new();
    for h in cards(st, "c.grp = 1 AND c.gone IS NULL", &[])? {
        let name = h.card.say("FN");
        for l in h
            .card
            .units
            .iter()
            .filter_map(|u| u.main())
            .filter(|l| l.name == "X-ADDRESSBOOKSERVER-MEMBER" || l.name == "MEMBER")
        {
            let uid = l.text();
            let uid = uid.trim().strip_prefix("urn:uuid:").unwrap_or(uid.trim());
            out.entry((h.book.clone(), uid.to_string()))
                .or_default()
                .push(name.clone());
        }
    }
    Ok(out)
}

impl Row {
    /// Who it is: the person's name where there's a person.
    fn shown(&self) -> &str {
        self.person.as_deref().unwrap_or(&self.details.name)
    }

    fn labels(&self) -> Vec<&String> {
        let mut l: Vec<&String> = self.details.labels.iter().collect();
        for g in &self.groups {
            if !l.contains(&g) {
                l.push(g);
            }
        }
        l
    }

    fn is(&self, q: &str) -> bool {
        let d = &self.details;
        let mut hay = format!(
            "{} {} {} {} {} {} {} {}",
            self.shown(),
            d.name,
            d.nickname,
            d.company,
            d.department,
            d.job,
            d.note,
            self.labels()
                .iter()
                .map(|l| l.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        );
        let mut numbers = String::new();
        for f in &d.fields {
            hay.push(' ');
            hay.push_str(&f.value);
            if f.kind == "phone" {
                numbers.extend(f.value.chars().filter(char::is_ascii_digit));
                numbers.push(' ');
                numbers.push_str(&crate::vcard::phone_key(&f.value));
                numbers.push(' ');
            }
        }
        let hay = fold(&hay);
        let digits: String = q.chars().filter(char::is_ascii_digit).collect();
        let number =
            digits.len() >= 3 && q.chars().all(|c| c.is_ascii_digit() || " +-()".contains(c));
        // (+61 400 and 0400 are one number's two beginnings)
        let bare = crate::vcard::phone_key(&digits);
        let bare = bare.trim_start_matches('0');
        number && (numbers.contains(&digits) || bare.len() >= 6 && numbers.contains(bare))
            || fold(q).split_whitespace().all(|w| hay.contains(w))
    }

    fn json(&self) -> Value {
        let d = &self.details;
        let first = |k: &str| {
            d.all(k)
                .find(|f| f.first)
                .or(d.all(k).next())
                .map(|f| f.value.clone())
        };
        json!({
            "ref": self.key, "name": self.shown(), "person": self.person, "business": d.business && self.person.is_none(),
            "company": d.company, "job": d.job, "email": first("email"), "phone": first("phone"),
            "photo": self.photo.map(|id| format!("/api/contacts/photo/{id}?v={}", self.updated as i64)),
            "labels": self.labels(), "books": self.books, "waiting": self.waiting, "error": self.error,
        })
    }
}

/// Small letters without their accents, for finding: `José` as `jose`.
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'ā' => 'a',
            'é' | 'è' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' => 'e',
            'í' | 'ì' | 'î' | 'ï' | 'ī' | 'ı' => 'i',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' | 'ō' => 'o',
            'ú' | 'ù' | 'û' | 'ü' | 'ū' => 'u',
            'ç' | 'ć' | 'č' => 'c',
            'ñ' | 'ń' => 'n',
            'ş' | 'š' | 'ś' => 's',
            'ž' | 'ź' | 'ż' => 'z',
            'ý' | 'ÿ' => 'y',
            'ł' => 'l',
            'ğ' => 'g',
            c => c,
        })
        .collect()
}

/// Contacts for a list, with the labels and address books there are.
pub fn list(st: &Store, f: &Filter) -> Result<Value> {
    let every = rows(st, "1 = 1", &[])?;
    let mut labels: BTreeMap<String, usize> = BTreeMap::new();
    for r in &every {
        for l in r.labels() {
            *labels.entry(l.clone()).or_default() += 1;
        }
    }
    let q = f.q.as_deref().unwrap_or("").trim();
    let found: Vec<&Row> = every
        .iter()
        .filter(|r| {
            f.book.as_ref().is_none_or(|b| r.books.contains(b))
                && f.label.as_ref().is_none_or(|l| r.labels().contains(&l))
                && (q.is_empty() || r.is(q))
        })
        .collect();
    let deleted = if schema::here(st)? {
        all(
            st,
            "SELECT COUNT(*) AS n FROM contact_cards WHERE gone IS NOT NULL AND grp = 0 AND gone_by NOT IN ('join', 'undo')",
            &[],
        )?
        .first()
        .and_then(|r| num(r, "n"))
        .unwrap_or(0)
    } else {
        0
    };
    Ok(json!({
        "total": every.len(), "found": found.len(),
        "items": found.iter().skip(f.offset).take(f.limit.clamp(1, 2000)).map(|r| r.json()).collect::<Vec<_>>(),
        "labels": labels.iter().map(|(n, c)| json!({"name": n, "contacts": c})).collect::<Vec<_>>(),
        "books": books(st)?, "deleted": deleted,
    }))
}

/// The keys of the contacts a filter finds, for doing something to all of them.
pub fn keys(st: &Store, f: &Filter) -> Result<Vec<String>> {
    let q = f.q.as_deref().unwrap_or("").trim();
    Ok(rows(st, "1 = 1", &[])?
        .iter()
        .filter(|r| {
            f.book.as_ref().is_none_or(|b| r.books.contains(b))
                && f.label.as_ref().is_none_or(|l| r.labels().contains(&l))
                && (q.is_empty() || r.is(q))
        })
        .map(|r| r.key.clone())
        .collect())
}

/// Someone Fusion knows that has no contact yet (`v12`): their number and name.
fn no_card_yet(st: &Store, key: &str) -> Result<Option<(i64, String)>> {
    let Some(v) = key.strip_prefix('v').and_then(|n| n.parse::<i64>().ok()) else {
        return Ok(None);
    };
    if schema::here(st)?
        && !cards(
            st,
            "c.voice_id = ? AND c.gone IS NULL AND c.grp = 0",
            &[i(v)],
        )?
        .is_empty()
    {
        return Ok(None);
    }
    Ok(person(st, v)?.map(|n| (v, n)))
}

/// One contact, everything it says. A person with none has their name, and no cards.
pub fn get(st: &Store, key: &str) -> Result<Value> {
    if let Some((_, name)) = no_card_yet(st, key)? {
        let (given, family) = details::cut(&name);
        let d = Details {
            name: name.clone(),
            given,
            family,
            ..Details::default()
        };
        return Ok(json!({
            "ref": key, "name": name, "person": name, "business": false, "cards": [], "groups": [], "labels": [], "books": [],
            "details": d,
        }));
    }
    let held = of(st, key)?;
    let first = held.first().ok_or_else(gone_error)?;
    let row = match first.voice {
        Some(v) => rows(st, "c.voice_id = ?", &[i(v)])?,
        None => rows(st, "c.id = ?", &[i(first.id)])?,
    }
    .into_iter()
    .next()
    .ok_or_else(gone_error)?;
    let names: HashMap<String, Book> = books(st)?.into_iter().map(|b| (b.id.clone(), b)).collect();
    let mut v = row.json();
    v["details"] = serde_json::to_value(&row.details).unwrap_or(Value::Null);
    v["groups"] = json!(row.groups);
    v["cards"] = held
        .iter()
        .map(|h| {
            let b = names.get(&h.book);
            json!({
                "id": h.id, "book": h.book, "book_name": b.map(|b| b.name.clone()), "account": b.and_then(|b| b.account.clone()),
                "writable": b.is_some_and(|b| b.writable), "name": Details::of(&h.card).name, "waiting": h.dirty && h.book != OWN,
            })
        })
        .collect();
    Ok(v)
}

/// A new contact: its key.
pub fn create(st: &Store, d: Details, book: Option<&str>) -> Result<String> {
    let d = d.tidy().map_err(value_error)?;
    let book = book_for(st, book)?;
    let mut card = details::card(&d);
    let id = place(st, &mut card, &book.id, None)?;
    settle::card(st, id)?;
    let h = cards(st, "c.id = ?", &[i(id)])?;
    Ok(key_of(h.first().and_then(|h| h.voice), id))
}

/// A card put in a book, with whom it's about.
pub fn place(st: &Store, card: &mut Card, book: &str, batch: Option<&str>) -> Result<i64> {
    let (voice, made) = who::person_for(st, card, book)?;
    let id = add(
        st,
        card,
        &New {
            book: book.into(),
            voice,
            made,
            dirty: book != OWN,
            batch: batch.map(str::to_string),
            ..New::default()
        },
    )?;
    who::addresses(st, id)?;
    Ok(id)
}

/// A contact changed: its key. Every card that had a detail follows; what's new goes in the first that can be changed.
pub fn save(st: &Store, key: &str, to: Details) -> Result<String> {
    if let Some((v, name)) = no_card_yet(st, key)? {
        let to = to.tidy().map_err(value_error)?;
        if to.name != name {
            who::rename(st, &name, &to.name)?;
        }
        let book = book_for(st, None)?;
        let id = add(
            st,
            &mut details::card(&to),
            &New {
                dirty: book.id != OWN,
                book: book.id,
                voice: Some(v),
                ..New::default()
            },
        )?;
        who::addresses(st, id)?;
        settle::card(st, id)?;
        return Ok(key.to_string());
    }
    let mut held = of(st, key)?;
    let voice = held.first().and_then(|h| h.voice);
    let mut to = to.tidy().map_err(value_error)?;
    let was = details::together(
        &held
            .iter()
            .map(|h| Details::of(&h.card))
            .collect::<Vec<_>>(),
    );
    let who = voice.map(|v| person(st, v)).transpose()?.flatten();
    // the page shows the person's name: what's typed there is theirs, and the card's follows it
    if let Some(p) = &who {
        if to.name == *p && was.name != *p {
            to.name.clone_from(&was.name);
        } else if to.name != *p && to.name != was.name {
            who::rename(st, p, &to.name)?;
        }
    }
    let can: HashMap<String, bool> = books(st)?.into_iter().map(|b| (b.id, b.writable)).collect();
    let can = |h: &Held| can.get(&h.book).copied().unwrap_or(false);
    let main = held.iter().position(&can);
    for (n, h) in held.iter_mut().enumerate() {
        if !can(h) {
            continue;
        }
        let before = h.card.clone();
        details::apply(&mut h.card, &was, &to, Some(n) == main);
        if h.card != before {
            write(st, h.id, &h.card, true)?;
        }
    }
    if main.is_none() {
        // nothing here can be changed, so what's new is kept beside it
        let mut card = details::card(&Details {
            name: to.name.clone(),
            given: to.given.clone(),
            family: to.family.clone(),
            ..Details::default()
        });
        details::apply(&mut card, &was, &to, true);
        own_book(st)?;
        add(
            st,
            &mut card,
            &New {
                book: OWN.into(),
                voice,
                ..New::default()
            },
        )?;
    }
    let mut out = key.to_string();
    for h in &held {
        // (a company given a person's name has a person now)
        if h.voice.is_none() && who::personal(&Details::of(&h.card)) && who.is_none() {
            let (v, made) = who::person_for(st, &h.card, &h.book)?;
            if let Some(v) = v {
                run(
                    st,
                    "UPDATE contact_cards SET voice_id = ?, made = ? WHERE id = ?",
                    &[i(v), i(i64::from(made)), i(h.id)],
                )?;
                out = key_of(Some(v), h.id);
            }
        }
        who::addresses(st, h.id)?;
        settle::card(st, h.id)?;
    }
    Ok(out)
}

/// The photo changed in the first card that can be; None takes it away from all of them.
pub fn save_photo(st: &Store, key: &str, raw: Option<&[u8]>) -> Result<()> {
    let can: HashMap<String, bool> = books(st)?.into_iter().map(|b| (b.id, b.writable)).collect();
    let mut done = false;
    for mut h in of(st, key)?
        .into_iter()
        .filter(|h| can.get(&h.book).copied().unwrap_or(false))
    {
        if raw.is_none() || !done {
            set_photo(&mut h.card, raw)?;
            write(st, h.id, &h.card, true)?;
            done = true;
        }
    }
    if done {
        Ok(())
    } else {
        Err(value_error("this contact’s address book can only be read"))
    }
}

/// Labels put on or taken off several contacts.
pub fn label(st: &Store, keys: &[String], add: &[String], drop: &[String]) -> Result<usize> {
    let mut n = 0;
    for k in keys {
        let was = details::together(
            &of(st, k)?
                .iter()
                .map(|h| Details::of(&h.card))
                .collect::<Vec<_>>(),
        );
        let mut to = was.clone();
        to.labels.retain(|l| !drop.contains(l));
        for l in add {
            if !to.labels.contains(l) {
                to.labels.push(l.clone());
            }
        }
        if to.labels != was.labels {
            save(st, k, to)?;
            n += 1;
        }
    }
    Ok(n)
}

/// Contacts deleted: the cards that went, to put them back with.
pub fn remove(st: &Store, keys: &[String]) -> Result<Vec<i64>> {
    let can: HashMap<String, Book> = books(st)?.into_iter().map(|b| (b.id.clone(), b)).collect();
    let mut every = Vec::new();
    for k in keys {
        let held = of(st, k)?;
        if let Some(b) = held
            .iter()
            .filter_map(|h| can.get(&h.book))
            .find(|b| !b.writable)
        {
            return Err(value_error(format!(
                "“{}” can only be read, so contacts in it can’t be deleted here",
                b.name
            )));
        }
        every.extend(held);
    }
    let ids: Vec<i64> = every.iter().map(|h| h.id).collect();
    drop_cards(st, &ids, "you", true)?;
    Ok(ids)
}

/// Cards set aside as deleted. `tell`: the server is to be told.
pub fn drop_cards(st: &Store, ids: &[i64], by: &str, tell: bool) -> Result<()> {
    for id in ids {
        let Some(h) = cards(st, "c.id = ? AND c.gone IS NULL", &[i(*id)])?.pop() else {
            continue;
        };
        // (one the server never had has nobody to tell)
        let tell = tell && h.book != OWN && h.href.is_some();
        run(
            st,
            "UPDATE contact_cards SET gone = ?, gone_by = ?, dirty = ?, error = NULL WHERE id = ?",
            &[Py::Float(now()), t(by), i(i64::from(tell)), i(*id)],
        )?;
        if let Some(v) = h.voice.filter(|_| h.made) {
            settle::unwrite(st, &h, v)?;
            fusion_catalogue::people::forget_empty(st, v)?;
        }
    }
    Ok(())
}

/// Deleted contacts put back; how many.
pub fn restore(st: &Store, ids: &[i64]) -> Result<usize> {
    // (a card that a join, undone since, gave another's name has its own again before names are compared)
    crate::settle::every(st)?;
    let mut n = 0;
    for id in ids {
        let Some(h) = cards(st, "c.id = ? AND c.gone IS NOT NULL", &[i(*id)])?.pop() else {
            continue;
        };
        let (voice, made) = match h.voice {
            Some(v) => (Some(v), h.made),
            None => who::person_again(st, &h)?,
        };
        // told already: the server gets it again as a new one. Not told yet: as if nothing happened, but for what was
        // changed before.
        let told = h.book != OWN && !h.dirty;
        let same = h.base.as_deref() == Some(h.card.text().as_str());
        run(
            st,
            "UPDATE contact_cards SET gone = NULL, gone_by = NULL, voice_id = ?, made = ?, dirty = ?, updated = ?, \
             base = CASE WHEN ? THEN NULL ELSE base END, href = CASE WHEN ? THEN NULL ELSE href END, \
             etag = CASE WHEN ? THEN NULL ELSE etag END, name_person = NULL, bday_person = NULL WHERE id = ?",
            &[
                voice.map_or(Py::None, i),
                i(i64::from(made)),
                i(i64::from(h.book != OWN && (told || !same))),
                Py::Float(now()),
                i(i64::from(told)),
                i(i64::from(told)),
                i(i64::from(told)),
                i(*id),
            ],
        )?;
        who::addresses(st, *id)?;
        settle::card(st, *id)?;
        n += 1;
    }
    Ok(n)
}

/// What was deleted and can still be put back, the latest first.
pub fn deleted(st: &Store) -> Result<Vec<Value>> {
    if !schema::here(st)? {
        return Ok(Vec::new());
    }
    Ok(all(
        st,
        "SELECT c.id, c.name, c.gone, c.gone_by, b.name AS book FROM contact_cards c JOIN contact_books b ON b.id = c.book \
         WHERE c.gone IS NOT NULL AND c.grp = 0 AND c.gone_by NOT IN ('join', 'undo') ORDER BY c.gone DESC, c.name LIMIT 2000",
        &[],
    )?
    .into_iter()
    .map(Value::Object)
    .collect())
}

/// Cards deleted more than [`KEPT`] days ago, forgotten, once the server knows.
pub fn purge(st: &Store) -> Result<()> {
    if !schema::here(st)? {
        return Ok(());
    }
    run(
        st,
        "DELETE FROM contact_cards WHERE gone IS NOT NULL AND dirty = 0 AND gone < ?",
        &[Py::Float(now() - KEPT * 86400.0)],
    )
}

/// Which contacts have one of these addresses or numbers: `(value, key, name)`, for email and what else asks.
pub fn by_value(st: &Store, kind: &str, value: &str) -> Result<Vec<(String, String)>> {
    if !schema::here(st)? {
        return Ok(Vec::new());
    }
    let v = if kind == "phone" {
        crate::vcard::phone_key(value)
    } else {
        value.trim().to_lowercase()
    };
    Ok(all(
        st,
        "SELECT c.id, c.voice_id, COALESCE(p.name, c.name) AS name FROM contact_values v JOIN contact_cards c \
         ON c.id = v.card_id LEFT JOIN voices p ON p.id = c.voice_id \
         WHERE v.kind = ? AND v.value = ? AND c.gone IS NULL ORDER BY c.id",
        &[t(kind), t(&v)],
    )?
    .iter()
    .map(|r| {
        (
            key_of(num(r, "voice_id"), num(r, "id").unwrap_or(0)),
            text(r, "name").to_string(),
        )
    })
    .collect())
}
