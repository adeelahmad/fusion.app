//! `fusion sources`: what each watched folder takes in and which flows run on it (ADR-060), from the command line.
//! The same options the web app's folder settings and `PATCH /api/watch/{id}` change.

use std::process::ExitCode;
use std::sync::Arc;

use fusion_config::env::Env;
use fusion_config::settings::{self, Paths};
use fusion_reads::sources::{self as SRC, SourceRules};
use pycompat::{Dict, Py};

fn usage() -> ExitCode {
    eprintln!(
        "usage: fusion sources [<folder or id> [--kinds K,K|all] [--flow ID=on|off|default]...]\n  \
         (nothing)                     each watched folder, the kinds it takes and its flows\n  \
         --kinds audio,video           take only these kinds ({}); all: what it took before\n  \
         --flow video-frames=off       keep a flow off this folder's files (on, or default: the flow's own)\n  \
         --flow transcription=off      catalogue its recordings without transcribing them",
        SRC::KINDS.join(", ")
    );
    ExitCode::from(2)
}

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("fusion sources: {msg}");
    ExitCode::FAILURE
}

/// What the command asks for: the folder, then its changes.
#[derive(Debug, Default, PartialEq)]
struct Ask {
    folder: Option<String>,
    kinds: Option<Vec<String>>,
    /// (flow id, Some(on) or None for the flow's own default)
    flows: Vec<(String, Option<bool>)>,
}

fn parse(words: &[String]) -> Option<Ask> {
    let mut ask = Ask::default();
    let mut it = words.iter();
    while let Some(w) = it.next() {
        let (flag, inline) = match w.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (w.as_str(), None),
        };
        match flag {
            "--kinds" => {
                let v = inline.or_else(|| it.next().cloned())?;
                ask.kinds = Some(if v.trim() == "all" {
                    Vec::new()
                } else {
                    v.split(',')
                        .map(|k| k.trim().to_lowercase())
                        .filter(|k| !k.is_empty())
                        .collect()
                });
            }
            "--flow" => {
                let v = inline.or_else(|| it.next().cloned())?;
                let (id, state) = v.split_once('=')?;
                let state = match state.trim() {
                    "on" | "true" => Some(true),
                    "off" | "false" => Some(false),
                    "default" => None,
                    _ => return None,
                };
                ask.flows.push((id.trim().to_string(), state));
            }
            f if f.starts_with('-') => return None,
            _ if ask.folder.is_none() => ask.folder = Some(w.clone()),
            _ => return None,
        }
    }
    if ask.folder.is_none() && (ask.kinds.is_some() || !ask.flows.is_empty()) {
        return None;
    }
    Some(ask)
}

/// The folder's options with the asked changes, checked.
fn changed(options: &Dict, ask: &Ask) -> fusion_config::Result<Dict> {
    let mut out = options.clone();
    let mut rules = SourceRules::from_options(options);
    if let Some(k) = &ask.kinds {
        rules.kinds = k.clone();
    }
    for (id, state) in &ask.flows {
        match state {
            Some(on) => {
                rules.flows.insert(id.clone(), *on);
            }
            None => {
                rules.flows.remove(id);
            }
        }
    }
    out.remove_str("kinds");
    out.remove_str("flows");
    for (k, v) in rules.to_options().iter() {
        out.insert(k.clone(), v.clone());
    }
    // (an unknown kind is refused here, with the list)
    if let Some(k) = &ask.kinds {
        out.insert(
            Py::Str("kinds".into()),
            Py::List(k.iter().map(|x| Py::Str(x.clone())).collect()),
        );
    }
    SRC::clean(&mut out)?;
    Ok(out)
}

pub fn command(words: &[String]) -> ExitCode {
    let Some(ask) = parse(words) else {
        return usage();
    };
    let env = Env::process();
    let paths = Paths::from_env(&env);
    let cfg = match settings::load(&Py::Dict(Dict::new()), None, &paths, &env) {
        Ok((c, _)) => c,
        Err(e) => return fail(e.message),
    };
    if !cfg.get("db").truthy() {
        return fail("watched folders need the catalogue (db is off)");
    }
    let st = match fusion_catalogue::Store::new(&cfg.get("db").to_str()).and_then(|s| s.open()) {
        Ok(s) => Arc::new(s),
        Err(e) => return fail(e.message),
    };
    let went = run(&st, &ask, &env);
    let _ = st.close();
    match went {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(e.message),
    }
}

fn run(st: &Arc<fusion_catalogue::Store>, ask: &Ask, env: &Env) -> fusion_config::Result<()> {
    let folders = fusion_reads::catalog::watches(st)?;
    let Some(want) = &ask.folder else {
        if folders.is_empty() {
            println!("no folders watched (fusion watch --add DIR)");
        }
        for f in &folders {
            println!(
                "{:3} {}  {}",
                f.get_str("id").map(Py::to_str).unwrap_or_default(),
                f.get_str("path").map(Py::to_str).unwrap_or_default(),
                SRC::rules_of(f).describe()
            );
        }
        return Ok(());
    };
    let full = fusion_config::path::expanduser(want, env);
    let full = fusion_config::path::resolve(&full).unwrap_or(full);
    let Some(f) = folders.iter().find(|f| {
        let id = f.get_str("id").map(Py::to_str).unwrap_or_default();
        let path = f.get_str("path").map(Py::to_str).unwrap_or_default();
        id == *want || path == *want || path == full
    }) else {
        return Err(fusion_config::PyError::new(
            "KeyError",
            format!("{want} isn't a watched folder (fusion sources lists them)"),
        ));
    };
    if ask.kinds.is_some() || !ask.flows.is_empty() {
        let options = match f.get_str("options") {
            Some(Py::Dict(o)) => o.clone(),
            _ => Dict::new(),
        };
        let opts = changed(&options, ask)?;
        let id = fusion_reads::db::i(f.get_str("id").unwrap_or(&Py::None)).unwrap_or(0);
        let mut fields = Dict::new();
        fields.insert(Py::Str("options".into()), Py::Dict(opts.clone()));
        fusion_reads::catalog::set_watch(st, id, &fields)?;
        println!(
            "{}  {}  (the running app takes it at its next look)",
            f.get_str("path").map(Py::to_str).unwrap_or_default(),
            SRC::rules_of(&{
                let mut g = f.clone();
                g.insert(Py::Str("options".into()), Py::Dict(opts));
                g
            })
            .describe()
        );
    } else {
        println!(
            "{}  {}",
            f.get_str("path").map(Py::to_str).unwrap_or_default(),
            SRC::rules_of(f).describe()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_string()).collect()
    }

    #[test]
    fn reads_what_is_asked() {
        assert_eq!(parse(&[]), Some(Ask::default()));
        let a = parse(&w(&[
            "3",
            "--kinds",
            "Audio,video",
            "--flow",
            "video-frames=off",
            "--flow=transcription=default",
        ]));
        assert_eq!(
            a,
            Some(Ask {
                folder: Some("3".into()),
                kinds: Some(w(&["audio", "video"])),
                flows: vec![
                    ("video-frames".into(), Some(false)),
                    ("transcription".into(), None)
                ],
            })
        );
        assert_eq!(
            parse(&w(&["x", "--kinds=all"])).and_then(|a| a.kinds),
            Some(Vec::new())
        );
        assert_eq!(parse(&w(&["--kinds", "audio"])), None);
        assert_eq!(parse(&w(&["x", "--flow", "a=maybe"])), None);
        assert_eq!(parse(&w(&["x", "--bogus"])), None);
    }

    #[test]
    fn changes_keep_the_rest() -> fusion_config::Result<()> {
        let mut o = Dict::new();
        o.insert(
            Py::Str("only".into()),
            Py::List(vec![Py::Str("*.mp4".into())]),
        );
        o.insert(
            Py::Str("flows".into()),
            pycompat::from_json(&serde_json::json!({"picture-facts": false})),
        );
        let ask = parse(&w(&[
            "x",
            "--kinds",
            "video",
            "--flow",
            "video-frames=off",
            "--flow",
            "picture-facts=default",
        ]))
        .unwrap_or_default();
        let out = changed(&o, &ask)?;
        let r = SourceRules::from_options(&out);
        assert_eq!(r.kinds, ["video"]);
        assert_eq!(r.runs("video-frames"), Some(false));
        assert_eq!(r.runs("picture-facts"), None);
        assert!(out.get_str("only").is_some());
        let bad = parse(&w(&["x", "--kinds", "films"])).unwrap_or_default();
        assert!(changed(&o, &bad).is_err());
        Ok(())
    }
}
