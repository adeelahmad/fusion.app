//! Checkboxes in notes pages. A page is the editor's own Yjs document, kept as it comes (`fusion_reads::pages`):
//! blocks by id, each with its flavour, properties and children. A checkbox is an `affine:list` block whose type is
//! `todo`. It's ticked by the same edit the editor makes, so an open page takes it in like one from another device.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use fusion_catalogue::{Store, clock};
use fusion_config::Result;
use fusion_reads::db::{self, at};
use pycompat::Py;
use yrs::updates::decoder::Decode;
use yrs::{Any, Array, Doc, GetString, Map, MapRef, Out, ReadTxn, StateVector, Transact, Update};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub block: String,
    pub text: String,
    pub done: bool,
}

/// A page with checkboxes in it.
#[derive(Debug, Clone)]
pub struct Page {
    pub target: String,
    pub title: String,
    pub updated: f64,
    pub checks: Arc<Vec<Check>>,
}

fn unreadable() -> fusion_config::PyError {
    db::value_error("this notes page can't be read here. Open it and tick the box there.")
}

fn open(state: &[u8]) -> Result<Doc> {
    let doc = Doc::new();
    let update = Update::decode_v1(state).map_err(|_| unreadable())?;
    doc.transact_mut()
        .apply_update(update)
        .map_err(|_| unreadable())?;
    Ok(doc)
}

fn word<T: ReadTxn>(b: &MapRef, txn: &T, key: &str) -> Option<String> {
    match b.get(txn, key)? {
        Out::Any(Any::String(s)) => Some(s.to_string()),
        Out::YText(t) => Some(t.get_string(txn)),
        _ => None,
    }
}

fn is_check<T: ReadTxn>(b: &MapRef, txn: &T) -> bool {
    word(b, txn, "sys:flavour").as_deref() == Some("affine:list")
        && word(b, txn, "prop:type").as_deref() == Some("todo")
}

/// The checkboxes of a page's state, in the order they're read. One with no words isn't one yet.
pub fn checks(state: &[u8]) -> Result<Vec<Check>> {
    let doc = open(state)?;
    let txn = doc.transact();
    let Some(blocks) = txn.get_map("blocks") else {
        return Ok(Vec::new());
    };
    let block = |id: &str| match blocks.get(&txn, id) {
        Some(Out::YMap(b)) => Some(b),
        _ => None,
    };
    let mut next: Vec<String> = blocks
        .iter(&txn)
        .filter_map(|(id, b)| match b {
            Out::YMap(b) if word(&b, &txn, "sys:flavour").as_deref() == Some("affine:page") => {
                Some(id.to_string())
            }
            _ => None,
        })
        .collect();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    while let Some(id) = next.pop() {
        let Some(b) = block(&id).filter(|_| seen.insert(id.clone())) else {
            continue;
        };
        if is_check(&b, &txn) {
            let text = word(&b, &txn, "prop:text").unwrap_or_default();
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if !text.is_empty() {
                out.push(Check {
                    block: id.clone(),
                    text,
                    done: matches!(b.get(&txn, "prop:checked"), Some(Out::Any(Any::Bool(true)))),
                });
            }
        }
        if let Some(Out::YArray(kids)) = b.get(&txn, "sys:children") {
            let kids: Vec<String> = kids
                .iter(&txn)
                .filter_map(|k| match k {
                    Out::Any(Any::String(s)) => Some(s.to_string()),
                    _ => None,
                })
                .collect();
            next.extend(kids.into_iter().rev());
        }
    }
    Ok(out)
}

/// The state with one checkbox ticked, or not; None when it has no such checkbox.
pub fn ticked(state: &[u8], block: &str, done: bool) -> Result<Option<Vec<u8>>> {
    let doc = open(state)?;
    let blocks = doc.get_or_insert_map("blocks");
    let mut txn = doc.transact_mut();
    let Some(Out::YMap(b)) = blocks.get(&txn, block) else {
        return Ok(None);
    };
    if !is_check(&b, &txn) {
        return Ok(None);
    }
    b.insert(&mut txn, "prop:checked", done);
    Ok(Some(txn.encode_state_as_update_v1(&StateVector::default())))
}

type Read = HashMap<String, (f64, Arc<Vec<Check>>)>;
/// Pages as last read, by target and when they last changed: a page is opened again only once it's different.
static READ: LazyLock<Mutex<Read>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn state_of(st: &Store, target: &str) -> Result<Option<Vec<u8>>> {
    Ok(db::one(
        st,
        "SELECT state FROM pages WHERE target = ?",
        &[Py::Str(target.into())],
    )?
    .and_then(|r| match at(&r, "state") {
        Py::Bytes(b) if !b.is_empty() => Some(b.clone()),
        _ => None,
    }))
}

/// Every page with checkboxes, the latest changed first. One that can't be read is left out.
pub fn all(st: &Store) -> Result<Vec<Page>> {
    let mut out = Vec::new();
    let trashed = fusion_reads::pages::trashed(st)?;
    for r in db::all(
        st,
        "SELECT target, title, updated FROM pages WHERE state IS NOT NULL ORDER BY updated DESC, target",
        &[],
    )? {
        let target = at(&r, "target").to_str();
        if trashed.contains(&target) {
            continue;
        }
        let updated = pycompat::to_json(at(&r, "updated"))
            .as_f64()
            .unwrap_or_default();
        let known = READ
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&target)
            .filter(|(t, _)| *t == updated)
            .map(|(_, c)| Arc::clone(c));
        let checks = match known {
            Some(c) => c,
            None => {
                let c = Arc::new(
                    state_of(st, &target)?
                        .and_then(|s| checks(&s).ok())
                        .unwrap_or_default(),
                );
                READ.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(target.clone(), (updated, Arc::clone(&c)));
                c
            }
        };
        if !checks.is_empty() {
            out.push(Page {
                title: match at(&r, "title") {
                    Py::None => String::new(),
                    t => t.to_str(),
                },
                target,
                updated,
                checks,
            });
        }
    }
    Ok(out)
}

/// A checkbox ticked, or not, in its page as it is now.
pub fn tick(st: &Store, target: &str, block: &str, done: bool) -> Result<()> {
    let gone = || db::lookup_error("that box isn't on its page any more");
    // (what the page is now and what it becomes are one step: an editor's save in between isn't lost)
    st.with(|c| {
        let rows = c.all(
            "SELECT state FROM pages WHERE target = ?",
            &[Py::Str(target.into())],
        )?;
        let state = rows.first().and_then(|r| r.values.first());
        let Some(Py::Bytes(state)) = state else {
            return Err(gone());
        };
        let new = ticked(state, block, done)?.ok_or_else(gone)?;
        c.execute(
            "UPDATE pages SET state = ?, updated = ? WHERE target = ?",
            &[
                Py::Bytes(new),
                Py::Float(clock::time()),
                Py::Str(target.into()),
            ],
        )?;
        c.commit()
    })
}
