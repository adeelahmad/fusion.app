//! The duplicates' routes (pytts/web/dedup_api.py): looking for them over the library, a search's results
//! or some collections (a job); two transcripts side by side; the AI's view of pairs (a job); hiding
//! copies, telling pairs apart, the hidden ones and putting them back.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use pycompat::Py;

use crate::api::{Api, Reply, Request};
use crate::dedup as D;
use crate::py::{dict, int, list, s};

pub const ROUTES: [&str; 8] = [
    "POST /api/dedup/scan",
    "POST /api/dedup/judge",
    "GET /api/dedup/compare",
    "POST /api/dedup/hide",
    "POST /api/dedup/distinct",
    "GET /api/dedup/hidden",
    "POST /api/dedup/undo",
    "GET /api/files/{id}/duplicate",
];

pub fn handle(
    api: &Arc<Api>,
    st: &Arc<Store>,
    route: &str,
    req: &Request,
) -> Option<Result<Reply>> {
    Some(match route {
        "POST /api/dedup/scan" => scan(api, st, req),
        "POST /api/dedup/judge" => judge(api, req),
        "GET /api/dedup/compare" => compare(st, req),
        "POST /api/dedup/hide" => hide(st, req),
        "POST /api/dedup/distinct" => distinct(st, req),
        "GET /api/dedup/hidden" => D::hidden(st).map(|rows| {
            Reply::ok(dict([(
                "hidden",
                list(rows.into_iter().map(Py::Dict).collect()),
            )]))
        }),
        "POST /api/dedup/undo" => undo(st, req),
        "GET /api/files/{id}/duplicate" => of(st, req),
        _ => return None,
    })
}

fn error(status: u16, message: &str) -> Reply {
    Reply::Json {
        status,
        body: dict([("error", s(message))]),
    }
}

fn compare(st: &Store, req: &Request) -> Result<Reply> {
    let ab = match (req.q("a"), req.q("b")) {
        (Some(a), Some(b)) => crate::api::to_int(a).and_then(|a| Ok((a, crate::api::to_int(b)?))),
        _ => Err(PyError::new("KeyError", "a")),
    };
    let Ok((a, b)) = ab else {
        return Ok(error(400, "a and b: two recordings' ids"));
    };
    match D::compare(st, a, b) {
        Ok(v) => Ok(Reply::ok(v)),
        Err(e) if e.kind == "LookupError" => Ok(error(404, &e.message)),
        Err(e) => Err(e),
    }
}

/// `d.get(k) or []`, iterated as Python iterates it (a dict gives its keys, a str its characters).
fn items_of(v: Option<&Py>) -> Result<Vec<Py>> {
    match v {
        None => Ok(Vec::new()),
        Some(v) if !v.truthy() => Ok(Vec::new()),
        Some(Py::List(x) | Py::Tuple(x)) => Ok(x.clone()),
        Some(Py::Dict(d)) => Ok(d.iter().map(|(k, _)| k.clone()).collect()),
        Some(Py::Str(t)) => Ok(t.chars().map(|c| s(c.to_string())).collect()),
        Some(other) => Err(PyError::new(
            "TypeError",
            format!("'{}' object is not iterable", other.type_name()),
        )),
    }
}

/// `{pairs: [{copy, keep, how?, score?}], by?: you|ai}`: each copy hidden as a duplicate of what's kept.
fn hide(st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let d = req.json()?;
    let parsed = (|| -> Result<Vec<(i64, i64, Py, Py)>> {
        let mut out = Vec::new();
        for p in items_of(d.get_str("pairs"))? {
            let Py::Dict(p) = p else {
                return Err(PyError::new("TypeError", "not a dict"));
            };
            let copy = p
                .get_str("copy")
                .ok_or_else(|| PyError::new("KeyError", "copy"))?;
            let keep = p
                .get_str("keep")
                .ok_or_else(|| PyError::new("KeyError", "keep"))?;
            out.push((
                crate::graph::int_of(copy)?,
                crate::graph::int_of(keep)?,
                p.get_str("how").cloned().unwrap_or(Py::None),
                p.get_str("score").cloned().unwrap_or(Py::None),
            ));
        }
        Ok(out)
    })();
    let Ok(pairs) = parsed else {
        return Ok(error(400, "pairs: [{copy, keep}]"));
    };
    let by = if matches!(d.get_str("by"), Some(Py::Str(b)) if b == "ai") {
        "ai"
    } else {
        "you"
    };
    let n = D::hide(st, &pairs, by)?;
    D::refresh(st);
    Ok(Reply::ok(dict([("hidden", int(n))])))
}

/// `p[i]` as Python indexes it.
fn index(p: &Py, i: usize) -> Result<Py> {
    match p {
        Py::List(x) | Py::Tuple(x) => x
            .get(i)
            .cloned()
            .ok_or_else(|| PyError::new("IndexError", "list index out of range")),
        Py::Str(t) => t
            .chars()
            .nth(i)
            .map(|c| s(c.to_string()))
            .ok_or_else(|| PyError::new("IndexError", "string index out of range")),
        Py::Dict(_) => Err(PyError::new("KeyError", i.to_string())),
        other => Err(PyError::new(
            "TypeError",
            format!("'{}' object is not subscriptable", other.type_name()),
        )),
    }
}

/// `{pairs: [[a, b]]}`: not duplicates (not asked about again).
fn distinct(st: &Store, req: &Request) -> Result<Reply> {
    let d = req.json()?;
    let mut pairs = Vec::new();
    let given = match items_of(d.get_str("pairs")) {
        Ok(v) => v,
        Err(_) => return Ok(error(400, "pairs: [[a, b]]")),
    };
    for p in given {
        let pair = index(&p, 0).and_then(|a| {
            Ok((
                crate::graph::int_of(&a)?,
                crate::graph::int_of(&index(&p, 1)?)?,
            ))
        });
        match pair {
            Ok(pair) => pairs.push(pair),
            Err(e) if e.kind == "KeyError" => return Err(e),
            Err(_) => return Ok(error(400, "pairs: [[a, b]]")),
        }
    }
    Ok(Reply::ok(dict([(
        "told_apart",
        int(D::tell_apart(st, &pairs)?),
    )])))
}

/// `{ids: [...]}` or `{all: true}`: hidden duplicates put back as they were.
fn undo(st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let d = req.json()?;
    let n = if d.get_str("all").is_some_and(Py::truthy) {
        D::undo(st, None)?
    } else {
        let ids = items_of(d.get_str("ids"))?
            .iter()
            .map(crate::graph::int_of)
            .collect::<Result<Vec<i64>>>()?;
        D::undo(st, Some(&ids))?
    };
    D::refresh(st);
    Ok(Reply::ok(dict([("put_back", int(n))])))
}

fn of(st: &Store, req: &Request) -> Result<Reply> {
    let Ok(mid) = crate::api::to_int(req.param("id")) else {
        return Ok(error(404, "no such recording"));
    };
    Ok(Reply::ok(dict([(
        "duplicate",
        D::of(st, mid)?.map_or(Py::None, Py::Dict),
    )])))
}

/// `n` with thousands set apart by commas (Python's `{n:,}`).
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// None: the whole library; else the recordings of a search (`{query: {...}}`) or of collections.
fn scope_ids(st: &Arc<Store>, d: &pycompat::Dict) -> Result<Option<Vec<i64>>> {
    let scope = match d.get_str("scope") {
        Some(v) if v.truthy() => v.to_str(),
        _ => "library".into(),
    };
    match scope.as_str() {
        "library" => Ok(None),
        "search" => {
            let query = match d.get_str("query") {
                Some(v) if v.truthy() => v.clone(),
                _ => Py::Dict(pycompat::Dict::new()),
            };
            let mut data = pycompat::Dict::new();
            data.insert(s("query"), query);
            Ok(Some(crate::archive_api::ids_of(st, &data, 50000)?))
        }
        "collections" => {
            let mut ids: Vec<i64> = Vec::new();
            for c in items_of(d.get_str("collections"))? {
                let cid = crate::collect::resolve(st, &c)?;
                ids.extend(crate::collect::member_ids(st, cid)?);
            }
            ids.sort_unstable();
            ids.dedup();
            Ok(Some(ids))
        }
        _ => Err(PyError::new(
            "ValueError",
            "scope: library, search (with query) or collections (with collections)",
        )),
    }
}

/// `float(d.get(k) or default)`.
fn threshold(d: &pycompat::Dict, k: &str, default: &Py) -> Result<f64> {
    let v = match d.get_str(k) {
        Some(v) if v.truthy() => v.clone(),
        _ => default.clone(),
    };
    crate::py::py_float(&v).map_err(|e| PyError::new("ValueError", e))
}

/// `{scope: library|search|collections, query?, collections?, same?, review?}`: a job; its result is what
/// dedup's scan finds.
fn scan(api: &Arc<Api>, st: &Arc<Store>, req: &Request) -> Result<Reply> {
    let d = req.json()?;
    let cfg = api.cfg()?;
    let (Ok(same), Ok(review)) = (
        threshold(&d, "same", cfg.get("dedup_same")),
        threshold(&d, "review", cfg.get("dedup_review")),
    ) else {
        return Ok(error(400, "same and review are numbers from 0 to 1"));
    };
    if !(0.0 < review && review <= same && same <= 1.0) {
        return Ok(error(
            400,
            "review (ask me from) is at most same (duplicates from), both from 0 to 1",
        ));
    }
    let ids = match scope_ids(st, &d) {
        Ok(ids) => ids,
        Err(e) if matches!(e.kind, "ValueError" | "LookupError" | "KeyError") => {
            return Ok(error(400, &e.message));
        }
        Err(e) => return Err(e),
    };
    let scope = match d.get_str("scope") {
        Some(v) if v.truthy() => v.to_str(),
        _ => "library".into(),
    };
    let place = match scope.as_str() {
        "library" => "the whole library",
        "search" => "these search results",
        "collections" => "these collections",
        _ => "",
    }
    .to_string();
    let title = format!("Looking for duplicates in {place}");
    let api2 = Arc::clone(api);
    let work: crate::jobs::Work = Arc::new(move |job| {
        let st = api2.store()?;
        let note = |m: &str| job.add(dict([("type", s("note")), ("text", s(m))]));
        let progress = |done: usize, total: usize| {
            job.add(dict([
                ("type", s("progress")),
                ("done", int(i64::try_from(done).unwrap_or(i64::MAX))),
                ("total", int(i64::try_from(total).unwrap_or(i64::MAX))),
                (
                    "text",
                    s(format!(
                        "{} of {} pairs compared",
                        grouped(done),
                        grouped(total)
                    )),
                ),
            ]));
        };
        let mut out = D::scan(&st, ids.as_deref(), same, review, &note, &progress)?;
        crate::py::set(&mut out, "scope", s(scope.as_str()));
        let copies = crate::py::py_int(crate::py::get_or_none(&out, "copies")).unwrap_or(0);
        let maybe = match crate::py::get_or_none(&out, "maybe") {
            Py::List(v) => v.len(),
            _ => 0,
        };
        if (copies != 0 || maybe != 0)
            && let Some(n) = crate::notify::get(&api2)
        {
            let title = format!("Duplicates in {place}: {copies} copies, {maybe} to look at");
            let render = |_n: i64, _d: &pycompat::Dict| {
                (
                    title.clone(),
                    String::new(),
                    Some("/duplicates".to_string()),
                )
            };
            let mut data = pycompat::Dict::new();
            data.insert(s("names"), list(vec![s(title.as_str())]));
            n.add(
                "duplicates",
                &format!("duplicates:{title}"),
                &render,
                data,
                crate::notify::More::default(),
            );
        }
        Ok(out)
    });
    let job = crate::jobs::new_job(api, "dedup", &title, work);
    Ok(Reply::Json {
        status: 202,
        body: dict([("job", s(job.id.as_str()))]),
    })
}

/// `{pairs: [[a, b], ...]}`: a job asking the AI about each; its result `{verdicts: [...], failed: [...]}`.
fn judge(api: &Arc<Api>, req: &Request) -> Result<Reply> {
    let d = req.json()?;
    let mut pairs: Vec<(i64, i64)> = Vec::new();
    for p in items_of(d.get_str("pairs"))? {
        if let Py::List(x) | Py::Tuple(x) = &p
            && x.len() == 2
        {
            pairs.push((crate::graph::int_of(&x[0])?, crate::graph::int_of(&x[1])?));
        }
    }
    if pairs.is_empty() {
        return Ok(error(400, "pairs: [[a, b], ...]"));
    }
    let client = crate::llm::Client::from_settings(&*api.cfg()?)?;
    let problem = client.problem();
    if !problem.is_empty() {
        return Ok(error(
            409,
            &format!("AI isn't set up: {problem} (Settings)"),
        ));
    }
    let api2 = Arc::clone(api);
    let n = pairs.len();
    let work: crate::jobs::Work = Arc::new(move |job| {
        let st = api2.store()?;
        let mut client = crate::llm::Client::from_settings(&*api2.cfg()?)?;
        let (mut verdicts, mut failed) = (Vec::new(), Vec::new());
        for (i, (a, b)) in pairs.iter().enumerate() {
            match D::compare(&st, *a, *b).and_then(|pair| D::judge(&mut client, &pair)) {
                Ok(v) => verdicts.push(v),
                Err(e) => {
                    let text: String = format!("{}: {}", e.kind, e.message)
                        .chars()
                        .take(300)
                        .collect();
                    failed.push(dict([("a", int(*a)), ("b", int(*b)), ("error", s(text))]));
                }
            }
            job.add(dict([
                ("type", s("progress")),
                ("done", int(i64::try_from(i + 1).unwrap_or(i64::MAX))),
                ("total", int(i64::try_from(pairs.len()).unwrap_or(i64::MAX))),
                ("text", s(format!("{} of {} pairs", i + 1, pairs.len()))),
            ]));
        }
        if verdicts.is_empty()
            && let Some(first) = failed.first()
        {
            return Err(PyError::new(
                "RuntimeError",
                crate::py::get_or_none(first, "error").to_str(),
            ));
        }
        Ok(dict([
            ("verdicts", list(verdicts)),
            ("failed", list(failed)),
        ]))
    });
    let job = crate::jobs::new_job(
        api,
        "ai",
        &format!(
            "The AI on {n} possible duplicate{}",
            if n == 1 { "" } else { "s" }
        ),
        work,
    );
    Ok(Reply::Json {
        status: 202,
        body: dict([("job", s(job.id.as_str()))]),
    })
}
