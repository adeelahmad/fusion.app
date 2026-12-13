//! Links between names in the graph, as kinds of link (graph_links.py): a kind can be two-way
//! ("works with": kept once whichever way it was said), or one of a pair with its reverse ("is
//! the manager of" and "reports to": one link, read from either side, kept under the kind whose
//! settings name the other). "mentioned with" is two-way from the start. Each link can also say
//! when it held (valid_from, valid_to) and how sure it is (confidence, 0-1).

use std::collections::{HashMap, HashSet};

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use pycompat::{Dict, Py};

use crate::db::{self, at};
use crate::py::{dict, float, int, s};

pub const BUILT_IN_TWO_WAY: [&str; 1] = ["mentioned with"];

/// `norm(typ)`: spaces as one, lower case, 60 characters at most.
pub fn norm(typ: &str) -> String {
    let t = pycompat::re!(r"\s+").sub_with(typ, 0, |_| " ".into());
    pycompat::lower(pycompat::strip(&t))
        .chars()
        .take(60)
        .collect()
}

fn low(v: &Py) -> String {
    pycompat::lower(&v.to_str())
}

/// `kinds(store)`: {type: {two_way, reverse, canonical}} for every kind with settings.
pub fn kinds(st: &Store) -> Result<Vec<(String, Dict)>> {
    let mut out: Vec<(String, Dict)> = Vec::new();
    let put = |out: &mut Vec<(String, Dict)>, k: String, v: Py| {
        let Py::Dict(d) = v else { return };
        if let Some(slot) = out.iter_mut().find(|(n, _)| *n == k) {
            slot.1 = d;
        } else {
            out.push((k, d));
        }
    };
    for t in BUILT_IN_TWO_WAY {
        put(
            &mut out,
            t.into(),
            dict([
                ("type", s(t)),
                ("two_way", Py::Bool(true)),
                ("reverse", Py::None),
                ("canonical", Py::Bool(true)),
                ("built_in", Py::Bool(true)),
            ]),
        );
    }
    for r in db::all(
        st,
        "SELECT type, two_way, reverse, help FROM kg_link_types",
        &[],
    )? {
        let t = low(at(&r, "type"));
        let rev = at(&r, "reverse");
        let help = if at(&r, "help").truthy() {
            at(&r, "help").clone()
        } else {
            s("")
        };
        put(
            &mut out,
            t.clone(),
            dict([
                ("type", s(t.clone())),
                ("two_way", Py::Bool(at(&r, "two_way").truthy())),
                ("help", help),
                ("reverse", if rev.truthy() { s(low(rev)) } else { Py::None }),
                ("canonical", Py::Bool(true)),
            ]),
        );
        if rev.truthy() {
            put(
                &mut out,
                low(rev),
                dict([
                    ("type", s(low(rev))),
                    ("two_way", Py::Bool(false)),
                    ("reverse", s(t)),
                    ("canonical", Py::Bool(false)),
                    ("help", s("")),
                ]),
            );
        }
    }
    Ok(out)
}

/// `canonical(store, typ)`: (the type it's kept as, swap src and dst?, two-way?).
pub fn canonical(st: &Store, typ: &str) -> Result<(String, bool, bool)> {
    let t = norm(typ);
    if BUILT_IN_TWO_WAY.contains(&t.as_str()) {
        return Ok((t, false, true));
    }
    if let Some(own) = db::one(
        st,
        "SELECT type, two_way FROM kg_link_types WHERE type = ? COLLATE NOCASE",
        &[s(t.clone())],
    )? {
        return Ok((t, false, at(&own, "two_way").truthy()));
    }
    if let Some(rev) = db::one(
        st,
        "SELECT type FROM kg_link_types WHERE reverse = ? COLLATE NOCASE",
        &[s(t.clone())],
    )? {
        return Ok((low(at(&rev, "type")), true, false));
    }
    Ok((t, false, false))
}

/// `two_way_types(store)`.
pub fn two_way_types(st: &Store) -> Result<HashSet<String>> {
    let mut out: HashSet<String> = BUILT_IN_TWO_WAY.iter().map(|t| (*t).to_string()).collect();
    for r in db::all(st, "SELECT type FROM kg_link_types WHERE two_way = 1", &[])? {
        out.insert(low(at(&r, "type")));
    }
    Ok(out)
}

/// `reverse_of(store)`: {kept type: its reverse}.
pub fn reverse_of(st: &Store) -> Result<HashMap<String, String>> {
    Ok(db::all(
        st,
        "SELECT type, reverse FROM kg_link_types WHERE reverse IS NOT NULL AND reverse != ''",
        &[],
    )?
    .iter()
    .map(|r| (low(at(r, "type")), low(at(r, "reverse"))))
    .collect())
}

fn v(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m.into())
}

/// `set_kind(store, typ, two_way, reverse, help)`: a kind's settings; the links already kept are
/// brought in line.
pub fn set_kind(
    st: &Store,
    typ: &str,
    two_way: Option<&Py>,
    reverse: Option<&Py>,
    help: &Py,
) -> Result<Py> {
    let t = norm(typ);
    if t.is_empty() {
        return Err(v("which kind of link?"));
    }
    if BUILT_IN_TWO_WAY.contains(&t.as_str()) {
        return Err(v(format!("“{t}” is always two-way")));
    }
    let row = db::one(
        st,
        "SELECT * FROM kg_link_types WHERE type = ? COLLATE NOCASE",
        &[s(t.clone())],
    )?;
    if let Some(is_rev) = db::one(
        st,
        "SELECT type FROM kg_link_types WHERE reverse = ? COLLATE NOCASE",
        &[s(t.clone())],
    )? {
        return Err(v(format!(
            "“{t}” is the reverse of “{}”: change it there",
            at(&is_rev, "type").to_str()
        )));
    }
    let now = fusion_catalogue::clock::time();
    let tw = match (two_way, &row) {
        (None, Some(r)) => at(r, "two_way").truthy(),
        (Some(x), _) => x.truthy(),
        (None, None) => false,
    };
    let rv: Option<String> = match reverse {
        None => row.as_ref().and_then(|r| {
            let x = at(r, "reverse");
            (!matches!(x, Py::None)).then(|| x.to_str())
        }),
        Some(x) => {
            let n = norm(&crate::py::str_or_empty(x));
            (!n.is_empty()).then_some(n)
        }
    };
    if tw && rv.as_deref().is_some_and(|r| !r.is_empty()) {
        return Err(v(
            "a two-way kind is its own reverse: it can't have another",
        ));
    }
    if let Some(r) = rv.as_deref().filter(|r| !r.is_empty()) {
        if r == t {
            return Err(v(
                "a kind can't be its own reverse: make it two-way instead",
            ));
        }
        if BUILT_IN_TWO_WAY.contains(&r) {
            return Err(v(format!("“{r}” is two-way, so it can't be a reverse")));
        }
        if let Some(other) = db::one(
            st,
            "SELECT type, reverse FROM kg_link_types WHERE (type = ? COLLATE NOCASE AND (two_way = 1 OR \
             COALESCE(reverse, '') != '')) OR (reverse = ? COLLATE NOCASE AND type != ? COLLATE NOCASE)",
            &[s(r), s(r), s(t.clone())],
        )? {
            return Err(v(format!(
                "“{r}” has settings of its own already (with “{}”)",
                at(&other, "type").to_str()
            )));
        }
    }
    let help_text = if help.truthy() { help.clone() } else { s("") };
    db::exec(
        st,
        "INSERT INTO kg_link_types(type, two_way, reverse, help, created, updated) VALUES (?, ?, ?, ?, ?, ?) ON \
         CONFLICT(type) DO UPDATE SET two_way = excluded.two_way, reverse = excluded.reverse, help = COALESCE(?, \
         kg_link_types.help), updated = excluded.updated",
        &[
            s(t.clone()),
            int(i64::from(tw)),
            rv.clone().map_or(Py::None, s),
            help_text,
            float(now),
            float(now),
            help.clone(),
        ],
    )?;
    let mut moved = 0;
    if let Some(r) = rv.as_deref().filter(|r| !r.is_empty()) {
        moved += turn_round(st, r, &t)?;
    }
    if tw {
        moved += one_way_each(st, &t)?;
    }
    db::commit(st)?;
    Ok(dict([
        ("type", s(t)),
        ("two_way", Py::Bool(tw)),
        ("reverse", rv.map_or(Py::None, s)),
        ("brought_in_line", int(moved)),
    ]))
}

pub fn clear_kind(st: &Store, typ: &str) -> Result<()> {
    db::exec(
        st,
        "DELETE FROM kg_link_types WHERE type = ? COLLATE NOCASE",
        &[s(norm(typ))],
    )?;
    db::commit(st)
}

/// `_merge_into(gone, kept)`: a link folded into another (its lines, fields and settings go with it).
fn merge_into(st: &Store, gone: i64, kept: i64) -> Result<()> {
    let g =
        db::one(st, "SELECT * FROM kg_relations WHERE id = ?", &[int(gone)])?.unwrap_or_default();
    let k =
        db::one(st, "SELECT * FROM kg_relations WHERE id = ?", &[int(kept)])?.unwrap_or_default();
    db::exec(
        st,
        "UPDATE kg_evidence SET relation_id = ? WHERE relation_id = ?",
        &[int(kept), int(gone)],
    )?;
    let mut sets: Vec<(String, Py)> = Vec::new();
    for c in ["description", "valid_from", "valid_to", "confidence"] {
        if !matches!(at(&g, c), Py::None) && matches!(at(&k, c), Py::None) {
            sets.push((c.into(), at(&g, c).clone()));
        }
    }
    if *at(&g, "origin") == s("yours") && *at(&k, "origin") != s("yours") {
        sets.push(("origin".into(), s("yours")));
    }
    if !sets.is_empty() {
        let cols = sets
            .iter()
            .map(|(c, _)| format!("{c} = ?"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut args: Vec<Py> = sets.into_iter().map(|(_, x)| x).collect();
        args.push(int(kept));
        db::exec(
            st,
            &format!("UPDATE kg_relations SET {cols} WHERE id = ?"),
            &args,
        )?;
    }
    crate::fieldsets::move_values(st, &format!("r{gone}"), &format!("r{kept}"))?;
    db::exec(st, "DELETE FROM kg_relations WHERE id = ?", &[int(gone)])?;
    Ok(())
}

fn turn_round(st: &Store, rev: &str, kept_as: &str) -> Result<i64> {
    let mut n = 0;
    for r in db::all(
        st,
        "SELECT id, src, dst FROM kg_relations WHERE type = ? COLLATE NOCASE",
        &[s(rev)],
    )? {
        if let Some(same) = db::one(
            st,
            "SELECT id FROM kg_relations WHERE src = ? AND dst = ? AND type = ?",
            &[at(&r, "dst").clone(), at(&r, "src").clone(), s(kept_as)],
        )? {
            merge_into(
                st,
                db::i(at(&r, "id")).unwrap_or(0),
                db::i(at(&same, "id")).unwrap_or(0),
            )?;
        } else {
            db::exec(
                st,
                "UPDATE kg_relations SET src = ?, dst = ?, type = ?, updated = ? WHERE id = ?",
                &[
                    at(&r, "dst").clone(),
                    at(&r, "src").clone(),
                    s(kept_as),
                    float(fusion_catalogue::clock::time()),
                    at(&r, "id").clone(),
                ],
            )?;
        }
        n += 1;
    }
    Ok(n)
}

fn one_way_each(st: &Store, typ: &str) -> Result<i64> {
    let mut n = 0;
    for r in db::all(
        st,
        "SELECT a.id AS a, b.id AS b FROM kg_relations a JOIN kg_relations b ON a.src = b.dst AND \
         a.dst = b.src AND a.type = b.type WHERE a.type = ? AND a.id < b.id",
        &[s(typ)],
    )? {
        if db::one(
            st,
            "SELECT 1 FROM kg_relations WHERE id = ?",
            &[at(&r, "b").clone()],
        )?
        .is_some()
        {
            merge_into(
                st,
                db::i(at(&r, "b")).unwrap_or(0),
                db::i(at(&r, "a")).unwrap_or(0),
            )?;
            n += 1;
        }
    }
    Ok(n)
}

/// `clean_date(v)`: a year, a month or a day; empty clears it.
pub fn clean_date(x: &Py) -> Result<Py> {
    let t = pycompat::strip(&crate::py::str_or_empty(x)).to_string();
    if t.is_empty() {
        return Ok(Py::None);
    }
    if pycompat::re!(r"^\d{4}(-\d{2}(-\d{2})?)?$")
        .search(&t)
        .is_none()
    {
        return Err(v(format!(
            "a date like 2024, 2024-03 or 2024-03-02, not {}",
            x.repr()
        )));
    }
    Ok(s(t))
}

/// `clean_confidence(v)`: 0-1 (or a percentage, 0-100); empty clears it.
pub fn clean_confidence(x: &Py) -> Result<Py> {
    if matches!(x, Py::None) || pycompat::strip(&x.to_str()).is_empty() {
        return Ok(Py::None);
    }
    let t = x.to_str();
    let t = pycompat::strip(&t).trim_end_matches('%');
    let Ok(mut f) = pycompat::float_from_str(t) else {
        return Err(v(format!(
            "how sure, from 0 to 1 (or a percentage), not {}",
            x.repr()
        )));
    };
    if f > 1.0 {
        f /= 100.0;
    }
    if !(0.0..=1.0).contains(&f) {
        return Err(v("how sure: from 0 to 1 (or 0 to 100%)"));
    }
    Ok(float(pycompat::round_float(f, 3)))
}
