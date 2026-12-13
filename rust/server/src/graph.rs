//! What pytts/web/graph_api.py answers from the server's memory (the DBpedia cache, the AI client, the jobs):
//! the graph's status, what it's reading, the stop words set.

use std::sync::Arc;

use fusion_config::{Result, settings as S};
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use fusion_reads::graph as G;
use fusion_reads::py::{get_or_none as at, int, list, s};
use pycompat::{Dict, Py};

fn status(api: &Api) -> Result<Reply> {
    let cfg = api.cfg()?;
    let st = api.store()?;
    let mut out = G::status(&st)?;
    if let Ok(dbp) = fusion_reads::dbpedia::DBpedia::new(&cfg)
        && let Ok(c) = dbp.counts()
    {
        out.insert(s("dbpedia"), c);
    }
    out.insert(
        s("auto"),
        Py::Bool(!matches!(cfg.get("graph_auto"), Py::Bool(false))),
    );
    let mode = match cfg.get("graph_dbpedia") {
        Py::None => s("names"),
        v => v.clone(),
    };
    out.insert(s("dbpedia_mode"), mode);
    let ai = fusion_reads::llm::Client::from_settings(&cfg).is_ok_and(|c| c.problem().is_empty());
    out.insert(s("ai"), Py::Bool(ai));
    Ok(Reply::ok(Py::Dict(out)))
}

/// What the graph is reading: the jobs reading recordings now, the recordings waiting to be read (new, or
/// changed since), the ones that failed (with why) and the last ones read (what each added).
fn reading(api: &Api, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    G::ensure(&st)?;
    let n = req.int_query("limit", 20)?.clamp(1, 100);
    let named = |rows: Vec<Dict>| -> Vec<Py> {
        rows.into_iter()
            .map(|mut r| {
                let name = r
                    .get_str("name")
                    .filter(|v| v.truthy())
                    .map(Py::to_str)
                    .unwrap_or_default();
                r.insert(s("name"), s(G::stem(&name)));
                Py::Dict(r)
            })
            .collect()
    };
    let waiting = db::all(
        &st,
        "SELECT m.id AS media_id, COALESCE(m.title, m.name) AS name, m.dated, k.media_id IS NOT NULL AS changed FROM \
         media m JOIN results r ON r.media_id = m.id LEFT JOIN kg_files k ON k.media_id = m.id WHERE r.kind IN ('ok', \
         'english') AND (k.media_id IS NULL OR k.dirty = 1) ORDER BY m.dated DESC LIMIT ?",
        &[int(n)],
    )?;
    let failed = db::all(
        &st,
        "SELECT k.media_id, COALESCE(m.title, m.name) AS name, k.error, k.built FROM kg_files k JOIN media m ON m.id = \
         k.media_id WHERE k.error IS NOT NULL ORDER BY k.built DESC LIMIT ?",
        &[int(n)],
    )?;
    let done = db::all(
        &st,
        "SELECT k.media_id, COALESCE(m.title, m.name) AS name, k.built, k.entities, k.relations, k.refined FROM \
         kg_files k JOIN media m ON m.id = k.media_id WHERE k.error IS NULL AND k.built IS NOT NULL ORDER BY k.built \
         DESC LIMIT 5",
        &[],
    )?;
    let counts = db::one(
        &st,
        "SELECT (SELECT COUNT(*) FROM media m JOIN results r ON r.media_id = m.id LEFT JOIN kg_files k ON k.media_id = \
         m.id WHERE r.kind IN ('ok', 'english') AND (k.media_id IS NULL OR k.dirty = 1)) AS waiting_n, (SELECT \
         COUNT(*) FROM kg_files WHERE error IS NOT NULL) AS failed_n",
        &[],
    )?
    .unwrap_or_default();
    let mut jobs: Vec<Py> = match fusion_reads::jobs::listing() {
        Py::List(v) => v
            .into_iter()
            .filter(|j| {
                at(j, "kind").to_str() == "graph"
                    && matches!(at(j, "status").to_str().as_str(), "running" | "queued")
            })
            .collect(),
        _ => Vec::new(),
    };
    jobs.truncate(10);
    let mut out = Dict::new();
    out.insert(s("running"), list(jobs));
    out.insert(s("waiting"), list(named(waiting)));
    out.insert(s("failed"), list(named(failed)));
    out.insert(s("done"), list(named(done)));
    for (k, v) in counts.iter() {
        out.insert(k.clone(), v.clone());
    }
    Ok(Reply::ok(Py::Dict(out)))
}

fn set_stopwords(api: &Api, req: &Request) -> Result<Reply> {
    let cfg = api.cfg()?;
    let d = req.json()?;
    let values = fusion_reads::stopwords::changes(
        &cfg,
        d.get_str("add"),
        d.get_str("keep"),
        d.get_str("use"),
        d.get_str("leave_out"),
        d.get_str("count"),
    );
    let values = Py::Dict(values);
    S::check(&values, api.config_path(), &api.paths, &api.env)?;
    S::set_config_values(&values, &api.paths)?;
    let cfg = api.cfg()?;
    fusion_reads::stopwords::configure(&cfg);
    let st = api.store()?;
    db::exec(&st, "UPDATE kg_files SET dirty = 1", &[])?; // names the graph picks out change with them
    db::commit(&st)?;
    Ok(Reply::ok(fusion_reads::stopwords::view(&cfg)))
}

pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    Some(match route {
        "GET /api/graph/status" => status(api),
        "GET /api/graph/reading" => reading(api, req),
        "PUT /api/stopwords" => set_stopwords(api, req),
        _ => return None,
    })
}
