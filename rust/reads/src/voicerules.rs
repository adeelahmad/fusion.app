//! pytts/voicerules.py: voice rules, set on a collection: when one of its voices speaks in a
//! recording, transcribe it (the whole recording, or just their parts) or don't. Its voices are the
//! ones you pick, or everyone who speaks in its recordings (only the ones you've named, if you like).

use std::collections::HashSet;
use std::sync::Arc;

use fusion_catalogue::{Store, clock};
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::db::{self, at, i, set};
use crate::py::{dict, int, s};

pub const ACTIONS: [&str; 3] = ["none", "transcribe", "skip"];
pub const SCOPES: [&str; 2] = ["file", "parts"];
pub const SOURCES: [&str; 2] = ["chosen", "members"];

fn default() -> Dict {
    let mut d = Dict::new();
    set(&mut d, "action", s("none"));
    set(&mut d, "scope", s("file"));
    set(&mut d, "voices", s("chosen"));
    set(&mut d, "named_only", Py::Bool(true));
    set(&mut d, "chosen", Py::List(Vec::new()));
    d
}

/// A stored rule (its text, or a dict), with the defaults for what it doesn't say.
pub fn parse(text: &Py) -> Dict {
    let p = match text {
        Py::Str(t) if !t.is_empty() => match pycompat::json_loads(t) {
            Ok(Py::Dict(d)) => d,
            _ => Dict::new(),
        },
        Py::Dict(d) => d.clone(),
        _ => Dict::new(),
    };
    let mut out = default();
    for (k, v) in p.iter() {
        if let Py::Str(key) = k
            && out.get_str(key).is_some()
        {
            out.insert(k.clone(), v.clone());
        }
    }
    out
}

pub fn clean(policy: &Py) -> Result<Dict> {
    let mut p = parse(policy);
    let is = |p: &Dict, k: &str, allowed: &[&str]| allowed.iter().any(|a| *at(p, k) == s(*a));
    if !is(&p, "action", &ACTIONS) {
        return Err(db::value_error(format!(
            "action: one of {}",
            ACTIONS.join(", ")
        )));
    }
    if !is(&p, "scope", &SCOPES) {
        return Err(db::value_error("scope: file or parts"));
    }
    if !is(&p, "voices", &SOURCES) {
        return Err(db::value_error("voices: chosen or members"));
    }
    let named = at(&p, "named_only").truthy();
    set(&mut p, "named_only", Py::Bool(named));
    let chosen = at(&p, "chosen").clone();
    let mut ids: Vec<i64> = Vec::new();
    let items = crate::py::iter_or_empty(Some(&chosen))
        .map_err(|_| db::value_error("chosen: voice ids"))?;
    for v in items {
        let id = crate::py::py_int(&v).map_err(|_| db::value_error("chosen: voice ids"))?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    set(&mut p, "chosen", Py::List(db::ints(&ids)));
    Ok(p)
}

fn ints_of(v: &Py) -> Vec<i64> {
    match v {
        Py::List(l) => l.iter().filter_map(i).collect(),
        _ => Vec::new(),
    }
}

/// The voices a rule covers now (ids).
pub fn voice_ids(st: &Store, cid: i64, p: &Dict) -> Result<Vec<i64>> {
    let mut out: Vec<i64> = if *at(p, "voices") == s("chosen") {
        let ids = ints_of(at(p, "chosen"));
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        db::all(
            st,
            &format!(
                "SELECT id FROM voices WHERE id IN ({})",
                vec!["?"; ids.len()].join(",")
            ),
            &db::ints(&ids),
        )?
        .iter()
        .filter_map(|r| i(at(r, "id")))
        .collect()
    } else {
        db::all(
            st,
            &format!(
                "SELECT DISTINCT v.id FROM collection_members cm JOIN speakers sp ON sp.media_id = cm.media_id \
                 JOIN voices v ON v.id = sp.voice_id WHERE cm.collection_id = ?{}",
                if at(p, "named_only").truthy() {
                    " AND COALESCE(v.auto, 0) = 0"
                } else {
                    ""
                }
            ),
            &[int(cid)],
        )?
        .iter()
        .filter_map(|r| i(at(r, "id")))
        .collect()
    };
    out.sort_unstable();
    Ok(out)
}

/// A collection's voice rule, and the voices it covers now (with how many recordings each is in).
pub fn get(st: &Arc<Store>, cid: i64) -> Result<Py> {
    let Some(row) = db::one(
        st,
        "SELECT id, name, voice_policy FROM collections WHERE id = ?",
        &[int(cid)],
    )?
    else {
        return Err(db::lookup_error(format!("no collection #{cid}")));
    };
    let p = parse(at(&row, "voice_policy"));
    if *at(&p, "voices") == s("members") {
        crate::collect::up_to_date(st, 5.0);
    }
    let ids = voice_ids(st, cid, &p)?;
    let mut voices: Vec<Py> = Vec::new();
    if !ids.is_empty() {
        voices = db::all(
            st,
            &format!(
                "SELECT v.id, v.name, COALESCE(v.auto, 0) AS auto, (SELECT COUNT(DISTINCT sp.media_id) FROM speakers sp \
                 WHERE sp.voice_id = v.id) AS recordings FROM voices v WHERE v.id IN ({}) \
                 ORDER BY COALESCE(v.auto, 0), v.name COLLATE NOCASE",
                vec!["?"; ids.len()].join(",")
            ),
            &db::ints(&ids),
        )?
        .into_iter()
        .map(Py::Dict)
        .collect();
    }
    Ok(dict([
        ("collection", int(cid)),
        ("name", at(&row, "name").clone()),
        ("policy", Py::Dict(p)),
        ("voices", Py::List(voices)),
    ]))
}

pub fn put(st: &Arc<Store>, cid: i64, policy: &Py) -> Result<Py> {
    let p = clean(policy)?;
    if db::one(st, "SELECT 1 FROM collections WHERE id = ?", &[int(cid)])?.is_none() {
        return Err(db::lookup_error(format!("no collection #{cid}")));
    }
    db::exec(
        st,
        "UPDATE collections SET voice_policy = ?, updated = ? WHERE id = ?",
        &[
            s(db::dumps(&Py::Dict(p))),
            Py::Float(clock::time()),
            int(cid),
        ],
    )?;
    if db::one(
        st,
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'node_dirty'",
        &[],
    )?
    .is_some()
    {
        db::exec(
            st,
            "INSERT OR IGNORE INTO node_dirty(kind, ref) VALUES ('collection', ?)",
            &[s(cid.to_string())],
        )?;
    }
    db::commit(st)?;
    get(st, cid)
}

/// The rules that do something: collection, name, action, scope and its voices' ids now.
pub fn active(st: &Store, refresh: bool) -> Result<Vec<Py>> {
    let rows = db::all(
        st,
        "SELECT id, name, voice_policy FROM collections WHERE voice_policy IS NOT NULL ORDER BY name COLLATE NOCASE",
        &[],
    )?;
    let rules: Vec<(Dict, Dict)> = rows
        .into_iter()
        .map(|r| {
            let p = parse(at(&r, "voice_policy"));
            (r, p)
        })
        .filter(|(_, p)| *at(p, "action") != s("none"))
        .collect();
    if refresh && rules.iter().any(|(_, p)| *at(p, "voices") == s("members")) {
        crate::collect::ensure_fresh(st, None)?;
    }
    let mut out = Vec::new();
    for (r, p) in &rules {
        let ids = voice_ids(st, i(at(r, "id")).unwrap_or(0), p)?;
        if !ids.is_empty() {
            out.push(dict([
                ("collection", at(r, "id").clone()),
                ("name", at(r, "name").clone()),
                ("action", at(p, "action").clone()),
                ("scope", at(p, "scope").clone()),
                ("voices", Py::List(db::ints(&ids))),
            ]));
        }
    }
    Ok(out)
}

pub fn describe(rule: &Py) -> String {
    let g = |k: &str| crate::py::get_or_none(rule, k).to_str();
    let what = match (g("action").as_str(), g("scope").as_str()) {
        ("transcribe", "file") => "transcribe",
        ("transcribe", "parts") => "transcribe their parts",
        ("skip", "file") => "don't transcribe",
        ("skip", "parts") => "leave their parts out",
        _ => "",
    };
    format!("“{}”: {what}", g("name"))
}

/// For a recording catalogued with its voices only: why it still isn't transcribed ('' when it now
/// would be).
pub fn waiting(
    st: &Store,
    media_id: i64,
    rules: &[Py],
    known_only: bool,
    named_count: bool,
) -> Result<String> {
    let voices = st.voices_of(&int(media_id))?;
    let ids: HashSet<i64> = voices.iter().filter_map(|v| i(at(v, "id"))).collect();
    let voices_of = |r: &Py| -> HashSet<i64> {
        ints_of(crate::py::get_or_none(r, "voices"))
            .into_iter()
            .collect()
    };
    let is = |r: &Py, k: &str, v: &str| *crate::py::get_or_none(r, k) == s(v);
    for r in rules {
        let rv = voices_of(r);
        if is(r, "action", "skip") && is(r, "scope", "file") && !ids.is_disjoint(&rv) {
            let names: Vec<String> = voices
                .iter()
                .filter(|v| i(at(v, "id")).is_some_and(|x| rv.contains(&x)))
                .map(|v| at(v, "name").to_str())
                .collect();
            return Ok(format!(
                "voices indexed; {} speaks in it and {}",
                names.join(", "),
                describe(r)
            ));
        }
    }
    let left_out: HashSet<i64> = rules
        .iter()
        .filter(|r| is(r, "action", "skip"))
        .flat_map(voices_of)
        .collect();
    if !ids.is_empty() && ids.is_subset(&left_out) {
        return Ok("voices indexed; only voices the voice rules leave out speak in it".into());
    }
    if !known_only {
        return Ok(String::new());
    }
    if named_count && voices.iter().any(|v| !at(v, "auto").truthy()) {
        return Ok(String::new());
    }
    if rules
        .iter()
        .any(|r| is(r, "action", "transcribe") && !ids.is_disjoint(&voices_of(r)))
    {
        return Ok(String::new());
    }
    Ok("voices indexed; no known voice speaks in it yet".into())
}
