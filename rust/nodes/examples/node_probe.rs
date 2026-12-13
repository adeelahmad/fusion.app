//! The Rust side of rust/tools/nodes_parity.py: one replication step on a catalogue, as a command.
//!
//!   node_probe ensure <db>
//!   node_probe publish <db> <self_id>
//!   node_probe serve <db> <home> <port> [inbox]   (until stdin closes; prints "ready <port>")
//!   node_probe send <db> <home>                   (what's queued in node_sends, sent once)
//!   node_probe service-files <home> <root>        (the systemd unit and launchd plist, as JSON)
//!   node_probe sync <db> <home> <peer_id>     (one sync with that node; prints the result as JSON)

use std::io::Read;
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{Env, Paths, Result};
use fusion_nodes::nodes::{self, Ctx, NodeService};
use fusion_nodes::{peer, replicate};
use pycompat::{Dict, Py};

fn ctx(home: &str, port: Option<i64>, inbox: Option<&str>) -> Result<Ctx> {
    let mut env = Env::process();
    env.set("PYTTS_HOME", home);
    let paths = Paths::from_env(&env);
    let mut flags = Dict::new();
    flags.insert(Py::Str("graph_auto".into()), Py::Bool(false));
    if let Some(p) = port {
        flags.insert(Py::Str("node_port".into()), Py::Int(p.into()));
        flags.insert(Py::Str("node_host".into()), Py::Str("127.0.0.1".into()));
    }
    if let Some(i) = inbox {
        flags.insert(Py::Str("node_inbox".into()), Py::Str(i.into()));
    }
    let (cfg, _) = fusion_config::settings::load(&Py::Dict(flags), None, &paths, &env)?;
    Ok(Ctx { cfg, env, paths })
}

async fn go(args: Vec<String>) -> Result<String> {
    let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
    if arg(1) == "service-files" {
        let place = fusion_nodes::service::Place {
            root: arg(3).into(),
            home: arg(2).into(),
            env: Env::process(),
        };
        return peer::wire_json(&fusion_nodes::service::describe(&place, true));
    }
    let store = Arc::new(Store::new(&arg(2))?.open()?);
    match arg(1).as_str() {
        "ensure" => {
            let st = store.clone();
            replicate::blocking(move || replicate::ensure(&st)).await?;
            Ok("ok".into())
        }
        "publish" => {
            let (st, me) = (store.clone(), arg(3));
            let made =
                replicate::blocking(move || replicate::publish(&st, &me, 5000, None)).await?;
            Ok(made.to_string())
        }
        "serve" => {
            let port: i64 = arg(4).parse().unwrap_or(0);
            let inbox = args.get(5).map(String::as_str);
            let svc = NodeService::new(
                ctx(&arg(3), Some(port), inbox)?,
                store,
                Arc::new(|m: &str| eprintln!("{m}")),
                None,
                None,
            )?;
            svc.listen().await;
            println!("ready {}", svc.port());
            tokio::task::spawn_blocking(|| {
                let mut sink = Vec::new();
                let _ = std::io::stdin().read_to_end(&mut sink);
            })
            .await
            .ok();
            svc.stop().await;
            Ok(String::new())
        }
        "sync" => {
            let svc = NodeService::new(
                ctx(&arg(3), None, None)?,
                store.clone(),
                Arc::new(|m: &str| eprintln!("{m}")),
                None,
                None,
            )?;
            let st = store.clone();
            let all = replicate::blocking(move || nodes::peers(&st)).await?;
            let Some(p) = all
                .into_iter()
                .find(|p| p.get_str("id").map(Py::to_str) == Some(arg(4)))
            else {
                return Ok("no such node".into());
            };
            let out = svc.sync_peer(&p).await?;
            peer::wire_json(&Py::Dict(out))
        }
        "send" => {
            let svc = NodeService::new(
                ctx(&arg(3), None, None)?,
                store.clone(),
                Arc::new(|m: &str| eprintln!("{m}")),
                None,
                None,
            )?;
            let get: fusion_nodes::sends::GetNodes = Arc::new(move || {
                let svc = svc.clone();
                Box::pin(async move {
                    Ok(Arc::new(nodes::ForSender(svc)) as Arc<dyn fusion_nodes::sends::Nodes>)
                })
            });
            let sender = fusion_nodes::sends::Sender::new(
                store.clone(),
                get,
                Arc::new(|m: &str| eprintln!("{m}")),
                120.0,
            );
            let st = store.clone();
            let rows = replicate::blocking(move || fusion_nodes::sends::pending(&st, 100)).await?;
            let out = sender.send_all(rows).await;
            peer::wire_json(&Py::Dict(out))
        }
        other => Ok(format!("unknown command {other}")),
    }
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    match go(args).await {
        Ok(out) => println!("{out}"),
        Err(e) => {
            println!("{}", peer::described(&e));
            std::process::exit(1);
        }
    }
}
