//! The Monitor page's routes (`/api/monitor…`): this machine's live processor, memory and graphics readings
//! (fusion_vitals::monitor, a reading every 2 s, or 10 at rest, the last 10 minutes kept in memory), the same from each node
//! over the node link, and the limits that raise an alert.
//!
//! Each reading also goes onto the event stream (`{"type": "monitor"}`), which the header's meter and the page
//! draw from; an alert goes as `{"type": "monitor.alert"}` and the web app shows it. The limits are kept in
//! `monitor.json` in Fusion's home.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_reads::api::{Api, Reply, Request};
use fusion_vitals::monitor::{self, Limits};
use pycompat::{Dict, Py};

pub const ROUTES: [&str; 3] = [
    "GET /api/monitor",
    "PUT /api/monitor/limits",
    "GET /api/monitor/nodes",
];

const FILE: &str = "monitor.json";

fn s(v: &str) -> Py {
    Py::Str(v.into())
}

fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

/// The limits saved in Fusion's home, else the defaults.
pub fn load(home: &Path) -> Limits {
    let Ok(text) = std::fs::read_to_string(path(home)) else {
        return Limits::default();
    };
    match pycompat::json_loads(&text) {
        Ok(Py::Dict(d)) => Limits::default().with(&d).unwrap_or_default(),
        _ => Limits::default(),
    }
}

fn save(home: &Path, limits: &Limits) -> std::io::Result<()> {
    let text = pycompat::json_dumps(&Py::Dict(limits.to_dict()), false)
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    let tmp = home.join(format!("{FILE}.part"));
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, path(home))
}

/// Start sampling, with the saved limits, each reading and alert onto the event stream.
pub fn start(api: &Arc<Api>) {
    let home = fusion_reads::api::home(api);
    let m = monitor::global();
    m.set_limits(load(&home));
    m.looking(Box::new(crate::units::fusion_reads::someone_listens));
    let weak = Arc::downgrade(api);
    m.on_sample(Box::new(move |sample: &Dict| {
        if let Some(api) = weak.upgrade() {
            let mut ev = Dict::new();
            ev.insert(s("type"), s("monitor"));
            ev.insert(s("sample"), Py::Dict(sample.clone()));
            api.publish(&Py::Dict(ev));
        }
    }));
    let weak = Arc::downgrade(api);
    m.on_alert(Box::new(move |alert: &Dict| {
        if let Some(text) = alert.get_str("text") {
            fusion_reads::logs::info(&format!("monitor: {}", text.to_str()));
        }
        if let Some(api) = weak.upgrade() {
            let mut ev = Dict::new();
            ev.insert(s("type"), s("monitor.alert"));
            ev.insert(s("alert"), Py::Dict(alert.clone()));
            api.publish(&Py::Dict(ev));
        }
    }));
}

fn since(req: &Request, key: &str) -> f64 {
    req.q(key)
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.0)
}

/// Every node's readings, asked at once (a node that doesn't answer in 4 s says why).
fn nodes(req: &Request) -> Py {
    let Some(api) = fusion_nodes::nodes_api::shared() else {
        return Py::List(Vec::new());
    };
    let peers = api.peers_now().unwrap_or_default();
    let asked: Vec<(Dict, String, f64)> = peers
        .into_iter()
        .map(|p| {
            let id = p.get_str("id").map(Py::to_str).unwrap_or_default();
            let after = since(req, &format!("since.{id}"));
            (p, id, after)
        })
        .filter(|(_, id, _)| !id.is_empty())
        .collect();
    let answers: Vec<Py> = std::thread::scope(|scope| {
        let handles: Vec<_> = asked
            .iter()
            .map(|(p, id, after)| {
                let api = api.clone();
                scope.spawn(move || {
                    let mut msg = Dict::new();
                    msg.insert(s("t"), s("vitals"));
                    msg.insert(s("since"), Py::Float(*after));
                    let mut row = Dict::new();
                    row.insert(s("id"), s(id));
                    row.insert(
                        s("name"),
                        p.get_str("name").cloned().unwrap_or_else(|| s(id)),
                    );
                    row.insert(
                        s("rented"),
                        Py::Bool(fusion_nodes::rented::row_is_rented(p)),
                    );
                    match api.ask_blocking(id, msg, 4.0) {
                        Ok(got) => {
                            for k in ["latest", "history", "alerts"] {
                                row.insert(s(k), got.get_str(k).cloned().unwrap_or(Py::None));
                            }
                            row.insert(s("ok"), Py::Bool(true));
                        }
                        Err(e) => {
                            let why = e.to_string();
                            let error = if why.contains("vitals") || why.contains("unknown") {
                                "This node runs an older Fusion without live charts. Update it to see them."
                                    .to_string()
                            } else {
                                format!("It didn't answer: {why}")
                            };
                            row.insert(s("ok"), Py::Bool(false));
                            row.insert(s("error"), s(&error));
                        }
                    }
                    Py::Dict(row)
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    Py::List(answers)
}

/// `/api/monitor…` (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let m = monitor::global();
    Some(Ok(match route {
        "GET /api/monitor" => {
            let mut view = m.view(since(req, "since"));
            view.insert(s("name"), s(&monitor::machine_name()));
            Reply::ok(Py::Dict(view))
        }
        "GET /api/monitor/nodes" => Reply::ok(nodes(req)),
        _ => {
            let body = req.json().unwrap_or_default();
            match m.limits().with(&body) {
                Some(limits) => {
                    let home = fusion_reads::api::home(api);
                    if let Err(e) = save(&home, &limits) {
                        return Some(Ok(fusion_reads::api::fail(
                            &format!("The limits weren't saved: {e}"),
                            500,
                        )));
                    }
                    m.set_limits(limits.clone());
                    Reply::ok(Py::Dict(limits.to_dict()))
                }
                None => fusion_reads::api::fail(
                    "Each limit is a share from 0 to 100 (0 turns it off), and the time is 0 to 3600 seconds.",
                    400,
                ),
            }
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_are_kept_in_the_home_and_bad_files_fall_back_to_the_defaults() {
        let home = std::env::current_dir()
            .unwrap_or_default()
            .join("target")
            .join("monitor-test-home");
        let _ = std::fs::create_dir_all(&home);
        let _ = std::fs::remove_file(path(&home));
        assert_eq!(load(&home), Limits::default());
        let l = Limits {
            cpu: 85.0,
            seconds: 30.0,
            ..Limits::default()
        };
        assert!(save(&home, &l).is_ok());
        assert_eq!(load(&home), l);
        let _ = std::fs::write(path(&home), "not json");
        assert_eq!(load(&home), Limits::default());
        let _ = std::fs::remove_dir_all(&home);
    }
}
