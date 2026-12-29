//! The sections documents are kept under and the kinds there are, as the owner has them (ADR-193): Fusion's own
//! ([`cues::SECTIONS`], [`cues::TYPES`]) with what the owner called, moved, added or took away. Nothing Fusion comes
//! with is ever lost: one taken away can be put back.

use fusion_catalogue::Store;
use fusion_catalogue::store::Db;
use fusion_config::Result;
use pycompat::Py;
use serde_json::{Map, Value, json};

use crate::cues::{self, Def, field_of, type_of};
use crate::schema;
use crate::store::{
    Obj, all, i, in_txn, line, lookup_error, now, num, opt_t, t, text, value_error,
};

/// Where documents go that have no other section; it can be renamed, never taken away.
pub const REST: &str = "other";
const MOST_WORDS: usize = 30;
const MOST_FIELDS: usize = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub id: String,
    pub name: String,
    /// The owner's, not one Fusion comes with.
    pub own: bool,
    pub removed: bool,
    pos: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kind {
    pub id: String,
    pub name: String,
    pub section: String,
    /// The owner's words for it, beside the ones Fusion knows.
    pub words: Vec<String>,
    pub fields: Vec<Def>,
    pub renews: bool,
    /// How many days before it expires it's brought up.
    pub notice: i64,
    pub own: bool,
    pub removed: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Setup {
    pub sections: Vec<Section>,
    pub kinds: Vec<Kind>,
    /// Whether the owner changed any kind: what was looked at before may be read differently.
    mark: String,
}

/// What a document is, by Fusion's rules and the owner's words.
#[derive(Debug, Clone)]
pub struct Found {
    pub kind: String,
    pub section: String,
    pub own: bool,
    pub score: f64,
    pub because: Vec<String>,
    pub fields: Vec<cues::Value>,
    pub names: Vec<String>,
}

/// Many countries want six months left on a passport.
fn notice(id: &str) -> i64 {
    match id {
        "passport" | "visa" => 180,
        _ => 60,
    }
}

fn list(r: &Obj, k: &str) -> Option<Vec<Value>> {
    serde_json::from_str(text(r, k)).ok()
}

fn def_json(d: &Def) -> Value {
    json!({"key": d.key, "label": d.label, "kind": d.kind, "hidden": d.secret})
}

fn def_of(v: &Value) -> Option<Def> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    Some(Def {
        key: s("key")?,
        label: s("label")?,
        kind: s("kind")?,
        secret: v.get("hidden").and_then(Value::as_bool).unwrap_or(false),
    })
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

impl Setup {
    pub fn read(st: &Store) -> Result<Setup> {
        let mut out = Setup {
            sections: cues::SECTIONS
                .iter()
                .map(|(id, name)| Section {
                    id: (*id).into(),
                    name: (*name).into(),
                    own: false,
                    removed: false,
                    pos: None,
                })
                .collect(),
            kinds: cues::TYPES
                .iter()
                .map(|k| Kind {
                    id: k.id.into(),
                    name: k.name.into(),
                    section: k.section.into(),
                    words: Vec::new(),
                    fields: cues::defs(k),
                    renews: k.renews,
                    notice: notice(k.id),
                    own: false,
                    removed: false,
                })
                .collect(),
            mark: String::new(),
        };
        if schema::here_own(st)? {
            for r in all(
                st,
                "SELECT id, name, pos, removed FROM paper_sections ORDER BY updated, id",
                &[],
            )? {
                let id = text(&r, "id");
                let name = Some(text(&r, "name")).filter(|n| !n.is_empty());
                let (removed, pos) = (num(&r, "removed") == Some(1), num(&r, "pos"));
                match out.sections.iter_mut().find(|s| s.id == id) {
                    Some(s) => {
                        s.name = name.map_or(s.name.clone(), str::to_string);
                        (s.removed, s.pos) = (removed, pos);
                    }
                    None => out.sections.push(Section {
                        id: id.into(),
                        name: name.unwrap_or(id).into(),
                        own: true,
                        removed,
                        pos,
                    }),
                }
            }
            for r in all(
                st,
                "SELECT id, name, section, words, fields, renews, notice, removed FROM paper_kinds ORDER BY id",
                &[],
            )? {
                let id = text(&r, "id");
                out.mark.push_str(&format!(
                    "{id}{}{}{:?}",
                    text(&r, "words"),
                    text(&r, "fields"),
                    num(&r, "removed")
                ));
                let at = match out.kinds.iter().position(|k| k.id == id) {
                    Some(at) => at,
                    None => {
                        out.kinds.push(Kind {
                            id: id.into(),
                            name: id.into(),
                            section: REST.into(),
                            words: Vec::new(),
                            fields: Vec::new(),
                            renews: false,
                            notice: notice(id),
                            own: true,
                            removed: false,
                        });
                        out.kinds.len() - 1
                    }
                };
                let k = &mut out.kinds[at];
                for (col, to) in [("name", &mut k.name), ("section", &mut k.section)] {
                    if !text(&r, col).is_empty() {
                        *to = text(&r, col).into();
                    }
                }
                if let Some(w) = list(&r, "words") {
                    k.words = w
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect();
                }
                if let Some(f) = list(&r, "fields") {
                    k.fields = f.iter().filter_map(def_of).collect();
                }
                k.renews = num(&r, "renews").map_or(k.renews, |v| v == 1);
                k.notice = num(&r, "notice").unwrap_or(k.notice);
                k.removed = num(&r, "removed") == Some(1);
            }
        }
        if schema::here(st)? {
            // sections written on a document before there was a list of them
            for r in all(
                st,
                "SELECT DISTINCT section FROM papers ORDER BY section COLLATE NOCASE",
                &[],
            )? {
                let id = text(&r, "section");
                if !id.is_empty() && !out.sections.iter().any(|s| s.id == id) {
                    out.sections.push(Section {
                        id: id.into(),
                        name: id.into(),
                        own: true,
                        removed: false,
                        pos: None,
                    });
                }
            }
        }
        // (a stable sort: those the owner never moved keep Fusion's order, after the ones they did)
        out.sections.sort_by_key(|s| s.pos.unwrap_or(i64::MAX));
        Ok(out)
    }

    pub fn kind(&self, id: &str) -> Option<&Kind> {
        self.kinds.iter().find(|k| k.id == id)
    }

    pub fn section_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.sections
            .iter()
            .find(|s| s.id == id)
            .map_or(id, |s| &s.name)
    }

    /// The sections shown, in their order.
    pub fn shown(&self) -> impl Iterator<Item = &Section> {
        self.sections.iter().filter(|s| !s.removed)
    }

    /// A section by its id or what it's called; anything else is a new one of the owner's.
    pub fn section(&self, given: &str) -> Result<String> {
        let s = line("section", given, 60)?;
        if s.is_empty() {
            return Err(value_error("which section does it go in?"));
        }
        let by = |f: &dyn Fn(&Section) -> bool| self.shown().find(|x| f(x)).map(|x| x.id.clone());
        Ok(by(&|x| same(&x.name, &s))
            .or_else(|| by(&|x| same(&x.id, &s)))
            // (one taken away that's named again comes back with its own id)
            .or_else(|| {
                self.sections
                    .iter()
                    .find(|x| same(&x.name, &s) || same(&x.id, &s))
                    .map(|x| x.id.clone())
            })
            .unwrap_or(s))
    }

    /// The part of a file's mark that changes when the owner changes a kind; nothing while they haven't.
    pub fn mark(&self) -> &str {
        &self.mark
    }

    /// What a document is and what it says. The owner's own words win over Fusion's rules, except over the
    /// machine-readable lines of a passport.
    pub fn recognise(&self, name: &str, body: &str, today: &str) -> Option<Found> {
        let said = cues::Folded::new(name, body);
        let theirs = self
            .kinds
            .iter()
            .filter(|k| !k.removed)
            .filter_map(|k| {
                let hit: Vec<(f64, &String)> = k
                    .words
                    .iter()
                    .map(|w| (said.weigh(&w.to_lowercase(), cues::ENOUGH), w))
                    .filter(|(n, _)| *n > 0.0)
                    .collect();
                let score: f64 = hit.iter().map(|(n, _)| n).sum();
                (score > 0.0).then(|| {
                    (
                        score,
                        k,
                        hit.into_iter()
                            .map(|(_, w)| w.clone())
                            .take(2)
                            .collect::<Vec<_>>(),
                    )
                })
            })
            .max_by(|a, b| a.0.total_cmp(&b.0));
        let ours = cues::best(&said, body, today, &|t| {
            self.kind(t.id).is_none_or(|k| !k.removed)
        });
        let (score, kind, because) = match (theirs, ours) {
            (Some(a), Some(b)) if b.0 > a.0 + cues::ENOUGH => {
                (b.0, self.kind(b.1.id)?, words_of(&b.2))
            }
            (Some(a), _) => a,
            (None, Some(b)) => (b.0, self.kind(b.1.id)?, words_of(&b.2)),
            (None, None) => return None,
        };
        let fields = cues::fields(&kind.id, &kind.fields, body, today);
        let names = cues::names_on(&fields, body);
        Some(Found {
            kind: kind.id.clone(),
            section: kind.section.clone(),
            own: kind.own,
            score,
            because,
            fields,
            names,
        })
    }

    /// The kinds offered, as the API gives them; `also` is one a document has though it was taken away.
    pub fn types_json(&self, also: &str) -> Value {
        json!(self.kinds.iter().filter(|k| !k.removed || k.id == also).map(|k| json!({
            "id": k.id, "name": k.name, "section": k.section, "fields": k.fields.iter().map(def_json).collect::<Vec<_>>(),
        })).collect::<Vec<_>>())
    }

    pub fn sections_json(&self) -> Value {
        json!(
            self.shown()
                .map(|s| json!({"id": s.id, "name": s.name}))
                .collect::<Vec<_>>()
        )
    }
}

fn words_of(w: &[&str]) -> Vec<String> {
    w.iter().map(|x| (*x).to_string()).collect()
}

/// Everything there is to manage, with how many documents each has.
pub fn all_of(st: &Store) -> Result<Value> {
    let s = Setup::read(st)?;
    let mut by: std::collections::HashMap<(bool, String), i64> = std::collections::HashMap::new();
    if schema::here(st)? {
        for r in all(
            st,
            "SELECT p.section, p.type, COUNT(*) AS n FROM papers p JOIN resources r ON r.id = p.resource_id \
             AND r.state != 'trashed' WHERE p.state = 'filed' GROUP BY p.section, p.type",
            &[],
        )? {
            let n = num(&r, "n").unwrap_or(0);
            *by.entry((true, text(&r, "section").into())).or_default() += n;
            *by.entry((false, text(&r, "type").into())).or_default() += n;
        }
    }
    let count = |sect: bool, id: &str| by.get(&(sect, id.to_string())).copied().unwrap_or(0);
    let known = |id: &str| type_of(id).map_or(Vec::new(), cues::Type::says);
    Ok(json!({
        "sections": s.sections.iter().map(|x| json!({
            "id": x.id, "name": x.name, "own": x.own, "removed": x.removed, "count": count(true, &x.id),
            "kinds": s.kinds.iter().filter(|k| !k.removed && k.section == x.id).count(), "fixed": x.id == REST,
        })).collect::<Vec<_>>(),
        "types": s.kinds.iter().map(|k| json!({
            "id": k.id, "name": k.name, "section": k.section, "section_name": s.section_name(&k.section), "own": k.own,
            "removed": k.removed, "words": k.words, "known": known(&k.id),
            "fields": k.fields.iter().map(def_json).collect::<Vec<_>>(), "renews": k.renews, "notice": k.notice,
            "count": count(false, &k.id),
        })).collect::<Vec<_>>(),
        "fields": cues::FIELDS.iter().map(|f| def_json(&cues::def(f))).collect::<Vec<_>>(),
    }))
}

fn gone(what: &str) -> fusion_config::PyError {
    lookup_error(format!("there's no {what} like that"))
}

/// A section added (no `id`), called something else, or put back. Its id.
pub fn put_section(st: &Store, id: Option<&str>, name: Option<&str>) -> Result<String> {
    schema::ensure(st)?;
    let s = Setup::read(st)?;
    let name = name
        .map(|n| line("the section's name", n, 60))
        .transpose()?;
    if name.as_deref() == Some("") {
        return Err(value_error("what is the section called?"));
    }
    if let Some(n) = &name
        && s.shown()
            .any(|x| same(&x.name, n) && Some(x.id.as_str()) != id)
    {
        return Err(value_error(format!("there's a section called {n} already")));
    }
    let id = match id {
        Some(id) => s
            .sections
            .iter()
            .find(|x| x.id == id)
            .ok_or_else(|| gone("section"))?
            .id
            .clone(),
        None => s.section(name.as_deref().unwrap_or(""))?,
    };
    in_txn(st, |db| write_section(db, &id, name.as_deref(), false))?;
    Ok(id)
}

fn write_section(db: &mut Db, id: &str, name: Option<&str>, removed: bool) -> Result<()> {
    db.execute(
        "INSERT INTO paper_sections(id, name, removed, updated) VALUES (?, ?, ?, ?) ON CONFLICT(id) DO UPDATE SET \
         name = COALESCE(excluded.name, name), removed = excluded.removed, updated = excluded.updated",
        &[t(id), opt_t(name), i(i64::from(removed)), Py::Float(now())],
    )?;
    Ok(())
}

/// The owner's section written down, so it stays when its last document goes.
pub(crate) fn keep_section(db: &mut Db, s: &Setup, id: &str) -> Result<()> {
    if s.sections.iter().any(|x| x.id == id && !x.removed) {
        return Ok(());
    }
    write_section(db, id, None, false)
}

/// The order sections are shown in; those not named come after.
pub fn order(st: &Store, ids: &[String]) -> Result<()> {
    schema::ensure(st)?;
    let s = Setup::read(st)?;
    if let Some(x) = ids.iter().find(|x| !s.sections.iter().any(|y| y.id == **x)) {
        return Err(gone(&format!("section ({x})")));
    }
    in_txn(st, |db| {
        db.execute("UPDATE paper_sections SET pos = NULL", &[])?;
        for (n, id) in ids.iter().enumerate() {
            db.execute(
                "INSERT INTO paper_sections(id, pos, updated) VALUES (?, ?, ?) ON CONFLICT(id) DO UPDATE SET pos = excluded.pos",
                &[t(id), i(n as i64), Py::Float(now())],
            )?;
        }
        Ok(())
    })
}

/// A section taken away: its documents and kinds go to `to`. How many documents moved.
pub fn drop_section(st: &Store, id: &str, to: Option<&str>) -> Result<i64> {
    schema::ensure(st)?;
    let s = Setup::read(st)?;
    let was = s
        .shown()
        .find(|x| x.id == id)
        .ok_or_else(|| gone("section"))?;
    if id == REST {
        return Err(value_error(format!(
            "{} stays: it's where documents go that have no other section. You can rename it",
            was.name
        )));
    }
    let to = s
        .shown()
        .find(|x| x.id == to.unwrap_or(REST) && x.id != id)
        .ok_or_else(|| value_error("pick another section for its documents to go to"))?
        .id
        .clone();
    let theirs: Vec<&Kind> = s.kinds.iter().filter(|k| k.section == id).collect();
    in_txn(st, |db| {
        let moved = moved(db, id, &to)?;
        for k in theirs {
            db.execute(
                "INSERT INTO paper_kinds(id, section, updated) VALUES (?, ?, ?) ON CONFLICT(id) DO UPDATE SET \
                 section = excluded.section, updated = excluded.updated",
                &[t(&k.id), t(&to), Py::Float(now())],
            )?;
        }
        write_section(db, id, None, true)?;
        Ok(moved)
    })
}

fn moved(db: &mut Db, from: &str, to: &str) -> Result<i64> {
    Ok(db
        .execute(
            "UPDATE papers SET section = ? WHERE section = ?",
            &[t(to), t(from)],
        )?
        .rowcount)
}

/// Every document of one section put in another, made when it's new; one of the owner's left empty goes.
pub fn join_sections(st: &Store, from: &str, to: &str) -> Result<i64> {
    if !schema::here(st)? {
        return Ok(0);
    }
    schema::ensure(st)?;
    let s = Setup::read(st)?;
    let (from, to) = (s.section(from)?, s.section(to)?);
    if from == to {
        return Ok(0);
    }
    in_txn(st, |db| {
        keep_section(db, &s, &to)?;
        if s.sections.iter().any(|x| x.id == from && x.own) {
            db.execute(
                "UPDATE paper_kinds SET section = ? WHERE section = ?",
                &[t(&to), t(&from)],
            )?;
            write_section(db, &from, None, true)?;
        }
        moved(db, &from, &to)
    })
}

/// A kind of document as the owner gives it; what isn't given stays.
#[derive(Debug, Clone, Default)]
pub struct PutKind {
    pub id: Option<String>,
    pub name: Option<String>,
    pub section: Option<String>,
    pub words: Option<Vec<String>>,
    pub fields: Option<Vec<Map<String, Value>>>,
    pub renews: Option<bool>,
    pub notice: Option<i64>,
}

fn field(v: &Map<String, Value>) -> Result<Def> {
    let s = |k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|x| !x.is_empty())
    };
    let known = s("key").and_then(field_of).or_else(|| {
        // one of Fusion's by its name keeps what Fusion knows of it
        let l = s("label")?;
        s("key")
            .is_none()
            .then(|| cues::FIELDS.iter().find(|f| same(f.label, l)))?
    });
    let label = line(
        "the field's name",
        s("label").or(known.map(|f| f.label)).unwrap_or(""),
        60,
    )?;
    let key = match (known, s("key")) {
        (Some(f), _) => f.key.to_string(),
        (None, Some(k)) => k.to_string(),
        (None, None) => crate::store::key_of(&label),
    };
    if key.is_empty() || label.is_empty() {
        return Err(value_error("a field needs a name"));
    }
    let kind = s("kind").or(known.map(|f| f.kind)).unwrap_or("text");
    if !["text", "date", "id"].contains(&kind) {
        return Err(value_error("a field is text, a date or an id"));
    }
    Ok(Def {
        key,
        label,
        kind: kind.into(),
        secret: v
            .get("hidden")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| known.map_or(kind == "id", |f| f.secret)),
    })
}

/// A kind of document added (no `id`), changed, or put back. Its id.
pub fn put_kind(st: &Store, p: &PutKind) -> Result<String> {
    schema::ensure(st)?;
    let s = Setup::read(st)?;
    let name = p
        .name
        .as_deref()
        .map(|n| line("its name", n, 60))
        .transpose()?;
    let was = match &p.id {
        Some(id) => Some(s.kind(id).ok_or_else(|| gone("kind of document"))?),
        None => None,
    };
    if name.as_deref().is_some_and(str::is_empty) || (was.is_none() && name.is_none()) {
        return Err(value_error("what kind of document is it? Give it a name"));
    }
    if let Some(n) = &name
        && s.kinds
            .iter()
            .any(|k| !k.removed && same(&k.name, n) && Some(&k.id) != p.id.as_ref())
    {
        return Err(value_error(format!("there's a kind called {n} already")));
    }
    let id = match (&p.id, &name) {
        (Some(id), _) => id.clone(),
        (None, name) => {
            let base = format!(
                "own_{}",
                crate::store::key_of(name.as_deref().unwrap_or(""))
            );
            // (one of the same name that was taken away comes back as it was)
            let free = |x: &String| {
                s.kind(x)
                    .is_none_or(|k| k.removed && name.as_deref().is_some_and(|n| same(&k.name, n)))
            };
            (1..)
                .map(|n| {
                    if n == 1 {
                        base.clone()
                    } else {
                        format!("{base}_{n}")
                    }
                })
                .find(free)
                .unwrap_or(base)
        }
    };
    let section = p.section.as_deref().map(|x| s.section(x)).transpose()?;
    let words = p
        .words
        .as_ref()
        .map(|w| {
            let mut out: Vec<String> = Vec::new();
            for x in w {
                let x = line("a word it says", x, 80)?;
                if x.chars().filter(|c| c.is_alphanumeric()).count() < 2 {
                    if x.is_empty() {
                        continue;
                    }
                    return Err(value_error(format!(
                        "“{x}” is in too many files: use a longer word"
                    )));
                }
                if !out.iter().any(|o| same(o, &x)) {
                    out.push(x);
                }
            }
            if out.len() > MOST_WORDS {
                return Err(value_error(format!("keep it to {MOST_WORDS} words")));
            }
            Ok(json!(out).to_string())
        })
        .transpose()?;
    let fields = p
        .fields
        .as_ref()
        .map(|f| {
            let mut out: Vec<Def> = Vec::new();
            for x in f {
                let d = field(x)?;
                if out.iter().any(|o| o.key == d.key) {
                    return Err(value_error(format!(
                        "there are two fields called {}",
                        d.label
                    )));
                }
                out.push(d);
            }
            if out.len() > MOST_FIELDS {
                return Err(value_error(format!("keep it to {MOST_FIELDS} fields")));
            }
            Ok(json!(out.iter().map(def_json).collect::<Vec<_>>()).to_string())
        })
        .transpose()?;
    if p.notice.is_some_and(|n| !(0..=1000).contains(&n)) {
        return Err(value_error("how many days before: 0 to 1000"));
    }
    in_txn(st, |db| {
        if let Some(x) = &section {
            keep_section(db, &s, x)?;
        }
        db.execute(
            "INSERT INTO paper_kinds(id, name, section, words, fields, renews, notice, removed, updated) \
             VALUES (?, ?, ?, ?, ?, ?, ?, 0, ?) ON CONFLICT(id) DO UPDATE SET name = COALESCE(excluded.name, name), \
             section = COALESCE(excluded.section, section), words = COALESCE(excluded.words, words), \
             fields = COALESCE(excluded.fields, fields), renews = COALESCE(excluded.renews, renews), \
             notice = COALESCE(excluded.notice, notice), removed = 0, updated = excluded.updated",
            &[
                t(&id),
                opt_t(name.as_deref()),
                opt_t(section.as_deref()),
                opt_t(words.as_deref()),
                opt_t(fields.as_deref()),
                p.renews.map_or(Py::None, |v| i(i64::from(v))),
                p.notice.map_or(Py::None, i),
                Py::Float(now()),
            ],
        )?;
        Ok(())
    })?;
    Ok(id)
}

/// A kind of document taken away: never suggested or offered again. Documents that are one stay as they are;
/// suggestions waiting as one go. How many documents are one.
pub fn drop_kind(st: &Store, id: &str) -> Result<i64> {
    schema::ensure(st)?;
    let s = Setup::read(st)?;
    s.kind(id)
        .filter(|k| !k.removed)
        .ok_or_else(|| gone("kind of document"))?;
    in_txn(st, |db| {
        db.execute(
            "INSERT INTO paper_kinds(id, removed, updated) VALUES (?, 1, ?) ON CONFLICT(id) DO UPDATE SET \
             removed = 1, updated = excluded.updated",
            &[t(id), Py::Float(now())],
        )?;
        db.execute(
            "DELETE FROM papers WHERE state = 'waiting' AND type = ?",
            &[t(id)],
        )?;
        Ok(())
    })?;
    crate::hidden::changed();
    Ok(all(
        st,
        "SELECT COUNT(*) AS n FROM papers WHERE state = 'filed' AND type = ?",
        &[t(id)],
    )?
    .first()
    .and_then(|r| num(r, "n"))
    .unwrap_or(0))
}
