//! What watched folders take, against the Python's answers (rust/tools/watchfilter_cases.py writes
//! watchfilter_cases.jsonl): explain() for each setting, folder option, path and size; which folder
//! patterns rclone can skip; which folders aren't entered; and select.Ignore's matches.

use fusion_config::{Env, Paths};
use fusion_reads::select::Ignore;
use fusion_reads::watchfilter::{FolderFilter, explain};
use pycompat::{Dict, Py};

fn settings(flags: &Py) -> fusion_config::Settings {
    let home = std::env::temp_dir().join("wf-rust-home");
    let _ = std::fs::create_dir_all(&home);
    let mut env = Env::default();
    env.set("PYTTS_HOME", &home.to_string_lossy());
    env.set("HOME", &std::env::var("HOME").unwrap_or_default());
    let paths = Paths::from_env(&env);
    match fusion_config::settings::load(flags, None, &paths, &env) {
        Ok((cfg, _)) => cfg,
        Err(e) => panic!("settings: {e:?}"),
    }
}

fn dict(v: Option<&Py>) -> Dict {
    match v {
        Some(Py::Dict(d)) => d.clone(),
        _ => Dict::new(),
    }
}

#[test]
#[ignore = "needs rust/tools/watchfilter_cases.py's file"]
fn watchfilter_against_python() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/watchfilter_cases.jsonl"
    ))
    .unwrap_or_default();
    assert!(
        !text.is_empty(),
        "run rust/tools/watchfilter_cases.py first"
    );
    let (mut n, mut bad) = (0, 0);
    let mut cache: Vec<(String, fusion_config::Settings)> = Vec::new();
    for line in text.lines() {
        let Ok(Py::Dict(case)) = pycompat::json_loads(line) else {
            panic!("a line that isn't a case: {line}");
        };
        n += 1;
        if let Some(Py::List(pats)) = case.get_str("patterns") {
            let pats: Vec<String> = pats.iter().map(Py::to_str).collect();
            let ig = Ignore::new(&pats).unwrap_or_default();
            let rel = case.get_str("rel").map(Py::to_str).unwrap_or_default();
            let is_dir = case.get_str("is_dir").is_some_and(Py::truthy);
            let abs = case.get_str("absolute").map(Py::to_str).unwrap_or_default();
            let want = case.get_str("match").is_some_and(Py::truthy);
            if ig.matches(&rel, is_dir, &abs) != want {
                bad += 1;
                eprintln!("Ignore {pats:?} {rel:?} dir={is_dir} abs={abs:?}: python {want}");
            }
            continue;
        }
        let flags = case
            .get_str("flags")
            .cloned()
            .unwrap_or(Py::Dict(Dict::new()));
        let key = pycompat::json_dumps(&flags, false).unwrap_or_default();
        if !cache.iter().any(|(k, _)| *k == key) {
            cache.push((key.clone(), settings(&flags)));
        }
        let cfg = &cache
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, c)| c.clone())
            .unwrap_or_else(|| settings(&flags));
        let options = dict(case.get_str("options"));
        if let Some(Py::List(want)) = case.get_str("excludes") {
            let f = FolderFilter::of(cfg, &options, &[]).unwrap_or_else(|e| panic!("{e:?}"));
            let got: Vec<Py> = f.rclone_excludes().into_iter().map(Py::Str).collect();
            if &got != want {
                bad += 1;
                eprintln!("excludes {flags:?} {options:?}: rust {got:?} python {want:?}");
            }
            for (d, skipped) in dict(case.get_str("dirs")).iter() {
                if f.dir_skipped(&d.to_str()) != skipped.truthy() {
                    bad += 1;
                    eprintln!("dir_skipped {flags:?} {options:?} {d:?}: python {skipped:?}");
                }
            }
            continue;
        }
        let rel = case.get_str("rel").map(Py::to_str).unwrap_or_default();
        let size = case.get_str("size").and_then(|v| match v {
            Py::Int(_) => pycompat::json_dumps(v, false).ok()?.parse::<i64>().ok(),
            _ => None,
        });
        let want = case.get_str("out").cloned().unwrap_or(Py::None);
        let got = match explain(cfg, &rel, size, &options) {
            Ok(d) => Py::Dict(d),
            Err(e) => Py::Str(format!("{}: {}", e.kind, e.message)),
        };
        if pycompat::json_dumps(&got, false) != pycompat::json_dumps(&want, false) {
            bad += 1;
            if bad < 20 {
                eprintln!(
                    "explain {flags:?} {options:?} {rel:?} {size:?}\n  rust   {got:?}\n  python {want:?}"
                );
            }
        }
    }
    eprintln!("{n} cases, {bad} differ");
    assert_eq!(bad, 0);
}
