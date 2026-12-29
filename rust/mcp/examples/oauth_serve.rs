//! Fusion's MCP server with OAuth (ADR-077), alone on a port, for trying a real MCP client against it (the
//! official SDK's OAuth flow, `rust/tools/mcp_oauth_client/`): `cargo run --example oauth_serve -- <port> <home>`.
//! The MCP token is `mcptok`; the tools reach no app (their calls fail, listing them works). Never a real
//! home. While `<home>/allow` exists, every request is allowed, as the owner's Allow in Settings does.

use std::sync::Arc;

use fusion_mcp::{app_api::AppApi, oauth, server, tools};

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let port: u16 = args.next().and_then(|p| p.parse().ok()).unwrap_or(18960);
    let Some(home) = args.next().map(std::path::PathBuf::from) else {
        eprintln!("usage: oauth_serve <port> <home folder of its own>");
        std::process::exit(2);
    };
    if std::fs::create_dir_all(&home).is_err()
        || std::fs::write(home.join("web.token"), "apptok\n").is_err()
    {
        eprintln!("can't write in {}", home.display());
        std::process::exit(1);
    }
    let gate = Arc::new(server::Gate::default());
    gate.set_token("mcptok");
    let o = oauth::OAuth::new(
        home.clone(),
        "http://127.0.0.1:8765/settings".into(),
        oauth::https_fetch(),
        Arc::new(|line: &str| eprintln!("{line}")),
    );
    gate.set_oauth(Some(o.clone()));
    let api = match AppApi::new("http://127.0.0.1:9", home.join("web.token")) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let tools = tools::Tools::new(api, "1", None);
    match server::start(port, gate, tools).await {
        Ok(_running) => {
            eprintln!("listening on http://127.0.0.1:{port}/mcp");
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                if !home.join("allow").exists() {
                    continue;
                }
                for r in o.view()["requests"].as_array().into_iter().flatten() {
                    if let Err(e) = o.answer(r["id"].as_str().unwrap_or(""), true) {
                        eprintln!("{e}");
                    }
                }
            }
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
