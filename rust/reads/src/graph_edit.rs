//! pytts/graph.py, your edits to the graph: names, types, notes, the voice something is, its
//! DBpedia resource; removing (and the names banned with it); merges, logged with what's needed to
//! undo each; relations you add, change or take out; and pairs of names that may be one thing.

use std::collections::{HashMap, HashSet};

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use pycompat::{Dict, Py};

use crate::db::{self, at, i, set};
use crate::dbpedia::key;
use crate::graph::{TYPES, ensure, int_of, now, pstr, qs, voice_id};
use crate::graph_links as GLK;
use crate::py::{dict, int, s, str_or_empty};

/// `re.sub(r"\s+", " ", text).strip()`.
pub fn squash(text: &str) -> String {
    let t = pycompat::re!(r"\s+").sub_with(text, 0, |_| " ".into());
    pycompat::strip(&t).to_string()
}

/// `str(v or "")`.
fn text_or_empty(v: &Py) -> String {
    if v.truthy() { pstr(v) } else { String::new() }
}

/// `edit(store, eid, changes)`: name, type, description, notes, hidden, the voice it is, its DBpedia
/// resource (null: unlinked).
pub fn edit(st: &Store, eid: i64, changes: &Dict) -> Result<Py> {
    let Some(e) = db::one(st, "SELECT * FROM kg_entities WHERE id = ?", &[int(eid)])? else {
        return Err(db::lookup_error("no such entity"));
    };
    let mut sets: Vec<String> = vec!["kept = 1".into(), "updated = ?".into()];
    let mut args: Vec<Py> = vec![Py::Float(now())];
    if let Some(v) = changes.get_str("name") {
        let name = squash(&text_or_empty(v));
        if name.is_empty() {
            return Err(db::value_error("a name can't be empty"));
        }
        if s(name.clone()) != *at(&e, "name") {
            let old = str_or_empty(at(&e, "name"));
            db::exec(
                st,
                "INSERT OR IGNORE INTO kg_aliases(entity_id, alias, key, origin) VALUES (?, ?, ?, 'old name')",
                &[int(eid), at(&e, "name").clone(), s(key(&old))],
            )?;
            sets.extend(["name = ?".into(), "key = ?".into()]);
            args.extend([s(name.clone()), s(key(&name))]);
        }
    }
    if let Some(t) = changes.get_str("type") {
        if !TYPES.iter().any(|x| t.str_value() == Some(*x)) {
            return Err(db::value_error(format!(
                "a type is one of {}",
                TYPES.join(", ")
            )));
        }
        sets.push("type = ?".into());
        args.push(t.clone());
    }
    for col in ["description", "notes"] {
        if let Some(v) = changes.get_str(col) {
            sets.push(format!("{col} = ?"));
            let t = text_or_empty(v);
            args.push(if t.is_empty() { Py::None } else { s(t) });
        }
    }
    if let Some(v) = changes.get_str("hidden") {
        sets.push("hidden = ?".into());
        args.push(int(i64::from(v.truthy())));
    }
    if let Some(v) = changes.get_str("voice") {
        let vid = if matches!(v, Py::None) || v.str_value() == Some("") {
            None
        } else {
            Some(voice_id(st, v)?)
        };
        if let Some(vid) = vid.filter(|x| *x != 0) {
            if let Some(other) = db::one(
                st,
                "SELECT id FROM kg_entities WHERE voice_id = ? AND id != ?",
                &[int(vid), int(eid)],
            )? {
                // that voice already has its person: they're one
                let oid = i(at(&other, "id")).unwrap_or(0);
                merge(st, oid, &[eid], "the same voice")?;
                return Ok(dict([("merged_into", int(oid))]));
            }
            sets.push("type = 'Person'".into());
        }
        sets.push("voice_id = ?".into());
        args.push(vid.map_or(Py::None, int));
    }
    if let Some(v) = changes.get_str("uri") {
        let u = pycompat::strip(&text_or_empty(v)).to_string();
        if !u.is_empty() && !(u.starts_with("http://") || u.starts_with("https://")) {
            return Err(db::value_error(
                "a DBpedia resource is an address (http://dbpedia.org/resource/...)",
            ));
        }
        sets.extend([
            "uri = ?".into(),
            "link_state = ?".into(),
            "link_score = ?".into(),
        ]);
        if u.is_empty() {
            args.extend([Py::None, s("unlinked"), Py::None]);
        } else {
            args.extend([s(u), s("yours"), Py::Float(1.0)]);
        }
    }
    args.push(int(eid));
    db::exec(
        st,
        &format!("UPDATE kg_entities SET {} WHERE id = ?", sets.join(", ")),
        &args,
    )?;
    db::commit(st)?;
    Ok(dict([("id", int(eid))]))
}

/// `forget(store, eid, ban)`: an entity removed (its evidence and relations); banned, the rules
/// don't pick that name out again.
pub fn forget(st: &Store, eid: i64, ban: bool) -> Result<()> {
    let Some(e) = db::one(
        st,
        "SELECT name, key FROM kg_entities WHERE id = ?",
        &[int(eid)],
    )?
    else {
        return Err(db::lookup_error("no such entity"));
    };
    if ban {
        db::exec(
            st,
            "INSERT OR REPLACE INTO kg_bans(key, name, created) VALUES (?, ?, ?)",
            &[
                at(&e, "key").clone(),
                at(&e, "name").clone(),
                Py::Float(now()),
            ],
        )?;
    }
    db::exec(st, "DELETE FROM kg_entities WHERE id = ?", &[int(eid)])?;
    db::exec(
        st,
        "DELETE FROM kg_pairs WHERE a = ? OR b = ?",
        &[int(eid), int(eid)],
    )?;
    db::commit(st)
}

/// What [`forget`] would take with it (the entity, its other names, relations and evidence), as JSON text that
/// [`bring_back`] puts back.
pub fn forgotten(st: &Store, eid: i64) -> Result<String> {
    let Some(e) = db::one(st, "SELECT * FROM kg_entities WHERE id = ?", &[int(eid)])? else {
        return Err(db::lookup_error("no such entity"));
    };
    let rows = |sql: &str, n: usize| -> Result<Py> {
        Ok(Py::List(
            db::all(st, sql, &vec![int(eid); n])?
                .into_iter()
                .map(Py::Dict)
                .collect(),
        ))
    };
    let data = dict([
        ("entity", Py::Dict(e)),
        (
            "aliases",
            rows("SELECT * FROM kg_aliases WHERE entity_id = ?", 1)?,
        ),
        (
            "relations",
            rows("SELECT * FROM kg_relations WHERE src = ? OR dst = ?", 2)?,
        ),
        (
            "evidence",
            rows(
                "SELECT * FROM kg_evidence WHERE entity_id = ? OR relation_id IN \
                 (SELECT id FROM kg_relations WHERE src = ? OR dst = ?)",
                3,
            )?,
        ),
    ]);
    Ok(pycompat::to_json(&data).to_string())
}

/// Puts back an entity taken out with [`forget`], from what [`forgotten`] kept: its names, its relations with
/// things still in the graph, and what was said about it in recordings still there. Its name isn't banned any more.
pub fn bring_back(st: &Store, data: &str) -> Result<i64> {
    let data = db::loads_or(&s(data.to_string()), Py::Dict(Dict::new()))?;
    let Py::Dict(e) = must(&data, "entity")?.clone() else {
        return Err(db::value_error("nothing kept to put back"));
    };
    let eid = i(at(&e, "id")).ok_or_else(|| db::value_error("nothing kept to put back"))?;
    if db::one(st, "SELECT 1 FROM kg_entities WHERE id = ?", &[int(eid)])?.is_some() {
        return Err(db::value_error("it's in the graph already"));
    }
    let there = |table: &str, id: &Py| -> Result<bool> {
        Ok(db::one(
            st,
            &format!("SELECT 1 FROM {table} WHERE id = ?"),
            std::slice::from_ref(id),
        )?
        .is_some())
    };
    let put = |table: &str, row: &Dict| -> Result<()> {
        // (names from what was kept: only plain column names go into the SQL)
        let (cols, vals): (Vec<String>, Vec<Py>) = row
            .iter()
            .map(|(k, v)| (k.to_str(), v.clone()))
            .filter(|(k, _)| k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
            .unzip();
        db::exec(
            st,
            &format!(
                "INSERT OR IGNORE INTO {table}({}) VALUES ({})",
                cols.join(", "),
                vec!["?"; cols.len()].join(", ")
            ),
            &vals,
        )?;
        Ok(())
    };
    let list = |k: &str| -> Vec<Dict> {
        match must(&data, k) {
            Ok(Py::List(v)) => v
                .iter()
                .filter_map(|r| match r {
                    Py::Dict(d) => Some(d.clone()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    };
    let mut e = e;
    if !matches!(at(&e, "voice_id"), Py::None) && !there("voices", at(&e, "voice_id"))? {
        e.insert(s("voice_id"), Py::None);
    }
    put("kg_entities", &e)?;
    for a in list("aliases") {
        put("kg_aliases", &a)?;
    }
    for r in list("relations") {
        if there("kg_entities", at(&r, "src"))? && there("kg_entities", at(&r, "dst"))? {
            put("kg_relations", &r)?;
        }
    }
    for x in list("evidence") {
        let rel = at(&x, "relation_id");
        if there("media", at(&x, "media_id"))?
            && (matches!(rel, Py::None) || there("kg_relations", rel)?)
        {
            put("kg_evidence", &x)?;
        }
    }
    db::exec(
        st,
        "DELETE FROM kg_bans WHERE key = ?",
        &[at(&e, "key").clone()],
    )?;
    db::commit(st)?;
    Ok(eid)
}

pub fn bans(st: &Store) -> Result<Py> {
    let rows = db::all(
        st,
        "SELECT key, name, created FROM kg_bans ORDER BY name",
        &[],
    )?;
    Ok(Py::List(rows.into_iter().map(Py::Dict).collect()))
}

pub fn unban(st: &Store, k: &str) -> Result<()> {
    db::exec(st, "DELETE FROM kg_bans WHERE key = ?", &[s(k)])?;
    // that name is picked out again where it's said
    db::exec(st, "UPDATE kg_files SET dirty = 1", &[])?;
    db::commit(st)
}

fn ids(st: &Store, sql: &str, args: &[Py]) -> Result<Vec<Py>> {
    Ok(db::all(st, sql, args)?
        .iter()
        .map(|r| at(r, "id").clone())
        .collect())
}

/// `merge(store, keep, others, rule)`: others into keep (their evidence, relations, names, notes,
/// link), each logged with what's needed to undo it.
pub fn merge(st: &Store, keep: i64, others: &[i64], rule: &str) -> Result<Vec<i64>> {
    let Some(mut k) = db::one(st, "SELECT * FROM kg_entities WHERE id = ?", &[int(keep)])? else {
        return Err(db::lookup_error("no such entity"));
    };
    let both_ways = GLK::two_way_types(st)?;
    let mut done = Vec::new();
    for &oid in others {
        if oid == keep {
            continue;
        }
        let Some(o) = db::one(st, "SELECT * FROM kg_entities WHERE id = ?", &[int(oid)])? else {
            continue;
        };
        let aliases = db::all(
            st,
            "SELECT * FROM kg_aliases WHERE entity_id = ?",
            &[int(oid)],
        )?;
        let evidence = ids(
            st,
            "SELECT id FROM kg_evidence WHERE entity_id = ?",
            &[int(oid)],
        )?;
        let mut keep_before = Dict::new();
        for c in [
            "notes",
            "uri",
            "uri_types",
            "wikidata",
            "voice_id",
            "description",
            "link_state",
        ] {
            set(&mut keep_before, c, at(&k, c).clone());
        }
        let mut moved: Vec<Py> = Vec::new();
        let mut collapsed: Vec<Py> = Vec::new();
        for r in db::all(
            st,
            "SELECT * FROM kg_relations WHERE src = ? OR dst = ?",
            &[int(oid), int(oid)],
        )? {
            let rid = at(&r, "id").clone();
            let (rs, rd) = (i(at(&r, "src")).unwrap_or(0), i(at(&r, "dst")).unwrap_or(0));
            let src = if rs == oid { keep } else { rs };
            let dst = if rd == oid { keep } else { rd };
            if src == dst {
                // a relation between the two: it goes
                let ev = ids(
                    st,
                    "SELECT id FROM kg_evidence WHERE relation_id = ?",
                    std::slice::from_ref(&rid),
                )?;
                collapsed.push(dict([
                    ("relation", Py::Dict(r.clone())),
                    ("into", Py::None),
                    ("evidence", Py::List(ev)),
                ]));
                db::exec(
                    st,
                    "UPDATE kg_evidence SET relation_id = NULL WHERE relation_id = ?",
                    std::slice::from_ref(&rid),
                )?;
                db::exec(st, "DELETE FROM kg_relations WHERE id = ?", &[rid])?;
                continue;
            }
            let typ = at(&r, "type").clone();
            let mut same = db::one(
                st,
                "SELECT id FROM kg_relations WHERE src = ? AND dst = ? AND type = ? AND id != ?",
                &[int(src), int(dst), typ.clone(), rid.clone()],
            )?;
            if same.is_none() && both_ways.contains(&pstr(&typ)) {
                same = db::one(
                    st,
                    "SELECT id FROM kg_relations WHERE src = ? AND dst = ? AND type = ?",
                    &[int(dst), int(src), typ.clone()],
                )?;
            }
            if let Some(same) = same {
                let into = at(&same, "id").clone();
                let ev = ids(
                    st,
                    "SELECT id FROM kg_evidence WHERE relation_id = ?",
                    std::slice::from_ref(&rid),
                )?;
                collapsed.push(dict([
                    ("relation", Py::Dict(r.clone())),
                    ("into", into.clone()),
                    ("evidence", Py::List(ev)),
                ]));
                db::exec(
                    st,
                    "UPDATE kg_evidence SET relation_id = ? WHERE relation_id = ?",
                    &[into, rid.clone()],
                )?;
                db::exec(st, "DELETE FROM kg_relations WHERE id = ?", &[rid])?;
            } else {
                moved.push(dict([
                    ("id", rid.clone()),
                    ("src", at(&r, "src").clone()),
                    ("dst", at(&r, "dst").clone()),
                ]));
                db::exec(
                    st,
                    "UPDATE kg_relations SET src = ?, dst = ? WHERE id = ?",
                    &[int(src), int(dst), rid],
                )?;
            }
        }
        db::exec(
            st,
            "UPDATE kg_evidence SET entity_id = ? WHERE entity_id = ?",
            &[int(keep), int(oid)],
        )?;
        let mut added: Vec<Py> = Vec::new();
        let keep_key = str_or_empty(at(&k, "key"));
        let mut names = vec![at(&o, "name").clone()];
        names.extend(aliases.iter().map(|a| at(a, "alias").clone()));
        for alias in names {
            let ak = key(&str_or_empty(&alias));
            if !ak.is_empty() && ak != keep_key {
                let cur = db::exec(
                    st,
                    "INSERT OR IGNORE INTO kg_aliases(entity_id, alias, key, origin) VALUES (?, ?, ?, ?)",
                    &[int(keep), alias, s(ak.clone()), s("merged")],
                )?;
                if cur.rowcount != 0 {
                    added.push(s(ak));
                }
            }
        }
        let notes: Vec<String> = [at(&k, "notes"), at(&o, "notes")]
            .into_iter()
            .filter(|x| x.truthy())
            .map(pstr)
            .collect();
        let notes = notes.join("\n\n");
        db::exec(
            st,
            "UPDATE kg_entities SET notes = ?, uri = COALESCE(uri, ?), uri_types = COALESCE(uri_types, ?), \
             wikidata = COALESCE(wikidata, ?), voice_id = COALESCE(voice_id, ?), description = COALESCE(description, ?), \
             link_state = CASE WHEN uri IS NULL AND ? IS NOT NULL THEN ? ELSE link_state END, updated = ? WHERE id = ?",
            &[
                if notes.is_empty() { Py::None } else { s(notes) },
                at(&o, "uri").clone(),
                at(&o, "uri_types").clone(),
                at(&o, "wikidata").clone(),
                at(&o, "voice_id").clone(),
                at(&o, "description").clone(),
                at(&o, "uri").clone(),
                at(&o, "link_state").clone(),
                Py::Float(now()),
                int(keep),
            ],
        )?;
        crate::fieldsets::move_values(st, &format!("e{oid}"), &format!("e{keep}"))?;
        db::exec(st, "DELETE FROM kg_entities WHERE id = ?", &[int(oid)])?;
        db::exec(
            st,
            "DELETE FROM kg_pairs WHERE a = ? OR b = ?",
            &[int(oid), int(oid)],
        )?;
        let mut data = Dict::new();
        set(&mut data, "entity", Py::Dict(o.clone()));
        set(
            &mut data,
            "aliases",
            Py::List(aliases.into_iter().map(Py::Dict).collect()),
        );
        set(&mut data, "evidence", Py::List(evidence));
        set(&mut data, "keep_before", Py::Dict(keep_before));
        set(&mut data, "moved", Py::List(moved));
        set(&mut data, "collapsed", Py::List(collapsed));
        set(&mut data, "aliases_added", Py::List(added));
        db::exec(
            st,
            "INSERT INTO kg_merges(kept, gone_name, gone_type, rule, data, created) VALUES (?, ?, ?, ?, ?, ?)",
            &[
                int(keep),
                at(&o, "name").clone(),
                at(&o, "type").clone(),
                s(rule),
                s(db::dumps(&Py::Dict(data))),
                Py::Float(now()),
            ],
        )?;
        k = db::one(st, "SELECT * FROM kg_entities WHERE id = ?", &[int(keep)])?
            .unwrap_or_default();
        done.push(oid);
    }
    db::commit(st)?;
    Ok(done)
}

pub fn merges(st: &Store, limit: i64) -> Result<Py> {
    let rows = db::all(
        st,
        "SELECT m.id, m.kept, e.name AS kept_name, m.gone_name, m.gone_type, m.rule, m.created, \
         m.undone FROM kg_merges m LEFT JOIN kg_entities e ON e.id = m.kept ORDER BY m.id DESC LIMIT ?",
        &[int(limit)],
    )?;
    Ok(Py::List(rows.into_iter().map(Py::Dict).collect()))
}

fn pget<'a>(d: &'a Py, k: &str) -> &'a Py {
    crate::py::get_or_none(d, k)
}

fn key_error(k: &str) -> PyError {
    PyError::new("KeyError", pycompat::str_repr(k))
}

fn must<'a>(d: &'a Py, k: &str) -> Result<&'a Py> {
    crate::py::get(d, k).ok_or_else(|| key_error(k))
}

fn list_of(v: &Py) -> Vec<Py> {
    match v {
        Py::List(x) | Py::Tuple(x) => x.clone(),
        _ => Vec::new(),
    }
}

/// `undo_merge(store, merge_id)`: a merged entity put back as it was (its name, other names,
/// evidence and relations).
pub fn undo_merge(st: &Store, merge_id: i64) -> Result<i64> {
    let row = db::one(st, "SELECT * FROM kg_merges WHERE id = ?", &[int(merge_id)])?;
    let Some(row) = row.filter(|r| !at(r, "undone").truthy()) else {
        return Err(db::lookup_error("no such merge to undo"));
    };
    let data = db::loads_or(at(&row, "data"), Py::Dict(Dict::new()))?;
    let o = must(&data, "entity")?.clone();
    let keep = at(&row, "kept").clone();
    if db::one(
        st,
        "SELECT 1 FROM kg_entities WHERE id = ?",
        std::slice::from_ref(&keep),
    )?
    .is_none()
    {
        return Err(db::value_error("the entity it was merged into is gone"));
    }
    let Py::Dict(od) = &o else {
        return Err(PyError::new(
            "AttributeError",
            "'list' object has no attribute 'keys'",
        ));
    };
    let o_id = must(&o, "id")?.clone();
    let free = db::one(
        st,
        "SELECT 1 FROM kg_entities WHERE id = ?",
        std::slice::from_ref(&o_id),
    )?
    .is_none();
    let cols: Vec<(String, Py)> = od
        .iter()
        .filter(|(c, _)| free || c.str_value() != Some("id"))
        .map(|(c, v)| (pstr(c), v.clone()))
        .collect();
    let cur = db::exec(
        st,
        &format!(
            "INSERT INTO kg_entities({}) VALUES ({})",
            cols.iter()
                .map(|(c, _)| c.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            qs(cols.len())
        ),
        &cols.iter().map(|(_, v)| v.clone()).collect::<Vec<_>>(),
    )?;
    let oid = if free { int_of(&o_id)? } else { cur.lastrowid };
    for a in list_of(must(&data, "aliases")?) {
        db::exec(
            st,
            "INSERT OR IGNORE INTO kg_aliases(entity_id, alias, key, origin) VALUES (?, ?, ?, ?)",
            &[
                int(oid),
                must(&a, "alias")?.clone(),
                must(&a, "key")?.clone(),
                must(&a, "origin")?.clone(),
            ],
        )?;
    }
    let added = list_of(must(&data, "aliases_added")?);
    if !added.is_empty() {
        let mut args = vec![keep.clone()];
        args.extend(added.iter().cloned());
        db::exec(
            st,
            &format!(
                "DELETE FROM kg_aliases WHERE entity_id = ? AND origin = 'merged' AND key IN ({})",
                qs(added.len())
            ),
            &args,
        )?;
    }
    let ev = list_of(must(&data, "evidence")?);
    for part in ev.chunks(500) {
        let mut args = vec![int(oid)];
        args.extend(part.iter().cloned());
        db::exec(
            st,
            &format!(
                "UPDATE kg_evidence SET entity_id = ? WHERE id IN ({})",
                qs(part.len())
            ),
            &args,
        )?;
    }
    let back = |v: &Py| if *v == o_id { int(oid) } else { v.clone() };
    for mv in list_of(must(&data, "moved")?) {
        db::exec(
            st,
            "UPDATE kg_relations SET src = ?, dst = ? WHERE id = ?",
            &[
                back(must(&mv, "src")?),
                back(must(&mv, "dst")?),
                must(&mv, "id")?.clone(),
            ],
        )?;
    }
    for c in list_of(must(&data, "collapsed")?) {
        let Py::Dict(mut r) = must(&c, "relation")?.clone() else {
            continue;
        };
        let rs = back(at(&r, "src"));
        let rd = back(at(&r, "dst"));
        set(&mut r, "src", rs);
        set(&mut r, "dst", rd);
        let rid = at(&r, "id").clone();
        let id_taken = db::one(
            st,
            "SELECT 1 FROM kg_relations WHERE id = ?",
            std::slice::from_ref(&rid),
        )?
        .is_some();
        let rcols: Vec<(String, Py)> = r
            .iter()
            .filter(|(x, _)| !(x.str_value() == Some("id") && id_taken))
            .map(|(x, v)| (pstr(x), v.clone()))
            .collect();
        let Ok(cur) = db::exec(
            st,
            &format!(
                "INSERT INTO kg_relations({}) VALUES ({})",
                rcols
                    .iter()
                    .map(|(c, _)| c.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                qs(rcols.len())
            ),
            &rcols.iter().map(|(_, v)| v.clone()).collect::<Vec<_>>(),
        ) else {
            continue;
        };
        let new_id = if rcols.iter().any(|(c, _)| c == "id") {
            rid
        } else {
            int(cur.lastrowid)
        };
        let evc = list_of(pget(&c, "evidence"));
        if !evc.is_empty() {
            let mut args = vec![new_id];
            args.extend(evc.iter().cloned());
            db::exec(
                st,
                &format!(
                    "UPDATE kg_evidence SET relation_id = ? WHERE id IN ({})",
                    qs(evc.len())
                ),
                &args,
            )?;
        }
    }
    let kb = pget(&data, "keep_before");
    if kb.truthy() {
        db::exec(
            st,
            "UPDATE kg_entities SET notes = ?, uri = ?, uri_types = ?, wikidata = ?, voice_id = ?, \
             description = ?, link_state = ? WHERE id = ?",
            &[
                pget(kb, "notes").clone(),
                pget(kb, "uri").clone(),
                pget(kb, "uri_types").clone(),
                pget(kb, "wikidata").clone(),
                pget(kb, "voice_id").clone(),
                pget(kb, "description").clone(),
                pget(kb, "link_state").clone(),
                keep,
            ],
        )?;
    }
    db::exec(
        st,
        "UPDATE kg_merges SET undone = ? WHERE id = ?",
        &[Py::Float(now()), int(merge_id)],
    )?;
    db::commit(st)?;
    Ok(oid)
}

/// `relation(store, src, dst, typ, origin, description, undirected)`: a link, kept the way its kind
/// says (graph_links): a reverse kind turned round, a two-way kind once whichever way it was said.
pub fn relation(
    st: &Store,
    src: i64,
    dst: i64,
    typ: &str,
    origin: &str,
    description: Option<&str>,
    undirected: bool,
) -> Result<i64> {
    let (typ, swap, both) = GLK::canonical(st, typ)?;
    let (mut src, mut dst) = if swap { (dst, src) } else { (src, dst) };
    if (undirected || both) && src > dst {
        std::mem::swap(&mut src, &mut dst);
    }
    let row = if both {
        db::one(
            st,
            "SELECT id, origin, description FROM kg_relations WHERE type = ? AND ((src = ? AND \
             dst = ?) OR (src = ? AND dst = ?))",
            &[s(typ.clone()), int(src), int(dst), int(dst), int(src)],
        )?
    } else {
        db::one(
            st,
            "SELECT id, origin, description FROM kg_relations WHERE src = ? AND dst = ? AND type = ?",
            &[int(src), int(dst), s(typ.clone())],
        )?
    };
    if let Some(row) = row {
        if let Some(d) = description.filter(|d| !d.is_empty())
            && !at(&row, "description").truthy()
        {
            db::exec(
                st,
                "UPDATE kg_relations SET description = ?, updated = ? WHERE id = ?",
                &[s(d), Py::Float(now()), at(&row, "id").clone()],
            )?;
        }
        return Ok(i(at(&row, "id")).unwrap_or(0));
    }
    let t = now();
    let cur = db::exec(
        st,
        "INSERT INTO kg_relations(src, dst, type, description, origin, created, updated) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
        &[
            int(src),
            int(dst),
            s(typ),
            description.map_or(Py::None, s),
            s(origin),
            Py::Float(t),
            Py::Float(t),
        ],
    )?;
    Ok(cur.lastrowid)
}

fn rel_type(t: &str) -> Result<String> {
    let typ = pycompat::lower(&squash(t));
    if typ.is_empty() {
        return Err(db::value_error("say how they're related"));
    }
    Ok(typ)
}

/// `add_relation(store, src, dst, typ, description)`: a relation of yours.
pub fn add_relation(st: &Store, src: i64, dst: i64, typ: &str, description: &str) -> Result<i64> {
    let typ = rel_type(typ)?;
    for x in [src, dst] {
        if db::one(st, "SELECT 1 FROM kg_entities WHERE id = ?", &[int(x)])?.is_none() {
            return Err(db::lookup_error("no such entity"));
        }
    }
    let rid = relation(
        st,
        src,
        dst,
        &typ,
        "yours",
        Some(description).filter(|d| !d.is_empty()),
        false,
    )?;
    db::exec(
        st,
        "UPDATE kg_relations SET origin = 'yours', hidden = 0 WHERE id = ?",
        &[int(rid)],
    )?;
    db::commit(st)?;
    Ok(rid)
}

fn prefix(t: &str, n: usize) -> String {
    t.chars().take(n).collect()
}

/// `edit_relation(store, rid, changes)`: its kind, when it held, how sure, its words, hidden.
pub fn edit_relation(st: &Store, rid: i64, changes: &Dict) -> Result<()> {
    let Some(mut r) = db::one(st, "SELECT * FROM kg_relations WHERE id = ?", &[int(rid)])? else {
        return Err(db::lookup_error("no such relation"));
    };
    let mut rid = rid;
    let mut attrs: Vec<(&str, Py)> = Vec::new();
    for k in ["valid_from", "valid_to", "confidence"] {
        if let Some(v) = changes.get_str(k) {
            let fixed = if k == "confidence" {
                GLK::clean_confidence(v)?
            } else {
                GLK::clean_date(v)?
            };
            attrs.push((k, fixed));
        }
    }
    let pick = |k: &str| {
        attrs
            .iter()
            .find(|(n, _)| *n == k)
            .map_or_else(|| at(&r, k).clone(), |(_, v)| v.clone())
    };
    let (vf, vt) = (pick("valid_from"), pick("valid_to"));
    if vf.truthy() && vt.truthy() {
        let (a, b) = (pstr(&vf), pstr(&vt));
        let n = a.chars().count().min(b.chars().count());
        if prefix(&b, n) < prefix(&a, n) {
            return Err(db::value_error("it can't end before it starts"));
        }
    }
    if !attrs.is_empty() {
        let mut args: Vec<Py> = attrs.iter().map(|(_, v)| v.clone()).collect();
        args.extend([Py::Float(now()), int(rid)]);
        db::exec(
            st,
            &format!(
                "UPDATE kg_relations SET {}, updated = ? WHERE id = ?",
                attrs
                    .iter()
                    .map(|(k, _)| format!("{k} = ?"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            &args,
        )?;
    }
    if let Some(t) = changes.get_str("type") {
        let typ = rel_type(&text_or_empty(t))?;
        let (typ, swap, _both) = GLK::canonical(st, &typ)?;
        if swap {
            // said as a reverse kind: kept the other way round
            db::exec(
                st,
                "UPDATE kg_relations SET src = ?, dst = ? WHERE id = ?",
                &[at(&r, "dst").clone(), at(&r, "src").clone(), int(rid)],
            )?;
            r = db::one(st, "SELECT * FROM kg_relations WHERE id = ?", &[int(rid)])?
                .unwrap_or_default();
        }
        let clash = db::one(
            st,
            "SELECT id FROM kg_relations WHERE src = ? AND dst = ? AND type = ? AND id != ?",
            &[
                at(&r, "src").clone(),
                at(&r, "dst").clone(),
                s(typ.clone()),
                int(rid),
            ],
        )?;
        if let Some(clash) = clash {
            let cid = i(at(&clash, "id")).unwrap_or(0);
            db::exec(
                st,
                "UPDATE kg_evidence SET relation_id = ? WHERE relation_id = ?",
                &[int(cid), int(rid)],
            )?;
            db::exec(st, "DELETE FROM kg_relations WHERE id = ?", &[int(rid)])?;
            rid = cid;
        } else {
            db::exec(
                st,
                "UPDATE kg_relations SET type = ?, origin = 'yours', updated = ? WHERE id = ?",
                &[s(typ), Py::Float(now()), int(rid)],
            )?;
        }
    }
    if let Some(v) = changes.get_str("description") {
        let t = text_or_empty(v);
        db::exec(
            st,
            "UPDATE kg_relations SET description = ?, updated = ? WHERE id = ?",
            &[
                if t.is_empty() { Py::None } else { s(t) },
                Py::Float(now()),
                int(rid),
            ],
        )?;
    }
    if let Some(v) = changes.get_str("hidden") {
        db::exec(
            st,
            "UPDATE kg_relations SET hidden = ?, updated = ? WHERE id = ?",
            &[int(i64::from(v.truthy())), Py::Float(now()), int(rid)],
        )?;
    }
    db::commit(st)
}

/// `delete_relation(store, rid)`: yours deleted; found by rules or AI, hidden (it would only come
/// back).
pub fn delete_relation(st: &Store, rid: i64) -> Result<()> {
    let Some(r) = db::one(
        st,
        "SELECT origin FROM kg_relations WHERE id = ?",
        &[int(rid)],
    )?
    else {
        return Err(db::lookup_error("no such relation"));
    };
    if at(&r, "origin").str_value() == Some("yours") {
        crate::fieldsets::forget(st, &format!("r{rid}"))?;
        db::exec(st, "DELETE FROM kg_relations WHERE id = ?", &[int(rid)])?;
    } else {
        db::exec(
            st,
            "UPDATE kg_relations SET hidden = 1, updated = ? WHERE id = ?",
            &[Py::Float(now()), int(rid)],
        )?;
    }
    db::commit(st)
}

// --------------------------------------------------------------------------- one thing, two names?

/// `sound(name)`: a spelling-blind key for Roman Urdu and English names.
pub fn sound(name: &str) -> String {
    let mut t = key(name);
    for (a, b) in [
        ("sahib", "sahab"),
        ("saheb", "sahab"),
        ("ph", "f"),
        ("kh", "k"),
        ("gh", "g"),
        ("sh", "s"),
        ("ch", "c"),
        ("th", "t"),
        ("dh", "d"),
        ("bh", "b"),
        ("w", "v"),
        ("z", "j"),
        ("q", "k"),
        ("ck", "k"),
        ("y", "i"),
        ("ee", "i"),
        ("oo", "u"),
        ("ou", "u"),
        ("aa", "a"),
        ("h", ""),
    ] {
        t = t.replace(a, b);
    }
    // (.)\1+ -> \1 ('.' takes anything but a newline)
    let mut out = String::with_capacity(t.len());
    let mut prev: Option<char> = None;
    for c in t.chars() {
        if prev == Some(c) && c != '\n' {
            continue;
        }
        out.push(c);
        prev = Some(c);
    }
    let mut chars = out.chars();
    match chars.next() {
        None => out,
        Some(first) => {
            let mut r = first.to_string();
            r.extend(chars.filter(|c| !"aeiou".contains(*c)));
            r
        }
    }
}

/// `_edits(a, b, most)`: the edit distance, or most + 1 once it's past most.
pub fn edits(a: &str, b: &str, most: usize) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > most {
        return most + 1;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (x, ca) in a.iter().enumerate() {
        let mut cur = vec![0; b.len() + 1];
        cur[0] = x + 1;
        for (y, cb) in b.iter().enumerate() {
            cur[y + 1] = (prev[y + 1] + 1)
                .min(cur[y] + 1)
                .min(prev[y] + usize::from(ca != cb));
        }
        if cur.iter().copied().min().unwrap_or(0) > most {
            return most + 1;
        }
        prev = cur;
    }
    prev[b.len()]
}

struct Cand {
    id: i64,
    typ: String,
    key: String,
    voice: bool,
    uri: Py,
    sound: String,
}

fn first_word(k: &str) -> String {
    k.split_whitespace().next().unwrap_or("").to_string()
}

fn word_in(word: &str, text: &str) -> bool {
    let p = format!(r"\b{}\b", pycompat::re::escape(word));
    pycompat::re::compile(&p, 0).is_ok_and(|re| re.is_match(text))
}

/// `find_pairs(store, limit)`: candidates for one thing under two names (strong, possible, weak);
/// merged or dismissed pairs aren't asked again.
pub fn find_pairs(st: &Store, limit: usize) -> Result<i64> {
    ensure(st)?;
    let ents: Vec<Cand> = db::all(
        st,
        "SELECT e.id, e.name, e.type, e.key, e.voice_id, e.uri FROM kg_entities e WHERE e.hidden = 0 AND e.type != 'Date' \
         ORDER BY e.id LIMIT 50000",
        &[],
    )?
    .iter()
    .map(|r| Cand {
        id: i(at(r, "id")).unwrap_or(0),
        typ: pstr(at(r, "type")),
        key: str_or_empty(at(r, "key")),
        voice: at(r, "voice_id").truthy(),
        uri: at(r, "uri").clone(),
        sound: sound(&str_or_empty(at(r, "name"))),
    })
    .collect();
    let mut files: HashMap<i64, HashSet<i64>> = HashMap::new();
    for r in db::all(
        st,
        "SELECT entity_id, media_id FROM kg_evidence WHERE entity_id IS NOT NULL GROUP BY 1, 2",
        &[],
    )? {
        if let (Some(e), Some(m)) = (i(at(&r, "entity_id")), i(at(&r, "media_id"))) {
            files.entry(e).or_default().insert(m);
        }
    }
    let have: HashSet<(i64, i64)> = db::all(st, "SELECT a, b FROM kg_pairs", &[])?
        .iter()
        .filter_map(|r| Some((i(at(r, "a"))?, i(at(r, "b"))?)))
        .collect();
    let mut blocks: indexmap::IndexMap<String, Vec<usize>> = indexmap::IndexMap::new();
    for (n, e) in ents.iter().enumerate() {
        let a: String = e.sound.chars().take(3).collect();
        let b = first_word(&e.key);
        let mut keys = vec![a];
        if !keys.contains(&b) {
            keys.push(b);
        }
        for k in keys.into_iter().filter(|k| !k.is_empty()) {
            blocks.entry(k).or_default().push(n);
        }
    }
    let mut found: indexmap::IndexMap<(i64, i64), (String, String)> = indexmap::IndexMap::new();
    let empty = HashSet::new();
    for group in blocks.values() {
        if group.len() > 400 {
            continue;
        }
        for x in 0..group.len() {
            for y in x + 1..group.len() {
                let (p, q) = (&ents[group[x]], &ents[group[y]]);
                let (a, b) = if p.id < q.id { (p, q) } else { (q, p) };
                let pk = (a.id, b.id);
                if have.contains(&pk) || found.contains_key(&pk) {
                    continue;
                }
                if a.voice && b.voice {
                    continue; // two voices are two people (merging voices is done on the People page)
                }
                if a.uri.truthy() && b.uri.truthy() && a.uri != b.uri {
                    continue;
                }
                let types_differ = a.typ != b.typ && a.typ != "Other" && b.typ != "Other";
                let fa = files.get(&a.id).unwrap_or(&empty);
                let fb = files.get(&b.id).unwrap_or(&empty);
                let shared = fa.intersection(fb).count();
                let (la, lb) = (a.key.chars().count(), b.key.chars().count());
                let shortest = la.min(lb);
                let (strength, mut why): (&str, Vec<String>) = if a.key == b.key {
                    ("strong", vec!["Same name".into()])
                } else if a.sound == b.sound && shortest >= 4 && la.abs_diff(lb) <= 3 {
                    (
                        if shortest >= 6 { "strong" } else { "possible" },
                        vec!["Spelled differently, sounds the same".into()],
                    )
                } else if shortest >= 8
                    && !format!("{}{}", a.key, b.key)
                        .chars()
                        .any(pycompat::is_decimal)
                    && edits(&a.key, &b.key, 2) <= 2
                {
                    ("strong", vec!["A letter or two apart".into()])
                } else if word_in(&a.key, &b.key) || word_in(&b.key, &a.key) {
                    ("possible", vec!["One name is inside the other".into()])
                } else if first_word(&a.key) == first_word(&b.key) && shared > 0 {
                    ("weak", vec!["Same first word".into()])
                } else {
                    continue;
                };
                let mut strength = strength;
                if shared > 0 {
                    why.push(format!(
                        "Both in {shared} of the same recording{}",
                        if shared != 1 { "s" } else { "" }
                    ));
                }
                if types_differ {
                    why.push("Types differ".into());
                    strength = match strength {
                        "strong" => "possible",
                        _ => "weak",
                    };
                }
                found.insert(pk, (strength.to_string(), why.join("; ")));
                if found.len() >= limit {
                    break;
                }
            }
        }
    }
    let t = now();
    let rows: Vec<Vec<Py>> = found
        .iter()
        .map(|((a, b), (st_, w))| {
            vec![int(*a), int(*b), s(st_.clone()), s(w.clone()), Py::Float(t)]
        })
        .collect();
    db::many(
        st,
        "INSERT OR IGNORE INTO kg_pairs(a, b, strength, why, state, created) VALUES (?, ?, ?, ?, 'open', ?)",
        &rows,
    )?;
    db::commit(st)?;
    Ok(found.len() as i64)
}

/// `pairs(store, state, limit)`: the pairs, strongest first.
pub fn pairs(st: &Store, state: &str, limit: i64) -> Result<Py> {
    let order = "CASE p.strength WHEN 'strong' THEN 0 WHEN 'possible' THEN 1 ELSE 2 END";
    let mut rows = db::all(
        st,
        &format!(
            "SELECT p.a, p.b, p.strength, p.why, p.state, ea.name AS a_name, ea.type AS a_type, eb.name AS b_name, \
             eb.type AS b_type, (SELECT COUNT(*) FROM kg_evidence v WHERE v.entity_id = p.a) AS a_mentions, \
             (SELECT COUNT(*) FROM kg_evidence v WHERE v.entity_id = p.b) AS b_mentions FROM kg_pairs p \
             JOIN kg_entities ea ON ea.id = p.a JOIN kg_entities eb ON eb.id = p.b WHERE p.state = ? \
             ORDER BY {order}, p.created LIMIT ?"
        ),
        &[s(state), int(limit)],
    )?;
    for r in &mut rows {
        let label = match at(r, "strength").str_value() {
            Some("strong") => s("Strong match"),
            Some("possible") => s("Possible match"),
            Some("weak") => s("Weak match"),
            _ => at(r, "strength").clone(),
        };
        set(r, "label", label);
    }
    Ok(Py::List(rows.into_iter().map(Py::Dict).collect()))
}

/// `settle_pair(store, a, b, action, keep)`: merge or dismiss.
pub fn settle_pair(st: &Store, a: i64, b: i64, action: &str, keep: Option<i64>) -> Result<()> {
    let (a, b) = (a.min(b), a.max(b));
    match action {
        "merge" => {
            let keep = keep.filter(|k| *k == a || *k == b).unwrap_or(a);
            merge(
                st,
                keep,
                &[if keep == a { b } else { a }],
                "you said they're the same",
            )?;
            Ok(())
        }
        "dismiss" => {
            db::exec(
                st,
                "UPDATE kg_pairs SET state = 'dismissed' WHERE a = ? AND b = ?",
                &[int(a), int(b)],
            )?;
            db::commit(st)
        }
        _ => Err(db::value_error("merge or dismiss")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_sound_alike() {
        assert_eq!(sound("Tareekh"), "trk");
        assert_eq!(sound("tarikh"), "trk");
        assert_eq!(sound("Khan sahib"), sound("Khan sahab"));
        assert_eq!(edits("kitten", "sitting", 2), 3);
        assert_eq!(edits("abcdefgh", "abcdefgx", 2), 1);
        assert_eq!(squash("  a \t b  "), "a b");
    }
}
