//! Papers filed under people: what they say, what's expiring, and which one took another's place.

use fusion_catalogue::Store;
use fusion_catalogue::store::Db;
use fusion_config::{PyError, Result};
use fusion_resources::model::Ref;
use pycompat::Py;
use serde_json::{Map, Value, json};

use crate::cues::{self, field_of, section_name, type_of};
use crate::{dates, hidden, look, schema};

pub type Obj = Map<String, Value>;

pub fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

pub fn lookup_error(m: impl Into<String>) -> PyError {
    PyError::new("LookupError", m)
}

pub(crate) fn i(v: i64) -> Py {
    Py::Int(v.into())
}

pub(crate) fn t(s: &str) -> Py {
    Py::Str(s.to_string())
}

pub(crate) fn opt_t(s: Option<&str>) -> Py {
    s.map_or(Py::None, t)
}

pub(crate) fn now() -> f64 {
    fusion_catalogue::clock::time()
}

pub(crate) fn objs(db: &Db, sql: &str, args: &[Py]) -> Result<Vec<Obj>> {
    Ok(db
        .all(sql, args)?
        .into_iter()
        .map(|r| {
            r.names
                .iter()
                .zip(r.values.iter())
                .map(|(n, v)| (n.clone(), pycompat::to_json(v)))
                .collect()
        })
        .collect())
}

pub(crate) fn all(st: &Store, sql: &str, args: &[Py]) -> Result<Vec<Obj>> {
    st.with(|db| objs(db, sql, args))
}

/// `f` in one transaction: committed when it returns Ok, rolled back otherwise.
pub(crate) fn in_txn<T>(st: &Store, f: impl FnOnce(&mut Db) -> Result<T>) -> Result<T> {
    st.with(|db| match f(db) {
        Ok(out) => {
            db.commit()?;
            Ok(out)
        }
        Err(e) => {
            let _ = db.rollback();
            Err(e)
        }
    })
}

pub(crate) fn text<'a>(o: &'a Obj, k: &str) -> &'a str {
    o.get(k).and_then(Value::as_str).unwrap_or("")
}

pub(crate) fn num(o: &Obj, k: &str) -> Option<i64> {
    o.get(k).and_then(Value::as_i64)
}

/// Today where this computer is, as YYYY-MM-DD.
pub fn today(st: &Store) -> Result<String> {
    let r = all(
        st,
        "SELECT date(?, 'unixepoch', 'localtime') AS d",
        &[Py::Float(now())],
    )?;
    Ok(r.first().map_or("", |r| text(r, "d")).to_string())
}

/// Who added a paper's people, so taking the paper away takes away only those.
const BY_PAPER: &str = "papers";

/// The file a request names (`x12`, `12`, or `m12` for a recording that has its row).
pub fn resource(st: &Store, r: &str) -> Result<i64> {
    let gone = || lookup_error("that file isn't in Fusion any more");
    let id = match Ref::parse(r)? {
        Ref::Resource(id) => id,
        Ref::Media(m) => return fusion_resources::model::link_of(st, m)?.ok_or_else(gone),
    };
    if !fusion_resources::schema::here(st)?.present()
        || all(st, "SELECT id FROM resources WHERE id = ?", &[i(id)])?.is_empty()
    {
        return Err(gone());
    }
    Ok(id)
}

/// Which papers to list.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub person: Option<String>,
    pub section: Option<String>,
    /// filed | waiting | no
    pub state: Option<String>,
    pub q: Option<String>,
    /// Only those expired or about to, that the owner hasn't answered.
    pub due: bool,
    pub id: Option<i64>,
}

/// How long before it expires a paper is worth bringing up: many countries want six months left on a passport.
fn notice(kind: &str) -> i64 {
    match kind {
        "passport" | "visa" => 180,
        _ => 60,
    }
}

fn value_of<'a>(p: &'a Obj, key: &str) -> Option<&'a str> {
    p.get("fields")?
        .as_array()?
        .iter()
        .find(|f| f["key"] == key)?
        .get("value")?
        .as_str()
}

fn names_of(p: &Obj) -> Vec<&str> {
    p.get("people")
        .and_then(Value::as_array)
        .map(|v| v.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// The day a paper dates from, to tell which of two is newer.
fn stands_from(p: &Obj) -> Option<i64> {
    ["expires", "issued", "starts"]
        .iter()
        .find_map(|k| value_of(p, k).and_then(dates::number))
}

/// Whether `b` took `a`'s place: the same type for the same people, and newer. Two passports of two countries, or
/// the papers of two cars, both stand.
fn replaces(b: &Obj, a: &Obj) -> bool {
    if text(a, "type") != text(b, "type") || names_of(a).is_empty() || names_of(a) != names_of(b) {
        return false;
    }
    let differ = |k: &str| match (value_of(a, k), value_of(b, k)) {
        (Some(x), Some(y)) => !x.eq_ignore_ascii_case(y),
        _ => false,
    };
    if differ("nationality") || differ("plate") {
        return false;
    }
    matches!((stands_from(a), stands_from(b)), (Some(x), Some(y)) if y > x)
}

/// Papers as the API gives them, hidden values left out.
pub fn list(st: &Store, f: &Filter) -> Result<Vec<Obj>> {
    if !schema::here(st)? {
        return Ok(Vec::new());
    }
    let mut rows = all(
        st,
        "SELECT p.resource_id AS id, 'x' || p.resource_id AS ref, r.name, r.kind, r.mime, r.media_id, r.dated, r.pages, \
         p.state, p.section, p.type, COALESCE(p.title, r.title, r.name) AS title, p.title AS own_title, p.note, p.old, \
         p.seen, p.by, p.score, p.why, p.created, p.updated \
         FROM papers p JOIN resources r ON r.id = p.resource_id ORDER BY p.updated DESC, p.resource_id DESC",
        &[],
    )?;
    let mut fields: std::collections::HashMap<i64, Vec<Value>> = std::collections::HashMap::new();
    for r in all(
        st,
        // a hidden value isn't read here at all
        "SELECT id, resource_id, key, label, kind, CASE WHEN secret = 1 THEN NULL ELSE value END AS value, secret, sure, by \
         FROM paper_fields ORDER BY pos, id",
        &[],
    )? {
        let Some(id) = num(&r, "resource_id") else {
            continue;
        };
        let secret = num(&r, "secret") == Some(1);
        fields.entry(id).or_default().push(json!({
            "id": r["id"], "key": r["key"], "label": r["label"], "kind": r["kind"], "value": r["value"],
            "hidden": secret, "sure": num(&r, "sure") != Some(0), "by": r["by"],
        }));
    }
    let mut people: std::collections::HashMap<(i64, bool), Vec<Value>> =
        std::collections::HashMap::new();
    for r in all(
        st,
        "SELECT p.resource_id, v.name, 1 AS filed FROM resource_people p JOIN voices v ON v.id = p.voice_id \
         UNION ALL SELECT p.resource_id, v.name, 0 FROM paper_people p JOIN voices v ON v.id = p.voice_id \
         ORDER BY 2 COLLATE NOCASE",
        &[],
    )? {
        if let Some(id) = num(&r, "resource_id") {
            people
                .entry((id, num(&r, "filed") == Some(1)))
                .or_default()
                .push(r["name"].clone());
        }
    }
    let now = dates::number(&today(st)?).unwrap_or(0);
    for p in &mut rows {
        let id = num(p, "id").unwrap_or(0);
        let filed = text(p, "state") == "filed";
        let mut who = people.remove(&(id, filed)).unwrap_or_default();
        who.dedup();
        p.insert("people".into(), Value::Array(who));
        p.insert(
            "fields".into(),
            Value::Array(fields.remove(&id).unwrap_or_default()),
        );
        let kind = type_of(text(p, "type"));
        p.insert("type_name".into(), json!(kind.map(|k| k.name)));
        p.insert(
            "section_name".into(),
            json!(section_name(text(p, "section"))),
        );
        let expires = value_of(p, "expires").map(str::to_string);
        let left = expires.as_deref().and_then(dates::number).map(|d| d - now);
        let status = match left {
            Some(d) if d < 0 => "expired",
            Some(d) if d <= notice(text(p, "type")) => "soon",
            Some(_) => "good",
            None => "",
        };
        p.insert("expires".into(), json!(expires));
        p.insert("days_left".into(), json!(left));
        p.insert("status".into(), json!(status));
    }
    // which took another's place
    let marks: Vec<Option<(bool, Value)>> = rows
        .iter()
        .map(|a| {
            if text(a, "state") != "filed" {
                return None;
            }
            match num(a, "old") {
                Some(0) => return None,
                Some(_) => return Some((true, Value::Null)),
                None if !type_of(text(a, "type")).is_some_and(|k| k.renews) => return None,
                None => {}
            }
            rows.iter()
                .filter(|b| {
                    text(b, "state") == "filed" && num(b, "old") != Some(1) && replaces(b, a)
                })
                .max_by_key(|b| stands_from(b))
                .map(|b| (true, json!({"ref": b["ref"], "title": b["title"]})))
        })
        .collect();
    // the filed one a suggestion would take the place of, so it's known before it's accepted
    let takes: Vec<Value> = rows
        .iter()
        .map(|b| {
            if text(b, "state") != "waiting" || !type_of(text(b, "type")).is_some_and(|k| k.renews)
            {
                return Value::Null;
            }
            rows.iter()
                .filter(|a| {
                    text(a, "state") == "filed" && num(a, "old").is_none() && replaces(b, a)
                })
                .max_by_key(|a| stands_from(a))
                .map_or(
                    Value::Null,
                    |a| json!({"ref": a["ref"], "title": a["title"]}),
                )
        })
        .collect();
    for ((p, m), takes) in rows.iter_mut().zip(marks).zip(takes) {
        p.insert("replaces".into(), takes);
        let (old, by) = m.unwrap_or((false, Value::Null));
        p.insert("old_set".into(), json!(num(p, "old").is_some()));
        p.insert("old".into(), json!(old));
        p.insert("replaced_by".into(), by);
        let due = !old
            && text(p, "state") == "filed"
            && matches!(text(p, "status"), "expired" | "soon")
            && text(p, "seen") != told(p);
        p.insert("due".into(), json!(due));
        p.remove("seen");
    }
    let q =
        f.q.as_deref()
            .map(|q| q.trim().to_lowercase())
            .unwrap_or_default();
    rows.retain(|p| {
        f.id.is_none_or(|id| num(p, "id") == Some(id))
            && f.state.as_deref().is_none_or(|s| text(p, "state") == s)
            && f.section.as_deref().is_none_or(|s| text(p, "section") == s)
            && f.person.as_deref().is_none_or(|n| {
                names_of(p)
                    .iter()
                    .any(|x| x.to_lowercase() == n.trim().to_lowercase())
            })
            && (!f.due || p["due"] == json!(true))
            && (q.is_empty() || {
                let mut hay = format!(
                    "{} {} {} {} {}",
                    text(p, "title"),
                    text(p, "name"),
                    text(p, "type_name"),
                    text(p, "section_name"),
                    names_of(p).join(" ")
                );
                for x in p["fields"].as_array().into_iter().flatten() {
                    hay.push(' ');
                    hay.push_str(x["value"].as_str().unwrap_or(""));
                }
                let hay = hay.to_lowercase();
                q.split_whitespace().all(|w| hay.contains(w))
            })
    });
    Ok(rows)
}

/// What the owner is told of a paper's expiry, as it's written down when they answer.
fn told(p: &Obj) -> String {
    format!("{} {}", text(p, "status"), text(p, "expires"))
}

pub fn get(st: &Store, id: i64) -> Result<Option<Obj>> {
    Ok(list(
        st,
        &Filter {
            id: Some(id),
            ..Filter::default()
        },
    )?
    .into_iter()
    .next())
}

/// Each section with something in it, and how many: the usual ones in their order, then the owner's.
pub fn sections(papers: &[Obj]) -> Vec<Value> {
    let count = |id: &str| papers.iter().filter(|p| text(p, "section") == id).count();
    let mut out: Vec<Value> = cues::SECTIONS
        .iter()
        .map(|(id, name)| json!({"id": id, "name": name, "count": count(id)}))
        .collect();
    let mut own: Vec<&str> = papers
        .iter()
        .map(|p| text(p, "section"))
        .filter(|s| !cues::SECTIONS.iter().any(|(id, _)| id == s))
        .collect();
    own.sort_by_key(|s| s.to_lowercase());
    own.dedup();
    out.extend(
        own.iter()
            .map(|s| json!({"id": s, "name": s, "count": count(s), "own": true})),
    );
    out
}

/// A field as the owner gives it. No value for a hidden one: the one kept stays as it is.
#[derive(Debug, Clone, Default)]
pub struct Field {
    pub key: Option<String>,
    pub label: String,
    pub kind: Option<String>,
    pub value: Option<String>,
    pub hidden: Option<bool>,
}

/// What the owner files a document as.
#[derive(Debug, Clone, Default)]
pub struct Put {
    pub section: Option<String>,
    pub kind: Option<String>,
    pub title: Option<String>,
    pub note: Option<String>,
    pub people: Option<Vec<String>>,
    pub fields: Option<Vec<Field>>,
    /// `Some(None)`: worked out from its dates again.
    pub old: Option<Option<bool>>,
}

const LONGEST: usize = 2000;

fn line(what: &str, s: &str, most: usize) -> Result<String> {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > most {
        return Err(value_error(format!(
            "{what}: keep it under {most} characters"
        )));
    }
    Ok(s)
}

/// A section by its id or its name; anything else is the owner's own.
pub fn section(text: &str) -> Result<String> {
    let s = line("section", text, 60)?;
    if s.is_empty() {
        return Err(value_error("which section does it go in?"));
    }
    Ok(cues::SECTIONS
        .iter()
        .find(|(id, name)| s.eq_ignore_ascii_case(id) || s.eq_ignore_ascii_case(name))
        .map_or(s, |(id, _)| (*id).to_string()))
}

/// A key for a field the owner named themselves.
fn key_of(label: &str) -> String {
    let k: String = label
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect();
    k.trim_matches('_').to_string()
}

/// Fields checked, those left as they are (`None`) filled from what's kept or what was read.
fn checked(st: &Store, id: i64, given: &[Field]) -> Result<Vec<cues::Value>> {
    let stored = look::values(st, id)?;
    let mut out: Vec<cues::Value> = Vec::new();
    for f in given {
        let label = line("the field's name", &f.label, 60)?;
        let key = match f.key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
            Some(k) => k.to_string(),
            None => key_of(&label),
        };
        if key.is_empty() {
            return Err(value_error("a field needs a name"));
        }
        if out.iter().any(|x| x.key == key) {
            return Err(value_error(format!("there are two fields called {label}")));
        }
        let was = stored.iter().find(|x| x.key == key);
        let known = field_of(&key);
        let kind = f
            .kind
            .clone()
            .or_else(|| was.map(|w| w.kind.clone()))
            .or_else(|| known.map(|k| k.kind.into()))
            .unwrap_or_else(|| "text".into());
        if !["text", "date", "id"].contains(&kind.as_str()) {
            return Err(value_error("a field is text, a date or an id"));
        }
        if f.hidden == Some(false) && f.value.is_none() && was.is_some_and(|w| w.secret) {
            // whoever stops hiding it must have been shown it: an app that can't see it can't uncover it
            return Err(value_error(format!(
                "{label}: show it before you stop hiding it"
            )));
        }
        let value = match &f.value {
            Some(v) => v.split_whitespace().collect::<Vec<_>>().join(" "),
            None => match was {
                Some(w) => w.value.clone(),
                None => continue,
            },
        };
        if value.is_empty() {
            continue;
        }
        if value.chars().count() > LONGEST {
            return Err(value_error(format!(
                "{label}: keep it under {LONGEST} characters"
            )));
        }
        let value = if kind == "date" {
            dates::parse(&value)
                .map(|(d, _)| d)
                .ok_or_else(|| value_error(format!("{label}: write the day as 2031-03-04")))?
        } else {
            value
        };
        let label = if label.is_empty() {
            known.map_or(key.clone(), |k| k.label.into())
        } else {
            label
        };
        out.push(cues::Value {
            secret: f
                .hidden
                .or_else(|| was.map(|w| w.secret))
                .or_else(|| known.map(|k| k.secret))
                .unwrap_or(kind == "id"),
            key,
            label,
            kind,
            value,
            sure: true,
        });
    }
    Ok(out)
}

/// Fields written in place of the ones there.
pub(crate) fn put_fields(db: &mut Db, id: i64, fields: &[cues::Value], by: &str) -> Result<()> {
    db.execute("DELETE FROM paper_fields WHERE resource_id = ?", &[i(id)])?;
    for (pos, f) in fields.iter().enumerate() {
        db.execute(
            "INSERT INTO paper_fields(resource_id, key, label, kind, value, secret, sure, by, pos, updated) \
             VALUES (?, ?, ?, ?, '', ?, ?, ?, ?, ?)",
            &[
                i(id),
                t(&f.key),
                t(&f.label),
                t(&f.kind),
                i(i64::from(f.secret)),
                i(i64::from(f.sure)),
                t(by),
                i(pos as i64),
                Py::Float(now()),
            ],
        )?;
        let row = objs(db, "SELECT last_insert_rowid() AS id", &[])?;
        let Some(field) = row.first().and_then(|r| num(r, "id")) else {
            return Err(PyError::new("RuntimeError", "it wasn't saved: try again"));
        };
        hidden::write(db, field, &f.value)?;
    }
    Ok(())
}

/// The people kept beside a paper: a suggestion's, or a filed one's for when it's taken away and put back.
pub(crate) fn put_people(db: &mut Db, id: i64, voices: &[i64]) -> Result<()> {
    db.execute("DELETE FROM paper_people WHERE resource_id = ?", &[i(id)])?;
    for v in voices {
        db.execute(
            "INSERT OR IGNORE INTO paper_people(resource_id, voice_id) VALUES (?, ?)",
            &[i(id), i(*v)],
        )?;
    }
    Ok(())
}

fn about(st: &Store, id: i64) -> Result<Vec<String>> {
    Ok(all(
        st,
        "SELECT v.name FROM resource_people p JOIN voices v ON v.id = p.voice_id WHERE p.resource_id = ?",
        &[i(id)],
    )?
    .iter()
    .map(|r| text(r, "name").to_string())
    .collect())
}

fn remember(st: &Store, id: i64) -> Result<()> {
    let ids: Vec<i64> = all(
        st,
        "SELECT voice_id FROM resource_people WHERE resource_id = ?",
        &[i(id)],
    )?
    .iter()
    .filter_map(|r| num(r, "voice_id"))
    .collect();
    in_txn(st, |db| put_people(db, id, &ids))
}

/// A document filed, or a filed one changed. What isn't given stays as it is, or as it was read.
pub fn save(st: &Store, id: i64, p: &Put, me: &[i64]) -> Result<()> {
    schema::ensure(st)?;
    let was = get(st, id)?;
    let read = if was.is_none() {
        look::guess(st, id, me)?
    } else {
        None
    };
    let kind = match &p.kind {
        Some(k) if k.is_empty() || type_of(k).is_some() => k.clone(),
        Some(k) => {
            return Err(value_error(format!(
                "{k} isn't a type of document Fusion knows"
            )));
        }
        None => was
            .as_ref()
            .map(|w| text(w, "type").to_string())
            .or_else(|| read.as_ref().map(|r| r.kind.into()))
            .unwrap_or_default(),
    };
    let sect = match &p.section {
        Some(s) => section(s)?,
        None => was
            .as_ref()
            .map(|w| text(w, "section").to_string())
            .or_else(|| type_of(&kind).map(|k| k.section.into()))
            .unwrap_or_else(|| "other".into()),
    };
    let title = p
        .title
        .as_deref()
        .map(|x| line("the title", x, 200))
        .transpose()?;
    if p.note
        .as_deref()
        .is_some_and(|n| n.chars().count() > LONGEST)
    {
        return Err(value_error(format!(
            "the note: keep it under {LONGEST} characters"
        )));
    }
    let fields = match &p.fields {
        Some(f) => Some(checked(st, id, f)?),
        None => read.as_ref().map(|r| r.fields.clone()),
    };
    let people: Vec<String> = match &p.people {
        Some(n) => n
            .iter()
            .map(|x| line("a name", x, 120))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .filter(|x| !x.is_empty())
            .collect(),
        None => match &was {
            Some(w) => names_of(w).iter().map(|x| (*x).to_string()).collect(),
            None => about(st, id)?,
        },
    };
    if people.is_empty() {
        return Err(value_error(
            "whose document is it? Pick at least one person",
        ));
    }
    in_txn(st, |db| {
        let at = Py::Float(now());
        db.execute(
            "INSERT INTO papers(resource_id, state, section, type, by, created, updated) VALUES (?, 'filed', ?, ?, 'you', ?, ?) \
             ON CONFLICT(resource_id) DO UPDATE SET state = 'filed', section = excluded.section, type = excluded.type, \
             by = 'you', updated = excluded.updated",
            &[i(id), t(&sect), t(&kind), at.clone(), at],
        )?;
        for (col, v) in [("title", &title), ("note", &p.note)] {
            if let Some(v) = v {
                db.execute(
                    &format!("UPDATE papers SET {col} = ? WHERE resource_id = ?"),
                    &[opt_t(Some(v.trim()).filter(|v| !v.is_empty())), i(id)],
                )?;
            }
        }
        if let Some(old) = p.old {
            db.execute(
                "UPDATE papers SET old = ? WHERE resource_id = ?",
                &[old.map_or(Py::None, |o| i(i64::from(o))), i(id)],
            )?;
        }
        if let Some(f) = &fields {
            put_fields(db, id, f, "you")?;
        }
        Ok(())
    })?;
    hidden::changed();
    fusion_resources::people::set(st, Ref::Resource(id), &people, BY_PAPER)?;
    remember(st, id)
}

/// A suggestion filed (`filed`), a paper left out (`no`), or either put back as it was (`waiting`).
pub fn set_state(st: &Store, id: i64, state: &str) -> Result<()> {
    if !["filed", "no", "waiting"].contains(&state) {
        return Err(value_error("state: filed, no or waiting"));
    }
    let gone = || lookup_error("that document isn't filed or suggested any more");
    let p = get(st, id)?.ok_or_else(gone)?;
    let was = text(&p, "state").to_string();
    if was == state {
        return Ok(());
    }
    if was == "filed" {
        // the people as they are now, so putting it back brings them back
        remember(st, id)?;
    }
    if state == "filed" {
        let mut names = all(
            st,
            "SELECT v.name FROM paper_people p JOIN voices v ON v.id = p.voice_id WHERE p.resource_id = ?",
            &[i(id)],
        )?
        .iter()
        .map(|r| text(r, "name").to_string())
        .collect::<Vec<_>>();
        names.extend(about(st, id)?);
        if names.is_empty() {
            return Err(value_error(
                "whose document is it? Pick at least one person",
            ));
        }
        fusion_resources::people::set(st, Ref::Resource(id), &names, BY_PAPER)?;
        remember(st, id)?;
    }
    in_txn(st, |db| {
        if was == "filed" {
            db.execute(
                "DELETE FROM resource_people WHERE resource_id = ? AND by = ?",
                &[i(id), t(BY_PAPER)],
            )?;
        }
        db.execute(
            "UPDATE papers SET state = ?, updated = ? WHERE resource_id = ?",
            &[t(state), Py::Float(now()), i(id)],
        )?;
        Ok(())
    })?;
    hidden::changed();
    Ok(())
}

/// The owner knows it's expiring: not brought up again until it has expired (or its day changes).
pub fn seen(st: &Store, id: i64, yes: bool) -> Result<()> {
    let p = get(st, id)?.ok_or_else(|| lookup_error("that document isn't filed any more"))?;
    in_txn(st, |db| {
        db.execute(
            "UPDATE papers SET seen = ? WHERE resource_id = ?",
            &[if yes { t(&told(&p)) } else { Py::None }, i(id)],
        )?;
        Ok(())
    })
}

/// A section of the owner's called something else (or joined into another). How many documents moved.
pub fn rename_section(st: &Store, from: &str, to: &str) -> Result<i64> {
    let (from, to) = (section(from)?, section(to)?);
    if !schema::here(st)? {
        return Ok(0);
    }
    in_txn(st, |db| {
        Ok(db
            .execute(
                "UPDATE papers SET section = ? WHERE section = ?",
                &[t(&to), t(&from)],
            )?
            .rowcount)
    })
}
