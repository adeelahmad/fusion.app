//! pytts/collect.py: collections, named sets of recordings by hand (added / excluded) and by rules.
//! Members are kept in collection_members and brought up to date on use whenever the catalogue
//! changed since (meta.revision); a rule may name other collections, which refresh first.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use fusion_catalogue::{Store, upkeep};
use fusion_config::{PyError, Result};
use pycompat::{Dict, Py, str_repr};

use crate::db::{self, at, i, set};
use crate::py::{dict, int, s};
use crate::rules::{self as r, RuleError};

static LOCKS: Mutex<Vec<(String, Arc<Mutex<()>>)>> = Mutex::new(Vec::new());

fn lock(st: &Store, cid: i64) -> Arc<Mutex<()>> {
    let key = format!("{}:{cid}", st.path);
    let mut g = LOCKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((_, l)) = g.iter().find(|(k, _)| *k == key) {
        return l.clone();
    }
    let l = Arc::new(Mutex::new(()));
    g.push((key, l.clone()));
    l
}

thread_local! {
    /// Where the last rule that couldn't be used went wrong (`e.where`, `e.at`), for the answers
    /// that show it (the rule builder's preview).
    static LAST_RULE_ERROR: std::cell::RefCell<(String, Option<usize>)> =
        const { std::cell::RefCell::new((String::new(), None)) };
}

/// `(e.where, e.at)` of the last RuleError turned into an exception on this thread.
pub fn last_rule_error_place() -> (String, Option<usize>) {
    LAST_RULE_ERROR.with(|l| l.borrow().clone())
}

/// A RuleError as the catalogue code raises it.
pub fn rule_error(e: RuleError) -> PyError {
    LAST_RULE_ERROR.with(|l| *l.borrow_mut() = (e.where_.clone(), e.at));
    PyError::new(
        if e.kind == "RuleError" {
            "pytts.rules.RuleError"
        } else {
            e.kind
        },
        e.message,
    )
}

pub fn revision(st: &Store) -> Result<i64> {
    let row = db::one(st, "SELECT value FROM meta WHERE key = 'revision'", &[])?;
    Ok(row
        .and_then(|r| crate::py::py_int(at(&r, "value")).ok())
        .unwrap_or(0))
}

/// '#3', 3, '3' or a name (any case) -> id.
pub fn resolve(st: &Store, reference: &Py) -> Result<i64> {
    let text = pycompat::strip(&reference.to_str()).to_string();
    let bare = text.trim_start_matches('#');
    if pycompat::str_is_digit(bare)
        && let Ok(n) = crate::py::py_int(&s(bare))
        && let Some(row) = db::one(st, "SELECT id FROM collections WHERE id = ?", &[int(n)])?
    {
        return Ok(i(at(&row, "id")).unwrap_or(n));
    }
    let row = db::one(
        st,
        "SELECT id FROM collections WHERE name = ? COLLATE NOCASE",
        &[s(text.clone())],
    )?;
    match row {
        Some(r) => Ok(i(at(&r, "id")).unwrap_or(0)),
        None => Err(db::lookup_error(format!(
            "no collection {}",
            str_repr(&text)
        ))),
    }
}

fn rule_of(row: &Dict) -> Py {
    match at(row, "rules") {
        Py::Str(t) => r::loads(Some(t)),
        _ => Py::None,
    }
}

/// Recompute who's in the collection: rule matches + added by hand - excluded by hand.
pub fn refresh(st: &Store, cid: i64, rev: Option<i64>, seen: &HashSet<i64>) -> Result<()> {
    let rev = match rev {
        Some(v) => v,
        None => revision(st)?,
    };
    let mut seen = seen.clone();
    seen.insert(cid);
    let Some(row) = db::one(
        st,
        "SELECT id, name, rules FROM collections WHERE id = ?",
        &[int(cid)],
    )?
    else {
        return Ok(());
    };
    let node = rule_of(&row);
    let comp = if node.truthy() {
        Some(r::compile_rule(&node, st.fts(), None, None).map_err(rule_error)?)
    } else {
        None
    };
    if let Some(c) = comp.as_ref().filter(|c| !c.collections.is_empty()) {
        // it reads other collections: bring those up to date first
        let star = c.collections.iter().any(|n| *n == s("*"));
        let names: HashSet<String> = c
            .collections
            .iter()
            .filter(|n| **n != s("*"))
            .map(|n| n.to_str().to_lowercase())
            .collect();
        let others = db::all(
            st,
            "SELECT id, name, revision FROM collections WHERE id != ?",
            &[int(cid)],
        )?;
        for o in others {
            if !star && !names.contains(&at(&o, "name").to_str().to_lowercase()) {
                continue;
            }
            let oid = i(at(&o, "id")).unwrap_or(0);
            if seen.contains(&oid) {
                return Err(rule_error(RuleError::new(format!(
                    "collections refer to each other ({} and {})",
                    at(&row, "name").to_str(),
                    at(&o, "name").to_str()
                ))));
            }
            if *at(&o, "revision") != int(rev) {
                refresh(st, oid, Some(rev), &seen)?;
            }
        }
    }
    let l = lock(st, cid);
    let _held = l.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // The rule is worked out first, reading only; then the members are written in one short
    // transaction.
    let mut members: HashSet<i64> = HashSet::new();
    if let Some(c) = &comp {
        let mut args = c.args.clone();
        args.push(int(cid));
        for row in db::rows(
            st,
            &format!(
                "SELECT m.id FROM media m LEFT JOIN results r ON r.media_id = m.id WHERE ({}) AND m.id NOT IN (SELECT media_id FROM collection_items WHERE collection_id = ? AND how = 'excluded')",
                c.sql
            ),
            &args,
        )? {
            members.extend(i(&row[0]));
        }
    }
    for row in db::rows(
        st,
        "SELECT media_id FROM collection_items WHERE collection_id = ? AND how = 'added'",
        &[int(cid)],
    )? {
        members.extend(i(&row[0]));
    }
    let have: HashSet<i64> = db::rows(
        st,
        "SELECT media_id FROM collection_members WHERE collection_id = ?",
        &[int(cid)],
    )?
    .iter()
    .filter_map(|row| i(&row[0]))
    .collect();
    let mut gone: Vec<i64> = have.difference(&members).copied().collect();
    let mut new: Vec<i64> = members.difference(&have).copied().collect();
    gone.sort_unstable();
    new.sort_unstable();
    if !gone.is_empty() {
        let rows: Vec<Vec<Py>> = gone.iter().map(|&m| vec![int(cid), int(m)]).collect();
        db::many(
            st,
            "DELETE FROM collection_members WHERE collection_id = ? AND media_id = ?",
            &rows,
        )?;
    }
    if !new.is_empty() {
        let now = fusion_catalogue::clock::time();
        let rows: Vec<Vec<Py>> = new
            .iter()
            .map(|&m| vec![int(cid), int(m), Py::Float(now)])
            .collect();
        db::many(
            st,
            "INSERT OR IGNORE INTO collection_members(collection_id, media_id, at) VALUES (?, ?, ?)",
            &rows,
        )?;
    }
    let totals = db::rows(
        st,
        "SELECT COUNT(*), COALESCE(SUM(m.duration), 0) FROM collection_members cm JOIN media m ON m.id = cm.media_id WHERE cm.collection_id = ?",
        &[int(cid)],
    )?;
    let (n, secs) = totals
        .into_iter()
        .next()
        .map(|mut v| (v.remove(0), v.remove(0)))
        .unwrap_or((int(0), int(0)));
    db::exec(
        st,
        "UPDATE collections SET revision = ?, refreshed = ?, members = ?, seconds = ?, error = NULL WHERE id = ?",
        &[
            int(rev),
            Py::Float(fusion_catalogue::clock::time()),
            n,
            secs,
            int(cid),
        ],
    )?;
    db::commit(st)
}

/// For pages: stale collections brought up to date on the side connection, waited for up to `wait`
/// seconds (past that, or when the catalogue is busy, the members as they are).
pub fn up_to_date(st: &Arc<Store>, wait: f64) -> bool {
    upkeep::soon(
        st,
        "collections",
        Box::new(|side: &Store, _c: &upkeep::Cancel| ensure_fresh(side, None).map(|()| Py::None)),
        wait,
    )
}

/// Refresh what's stale (all collections, or one); a rule that can't run keeps its old members and
/// says why.
pub fn ensure_fresh(st: &Store, cid: Option<i64>) -> Result<()> {
    let rev = revision(st)?;
    let rows = match cid.filter(|&c| c != 0) {
        Some(c) => db::all(
            st,
            "SELECT id FROM collections WHERE revision != ? AND id = ?",
            &[int(rev), int(c)],
        )?,
        None => db::all(
            st,
            "SELECT id FROM collections WHERE revision != ?",
            &[int(rev)],
        )?,
    };
    for row in rows {
        let id = i(at(&row, "id")).unwrap_or(0);
        match refresh(st, id, Some(rev), &HashSet::new()) {
            Ok(()) => {}
            Err(e) if e.kind == "pytts.rules.RuleError" => {
                db::exec(
                    st,
                    "UPDATE collections SET error = ?, revision = ? WHERE id = ?",
                    &[s(e.message), int(rev), int(id)],
                )?;
                db::commit(st)?;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn view(mut row: Dict) -> Result<Dict> {
    let node = rule_of(&row);
    let text = r::to_text(&node).map_err(rule_error)?;
    set(&mut row, "rules", node);
    set(&mut row, "text", s(text));
    Ok(row)
}

pub fn listing(st: &Arc<Store>) -> Result<Vec<Dict>> {
    up_to_date(st, 5.0);
    db::all(
        st,
        "SELECT c.id, c.name, c.description, c.rules, c.members, c.seconds, c.created, c.updated, c.error, (SELECT COUNT(*) FROM collection_items i WHERE i.collection_id = c.id AND i.how = 'added') AS added, (SELECT COUNT(*) FROM collection_items i WHERE i.collection_id = c.id AND i.how = 'excluded') AS excluded, (SELECT MIN(m.dated) FROM collection_members cm JOIN media m ON m.id = cm.media_id WHERE cm.collection_id = c.id) AS first, (SELECT MAX(m.dated) FROM collection_members cm JOIN media m ON m.id = cm.media_id WHERE cm.collection_id = c.id) AS last, (SELECT COUNT(*) FROM ai_docs d WHERE d.collection_id = c.id) AS docs, c.starred, c.seen_at, (SELECT COUNT(*) FROM collection_members cm WHERE cm.collection_id = c.id AND cm.at > COALESCE(c.seen_at, c.created, 0)) AS new FROM collections c ORDER BY c.name COLLATE NOCASE",
        &[],
    )?
    .into_iter()
    .map(view)
    .collect()
}

pub fn get(st: &Arc<Store>, cid: i64) -> Result<Dict> {
    let mut rows: Vec<Dict> = listing(st)?
        .into_iter()
        .filter(|r| i(at(r, "id")) == Some(cid))
        .collect();
    if rows.is_empty() {
        return Err(db::lookup_error(format!("no collection #{cid}")));
    }
    let mut out = rows.remove(0);
    let items = db::all(
        st,
        "SELECT i.media_id, i.how, i.at, m.name, m.dated, m.duration FROM collection_items i JOIN media m ON m.id = i.media_id WHERE i.collection_id = ? ORDER BY i.how, m.name",
        &[int(cid)],
    )?;
    set(
        &mut out,
        "items",
        Py::List(items.into_iter().map(Py::Dict).collect()),
    );
    Ok(out)
}

pub fn member_ids(st: &Arc<Store>, cid: i64) -> Result<Vec<i64>> {
    up_to_date(st, 5.0);
    Ok(db::rows(
        st,
        "SELECT cm.media_id FROM collection_members cm JOIN media m ON m.id = cm.media_id WHERE cm.collection_id = ? ORDER BY m.dated, m.id",
        &[int(cid)],
    )?
    .iter()
    .filter_map(|r| i(&r[0]))
    .collect())
}

/// The collections a recording is in (and how), and the ones it was taken out of.
pub fn of_media(st: &Arc<Store>, media_id: i64) -> Result<Vec<Dict>> {
    up_to_date(st, 1.0);
    db::all(
        st,
        "SELECT c.id, c.name, i.how, CASE WHEN cm.media_id IS NOT NULL THEN 1 ELSE 0 END AS member, c.rules IS NOT NULL AS has_rules FROM collections c LEFT JOIN collection_members cm ON cm.collection_id = c.id AND cm.media_id = ? LEFT JOIN collection_items i ON i.collection_id = c.id AND i.media_id = ? WHERE cm.media_id IS NOT NULL OR i.media_id IS NOT NULL ORDER BY c.name COLLATE NOCASE",
        &[int(media_id), int(media_id)],
    )
}

/// For members: 'added' by hand, else 'rules'.
pub fn how_in(st: &Store, cid: i64, ids: &[i64]) -> Result<HashMap<i64, String>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut args = vec![int(cid)];
    args.extend(db::ints(ids));
    let added: HashSet<i64> = db::rows(
        st,
        &format!(
            "SELECT media_id FROM collection_items WHERE collection_id = ? AND how = 'added' AND media_id IN ({})",
            db::marks(ids.len())
        ),
        &args,
    )?
    .iter()
    .filter_map(|r| i(&r[0]))
    .collect();
    Ok(ids
        .iter()
        .map(|&m| {
            (
                m,
                if added.contains(&m) { "added" } else { "rules" }.to_string(),
            )
        })
        .collect())
}

// --------------------------------------------------------------------------- changing

fn name_of(name: &Py) -> Result<String> {
    let raw = if name.truthy() {
        name.to_str()
    } else {
        String::new()
    };
    let n = pycompat::split_words(&raw).join(" ");
    if n.is_empty() {
        return Err(db::value_error("a collection needs a name"));
    }
    if n.chars().count() > 80 {
        return Err(db::value_error("keep the name under 80 characters"));
    }
    Ok(n)
}

fn rules_in(rules: &Py, text: Option<&Py>) -> Result<Py> {
    let node = match text {
        Some(t) if !matches!(t, Py::None) && !pycompat::strip(&t.to_str()).is_empty() => {
            r::parse(&t.to_str()).map_err(rule_error)?
        }
        _ => rules.clone(),
    };
    let empty = match &node {
        Py::Str(t) => t.is_empty(),
        Py::Dict(d) => d.is_empty(),
        Py::List(l) => l.is_empty(),
        _ => false,
    };
    let node = if empty { Py::None } else { node };
    r::check(&node).map_err(rule_error)
}

pub fn create(
    st: &Store,
    name: &Py,
    description: &str,
    rules: &Py,
    text: Option<&Py>,
    add: &[i64],
) -> Result<i64> {
    let n = name_of(name)?;
    if db::one(
        st,
        "SELECT id FROM collections WHERE name = ? COLLATE NOCASE",
        &[s(n.clone())],
    )?
    .is_some()
    {
        return Err(db::value_error(format!(
            "there's already a collection called {}",
            str_repr(&n)
        )));
    }
    let node = rules_in(rules, text)?;
    let now = fusion_catalogue::clock::time();
    let done = db::exec(
        st,
        "INSERT INTO collections(name, description, rules, created, updated) VALUES (?, ?, ?, ?, ?)",
        &[
            s(n),
            s(description),
            crate::py::opt_s(r::dumps(&node)),
            Py::Float(now),
            Py::Float(now),
        ],
    )?;
    let cid = done.lastrowid;
    db::commit(st)?;
    if add.is_empty() {
        refresh(st, cid, None, &HashSet::new())?;
    } else {
        set_items(st, cid, add, &[], &[], &[])?;
    }
    seen(st, cid)?; // what it starts with isn't new
    Ok(cid)
}

/// Copies among a collection's recordings: the same file (its bytes), or the same sound once decoded
/// (in another container, tagged otherwise). Each group keeps one: transcribed (not a copy of
/// another's transcript), edited by hand, then the oldest; the others are its copies.
pub fn duplicates(st: &Arc<Store>, cid: i64) -> Result<Py> {
    up_to_date(st, 5.0);
    let rows = db::all(
        st,
        "SELECT m.id, m.name, m.dir, m.dated, m.duration, m.size, m.content_key, m.audio_key, r.kind, r.reused_from, \
         r.edited FROM collection_members cm JOIN media m ON m.id = cm.media_id \
         LEFT JOIN results r ON r.media_id = m.id WHERE cm.collection_id = ? ORDER BY m.id",
        &[int(cid)],
    )?;
    let id_of = |r: &Dict| db::i(at(r, "id")).unwrap_or(0);
    let mut up: HashMap<i64, i64> = HashMap::new();
    fn top(up: &mut HashMap<i64, i64>, mut x: i64) -> i64 {
        loop {
            let p = *up.get(&x).unwrap_or(&x);
            if p == x {
                return x;
            }
            let gp = *up.get(&p).unwrap_or(&p);
            up.insert(x, gp);
            x = gp;
        }
    }
    let mut first: HashMap<String, i64> = HashMap::new();
    for r in &rows {
        for kind in ["content_key", "audio_key"] {
            let key = at(r, kind);
            if !key.truthy() {
                continue;
            }
            let key = format!("{kind}:{}", key.to_str());
            match first.get(&key) {
                Some(&f) => {
                    let (a, b) = (top(&mut up, f), top(&mut up, id_of(r)));
                    if a != b {
                        up.insert(a.max(b), a.min(b));
                    }
                }
                None => {
                    first.insert(key, id_of(r));
                }
            }
        }
    }
    let mut order: Vec<i64> = Vec::new();
    let mut by: HashMap<i64, Vec<&Dict>> = HashMap::new();
    for r in &rows {
        let root = top(&mut up, id_of(r));
        if !by.contains_key(&root) {
            order.push(root);
        }
        by.entry(root).or_default().push(r);
    }
    let mut groups: Vec<(i64, Py)> = Vec::new();
    let mut copies = 0;
    for root in order {
        let mut members = by.remove(&root).unwrap_or_default();
        if members.len() < 2 {
            continue;
        }
        members.sort_by_key(|r| {
            (
                *at(r, "kind") != s("ok"),
                !matches!(at(r, "reused_from"), Py::None),
                !at(r, "edited").truthy(),
                id_of(r),
            )
        });
        let keys: HashSet<String> = members
            .iter()
            .map(|r| crate::db::dumps(at(r, "content_key")))
            .collect();
        let same_file = keys.len() == 1 && at(members[0], "content_key").truthy();
        let items: Vec<Py> = members
            .iter()
            .map(|r| {
                let mut d = Dict::new();
                for k in [
                    "id",
                    "name",
                    "dir",
                    "dated",
                    "duration",
                    "size",
                    "kind",
                    "reused_from",
                    "edited",
                ] {
                    set(&mut d, k, at(r, k).clone());
                }
                Py::Dict(d)
            })
            .collect();
        let keep = id_of(members[0]);
        let rest: Vec<Py> = members[1..].iter().map(|r| int(id_of(r))).collect();
        copies += rest.len();
        groups.push((
            keep,
            dict([
                ("why", s(if same_file { "same file" } else { "same sound" })),
                ("keep", int(keep)),
                ("copies", Py::List(rest)),
                ("items", Py::List(items)),
            ]),
        ));
    }
    groups.sort_by_key(|(k, _)| *k);
    Ok(dict([
        (
            "groups",
            Py::List(groups.into_iter().map(|(_, g)| g).collect()),
        ),
        ("copies", int(i64::try_from(copies).unwrap_or(0))),
        ("recordings", int(i64::try_from(rows.len()).unwrap_or(0))),
    ]))
}

/// Opened: what's in it now is no longer new.
pub fn seen(st: &Store, cid: i64) -> Result<()> {
    db::exec(
        st,
        "UPDATE collections SET seen_at = ? WHERE id = ?",
        &[Py::Float(fusion_catalogue::clock::time()), int(cid)],
    )?;
    db::commit(st)
}

pub fn star(st: &Store, cid: i64, on: bool) -> Result<()> {
    let v = if on {
        Py::Float(fusion_catalogue::clock::time())
    } else {
        Py::None
    };
    db::exec(
        st,
        "UPDATE collections SET starred = ? WHERE id = ?",
        &[v, int(cid)],
    )?;
    db::commit(st)
}

/// What `update` is given (None: not given).
#[derive(Default)]
pub struct Changes {
    pub name: Option<Py>,
    pub description: Option<Py>,
    pub rules: Option<Py>,
    pub text: Option<Py>,
}

pub fn update(st: &Store, cid: i64, ch: &Changes) -> Result<()> {
    let mut sets: Vec<&str> = Vec::new();
    let mut args: Vec<Py> = Vec::new();
    if let Some(name) = &ch.name {
        let n = name_of(name)?;
        if db::one(
            st,
            "SELECT id FROM collections WHERE name = ? COLLATE NOCASE AND id != ?",
            &[s(n.clone()), int(cid)],
        )?
        .is_some()
        {
            return Err(db::value_error(format!(
                "there's already a collection called {}",
                str_repr(&n)
            )));
        }
        sets.push("name = ?");
        args.push(s(n));
    }
    if let Some(d) = &ch.description {
        sets.push("description = ?");
        args.push(if d.truthy() { d.clone() } else { s("") });
    }
    if ch.rules.is_some() || ch.text.is_some() {
        let node = rules_in(ch.rules.as_ref().unwrap_or(&Py::None), ch.text.as_ref())?;
        sets.push("rules = ?");
        args.push(crate::py::opt_s(r::dumps(&node)));
    }
    if sets.is_empty() {
        return Ok(());
    }
    sets.push("updated = ?");
    args.push(Py::Float(fusion_catalogue::clock::time()));
    args.push(int(cid));
    db::exec(
        st,
        &format!("UPDATE collections SET {} WHERE id = ?", sets.join(", ")),
        &args,
    )?;
    db::commit(st)?;
    refresh(st, cid, None, &HashSet::new())
}

/// The collection goes (its recordings stay), with its own fields' values, the fields it gave its
/// members (and their values) and its page of notes.
pub fn delete(st: &Store, cid: i64) -> Result<()> {
    db::exec(
        st,
        "UPDATE ai_docs SET collection_id = NULL WHERE collection_id = ?",
        &[int(cid)],
    )?;
    crate::fieldsets::forget(st, &format!("c{cid}"))?;
    crate::shelf::forget(st, cid)?;
    db::exec(
        st,
        "DELETE FROM field_values WHERE field_id IN (SELECT id FROM fields WHERE collection_id = ?)",
        &[int(cid)],
    )?;
    db::exec(
        st,
        "DELETE FROM fields WHERE collection_id = ?",
        &[int(cid)],
    )?;
    db::exec(
        st,
        "DELETE FROM pages WHERE target = ?",
        &[s(format!("c{cid}"))],
    )?;
    db::exec(
        st,
        "DELETE FROM page_links WHERE target = ?",
        &[s(format!("c{cid}"))],
    )?;
    db::exec(st, "DELETE FROM collections WHERE id = ?", &[int(cid)])?;
    db::commit(st)
}

/// add: in by hand. remove: out (undoes an add; a rule match is excluded). exclude: out even if a
/// rule matches. include: undo an exclusion.
pub fn set_items(
    st: &Store,
    cid: i64,
    add: &[i64],
    remove: &[i64],
    exclude: &[i64],
    include: &[i64],
) -> Result<Py> {
    let now = fusion_catalogue::clock::time();
    let (mut added, mut removed, mut excluded, mut included) = (0, 0, 0, 0);
    for &mid in add {
        db::exec(
            st,
            "INSERT INTO collection_items(collection_id, media_id, how, at) VALUES (?, ?, 'added', ?) ON CONFLICT(collection_id, media_id) DO UPDATE SET how = 'added', at = excluded.at",
            &[int(cid), int(mid), Py::Float(now)],
        )?;
        added += 1;
    }
    let mut rule_ids: Option<HashSet<i64>> = None;
    let mut exclude: Vec<i64> = exclude.to_vec();
    for &mid in remove {
        let row = db::one(
            st,
            "SELECT how FROM collection_items WHERE collection_id = ? AND media_id = ?",
            &[int(cid), int(mid)],
        )?;
        if row.is_some_and(|r| *at(&r, "how") == s("added")) {
            db::exec(
                st,
                "DELETE FROM collection_items WHERE collection_id = ? AND media_id = ?",
                &[int(cid), int(mid)],
            )?;
        }
        if rule_ids.is_none() {
            rule_ids = Some(rule_matches(st, cid)?);
        }
        if rule_ids.as_ref().is_some_and(|ids| ids.contains(&mid)) {
            exclude.push(mid);
        }
        removed += 1;
    }
    for &mid in &exclude {
        db::exec(
            st,
            "INSERT INTO collection_items(collection_id, media_id, how, at) VALUES (?, ?, 'excluded', ?) ON CONFLICT(collection_id, media_id) DO UPDATE SET how = 'excluded', at = excluded.at",
            &[int(cid), int(mid), Py::Float(now)],
        )?;
        excluded += 1;
    }
    for &mid in include {
        db::exec(
            st,
            "DELETE FROM collection_items WHERE collection_id = ? AND media_id = ? AND how = 'excluded'",
            &[int(cid), int(mid)],
        )?;
        included += 1;
    }
    db::exec(
        st,
        "UPDATE collections SET updated = ? WHERE id = ?",
        &[Py::Float(now), int(cid)],
    )?;
    db::commit(st)?;
    refresh(st, cid, None, &HashSet::new())?;
    Ok(dict([
        ("added", int(added)),
        ("removed", int(removed)),
        ("excluded", int(excluded)),
        ("included", int(included)),
    ]))
}

fn rule_matches(st: &Store, cid: i64) -> Result<HashSet<i64>> {
    let row = db::one(
        st,
        "SELECT rules FROM collections WHERE id = ?",
        &[int(cid)],
    )?;
    let node = row.as_ref().map_or(Py::None, rule_of);
    if !node.truthy() {
        return Ok(HashSet::new());
    }
    let comp = r::compile_rule(&node, st.fts(), None, None).map_err(rule_error)?;
    Ok(db::rows(
        st,
        &format!(
            "SELECT m.id FROM media m LEFT JOIN results r ON r.media_id = m.id WHERE {}",
            comp.sql
        ),
        &comp.args,
    )?
    .iter()
    .filter_map(|r| i(&r[0]))
    .collect())
}

/// How many recordings a rule takes, the newest few, and the lines that made them match.
pub fn preview(st: &Arc<Store>, rules: &Py, text: Option<&Py>, limit: i64) -> Result<Py> {
    let node = rules_in(rules, text)?;
    if matches!(node, Py::None) {
        return Ok(dict([
            ("rules", Py::None),
            ("text", s("")),
            ("count", int(0)),
            ("seconds", int(0)),
            ("results", Py::List(Vec::new())),
        ]));
    }
    let comp = r::compile_rule(&node, st.fts(), None, None).map_err(rule_error)?;
    if !comp.collections.is_empty() {
        up_to_date(st, 5.0);
    }
    let base = format!(
        "FROM media m LEFT JOIN results r ON r.media_id = m.id WHERE {}",
        comp.sql
    );
    let totals = db::rows(
        st,
        &format!("SELECT COUNT(*), COALESCE(SUM(m.duration), 0) {base}"),
        &comp.args,
    )?;
    let (count, secs) = totals
        .into_iter()
        .next()
        .map(|mut v| (v.remove(0), v.remove(0)))
        .unwrap_or((int(0), int(0)));
    let mut args = comp.args.clone();
    args.push(int(limit));
    let mut rows = db::all(
        st,
        &format!(
            "SELECT m.id, m.name, m.dated, m.duration, r.language, r.kind {base} ORDER BY m.dated DESC, m.id DESC LIMIT ?"
        ),
        &args,
    )?;
    let hint = r::line_hint(&node, st.fts()).map_err(rule_error)?;
    if let Some(h) = hint
        && !rows.is_empty()
    {
        let ids: Vec<i64> = rows.iter().filter_map(|x| i(at(x, "id"))).collect();
        let mut args = db::ints(&ids);
        args.extend(h.args.iter().cloned());
        let lines = db::all(
            st,
            &format!(
                "SELECT s.media_id, s.idx, s.t0, COALESCE(lv.name, s.speaker) AS speaker, s.text FROM segments s LEFT JOIN speakers lsp ON lsp.media_id = s.media_id AND lsp.label = s.speaker LEFT JOIN voices lv ON lv.id = lsp.voice_id JOIN media m ON m.id = s.media_id LEFT JOIN results r ON r.media_id = m.id WHERE s.media_id IN ({}) AND {} ORDER BY s.media_id, s.idx LIMIT 400",
                db::marks(ids.len()),
                h.sql
            ),
            &args,
        )?;
        let mut per: HashMap<i64, Vec<Py>> = HashMap::new();
        for ln in lines {
            let lst = per.entry(i(at(&ln, "media_id")).unwrap_or(0)).or_default();
            if lst.len() < 2 {
                lst.push(dict([
                    ("idx", at(&ln, "idx").clone()),
                    ("t0", at(&ln, "t0").clone()),
                    ("speaker", at(&ln, "speaker").clone()),
                    ("text", at(&ln, "text").clone()),
                ]));
            }
        }
        for x in &mut rows {
            let id = i(at(x, "id")).unwrap_or(0);
            set(
                x,
                "lines",
                Py::List(per.get(&id).cloned().unwrap_or_default()),
            );
        }
    }
    let text = r::to_text(&node).map_err(rule_error)?;
    Ok(dict([
        ("rules", node),
        ("text", s(text)),
        ("count", count),
        ("seconds", secs),
        (
            "results",
            Py::List(rows.into_iter().map(Py::Dict).collect()),
        ),
    ]))
}
