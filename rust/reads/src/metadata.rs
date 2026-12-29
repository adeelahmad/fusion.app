//! pytts/metadata.py: the user's metadata on recordings (title, date, language, description,
//! notes), the fields they add, notes and highlights on lines, and the second full-text index
//! (extra_fts) that all of it, AI notes and earlier versions go into.

use std::collections::HashMap;

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::{Dict, Py, re, str_repr};

use crate::db::{self, at, i, set};
use crate::py::{dict, int, s};

pub const TYPES: [&str; 12] = [
    "text",
    "longtext",
    "number",
    "date",
    "boolean",
    "url",
    "choice",
    "multichoice",
    "tags",
    "ref",
    "person",
    "json",
];

pub fn type_label(t: &str) -> &'static str {
    match t {
        "text" => "Text",
        "longtext" => "Long text",
        "number" => "Number",
        "date" => "Date",
        "boolean" => "Yes / no",
        "url" => "Web link",
        "choice" => "One of a list",
        "multichoice" => "Several of a list",
        "tags" => "Tags",
        "ref" => "Links to recordings, people, names or collections",
        "person" => "Person",
        "json" => "JSON",
        _ => "",
    }
}

/// What a ref field can point at: m12 a recording, c3 a collection, v5 a person, e7 a name.
pub fn is_ref(x: &str) -> bool {
    pycompat::re!(r"^[mcve][1-9][0-9]*$").is_match(x)
}

pub const REF_KINDS: [(&str, &str); 4] = [
    ("recording", "m"),
    ("collection", "c"),
    ("person", "v"),
    ("entity", "e"),
];

pub fn good_name(name: &str) -> bool {
    pycompat::re!(r"^[A-Za-z][A-Za-z0-9_\-]{0,63}$").is_match(name)
}

pub const EDITABLE: [&str; 5] = ["title", "description", "notes", "date", "language"];

pub fn slug(label: &str) -> String {
    let t = pycompat::re!(r"[^A-Za-z0-9]+").sub_with(pycompat::strip(label), 0, |_| "_".into());
    let mut out = t.trim_matches('_').to_lowercase();
    if !out.chars().next().is_some_and(pycompat::is_alpha) {
        out = format!("f_{out}");
    }
    out.chars().take(64).collect()
}

fn bool_of(v: &Py) -> Result<bool> {
    if let Py::Bool(b) = v {
        return Ok(*b);
    }
    let t = pycompat::strip(&v.to_str()).to_lowercase();
    match t.as_str() {
        "1" | "true" | "yes" | "y" | "on" | "haan" | "ji" => Ok(true),
        "0" | "false" | "no" | "n" | "off" | "nahi" | "" => Ok(false),
        _ => Err(db::value_error(format!("yes or no, not {}", v.repr()))),
    }
}

fn items(value: &Py, sep: &[char]) -> Vec<String> {
    let raw: Vec<String> = match value {
        Py::List(v) => v.iter().map(Py::to_str).collect(),
        other => {
            let mut t = other.to_str();
            if sep.len() > 1 {
                t = t.replace(sep[1], &sep[0].to_string());
            }
            t.split(sep[0]).map(str::to_string).collect()
        }
    };
    let mut out: Vec<String> = Vec::new();
    for x in raw {
        let x = pycompat::strip(&x).to_string();
        if !x.is_empty() && !out.contains(&x) {
            out.push(x);
        }
    }
    out
}

fn choices(options: Option<&Dict>, key: &str) -> Vec<String> {
    match options.and_then(|o| o.get_str(key)) {
        Some(Py::List(v)) => v.iter().map(Py::to_str).collect(),
        _ => Vec::new(),
    }
}

/// `datetime.isoformat()`.
pub fn isoformat(m: &pycompat::datetime::Moment) -> String {
    let mut out = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        m.year, m.month, m.day, m.hour, m.minute, m.second
    );
    if m.micro != 0 {
        out += &format!(".{:06}", m.micro);
    }
    if let Some(off) = m.offset_us {
        let sign = if off < 0 { '-' } else { '+' };
        let a = off.abs();
        let (h, rest) = (a / 3_600_000_000, a % 3_600_000_000);
        let (mi, rest) = (rest / 60_000_000, rest % 60_000_000);
        let (sec, us) = (rest / 1_000_000, rest % 1_000_000);
        out += &format!("{sign}{h:02}:{mi:02}");
        if sec != 0 || us != 0 {
            out += &format!(":{sec:02}");
        }
        if us != 0 {
            out += &format!(".{us:06}");
        }
    }
    out
}

/// A value for a field of this type, as stored (JSON); None removes it.
pub fn clean(ftype: &str, value: &Py, options: Option<&Dict>) -> Result<Option<String>> {
    match value {
        Py::None => return Ok(None),
        Py::Str(t) if pycompat::strip(t).is_empty() && ftype != "boolean" => return Ok(None),
        Py::List(v) if v.is_empty() => return Ok(None),
        _ => {}
    }
    let out: Py = match ftype {
        "text" | "longtext" | "person" => s(pycompat::strip(&value.to_str())),
        "url" => {
            let mut o = pycompat::strip(&value.to_str()).to_string();
            if !pycompat::re!(r"^[a-z][a-z0-9+.\-]*:", re::IGNORECASE).is_match(&o) {
                o = format!("https://{o}");
            }
            s(o)
        }
        "number" => {
            let t = value.to_str().replace(',', "");
            let n = pycompat::float_from_str(pycompat::strip(&t))
                .map_err(|_| db::value_error(format!("a number, not {}", value.repr())))?;
            if n.is_finite() && n.fract() == 0.0 {
                Py::Int(pycompat::int_from_float(n).map_err(db::value_error)?)
            } else {
                Py::Float(n)
            }
        }
        "date" => {
            let t = pycompat::strip(&value.to_str()).to_string();
            let bad = || db::value_error(format!("a date like 2024-03-02, not {}", value.repr()));
            if t.chars().count() <= 10 {
                let head: String = t.chars().take(10).collect();
                let m = pycompat::datetime::fromisoformat(&head).map_err(|_| bad())?;
                if head.len() > 10 || head.contains(['T', ' ', ':']) {
                    return Err(bad());
                }
                s(format!("{:04}-{:02}-{:02}", m.year, m.month, m.day))
            } else {
                let m = pycompat::datetime::fromisoformat(&t.replace('Z', "+00:00"))
                    .map_err(|_| bad())?;
                s(isoformat(&m))
            }
        }
        "boolean" => Py::Bool(bool_of(value)?),
        "choice" => {
            let o = pycompat::strip(&value.to_str()).to_string();
            let cs = choices(options, "choices");
            if !cs.is_empty() && !cs.contains(&o) {
                return Err(db::value_error(format!("one of {}", cs.join(", "))));
            }
            s(o)
        }
        "tags" => {
            let out = items(value, &[',']);
            if out.is_empty() {
                return Ok(None);
            }
            crate::py::strs(&out)
        }
        "multichoice" => {
            let out = items(value, &[',']);
            let cs = choices(options, "choices");
            let wrong: Vec<&String> = out
                .iter()
                .filter(|x| !cs.is_empty() && !cs.contains(x))
                .collect();
            if !wrong.is_empty() {
                return Err(db::value_error(format!(
                    "{}: not in the list ({})",
                    wrong
                        .iter()
                        .map(|x| x.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    cs.join(", ")
                )));
            }
            if out.is_empty() {
                return Ok(None);
            }
            crate::py::strs(&out)
        }
        "ref" => {
            let mut out = items(value, &[',', ';']);
            let kinds = {
                let k = choices(options, "kinds");
                if k.is_empty() {
                    REF_KINDS.iter().map(|(k, _)| k.to_string()).collect()
                } else {
                    k
                }
            };
            let allowed: Vec<&str> = kinds
                .iter()
                .filter_map(|k| REF_KINDS.iter().find(|(n, _)| n == k).map(|(_, p)| *p))
                .collect();
            let bad: Vec<&String> = out
                .iter()
                .filter(|x| !is_ref(x) || !allowed.iter().any(|p| x.starts_with(p)))
                .collect();
            if !bad.is_empty() {
                return Err(db::value_error(format!(
                    "{}: links are like m12 (a recording), c3 (a collection), v5 (a person) or e7 (a name in the graph), of the kinds this field takes ({})",
                    bad.iter()
                        .map(|x| x.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    kinds.join(", ")
                )));
            }
            let multiple = options
                .and_then(|o| o.get_str("multiple"))
                .is_none_or(Py::truthy);
            if !multiple {
                out.truncate(1);
            }
            if out.is_empty() {
                return Ok(None);
            }
            crate::py::strs(&out)
        }
        "json" => match value {
            Py::Str(t) => pycompat::json_loads(t).map_err(|_| db::value_error("not valid JSON"))?,
            other => other.clone(),
        },
        other => {
            return Err(db::value_error(format!(
                "unknown field type {}: {}",
                str_repr(other),
                TYPES.join(", ")
            )));
        }
    };
    Ok(Some(db::dumps_u(&out)))
}

pub fn guess_type(value: &Py) -> &'static str {
    match value {
        Py::Bool(_) => return "boolean",
        Py::Int(_) | Py::Float(_) => return "number",
        Py::List(_) => return "tags",
        Py::Dict(_) => return "json",
        _ => {}
    }
    let t = value.to_str();
    let t = pycompat::strip(&t);
    if pycompat::re!(r"\d{4}-\d{2}-\d{2}").fullmatch(t).is_some() {
        return "date";
    }
    if pycompat::re!(r"^https?://").is_match(t) {
        return "url";
    }
    if pycompat::re!(r"-?\d+(\.\d+)?").fullmatch(t).is_some() {
        return "number";
    }
    if t.chars().count() > 120 || t.contains('\n') {
        "longtext"
    } else {
        "text"
    }
}

/// A stored value as words (for search and the IIIF manifest).
pub fn shown(_ftype: &str, stored: &Py) -> String {
    let Py::Str(text) = stored else {
        return if matches!(stored, Py::None) {
            String::new()
        } else {
            stored.to_str()
        };
    };
    let Ok(v) = pycompat::json_loads(text) else {
        return text.clone();
    };
    match v {
        Py::Bool(b) => if b { "yes" } else { "no" }.into(),
        Py::List(items) => items.iter().map(Py::to_str).collect::<Vec<_>>().join(", "),
        Py::Dict(_) => db::dumps_u(&v),
        other => other.to_str(),
    }
}

fn options_of(r: &mut Dict) -> Result<()> {
    let o = db::loads_or(at(r, "options"), Py::Dict(Dict::new()))?;
    set(r, "options", o);
    Ok(())
}

// --------------------------------------------------------------------------- fields

/// Recordings' fields: every one (each with the collection it comes from, if one gives it to its
/// members), or only those a collection gives.
pub fn fields(st: &Store, collection: Option<i64>) -> Result<Vec<Dict>> {
    let (where_, args) = match collection.filter(|&c| c != 0) {
        Some(c) => ("WHERE f.collection_id = ?", vec![crate::py::int(c)]),
        None => ("", vec![]),
    };
    let mut rows = db::all(
        st,
        &format!(
            "SELECT f.*, c.name AS collection, (SELECT COUNT(*) FROM field_values v WHERE v.field_id = f.id) AS used FROM fields f LEFT JOIN collections c ON c.id = f.collection_id {where_} ORDER BY f.collection_id IS NOT NULL, f.position, f.id"
        ),
        &args,
    )?;
    for r in &mut rows {
        options_of(r)?;
    }
    Ok(rows)
}

pub fn field_by_name(st: &Store, name: &str) -> Result<Option<Dict>> {
    let mut r = db::one(
        st,
        "SELECT * FROM fields WHERE name = ? COLLATE NOCASE",
        &[s(name)],
    )?;
    if let Some(r) = r.as_mut() {
        options_of(r)?;
    }
    Ok(r)
}

/// Options with a default value (what members show until they're given their own) stored as the
/// type wants.
pub fn with_default(ftype: &str, options: &Py) -> Result<Dict> {
    let mut opts = match options {
        Py::Dict(d) => d.clone(),
        _ => Dict::new(),
    };
    if !db::given(opts.get_str("default")) {
        opts.remove_str("default");
    } else {
        let d = opts.get_str("default").cloned().unwrap_or(Py::None);
        let stored = clean(ftype, &d, Some(&opts))?;
        let v = match stored {
            Some(t) => pycompat::json_loads(&t).unwrap_or(Py::None),
            None => Py::None,
        };
        set(&mut opts, "default", v);
    }
    Ok(opts)
}

const BUILT_IN: [&str; 6] = [
    "title",
    "description",
    "notes",
    "date",
    "language",
    "anything",
];

pub fn add_field(
    st: &Store,
    label: &str,
    ftype: &str,
    options: &Py,
    help: &str,
    name: &str,
    collection_id: Option<i64>,
) -> Result<Option<Dict>> {
    let label = pycompat::strip(if label.is_empty() { name } else { label }).to_string();
    if label.is_empty() {
        return Err(db::value_error("a field needs a name"));
    }
    if !TYPES.contains(&ftype) {
        return Err(db::value_error(format!("type: {}", TYPES.join(", "))));
    }
    let name = if name.is_empty() {
        slug(&label)
    } else {
        name.to_string()
    };
    let name = pycompat::strip(&name).to_string();
    if !good_name(&name) {
        return Err(db::value_error(
            "a field's short name is letters, digits, _ or -, starting with a letter",
        ));
    }
    if BUILT_IN.contains(&name.to_lowercase().as_str()) {
        return Err(db::value_error(format!("{name} is built in already")));
    }
    if let Some(same) = field_by_name(st, &name)? {
        let cid = at(&same, "collection_id").clone();
        let where_ = if cid.truthy() {
            db::one(st, "SELECT name FROM collections WHERE id = ?", &[cid])?
        } else {
            None
        };
        return Err(db::value_error(format!(
            "there's a field called {name} already{}",
            where_.map_or(String::new(), |w| format!(
                " (the collection {} gives it)",
                at(&w, "name").to_str()
            ))
        )));
    }
    if let Some(c) = collection_id
        && db::one(
            st,
            "SELECT 1 FROM collections WHERE id = ?",
            &[crate::py::int(c)],
        )?
        .is_none()
    {
        return Err(db::lookup_error("no such collection"));
    }
    let top = db::one(
        st,
        "SELECT COALESCE(MAX(position), 0) + 1 AS n FROM fields",
        &[],
    )?
    .map(|r| at(&r, "n").clone())
    .unwrap_or(Py::None);
    let opts = with_default(ftype, options)?;
    db::exec(
        st,
        "INSERT INTO fields(name, label, type, options, help, position, created, collection_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        &[
            s(name.clone()),
            s(label),
            s(ftype),
            s(db::dumps(&Py::Dict(opts))),
            s(help),
            top,
            Py::Float(fusion_catalogue::clock::time()),
            collection_id.map_or(Py::None, crate::py::int),
        ],
    )?;
    db::commit(st)?;
    field_by_name(st, &name)
}

// --------------------------------------------------------------------------- values

/// Every field this recording has (set or not) with its value: the ones every recording has, and
/// the ones its collections give their members (a value it hasn't got of its own is the
/// collection's default, marked inherited). Links (ref fields) come with what they point at.
pub fn values(st: &std::sync::Arc<Store>, media_id: i64) -> Result<Vec<Dict>> {
    let mine: Vec<i64> = crate::collect::of_media(st, media_id)?
        .iter()
        .filter(|c| at(c, "member").truthy())
        .filter_map(|c| i(at(c, "id")))
        .collect();
    let mut rows = db::all(
        st,
        "SELECT f.id, f.name, f.label, f.type, f.options, f.help, f.collection_id, c.name AS collection, v.value, v.updated FROM fields f LEFT JOIN collections c ON c.id = f.collection_id LEFT JOIN field_values v ON v.field_id = f.id AND v.media_id = ? WHERE f.collection_id IS NULL OR f.collection_id IN (SELECT value FROM json_each(?)) ORDER BY f.collection_id IS NOT NULL, f.position, f.id",
        &[crate::py::int(media_id), s(db::ids_json(&mine))],
    )?;
    for r in &mut rows {
        inherit(r)?;
    }
    with_refs(st, &mut rows)?;
    Ok(rows)
}

/// The value as stored, or the default its options give (marked inherited).
pub fn inherit(r: &mut Dict) -> Result<()> {
    options_of(r)?;
    let v = db::loads_or(at(r, "value"), Py::None)?;
    set(r, "value", v);
    set(r, "inherited", Py::Bool(false));
    let default = match at(r, "options") {
        Py::Dict(o) => o.get_str("default").cloned(),
        _ => None,
    };
    if matches!(at(r, "value"), Py::None) && db::given(default.as_ref()) {
        set(r, "value", default.unwrap_or(Py::None));
        set(r, "inherited", Py::Bool(true));
    }
    Ok(())
}

/// Each ref field's value with what it points at: [{ref, kind, name, href}] in "refs".
pub fn with_refs(st: &Store, rows: &mut [Dict]) -> Result<()> {
    let mut want: Vec<String> = Vec::new();
    for r in rows.iter() {
        if *at(r, "type") == s("ref")
            && let Py::List(v) = at(r, "value")
        {
            want.extend(v.iter().map(Py::to_str));
        }
    }
    let names = if want.is_empty() {
        indexmap::IndexMap::new()
    } else {
        crate::fieldsets::resolve(st, &want)?
    };
    for r in rows.iter_mut() {
        if *at(r, "type") == s("ref")
            && let Py::List(v) = at(r, "value").clone()
        {
            let refs: Vec<Py> = v
                .iter()
                .map(|x| {
                    let k = x.to_str();
                    names.get(&k).cloned().unwrap_or_else(|| {
                        dict([
                            ("ref", x.clone()),
                            ("kind", s("")),
                            ("name", x.clone()),
                            ("href", Py::None),
                        ])
                    })
                })
                .collect();
            set(r, "refs", Py::List(refs));
        }
    }
    Ok(())
}

// --------------------------------------------------------------------------- notes

/// A recording's notes: on it, on a line (idx), or on a highlight.
pub fn notes(st: &Store, media_id: i64) -> Result<Vec<Dict>> {
    db::all(
        st,
        "SELECT n.*, s.text AS line, h.quote AS quote, h.color AS color FROM notes n LEFT JOIN segments s ON s.media_id = n.media_id AND s.idx = n.idx LEFT JOIN highlights h ON h.id = n.highlight_id WHERE n.media_id = ? ORDER BY COALESCE(n.t, -1), n.id",
        &[crate::py::int(media_id)],
    )
}

// --------------------------------------------------------------------------- highlights

pub const COLORS: [&str; 5] = ["yellow", "green", "blue", "pink", "purple"];
/// Characters kept before and after a highlight, to tell it apart and find it again after an edit.
pub const AROUND: usize = 32;

fn chars(t: &Py) -> Vec<char> {
    t.to_str().chars().collect()
}

fn slice(c: &[char], a: usize, b: usize) -> String {
    let b = b.min(c.len());
    let a = a.min(b);
    c[a..b].iter().collect()
}

/// The time of a character in a line: its share of the line's time.
fn time_at(seg: &Dict, off: i64) -> Py {
    let (t0, t1) = (at(seg, "t0"), at(seg, "t1"));
    let Some(a) = crate::py::number(t0) else {
        return Py::None;
    };
    let b = crate::py::number(t1);
    match b {
        None => Py::Float(a),
        Some(b) if b <= a => Py::Float(a),
        Some(b) => {
            let n = chars(at(seg, "text")).len().max(1) as f64;
            Py::Float(pycompat::round_float(a + (b - a) * off as f64 / n, 3))
        }
    }
}

type Lines = HashMap<i64, Dict>;

fn span(lines: &Lines, idx0: i64, off0: i64, idx1: i64, off1: i64) -> Vec<String> {
    let mut keys: Vec<i64> = lines
        .keys()
        .copied()
        .filter(|&k| idx0 <= k && k <= idx1)
        .collect();
    keys.sort_unstable();
    keys.iter()
        .map(|&k| {
            let c = chars(at(&lines[&k], "text"));
            let a = if k == idx0 { off0.max(0) as usize } else { 0 };
            let b = if k == idx1 {
                off1.max(0) as usize
            } else {
                c.len()
            };
            slice(&c, a, b)
        })
        .collect()
}

/// A highlight on the lines as they are now: where it was if its text is still there; moved within
/// its line(s) when an edit shifted it; stale when its text is gone.
pub fn anchor(h: &Dict, lines: &Lines) -> Dict {
    let mut h = h.clone();
    set(&mut h, "stale", Py::Bool(false));
    let n = |h: &Dict, k: &str| i(at(h, k)).unwrap_or(0);
    let (idx0, idx1) = (n(&h, "idx0"), n(&h, "idx1"));
    let (Some(first), Some(last)) = (lines.get(&idx0), lines.get(&idx1)) else {
        set(&mut h, "stale", Py::Bool(true));
        return h;
    };
    let quote = at(&h, "quote").to_str();
    let parts: Vec<String> = quote.split('\n').map(str::to_string).collect();
    if span(lines, idx0, n(&h, "off0"), idx1, n(&h, "off1")) == parts {
        return h;
    }
    if idx0 == idx1 {
        let text = chars(at(first, "text"));
        let q: Vec<char> = quote.chars().collect();
        let found: Vec<usize> = if q.is_empty() {
            Vec::new()
        } else {
            (0..text.len())
                .filter(|&k| text[k..].starts_with(&q))
                .collect()
        };
        if !found.is_empty() {
            let prefix: Vec<char> = chars(at(&h, "prefix"));
            let suffix: Vec<char> = chars(at(&h, "suffix"));
            let prefix = if at(&h, "prefix").truthy() {
                prefix
            } else {
                Vec::new()
            };
            let suffix = if at(&h, "suffix").truthy() {
                suffix
            } else {
                Vec::new()
            };
            let off0 = n(&h, "off0");
            let score = |k: usize| {
                let before = slice(&text, k.saturating_sub(prefix.len()), k);
                let after = slice(&text, k + q.len(), k + q.len() + suffix.len());
                let fits = i64::from(before == prefix.iter().collect::<String>())
                    + i64::from(after == suffix.iter().collect::<String>());
                (-fits, (k as i64 - off0).abs())
            };
            let best = found
                .iter()
                .copied()
                .min_by_key(|&k| score(k))
                .unwrap_or(found[0]);
            set(&mut h, "off0", crate::py::int(best as i64));
            set(&mut h, "off1", crate::py::int((best + q.len()) as i64));
            return h;
        }
    } else if parts.len() >= 2 {
        let ft = at(first, "text").to_str();
        let lt = at(last, "text").to_str();
        if ft.ends_with(&parts[0]) && lt.starts_with(&parts[parts.len() - 1]) {
            let a = ft.chars().count() - parts[0].chars().count();
            set(&mut h, "off0", crate::py::int(a as i64));
            set(
                &mut h,
                "off1",
                crate::py::int(parts[parts.len() - 1].chars().count() as i64),
            );
            return h;
        }
    }
    set(&mut h, "stale", Py::Bool(true));
    h
}

fn lines_of(st: &Store, media_id: i64, idx0: i64, idx1: i64) -> Result<Lines> {
    Ok(db::all(
        st,
        "SELECT idx, t0, t1, text FROM segments WHERE media_id = ? AND idx BETWEEN ? AND ? ORDER BY idx",
        &[crate::py::int(media_id), crate::py::int(idx0), crate::py::int(idx1)],
    )?
    .into_iter()
    .map(|r| (i(at(&r, "idx")).unwrap_or(0), r))
    .collect())
}

/// A recording's highlights, each where it is in the lines now, with its comments.
pub fn highlights(st: &Store, media_id: i64) -> Result<Vec<Dict>> {
    let rows = db::all(
        st,
        "SELECT * FROM highlights WHERE media_id = ? ORDER BY idx0, off0, id",
        &[crate::py::int(media_id)],
    )?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let lo = rows
        .iter()
        .filter_map(|r| i(at(r, "idx0")))
        .min()
        .unwrap_or(0);
    let hi = rows
        .iter()
        .filter_map(|r| i(at(r, "idx1")))
        .max()
        .unwrap_or(0);
    let lines = lines_of(st, media_id, lo, hi)?;
    let mut comments: HashMap<i64, Vec<Py>> = HashMap::new();
    for nt in db::all(
        st,
        "SELECT id, highlight_id, text, created, updated FROM notes WHERE media_id = ? AND highlight_id IS NOT NULL ORDER BY created, id",
        &[crate::py::int(media_id)],
    )? {
        let mut d = Dict::new();
        for k in ["id", "text", "created", "updated"] {
            set(&mut d, k, at(&nt, k).clone());
        }
        comments
            .entry(i(at(&nt, "highlight_id")).unwrap_or(0))
            .or_default()
            .push(Py::Dict(d));
    }
    let mut out = Vec::new();
    for r in rows {
        let mut h = anchor(&r, &lines);
        if !at(&h, "stale").truthy() {
            let k0 = i(at(&h, "idx0")).unwrap_or(0);
            let k1 = i(at(&h, "idx1")).unwrap_or(0);
            let t0 = time_at(&lines[&k0], i(at(&h, "off0")).unwrap_or(0));
            let t1 = time_at(&lines[&k1], i(at(&h, "off1")).unwrap_or(0));
            set(&mut h, "t0", t0);
            set(&mut h, "t1", t1);
        }
        let id = i(at(&r, "id")).unwrap_or(0);
        set(
            &mut h,
            "notes",
            Py::List(comments.get(&id).cloned().unwrap_or_default()),
        );
        out.push(h);
    }
    Ok(out)
}

// --------------------------------------------------------------------------- the second search index

fn stamp(t: &Py) -> String {
    let Some(x) = crate::py::number(t) else {
        return String::new();
    };
    let sec = x.trunc() as i64;
    format!(
        "{:02}:{:02}:{:02}",
        sec.div_euclid(3600),
        sec.rem_euclid(3600).div_euclid(60),
        sec.rem_euclid(60)
    )
}

/// (kind, ref, label, text) rows for one recording.
fn docs_for(st: &Store, mid: i64) -> Result<Vec<(String, String, String, String)>> {
    let id = crate::py::int(mid);
    let Some(m) = db::one(
        st,
        "SELECT * FROM media WHERE id = ?",
        std::slice::from_ref(&id),
    )?
    else {
        return Ok(Vec::new());
    };
    let mut out: Vec<(String, String, String, String)> = Vec::new();
    let mut tags = String::new();
    for col in ["tags", "archive"] {
        if at(&m, col).truthy()
            && let Some(Py::Dict(d)) = db::loads(at(&m, col))
        {
            let vals: Vec<String> = d
                .iter()
                .filter(|(_, v)| matches!(v, Py::Str(_) | Py::Int(_) | Py::Float(_) | Py::Bool(_)))
                .map(|(_, v)| v.to_str())
                .collect();
            tags += &format!(" {}", vals.join(" "));
        }
    }
    let voices: Vec<String> = db::all(
        st,
        "SELECT DISTINCT v.name FROM speakers sp JOIN voices v ON v.id = sp.voice_id WHERE sp.media_id = ?",
        std::slice::from_ref(&id),
    )?
    .iter()
    .map(|r| at(r, "name").to_str())
    .collect();
    let name = at(&m, "name").to_str();
    let stem = name
        .rsplit_once('.')
        .map_or(name.as_str(), |(a, _)| a)
        .replace('_', " ");
    let parts: Vec<String> = [
        stem,
        opt_text(at(&m, "title")),
        opt_text(at(&m, "description")),
        opt_text(at(&m, "dir")),
        tags,
        voices.join(" "),
    ]
    .into_iter()
    .filter(|x| !x.is_empty())
    .collect();
    out.push((
        "meta".into(),
        String::new(),
        "Name and details".into(),
        parts.join(" "),
    ));
    if at(&m, "notes").truthy() {
        out.push((
            "notes".into(),
            String::new(),
            "Notes".into(),
            crate::pages::plain(&at(&m, "notes").to_str()),
        ));
    }
    if at(&m, "chapters").truthy()
        && let Some(Py::List(chs)) = db::loads(at(&m, "chapters"))
    {
        let mut ok = true;
        let mut texts = Vec::new();
        for c in &chs {
            match c {
                Py::Dict(d) => texts.push(format!(
                    "{} {}",
                    d.get_str("title").map_or(String::new(), Py::to_str),
                    d.get_str("text").map_or(String::new(), Py::to_str)
                )),
                _ => ok = false,
            }
        }
        if ok {
            out.push((
                "chapters".into(),
                String::new(),
                "Chapters".into(),
                texts.join(" "),
            ));
        }
    }
    if at(&m, "descriptive").truthy() {
        let text = match db::loads(at(&m, "descriptive")) {
            Some(v) => crate::detail::description_text(&v),
            None => String::new(),
        };
        if !text.is_empty() {
            out.push((
                "description".into(),
                String::new(),
                "Archival description".into(),
                text,
            ));
        }
    }
    for n in db::all(
        st,
        "SELECT id, t, text FROM notes WHERE media_id = ?",
        std::slice::from_ref(&id),
    )? {
        let t = at(&n, "t");
        let label = if matches!(t, Py::None) {
            "Note".to_string()
        } else {
            format!("Note at {}", stamp(t))
        };
        out.push((
            "note".into(),
            at(&n, "id").to_str(),
            label,
            crate::pages::plain(&at(&n, "text").to_str()),
        ));
    }
    for f in db::all(
        st,
        "SELECT f.name, f.label, f.type, v.value FROM field_values v JOIN fields f ON f.id = v.field_id WHERE v.media_id = ?",
        std::slice::from_ref(&id),
    )? {
        let ftype = at(&f, "type").to_str();
        let mut text = shown(&ftype, at(&f, "value"));
        if ftype == "ref" {
            let refs: Vec<String> = match db::loads(at(&f, "value")) {
                Some(Py::List(v)) => v.iter().map(Py::to_str).collect(),
                _ => Vec::new(),
            };
            let names = crate::fieldsets::resolve(st, &refs)?;
            text = refs
                .iter()
                .map(|r| {
                    names
                        .get(r)
                        .map_or(r.clone(), |n| crate::py::get_or_none(n, "name").to_str())
                })
                .collect::<Vec<_>>()
                .join(", ");
        }
        let label = if at(&f, "label").truthy() {
            at(&f, "label").to_str()
        } else {
            at(&f, "name").to_str()
        };
        out.push(("field".into(), at(&f, "name").to_str(), label, text));
    }
    if let Some(page) = db::one(
        st,
        "SELECT title, text FROM pages WHERE target = ?",
        &[s(format!("m{mid}"))],
    )? && (at(&page, "text").truthy() || at(&page, "title").truthy())
    {
        let parts: Vec<String> = [at(&page, "title"), at(&page, "text")]
            .iter()
            .filter(|x| x.truthy())
            .map(|x| x.to_str())
            .collect();
        out.push((
            "page".into(),
            String::new(),
            "Notes page".into(),
            parts.join(" "),
        ));
    }
    for d in db::all(
        st,
        "SELECT id, title, content FROM ai_docs WHERE media_id = ?",
        std::slice::from_ref(&id),
    )? {
        let title = if at(&d, "title").truthy() {
            at(&d, "title").to_str()
        } else {
            "AI notes".into()
        };
        out.push((
            "ai".into(),
            at(&d, "id").to_str(),
            title,
            opt_text(at(&d, "content")),
        ));
    }
    let now: std::collections::HashSet<String> = db::all(
        st,
        "SELECT text FROM segments WHERE media_id = ?",
        std::slice::from_ref(&id),
    )?
    .iter()
    .map(|r| at(r, "text").to_str())
    .collect();
    for v in db::all(
        st,
        "SELECT id, label, data FROM versions WHERE media_id = ? ORDER BY at",
        std::slice::from_ref(&id),
    )? {
        let Ok(lines) = crate::versions::unpack(at(&v, "data")) else {
            continue;
        };
        let mut seen: Vec<String> = Vec::new();
        for r in &lines {
            let t = crate::py::get(r, "text")
                .filter(|t| t.truthy())
                .map_or(String::new(), Py::to_str);
            if !seen.contains(&t) {
                seen.push(t);
            }
        }
        let gone: Vec<String> = seen
            .into_iter()
            .filter(|l| !l.is_empty() && !now.contains(l))
            .collect();
        if !gone.is_empty() {
            let label = if at(&v, "label").truthy() {
                at(&v, "label").to_str()
            } else {
                "An earlier version".into()
            };
            out.push((
                "version".into(),
                at(&v, "id").to_str(),
                label,
                gone.join("\n"),
            ));
        }
    }
    let old: Vec<String> = db::all(
        st,
        "SELECT DISTINCT old FROM edits WHERE media_id = ? AND field = 'text' AND old IS NOT NULL",
        &[id],
    )?
    .iter()
    .map(|r| at(r, "old").to_str())
    .collect();
    let gone: Vec<String> = old
        .into_iter()
        .filter(|o| !o.is_empty() && !now.contains(o))
        .collect();
    if !gone.is_empty() {
        out.push((
            "version".into(),
            "edits".into(),
            "Earlier wording".into(),
            gone.join("\n"),
        ));
    }
    Ok(out
        .into_iter()
        .filter(|r| !pycompat::strip(&r.3).is_empty())
        .collect())
}

fn opt_text(v: &Py) -> String {
    if v.truthy() {
        v.to_str()
    } else {
        String::new()
    }
}

pub fn index(st: &Store, media_ids: &[i64]) -> Result<i64> {
    if !st.fts() {
        return Ok(0);
    }
    let mut n = 0;
    let now = fusion_catalogue::clock::time();
    for &mid in media_ids {
        db::exec(
            st,
            "DELETE FROM extra_fts WHERE media_id = ?",
            &[crate::py::int(mid)],
        )?;
        let rows = docs_for(st, mid)?;
        let params: Vec<Vec<Py>> = rows
            .into_iter()
            .map(|(k, r, l, t)| vec![s(t), s(k), s(r), s(l), crate::py::int(mid)])
            .collect();
        db::many(
            st,
            "INSERT INTO extra_fts(text, kind, ref, label, media_id) VALUES (?, ?, ?, ?, ?)",
            &params,
        )?;
        db::exec(
            st,
            "UPDATE media SET extra_at = ? WHERE id = ?",
            &[Py::Float(now), crate::py::int(mid)],
        )?;
        n += 1;
        if n % 50 == 0 {
            db::commit(st)?; // short transactions: others write in between
        }
    }
    db::commit(st)?;
    Ok(n)
}

/// Index what changed since it was last indexed (only looks when the catalogue's revision moved).
pub fn refresh(st: &Store, limit: i64) -> Result<i64> {
    if !st.fts() {
        return Ok(0);
    }
    let rev = db::one(st, "SELECT value FROM meta WHERE key = 'revision'", &[])?;
    let seen = db::one(st, "SELECT value FROM meta WHERE key = 'extra_rev'", &[])?;
    if let (Some(r), Some(sn)) = (&rev, &seen)
        && at(r, "value") == at(sn, "value")
    {
        return Ok(0);
    }
    let rows = db::all(
        st,
        "SELECT m.id FROM media m LEFT JOIN results r ON r.media_id = m.id WHERE m.extra_at IS NULL OR m.extra_at < MAX(COALESCE(m.updated, 0), COALESCE(r.updated, 0), COALESCE(r.names_at, 0), COALESCE(r.edited, 0), COALESCE((SELECT MAX(updated) FROM notes n WHERE n.media_id = m.id), 0), COALESCE((SELECT MAX(updated) FROM field_values v WHERE v.media_id = m.id), 0), COALESCE((SELECT MAX(created) FROM ai_docs d WHERE d.media_id = m.id), 0), COALESCE((SELECT MAX(at) FROM versions x WHERE x.media_id = m.id), 0)) LIMIT ?",
        &[crate::py::int(limit)],
    )?;
    let ids: Vec<i64> = rows.iter().filter_map(|r| i(at(r, "id"))).collect();
    let n = index(st, &ids)?;
    if (rows.len() as i64) < limit
        && let Some(r) = rev
    {
        db::exec(
            st,
            "INSERT INTO meta(key, value) VALUES ('extra_rev', ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            &[at(&r, "value").clone()],
        )?;
        db::commit(st)?;
    }
    Ok(n)
}

/// Where else (besides transcript lines) each recording matches: notes, fields, AI notes,
/// versions...
pub fn elsewhere(st: &Store, media_ids: &[i64], fts_q: &str, per: usize) -> HashMap<i64, Vec<Py>> {
    let mut out: HashMap<i64, Vec<Py>> = HashMap::new();
    if media_ids.is_empty() || !st.fts() {
        return out;
    }
    let mut args = vec![s(fts_q)];
    args.extend(db::ints(media_ids));
    let Ok(rows) = db::all(
        st,
        &format!(
            "SELECT media_id, kind, ref, label, snippet(extra_fts, 0, '<mark>', '</mark>', '…', 14) AS html FROM extra_fts WHERE extra_fts MATCH ? AND media_id IN ({}) ORDER BY rank",
            db::marks(media_ids.len())
        ),
        &args,
    ) else {
        return out;
    };
    for r in rows {
        let mid = match at(&r, "media_id") {
            Py::Int(_) => i(at(&r, "media_id")).unwrap_or(0),
            other => other.to_str().parse().unwrap_or(0),
        };
        let lst = out.entry(mid).or_default();
        if lst.len() < per {
            lst.push(dict([
                ("kind", at(&r, "kind").clone()),
                ("ref", at(&r, "ref").clone()),
                ("label", at(&r, "label").clone()),
                ("html", s(escape_marks(&opt_text(at(&r, "html"))))),
            ]));
        }
    }
    out
}

/// Escape the text and keep only our <mark> tags.
pub fn escape_marks(html: &str) -> String {
    pycompat::re!(r"(</?mark>)")
        .split(html, 0)
        .into_iter()
        .map(|p| {
            let p = p.unwrap_or_default();
            if p == "<mark>" || p == "</mark>" {
                p
            } else {
                p.replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;")
            }
        })
        .collect()
}

/// {field name or label: value} on every recording given (None removes). Unknown fields are made
/// when create is on, with the type given in types or guessed from the value.
pub fn set_values(
    st: &Store,
    media_ids: &[i64],
    changes: &Dict,
    create: bool,
    types: Option<&Dict>,
) -> Result<Py> {
    if media_ids.is_empty() {
        return Err(db::value_error("no recordings"));
    }
    let now = fusion_catalogue::clock::time();
    let mut done = Dict::new();
    for (key, value) in changes.iter() {
        let k = key.to_str();
        let f = match field_by_name(st, &k)? {
            Some(f) => Some(f),
            None => field_by_name(st, &slug(&k))?,
        };
        let f = match f {
            Some(f) => f,
            None => {
                if !create {
                    return Err(db::lookup_error(format!("no field {k}")));
                }
                let t = types
                    .and_then(|t| t.get_str(&k))
                    .filter(|t| t.truthy())
                    .map_or_else(|| guess_type(value).to_string(), Py::to_str);
                add_field(st, &k, &t, &Py::None, "", "", None)?
                    .ok_or_else(|| db::lookup_error(format!("no field {k}")))?
            }
        };
        let opts = match at(&f, "options") {
            Py::Dict(o) => Some(o.clone()),
            _ => None,
        };
        let stored = clean(&at(&f, "type").to_str(), value, opts.as_ref())?;
        for &mid in media_ids {
            match &stored {
                None => {
                    db::exec(
                        st,
                        "DELETE FROM field_values WHERE media_id = ? AND field_id = ?",
                        &[crate::py::int(mid), at(&f, "id").clone()],
                    )?;
                }
                Some(v) => {
                    db::exec(
                        st,
                        "INSERT INTO field_values(media_id, field_id, value, updated) VALUES (?, ?, ?, ?) ON CONFLICT(media_id, field_id) DO UPDATE SET value = excluded.value, updated = excluded.updated",
                        &[
                            crate::py::int(mid),
                            at(&f, "id").clone(),
                            s(v.clone()),
                            Py::Float(now),
                        ],
                    )?;
                }
            }
        }
        done.insert(
            at(&f, "name").clone(),
            crate::py::int(media_ids.len() as i64),
        );
    }
    db::exec(
        st,
        &format!(
            "UPDATE media SET extra_at = NULL WHERE id IN ({})",
            db::marks(media_ids.len())
        ),
        &db::ints(media_ids),
    )?;
    db::commit(st)?;
    Ok(dict([
        ("fields", Py::Dict(done)),
        ("recordings", crate::py::int(media_ids.len() as i64)),
    ]))
}

// --------------------------------------------------------------------------- editing fields, metadata, notes, highlights

/// A stored value in another type: what makes sense there (None drops it).
fn retyped(ftype: &str, old_type: &str, raw: &Py, opts: Option<&Dict>) -> Result<Option<String>> {
    let first = (|| -> Result<Option<String>> {
        let v = if raw.truthy() {
            db::loads_or(raw, Py::None)?
        } else {
            Py::None
        };
        clean(ftype, &v, opts)
    })();
    match first {
        Ok(v) => Ok(v),
        Err(e)
            if matches!(
                e.kind,
                "ValueError" | "TypeError" | "json.decoder.JSONDecodeError"
            ) =>
        {
            if ftype == "text" || ftype == "longtext" {
                clean(ftype, &s(shown(old_type, raw)), opts)
            } else {
                Ok(None)
            }
        }
        Err(e) => Err(e),
    }
}

/// The options a type change keeps: the ones given, else the field's own.
fn options_for(kw: &Dict, cur: &Dict) -> Result<Option<Dict>> {
    match kw.get_str("options").filter(|o| o.truthy()) {
        Some(Py::Dict(d)) => Ok(Some(d.clone())),
        Some(_) => Ok(None),
        None => match db::loads_or(at(cur, "options"), Py::Dict(Dict::new()))? {
            Py::Dict(d) => Ok(Some(d)),
            _ => Ok(None),
        },
    }
}

/// `update_field(field_id, label=, type=, options=, help=, position=)`: what's given changes.
pub fn update_field(st: &Store, field_id: i64, kw: &Dict) -> Result<Py> {
    let Some(cur) = db::one(st, "SELECT * FROM fields WHERE id = ?", &[int(field_id)])? else {
        return Err(db::lookup_error("no such field"));
    };
    let mut sets: Vec<(&str, Py)> = Vec::new();
    if let Some(l) = kw.get_str("label") {
        let l = pycompat::strip(&l.to_str()).to_string();
        if !l.is_empty() {
            sets.push(("label", s(l)));
        }
    }
    if let Some(h) = kw.get_str("help") {
        sets.push(("help", s(crate::py::str_or_empty(h))));
    }
    if let Some(o) = kw.get_str("options") {
        let t = kw
            .get_str("type")
            .filter(|t| t.truthy())
            .unwrap_or(at(&cur, "type"));
        sets.push((
            "options",
            s(db::dumps(&Py::Dict(with_default(&t.to_str(), o)?))),
        ));
    }
    if let Some(p) = kw.get_str("position") {
        let n = crate::py::py_int(p).map_err(|e| {
            db::value_error(e.split_once(": ").map_or(e.as_str(), |x| x.1).to_string())
        })?;
        sets.push(("position", int(n)));
    }
    if let Some(t) = kw.get_str("type")
        && t != at(&cur, "type")
    {
        let ftype = t.to_str();
        if !matches!(t, Py::Str(_)) || !TYPES.contains(&ftype.as_str()) {
            return Err(db::value_error(format!("type: {}", TYPES.join(", "))));
        }
        let opts = options_for(kw, &cur)?;
        let old_type = at(&cur, "type").to_str();
        for r in db::all(
            st,
            "SELECT media_id, value FROM field_values WHERE field_id = ?",
            &[int(field_id)],
        )? {
            match retyped(&ftype, &old_type, at(&r, "value"), opts.as_ref())? {
                None => {
                    db::exec(
                        st,
                        "DELETE FROM field_values WHERE media_id = ? AND field_id = ?",
                        &[at(&r, "media_id").clone(), int(field_id)],
                    )?;
                }
                Some(v) => {
                    db::exec(
                        st,
                        "UPDATE field_values SET value = ? WHERE media_id = ? AND field_id = ?",
                        &[s(v), at(&r, "media_id").clone(), int(field_id)],
                    )?;
                }
            }
        }
        sets.push(("type", s(ftype)));
    }
    if !sets.is_empty() {
        let cols = sets
            .iter()
            .map(|(k, _)| format!("{k} = ?"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut args: Vec<Py> = sets.into_iter().map(|(_, v)| v).collect();
        args.push(int(field_id));
        db::exec(st, &format!("UPDATE fields SET {cols} WHERE id = ?"), &args)?;
        db::exec(
            st,
            "UPDATE media SET extra_at = NULL WHERE id IN (SELECT media_id FROM field_values WHERE field_id = ?)",
            &[int(field_id)],
        )?;
        db::commit(st)?;
    }
    Ok(
        db::one(st, "SELECT * FROM fields WHERE id = ?", &[int(field_id)])?
            .map_or(Py::None, Py::Dict),
    )
}

pub fn delete_field(st: &Store, field_id: i64) -> Result<Py> {
    let n = db::scalar(
        st,
        "SELECT COUNT(*) AS n FROM field_values WHERE field_id = ?",
        &[int(field_id)],
    )?;
    db::exec(
        st,
        "UPDATE media SET extra_at = NULL WHERE id IN (SELECT media_id FROM field_values WHERE field_id = ?)",
        &[int(field_id)],
    )?;
    db::exec(
        st,
        "DELETE FROM field_values WHERE field_id = ?",
        &[int(field_id)],
    )?;
    db::exec(st, "DELETE FROM fields WHERE id = ?", &[int(field_id)])?;
    db::commit(st)?;
    Ok(n)
}

/// The built-in metadata: title, description, notes, date (YYYY-MM-DD[ HH:MM]; empty = the file's
/// own again) and language (of the transcript).
pub fn edit_media(st: &Store, media_ids: &[i64], changes: &Dict) -> Result<Py> {
    let unknown: Vec<String> = changes
        .iter()
        .map(|(k, _)| k.to_str())
        .filter(|k| !EDITABLE.contains(&k.as_str()))
        .collect();
    if !unknown.is_empty() {
        return Err(db::value_error(format!(
            "can't change {} here (title, description, notes, date, language; anything else is a field)",
            unknown.join(", ")
        )));
    }
    if media_ids.is_empty() {
        return Err(db::value_error("no recordings"));
    }
    let marks = db::marks(media_ids.len());
    let ids = db::ints(media_ids);
    let with_ids =
        |first: Vec<Py>| -> Vec<Py> { first.into_iter().chain(ids.iter().cloned()).collect() };
    for key in ["title", "description", "notes"] {
        if let Some(v) = changes.get_str(key) {
            let v = match v {
                Py::None => Py::None,
                other => {
                    let t = pycompat::strip(&other.to_str()).to_string();
                    if t.is_empty() { Py::None } else { s(t) }
                }
            };
            db::exec(
                st,
                &format!("UPDATE media SET {key} = ? WHERE id IN ({marks})"),
                &with_ids(vec![v]),
            )?;
        }
    }
    if let Some(d) = changes.get_str("date") {
        let v = pycompat::strip(&crate::py::str_or_empty(d)).to_string();
        if !v.is_empty() {
            let bad = || {
                db::value_error(format!(
                    "a date like 2024-03-02 or 2024-03-02 19:30, not {}",
                    pycompat::str_repr(&v)
                ))
            };
            let epoch = if v.chars().count() > 10 {
                pycompat::datetime::fromisoformat(&v.replace('Z', "+00:00")).map_err(|_| bad())?
            } else {
                if v.contains(['T', ' ', ':']) {
                    return Err(bad());
                }
                let mut m = pycompat::datetime::fromisoformat(&v).map_err(|_| bad())?;
                m.hour = 12;
                m
            }
            .timestamp()
            .map_err(|_| bad())?;
            db::exec(
                st,
                &format!("UPDATE media SET date_set = ?, dated = ? WHERE id IN ({marks})"),
                &with_ids(vec![Py::Float(epoch), Py::Float(epoch)]),
            )?;
        } else {
            // back to the file's own date
            db::exec(
                st,
                &format!("UPDATE media SET date_set = NULL WHERE id IN ({marks})"),
                &ids,
            )?;
            for r in db::all(
                st,
                &format!(
                    "SELECT id, created, birthtime, mtime_ns FROM media WHERE id IN ({marks})"
                ),
                &ids,
            )? {
                let when = fusion_catalogue::store::media_date(
                    at(&r, "created"),
                    at(&r, "birthtime"),
                    at(&r, "mtime_ns"),
                )?;
                db::exec(
                    st,
                    "UPDATE media SET dated = ? WHERE id = ?",
                    &[when.map_or(Py::None, Py::Float), at(&r, "id").clone()],
                )?;
            }
        }
    }
    if let Some(l) = changes.get_str("language") {
        let v = pycompat::lower(pycompat::strip(&crate::py::str_or_empty(l)));
        let v = if v.is_empty() { Py::None } else { s(v) };
        db::exec(
            st,
            &format!("UPDATE results SET language = ? WHERE media_id IN ({marks})"),
            &with_ids(vec![v]),
        )?;
    }
    db::exec(
        st,
        &format!("UPDATE media SET extra_at = NULL WHERE id IN ({marks})"),
        &ids,
    )?;
    db::commit(st)?;
    let mut changed: Vec<String> = changes.iter().map(|(k, _)| k.to_str()).collect();
    changed.sort();
    Ok(dict([
        ("changed", crate::py::strs(&changed)),
        ("recordings", int(media_ids.len() as i64)),
    ]))
}

/// A note on the recording, on a line (idx), or on a highlight (its place is the highlight's).
pub fn add_note(
    st: &Store,
    media_id: i64,
    text: &str,
    idx: Option<i64>,
    t: Option<f64>,
    highlight_id: Option<i64>,
) -> Result<i64> {
    let text = pycompat::strip(text).to_string();
    if text.is_empty() {
        return Err(db::value_error("an empty note"));
    }
    if db::one(st, "SELECT id FROM media WHERE id = ?", &[int(media_id)])?.is_none() {
        return Err(db::lookup_error("no such recording"));
    }
    let (mut idx, mut t): (Py, Py) = (idx.map_or(Py::None, int), t.map_or(Py::None, Py::Float));
    if let Some(h) = highlight_id {
        let Some(row) = db::one(
            st,
            "SELECT idx0, t0 FROM highlights WHERE id = ? AND media_id = ?",
            &[int(h), int(media_id)],
        )?
        else {
            return Err(db::lookup_error("no such highlight"));
        };
        idx = at(&row, "idx0").clone();
        t = at(&row, "t0").clone();
    }
    if !matches!(idx, Py::None) && matches!(t, Py::None) {
        t = db::one(
            st,
            "SELECT t0 FROM segments WHERE media_id = ? AND idx = ?",
            &[int(media_id), idx.clone()],
        )?
        .map_or(Py::None, |r| at(&r, "t0").clone());
    }
    let now = fusion_catalogue::clock::time();
    let done = db::exec(
        st,
        "INSERT INTO notes(media_id, idx, t, text, created, updated, highlight_id) VALUES (?, ?, ?, ?, ?, ?, ?)",
        &[
            int(media_id),
            idx,
            t,
            s(text),
            Py::Float(now),
            Py::Float(now),
            highlight_id.map_or(Py::None, int),
        ],
    )?;
    db::exec(
        st,
        "UPDATE media SET extra_at = NULL WHERE id = ?",
        &[int(media_id)],
    )?;
    db::commit(st)?;
    Ok(done.lastrowid)
}

fn note_media(st: &Store, note_id: i64) -> Result<Py> {
    match db::one(
        st,
        "SELECT media_id FROM notes WHERE id = ?",
        &[int(note_id)],
    )? {
        Some(r) => Ok(at(&r, "media_id").clone()),
        None => Err(db::lookup_error("no such note")),
    }
}

pub fn edit_note(st: &Store, note_id: i64, text: &str) -> Result<()> {
    let text = pycompat::strip(text).to_string();
    if text.is_empty() {
        return Err(db::value_error("an empty note (delete it instead)"));
    }
    let mid = note_media(st, note_id)?;
    db::exec(
        st,
        "UPDATE notes SET text = ?, updated = ? WHERE id = ?",
        &[
            s(text),
            Py::Float(fusion_catalogue::clock::time()),
            int(note_id),
        ],
    )?;
    db::exec(st, "UPDATE media SET extra_at = NULL WHERE id = ?", &[mid])?;
    db::commit(st)
}

pub fn delete_note(st: &Store, note_id: i64) -> Result<()> {
    let mid = note_media(st, note_id)?;
    db::exec(st, "DELETE FROM notes WHERE id = ?", &[int(note_id)])?;
    db::exec(st, "UPDATE media SET extra_at = NULL WHERE id = ?", &[mid])?;
    db::commit(st)
}

/// A highlight from character off0 of line idx0 to character off1 (not included) of line idx1,
/// with a first comment (note) when one is given.
#[expect(clippy::too_many_arguments, reason = "the original's signature")]
pub fn add_highlight(
    st: &Store,
    media_id: i64,
    idx0: i64,
    off0: i64,
    idx1: i64,
    off1: i64,
    color: &str,
    note: Option<&str>,
) -> Result<i64> {
    let color = if color.is_empty() { "yellow" } else { color };
    if !COLORS.contains(&color) {
        return Err(db::value_error(format!(
            "a highlight is {}",
            COLORS.join(", ")
        )));
    }
    if (idx1, off1) <= (idx0, off0) {
        return Err(db::value_error("a highlight ends after it starts"));
    }
    let lines = lines_of(st, media_id, idx0, idx1)?;
    let (Some(first), Some(last)) = (lines.get(&idx0), lines.get(&idx1)) else {
        if db::one(st, "SELECT id FROM media WHERE id = ?", &[int(media_id)])?.is_none() {
            return Err(db::lookup_error("no such recording"));
        }
        return Err(db::value_error("those lines aren't in the transcript"));
    };
    let c0 = chars(at(first, "text"));
    let c1 = chars(at(last, "text"));
    let off0 = off0.clamp(0, c0.len() as i64);
    let off1 = off1.clamp(0, c1.len() as i64);
    let quote = span(&lines, idx0, off0, idx1, off1).join("\n");
    if pycompat::strip(&quote).is_empty() {
        return Err(db::value_error("nothing to highlight there"));
    }
    let (o0, o1) = (off0 as usize, off1 as usize);
    let prefix = slice(&c0, o0.saturating_sub(AROUND), o0);
    let suffix = slice(&c1, o1, o1 + AROUND);
    let now = fusion_catalogue::clock::time();
    let done = db::exec(
        st,
        "INSERT INTO highlights(media_id, idx0, off0, idx1, off1, quote, prefix, suffix, color, t0, t1, created, updated) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        &[
            int(media_id),
            int(idx0),
            int(off0),
            int(idx1),
            int(off1),
            s(quote),
            s(prefix),
            s(suffix),
            s(color),
            time_at(first, off0),
            time_at(last, off1),
            Py::Float(now),
            Py::Float(now),
        ],
    )?;
    let hid = done.lastrowid;
    db::commit(st)?;
    if let Some(n) = note
        && !pycompat::strip(n).is_empty()
    {
        add_note(st, media_id, n, None, None, Some(hid))?;
    }
    Ok(hid)
}

fn highlight_media(st: &Store, highlight_id: i64) -> Result<i64> {
    match db::one(
        st,
        "SELECT media_id FROM highlights WHERE id = ?",
        &[int(highlight_id)],
    )? {
        Some(r) => Ok(i(at(&r, "media_id")).unwrap_or(0)),
        None => Err(db::lookup_error("no such highlight")),
    }
}

/// A highlight's colour; returns its recording.
pub fn set_highlight(st: &Store, highlight_id: i64, color: &str) -> Result<i64> {
    if !COLORS.contains(&color) {
        return Err(db::value_error(format!(
            "a highlight is {}",
            COLORS.join(", ")
        )));
    }
    let mid = highlight_media(st, highlight_id)?;
    db::exec(
        st,
        "UPDATE highlights SET color = ?, updated = ? WHERE id = ?",
        &[
            s(color),
            Py::Float(fusion_catalogue::clock::time()),
            int(highlight_id),
        ],
    )?;
    db::commit(st)?;
    Ok(mid)
}

/// A highlight gone, with its comments; returns its recording.
pub fn delete_highlight(st: &Store, highlight_id: i64) -> Result<i64> {
    let mid = highlight_media(st, highlight_id)?;
    db::exec(
        st,
        "DELETE FROM notes WHERE highlight_id = ?",
        &[int(highlight_id)],
    )?;
    db::exec(
        st,
        "DELETE FROM highlights WHERE id = ?",
        &[int(highlight_id)],
    )?;
    db::exec(
        st,
        "UPDATE media SET extra_at = NULL WHERE id = ?",
        &[int(mid)],
    )?;
    db::commit(st)?;
    Ok(mid)
}
