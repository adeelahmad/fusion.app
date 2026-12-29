//! What a thing is linked with, and linking two by hand (ADR-197), over HTTP: every page's Links, and the assistant.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::api::{Api, Reply, Request};
use crate::db::set;
use crate::links as L;
use crate::py::{dict, int, s};

pub const ROUTES: [&str; 3] = ["GET /api/links", "POST /api/links", "DELETE /api/links"];

pub fn handle(
    api: &Arc<Api>,
    st: &Arc<Store>,
    route: &str,
    req: &Request,
) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, st, route, req))
}

fn answer(api: &Arc<Api>, st: &Arc<Store>, route: &str, req: &Request) -> Result<Reply> {
    let out = match route {
        "GET /api/links" => L::of(st, req.q("of").unwrap_or(""))?,
        "POST /api/links" => changed(api, L::link(st, &req.json()?)?),
        _ => {
            let mut d = Dict::new();
            for k in ["a", "b"] {
                set(&mut d, k, s(req.q(k).unwrap_or("")));
            }
            changed(api, L::unlink(st, &d)?)
        }
    };
    Ok(Reply::ok(out))
}

/// Pages showing links hear that they changed.
fn changed(api: &Api, out: Py) -> Py {
    api.publish(&dict([
        ("type", s("links")),
        ("at", int(crate::graph::now() as i64)),
    ]));
    out
}
