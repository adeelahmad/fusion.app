//! `pytts repair` (commands.py): a recording's garbled lines listed, or (`--fix`) cleaned and heard again,
//! each changed only when its new words read clearly better. The work is the server's (rust/server's
//! repair.rs, which the web app's Repair runs as a job); here it reports its progress on stderr.

use std::sync::Arc;

use fusion_reads::api::Api;
use pycompat::argparse::{Kind, Opts};
use pycompat::{Dict, Py};

use crate::common::{self as C, Ctx, Done, Fail, arg, s, text};

fn get<'a>(d: &'a Py, k: &str) -> &'a Py {
    fusion_reads::py::get_or_none(d, k)
}

/// `x[:n]` of a str (by characters).
fn head(v: &Py, n: usize) -> Py {
    match v {
        Py::Str(t) => Py::Str(t.chars().take(n).collect()),
        other => other.clone(),
    }
}

/// Python's `repr()` of a value cut to its first n characters.
fn repr_head(v: &Py, n: usize) -> String {
    match head(v, n) {
        Py::Str(t) => pycompat::str_repr(&t),
        other => other.repr(),
    }
}

fn tools_text(t: &Py) -> String {
    let mut lines = Vec::new();
    if let Py::Dict(d) = t {
        for (k, v) in d.iter() {
            let k = k.to_str();
            if k == "custom" {
                continue;
            }
            let path = get(v, "path");
            let shown = if path.truthy() {
                format!("here: {}", path.to_str())
            } else {
                format!("not here: {}", get(v, "install").to_str())
            };
            lines.push(format!("{k:<13} {shown}"));
        }
    }
    let mut out = lines.join("\n");
    if let Py::List(custom) = get(t, "custom") {
        for c in custom {
            out.push_str(&format!(
                "\n{:<13} custom ({}): {}",
                get(c, "name").to_str(),
                get(c, "step").to_str(),
                get(c, "command").to_str()
            ));
        }
    }
    out
}

/// The recording a path or catalogue number names.
fn media_id(st: &fusion_catalogue::Store, given: &str, ctx: &Ctx) -> Result<i64, Fail> {
    let row = if !given.is_empty() && given.chars().all(|c| c.is_ascii_digit()) {
        let n: i64 = given
            .parse()
            .map_err(|_| Fail::System(format!("not in the catalogue: {given}")))?;
        fusion_reads::db::one(
            st,
            "SELECT id FROM media WHERE id = ?",
            &[Py::Int(n.into())],
        )
    } else {
        let p = fusion_config::path::expanduser(given, &ctx.env);
        let full = fusion_config::path::resolve(&p).unwrap_or(p.clone());
        fusion_reads::db::one(st, "SELECT id FROM media WHERE path = ?", &[s(full)])
    }
    .map_err(Fail::Error)?;
    row.and_then(|r| fusion_reads::db::i(r.get_str("id").unwrap_or(&Py::None)))
        .ok_or_else(|| Fail::System(format!("not in the catalogue: {given}")))
}

pub fn repair(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "repair",
        "Garbled lines of a recording (a path or catalogue number): list them, or repair them.",
    );
    p.add(&["recording"], Opts::new());
    p.add(
        &["--fix"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("repair them (each changes only if it reads clearly better)"),
    );
    p.add(
        &["--lines"],
        Opts::new().help("these lines only (numbers from the list, e.g. 3,7)"),
    );
    p.add(
        &["--steps"],
        Opts::new().help("denoise,dehum,declip,declick,dereverb,isolate,restore,upscale,level,slow (default: repair_steps)"),
    );
    p.add(
        &["--tools"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("which tools are here for each step"),
    );
    p.add(
        &["--backup"],
        Opts::new()
            .kind(Kind::Append)
            .default_value(Py::List(Vec::new()))
            .metavar("FILE")
            .help("another recording of the same moment (another microphone): CleanTake mends from it first"),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let opt = |k: &str| Some(text(&ns, k)).filter(|v| !v.is_empty());
    let api = Arc::new(Api::new(ctx.env.clone(), opt("config"), opt("db")));
    if arg(&ns, "tools").truthy() {
        let t = fusion_server::repair::tools(&api).map_err(Fail::Error)?;
        C::out(&ns, &t, &tools_text(&t));
        return Ok(0);
    }
    let st = C::open_store(&cfg, true)?;
    let mid = media_id(&st, &text(&ns, "recording"), ctx)?;
    let res: Py = if arg(&ns, "fix").truthy() {
        let idxs: Vec<i64> = match opt("lines") {
            Some(l) => l
                .split(',')
                .map(|x| {
                    fusion_reads::py::py_int(&s(x))
                        .map_err(|e| Fail::Error(fusion_config::PyError::parse(&e, "ValueError")))
                })
                .collect::<Result<_, _>>()?,
            None => Vec::new(),
        };
        let steps: Vec<String> = opt("steps")
            .unwrap_or_else(|| cfg.get("repair_steps").to_str())
            .split(',')
            .map(String::from)
            .collect();
        let backups: Vec<String> = match arg(&ns, "backup") {
            Py::List(v) => v
                .iter()
                .map(|b| {
                    let p = fusion_config::path::expanduser(&b.to_str(), &ctx.env);
                    fusion_config::path::resolve(&p).unwrap_or(p.clone())
                })
                .collect(),
            _ => Vec::new(),
        };
        let progress = |ev: Py| {
            use std::io::Write as _;
            let mut e = std::io::stderr();
            let _ = write!(
                e,
                "\r  {}/{}",
                get(&ev, "done").to_str(),
                get(&ev, "total").to_str()
            );
            let _ = e.flush();
        };
        fusion_server::repair::repair_lines(&api, &st, mid, &idxs, &steps, &progress, &backups)
            .map_err(Fail::Error)?
    } else {
        let mut d = Dict::new();
        d.insert(
            s("garbled"),
            fusion_reads::repair::garbled(&st, mid, 0.45).map_err(Fail::Error)?,
        );
        Py::Dict(d)
    };
    let shown = if let Py::List(g) = get(&res, "garbled") {
        let lines: Vec<String> = g
            .iter()
            .map(|x| {
                let t0 = fusion_reads::py::number(get(x, "t0"));
                let reasons: Vec<String> = match get(x, "reasons") {
                    Py::List(r) => r.iter().map(Py::to_str).collect(),
                    _ => Vec::new(),
                };
                format!(
                    "{:>5}  {}  {}  {}   ({})",
                    get(x, "idx").to_str(),
                    fusion_reads::text::hms(t0, false),
                    fusion_reads::pyfmt::format(get(x, "score"), ".2f").unwrap_or_default(),
                    head(get(x, "text"), 80).to_str(),
                    reasons.join("; ")
                )
            })
            .collect();
        if lines.is_empty() {
            "no garbled lines".to_string()
        } else {
            lines.join("\n")
        }
    } else {
        eprintln!();
        let lines = match get(&res, "lines") {
            Py::List(v) => v.clone(),
            _ => Vec::new(),
        };
        let body: Vec<String> = lines
            .iter()
            .map(|x| {
                let after = match x {
                    Py::Dict(d) if d.get_str("after").is_some() => get(x, "after").clone(),
                    Py::Dict(d) if d.get_str("error").is_some() => get(x, "error").clone(),
                    _ => s(""),
                };
                let before = match x {
                    Py::Dict(d) if d.get_str("before").is_some() => get(x, "before").clone(),
                    _ => s(""),
                };
                format!(
                    "{:>5}  {:<4}  {} -> {}",
                    get(x, "idx").to_str(),
                    if get(x, "kept").truthy() {
                        "kept"
                    } else {
                        "left"
                    },
                    repr_head(&before, 50),
                    repr_head(&after, 50)
                )
            })
            .collect();
        let steps: Vec<String> = match get(&res, "steps") {
            Py::List(v) => v.iter().map(Py::to_str).collect(),
            _ => Vec::new(),
        };
        format!(
            "{}\n{} of {} lines repaired ({})",
            body.join("\n"),
            get(&res, "changed").to_str(),
            lines.len(),
            steps.join(", ")
        )
    };
    C::out(&ns, &res, &shown);
    Ok(0)
}
