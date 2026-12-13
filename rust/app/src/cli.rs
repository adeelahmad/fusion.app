//! The command line of the services this binary serves itself: `pytts api [--host H] [--port P] ...`
//! and `pytts ui ...` (as `fusion_cli::spelled` writes them out after argparse has read them). With no
//! arguments (how `rust-anything app replay` starts a build) it serves the recording's fixture on
//! `$PORT`. Every other command is the CLI crate's.
//!
//! The address and port are the original's: `--host` / `--port`, else the settings' `api_host` /
//! `api_port` (config.yml, `--config FILE`, PYTTS_API_PORT...), read by the Rust settings
//! (rust/config). `--config` and `--db` also go on to the original, which reads its settings too.

use std::ffi::OsString;

use fusion_config::settings::{self, Paths};
use fusion_config::{Env, PyError};
use pycompat::{Dict, Py};

use crate::original::Launch;

/// The API's port when neither `--port` nor `PORT` says (the original's `api_port` default).
const API_PORT: u16 = 8767;

#[derive(Debug, PartialEq)]
pub enum Mode {
    Api {
        host: String,
        port: u16,
        /// What a "port taken" message offers instead: `--port`, or `--api-port` under `pytts serve`.
        other_port: &'static str,
        launch: Launch,
        /// `--config` and `--db` as given (the units read the settings with them too).
        config: Option<String>,
        db: Option<String>,
    },
    /// `pytts ui`: the web app service (unit 11).
    Ui {
        host: String,
        port: u16,
        /// Where the API is: http://host:port, or unix:/path of its file socket.
        api: String,
    },
    /// `pytts ui --build`: npm in web/ (a source checkout), writing web/dist.
    UiBuild,
}

/// Why the command line can't run: the text, and the exit status (2 for a bad flag, as argparse;
/// 1 for a setting the original stops on).
#[derive(Debug, PartialEq)]
pub struct Failure {
    pub message: String,
    pub status: u8,
}

fn usage(message: String) -> Failure {
    Failure {
        message: format!("fusion: {message}"),
        status: 2,
    }
}

/// A settings error as the original reports it: SystemExit's text alone, anything else with its class.
fn settings_failure(e: PyError) -> Failure {
    let message = if e.kind == "SystemExit" {
        e.message
    } else {
        format!("fusion: {}: {}", e.kind, e.message)
    };
    Failure { message, status: 1 }
}

pub fn parse(args: &[OsString], env: &Env) -> Result<Mode, Failure> {
    let Some(first) = args.first() else {
        let port = match env.non_empty("PORT") {
            Some(p) => port_number(p).map_err(usage)?,
            None => API_PORT,
        };
        return Ok(Mode::Api {
            host: "127.0.0.1".into(),
            port,
            other_port: "--port",
            launch: Launch::Recording,
            config: None,
            db: None,
        });
    };
    if first == "ui" {
        return parse_ui(args, env);
    }
    if first != "api" {
        return Err(usage(format!(
            "fusion: {}: not a command (fusion --help lists them)",
            first.to_string_lossy()
        )));
    }
    let (mut host, mut port, mut config, mut db) = (None, None, None, None);
    let mut rest = Vec::new();
    let mut words = args[1..].iter();
    while let Some(word) = words.next() {
        let text = word.to_string_lossy();
        let (flag, inline) = match text.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (text.to_string(), None),
        };
        if !matches!(flag.as_str(), "--host" | "--port" | "--config" | "--db") {
            if flag != "--debug" {
                rest.push(word.clone());
            }
            continue;
        }
        let value = match inline {
            Some(v) => v,
            None => words
                .next()
                .map(|v| v.to_string_lossy().into_owned())
                .ok_or_else(|| usage(format!("{flag} needs a value")))?,
        };
        match flag.as_str() {
            "--host" => host = Some(value),
            "--port" => {
                port = Some(
                    value
                        .trim()
                        .parse::<u16>()
                        .map_err(|_| usage(format!("--port {value}: not a port")))?,
                )
            }
            "--config" => {
                rest.push(format!("--config={value}").into());
                config = Some(value);
            }
            _ => {
                rest.push(format!("--db={value}").into());
                db = Some(value);
            }
        }
    }
    // pytts api's own settings: `--db` as a flag, `--config` as the extra file
    let mut flags = Dict::new();
    flags.insert(Py::Str("db".into()), db.clone().map_or(Py::None, Py::Str));
    let paths = Paths::from_env(env);
    let (cfg, _) = settings::load(&Py::Dict(flags), config.as_deref(), &paths, env)
        .map_err(settings_failure)?;
    let host = host
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| cfg.get("api_host").to_str());
    let port = match port.filter(|&p| p != 0) {
        Some(p) => p,
        None => match cfg.get("api_port") {
            Py::Int(p) => {
                u16::try_from(p).map_err(|_| usage(format!("api_port {p}: not a port")))?
            }
            other => return Err(usage(format!("api_port {}: not a port", other.repr()))),
        },
    };
    let other_port = if env.non_empty("PYTTS_SUPERVISOR").is_some() {
        "--api-port"
    } else {
        "--port"
    };
    Ok(Mode::Api {
        host,
        port,
        other_port,
        launch: Launch::Python { rest },
        config,
        db,
    })
}

/// `pytts ui [--host H] [--port P] [--api URL] [--build] [--db F] [--config F] [--json]`, as
/// `fusion_cli::spelled` writes it out after argparse has read it (its help and errors are said there).
fn parse_ui(args: &[OsString], env: &Env) -> Result<Mode, Failure> {
    let pass = || {
        Err(usage(format!(
            "fusion ui: {} not understood (fusion ui --help)",
            args[1..]
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ")
        )))
    };
    let (mut host, mut port, mut api, mut build, mut config, mut db) =
        (None, None, None, false, None, None);
    let mut words = args[1..].iter();
    while let Some(word) = words.next() {
        let Some(text) = word.to_str() else {
            return pass();
        };
        let (flag, inline) = match text.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (text, None),
        };
        match flag {
            "--build" if inline.is_none() => build = true,
            "--json" | "--debug" if inline.is_none() => {}
            "--host" | "--port" | "--api" | "--db" | "--config" => {
                let value = match inline {
                    Some(v) => v,
                    None => match words.next().and_then(|v| v.to_str()) {
                        Some(v) if !v.starts_with('-') || v.len() == 1 => v.to_string(),
                        _ => return pass(),
                    },
                };
                match flag {
                    "--host" => host = Some(value),
                    "--port" => match value.trim().parse::<i64>() {
                        Ok(p) => port = Some(p),
                        Err(_) => return pass(),
                    },
                    "--api" => api = Some(value),
                    "--db" => db = Some(value),
                    _ => config = Some(value),
                }
            }
            _ => return pass(),
        }
    }
    let mut flags = Dict::new();
    flags.insert(Py::Str("db".into()), db.map_or(Py::None, Py::Str));
    let paths = Paths::from_env(env);
    let (cfg, _) = settings::load(&Py::Dict(flags), config.as_deref(), &paths, env)
        .map_err(settings_failure)?;
    if build {
        return Ok(Mode::UiBuild);
    }
    let host = host
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| cfg.get("web_host").to_str());
    let port = match port.filter(|&p| p != 0) {
        Some(p) => u16::try_from(p).map_err(|_| usage(format!("--port {p}: not a port")))?,
        None => match cfg.get("web_port") {
            Py::Int(p) => {
                u16::try_from(p).map_err(|_| usage(format!("web_port {p}: not a port")))?
            }
            other => return Err(usage(format!("web_port {}: not a port", other.repr()))),
        },
    };
    let api = match api.filter(|a| !a.is_empty()) {
        Some(a) => a,
        None => {
            let sock = fusion_cli::services::socket_url(&cfg, env).map_err(settings_failure)?;
            if sock.is_empty() {
                let h = cfg.get("api_host").to_str();
                let shown = if matches!(h.as_str(), "0.0.0.0" | "::" | "") {
                    "127.0.0.1".to_string()
                } else {
                    h
                };
                format!("http://{shown}:{}", cfg.get("api_port").to_str())
            } else {
                sock
            }
        }
    };
    Ok(Mode::Ui { host, port, api })
}

fn port_number(text: &str) -> Result<u16, String> {
    match text.trim().parse::<u16>() {
        Ok(p) if p > 0 => Ok(p),
        _ => Err(format!("{text} is not a port (1 to 65535)")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    /// The settings of an empty home, whatever this machine's are.
    fn env() -> Env {
        let mut env = Env::default();
        env.set("PYTTS_HOME", "/nonexistent/pytts-home");
        env.set("PYTTS_ROOT", "/nonexistent/pytts-root");
        env
    }

    #[test]
    fn api_flags_and_the_rest() {
        let mode = parse(
            &os(&[
                "api",
                "--port=9000",
                "--watch",
                "--host",
                "::1",
                "--db",
                "x.db",
            ]),
            &env(),
        )
        .unwrap();
        assert_eq!(
            mode,
            Mode::Api {
                host: "::1".into(),
                port: 9000,
                other_port: "--port",
                launch: Launch::Python {
                    rest: os(&["--watch", "--db=x.db"])
                },
                config: None,
                db: Some("x.db".into()),
            }
        );
    }

    #[test]
    fn the_port_comes_from_the_settings() {
        let mut e = env();
        e.set("PYTTS_API_PORT", "9123");
        e.set("PYTTS_API_HOST", "0.0.0.0");
        e.set("PYTTS_SUPERVISOR", "1");
        let Mode::Api {
            host,
            port,
            other_port,
            ..
        } = parse(&os(&["api", "--watch"]), &e).unwrap()
        else {
            panic!("served here")
        };
        assert_eq!(
            (host.as_str(), port, other_port),
            ("0.0.0.0", 9123, "--api-port")
        );
        e.set("PYTTS_API_PORT", "x");
        let failed = parse(&os(&["api"]), &e).unwrap_err();
        assert!(failed.message.starts_with("bad setting: ") && failed.status == 1);
    }

    #[test]
    fn nothing_goes_to_python() {
        let failed = parse(&os(&["transcribe", "a.wav"]), &env()).unwrap_err();
        assert_eq!(failed.status, 2);
        assert!(parse(&os(&["ui", "--debug", "--json"]), &env()).is_ok());
        assert_eq!(
            parse(&os(&["ui", "--bogus"]), &env()).unwrap_err().status,
            2
        );
    }

    #[test]
    fn bad_values_are_errors() {
        assert_eq!(
            parse(&os(&["api", "--port", "x"]), &env())
                .unwrap_err()
                .status,
            2
        );
        assert!(parse(&os(&["api", "--port"]), &env()).is_err());
    }
}
