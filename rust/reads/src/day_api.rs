//! The day page (ADR-099) over HTTP: `GET /api/day?date=YYYY-MM-DD` (this computer's time zone), or
//! `?from=&to=` in epoch seconds when the page knows the person's own day.

use fusion_catalogue::Store;
use fusion_config::Result;

use crate::api::{Reply, Request};

pub const ROUTES: [&str; 1] = ["GET /api/day"];

pub fn handle(st: &Store, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(st, req))
}

fn seconds(req: &Request, k: &str) -> Result<Option<f64>> {
    match req.q_given(k) {
        None => Ok(None),
        Some(v) => v
            .trim()
            .parse::<f64>()
            .map(Some)
            .map_err(|_| crate::db::value_error(format!("{k} is a time in seconds since 1970"))),
    }
}

fn answer(st: &Store, req: &Request) -> Result<Reply> {
    let (from, to) = match (seconds(req, "from")?, seconds(req, "to")?) {
        (Some(a), Some(b)) => (a, b),
        _ => match req.q_given("date") {
            Some(d) => crate::day::bounds(st, d)?,
            None => {
                let today = crate::db::scalar(st, "SELECT date('now', 'localtime')", &[])?;
                crate::day::bounds(st, &today.to_str())?
            }
        },
    };
    Ok(Reply::ok(crate::day::day(st, from, to)?))
}
