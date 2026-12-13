//! The commands that read and name what the catalogue holds (commands.py): search, speakers, name,
//! show, stats and db. Each parses, prints and exits as the original does.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_catalogue::dbcare as DC;
use fusion_config::PyError;
use fusion_reads::catalog::{self as CAT, Ask, Query};
use fusion_reads::text::hms;
use pycompat::argparse::{Kind, Namespace, Nargs, Opts, Type};
use pycompat::{Dict, Py};

use crate::common::{self as C, Ctx, Done, Fail, arg, d, get, int, s, text};

/// commands.py's LANGS: what --lang takes, and the language it means.
const LANGS: [(&str, &str); 6] = [
    ("ur", "roman-urdu"),
    ("urdu", "roman-urdu"),
    ("roman-urdu", "roman-urdu"),
    ("en", "english"),
    ("english", "english"),
    ("mixed", "mixed"),
];

/// commands.py's STAGE_NAMES.
const STAGE_NAMES: [(&str, &str); 7] = [
    ("decode", "decode"),
    ("quality", "measure"),
    ("restore", "restore"),
    ("prepare", "denoise + silence + level"),
    ("speech_check", "speech check (VAD + music)"),
    ("whisper", "whisper (GPU)"),
    ("voiceprints", "voiceprints"),
];

fn lang(k: &str) -> Option<&'static str> {
    LANGS.iter().find(|(n, _)| *n == k).map(|(_, v)| *v)
}

/// `format(value, spec)`, as an f-string's `{value:spec}`.
fn pf(v: &Py, spec: &str) -> Result<String, Fail> {
    fusion_reads::pyfmt::format(v, spec).map_err(|e| {
        Fail::Error(match e {
            fusion_reads::pyfmt::FmtError::Hard(kind, m) => PyError::new(kind, m),
            fusion_reads::pyfmt::FmtError::Soft(m) => PyError::new("ValueError", m),
        })
    })
}

/// A number as Python divides it (None and the like: a TypeError, as `/` would raise).
fn num(v: &Py, op: &str) -> Result<f64, Fail> {
    match v {
        Py::Int(n) => Ok(pycompat::int_to_f64(n)),
        Py::Float(x) => Ok(*x),
        Py::Bool(b) => Ok(f64::from(u8::from(*b))),
        other => Err(Fail::Error(PyError::new(
            "TypeError",
            format!(
                "unsupported operand type(s) for /: '{}' and '{op}'",
                other.type_name()
            ),
        ))),
    }
}

/// `a or b`.
fn or<'a>(a: &'a Py, b: &'a Py) -> &'a Py {
    if a.truthy() { a } else { b }
}

/// `str(Path(p).expanduser().resolve())`.
fn absolute(ctx: &Ctx, p: &str) -> Result<String, Fail> {
    let p = fusion_config::path::PurePath::new(p)
        .expanduser(&ctx.env)?
        .to_string();
    Ok(fusion_config::path::resolve(&p)?)
}

/// `html.unescape` of what `html.escape` made (the snippets are escaped whole, quotes too).
fn unescape(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let mut rest = t;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let mut done = false;
        for (ent, ch) in [
            ("&amp;", "&"),
            ("&lt;", "<"),
            ("&gt;", ">"),
            ("&quot;", "\""),
            ("&#x27;", "'"),
        ] {
            if let Some(r) = rest.strip_prefix(ent) {
                out.push_str(ch);
                rest = r;
                done = true;
                break;
            }
        }
        if !done {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

fn plural(n: usize) -> &'static str {
    if n != 1 { "s" } else { "" }
}

fn dicts(rows: Vec<Dict>) -> Py {
    Py::List(rows.into_iter().map(Py::Dict).collect())
}

/// An id as Python holds it, for SQL and the like.
fn id_of(v: &Py) -> i64 {
    match v {
        Py::Int(n) => n.to_string().parse().unwrap_or(0),
        _ => 0,
    }
}

fn ints(ids: &[i64]) -> Py {
    Py::List(ids.iter().map(|i| int(*i)).collect())
}

/// The store, closed when the command is done with it (`finally: await store.close()`).
struct Open(Arc<Store>);

impl Drop for Open {
    fn drop(&mut self) {
        let _ = self.0.close();
    }
}

// ------------------------------------------------------------------------------------- search

pub fn search(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "search",
        "Full-text search over every transcript (and translation) in the catalogue.",
    );
    p.add(
        &["query"],
        Opts::new().nargs(Nargs::OneOrMore).help(
            "words (prefix-matched, \"a phrase\"); with AND / OR / NOT, ( ), -word or field:value (speaker:Ali \
             year:2024 duration>10m ...) it lists recordings instead of lines",
        ),
    );
    p.add(
        &["--files"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("list recordings (with their best lines), not lines"),
    );
    let mut langs: Vec<&str> = LANGS.iter().map(|(k, _)| *k).collect();
    langs.sort_unstable();
    p.add(
        &["--lang"],
        Opts::new()
            .str_choices(&langs)
            .help("only lines in this language"),
    );
    p.add(
        &["--speaker"],
        Opts::new().help("only this speaker (label like S1, or a named voice)"),
    );
    p.add(
        &["--path"],
        Opts::new().help("only files whose path contains this"),
    );
    p.add(
        &["-n", "--limit"],
        Opts::new().typ(Type::Int).default_value(int(30)),
    );
    // "-word" is a word left out, not an option: options first, the rest is the search (after --)
    let takes = [
        "--db",
        "--config",
        "--lang",
        "--speaker",
        "--path",
        "-n",
        "--limit",
    ];
    let flags = ["--json", "--files", "-h", "--help"];
    let (mut opts, mut words) = (Vec::new(), Vec::new());
    let mut it = argv.iter();
    while let Some(a) = it.next() {
        let name = a.split_once('=').map_or(a.as_str(), |(n, _)| n);
        if takes.contains(&name) {
            opts.push(a.clone());
            if !a.contains('=') {
                opts.push(it.next().cloned().unwrap_or_default());
            }
        } else if flags.contains(&a.as_str()) {
            opts.push(a.clone());
        } else if a != "--" {
            words.push(a.clone());
        }
    }
    if !words.is_empty() {
        opts.push("--".into());
        opts.extend(words);
    }
    let ns = C::parse(&p, &opts, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let query: Vec<String> = match arg(&ns, "query") {
        Py::List(v) => v.iter().map(Py::to_str).collect(),
        _ => Vec::new(),
    };
    let q = query.join(" ");
    if arg(&ns, "files").truthy() || fusion_reads::rules::has_operators(&q) {
        return search_files(&ns, &cfg, &q);
    }
    let st = Open(C::open_store(&cfg, true)?);
    let language = match lang(&text(&ns, "lang")) {
        Some(l) => s(l),
        None => Py::None,
    };
    let rows = st.0.search(
        &q,
        &language,
        arg(&ns, "speaker"),
        arg(&ns, "path"),
        arg(&ns, "limit"),
    )?;
    drop(st);
    let mut lines: Vec<String> = Vec::new();
    let mut last: Option<Py> = None;
    for r in &rows {
        let path = get(r, "path");
        if last.as_ref() != Some(path) {
            lines.push(path.to_str());
            last = Some(path.clone());
        }
        let who = or(
            or(get(r, "voice"), get(r, "speaker")),
            &Py::Str(String::new()),
        )
        .clone();
        lines.push(format!(
            "  {}  {}  {}",
            hms(Some(num(get(r, "t0"), "int")?), false),
            pf(&who, ">10")?,
            get(r, "snippet").to_str()
        ));
    }
    let found = !rows.is_empty();
    C::out(
        &ns,
        &dicts(rows),
        &if lines.is_empty() {
            "no matches".to_string()
        } else {
            lines.join("\n")
        },
    );
    Ok(if found { 0 } else { 1 })
}

/// The search language (as in the web app): recordings, best first, with their matching lines.
fn search_files(ns: &Namespace, cfg: &fusion_config::settings::Settings, q: &str) -> Done {
    let st = Open(C::open_store(cfg, true)?);
    let mut q = q.to_string();
    let l = text(ns, "lang");
    if !l.is_empty() {
        q.push_str(&format!(" lang:{}", lang(&l).unwrap_or(&l)));
    }
    if arg(ns, "speaker").truthy() {
        q.push_str(&format!(" speaker:\"{}\"", text(ns, "speaker")));
    }
    if arg(ns, "path").truthy() {
        q.push_str(&format!(" path:\"{}\"", text(ns, "path")));
    }
    let limit = match arg(ns, "limit") {
        Py::Int(n) => n
            .to_string()
            .parse::<i64>()
            .unwrap_or(if n.to_string().starts_with('-') {
                i64::MIN
            } else {
                i64::MAX
            }),
        _ => 30,
    };
    let mut query = Query::new(
        &q,
        Ask {
            per_page: Some(limit.min(200)),
            ..Ask::default()
        },
    );
    let res = CAT::search(&st.0, &mut query, false, 3)?;
    drop(st);
    let Py::Dict(res) = res else {
        return Err(Fail::Error(PyError::new(
            "TypeError",
            "the search gave no answer",
        )));
    };
    let mut lines = Vec::new();
    if get(&res, "warning").truthy() {
        lines.push(format!("note: {}", get(&res, "warning").to_str()));
    }
    let results = match get(&res, "results") {
        Py::List(v) => v.clone(),
        _ => Vec::new(),
    };
    for r in &results {
        let Py::Dict(r) = r else { continue };
        let language = match get(r, "language") {
            l if l.truthy() => format!(", {}", l.to_str()),
            _ => String::new(),
        };
        lines.push(format!(
            "{}  ({}{language})",
            get(r, "path").to_str(),
            hms(Some(num(or(get(r, "duration"), &int(0)), "int")?), false)
        ));
        if let Some(Py::List(snippets)) = r.get_str("snippets") {
            for sn in snippets {
                let Py::Dict(sn) = sn else { continue };
                let plain = get(sn, "html")
                    .to_str()
                    .replace("</mark>", "]")
                    .replace("<mark>", "[");
                lines.push(format!(
                    "  {}  {}  {}",
                    hms(Some(num(or(get(sn, "t0"), &int(0)), "int")?), false),
                    pf(or(get(sn, "speaker"), &Py::Str(String::new())), ">10")?,
                    unescape(&plain)
                ));
            }
        }
    }
    let total = get(&res, "total");
    let one = matches!(total, Py::Int(n) if n == &1.into());
    lines.push(format!(
        "{} recording{}",
        total.to_str(),
        if one { "" } else { "s" }
    ));
    let found = !results.is_empty();
    C::out(ns, &Py::List(results), &lines.join("\n"));
    Ok(if found { 0 } else { 1 })
}

// ------------------------------------------------------------------------------------- speakers

pub fn speakers(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "speakers",
        "Speakers found in the catalogue (id, file, label, minutes, name).",
    );
    p.add(
        &["path"],
        Opts::new().nargs(Nargs::Optional).help("only this file"),
    );
    p.add(&["--unnamed"], Opts::new().kind(Kind::StoreTrue));
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let st = Open(C::open_store(&cfg, true)?);
    let path = match arg(&ns, "path") {
        v if v.truthy() => s(absolute(ctx, &v.to_str())?),
        _ => Py::None,
    };
    let rows = st.0.speakers(&path, arg(&ns, "unnamed"), &Py::None)?;
    drop(st);
    let mut lines = Vec::new();
    for r in &rows {
        let minutes = num(or(get(r, "seconds"), &int(0)), "int")? / 60.0;
        lines.push(format!(
            "#{} {} {} min  {} turns  {} {}",
            pf(get(r, "id"), "<6")?,
            pf(get(r, "label"), "4s")?,
            pf(&Py::Float(minutes), "6.1f")?,
            pf(or(get(r, "turns"), &int(0)), "4d")?,
            pf(or(get(r, "voice"), &s("-")), "12s")?,
            get(r, "path").to_str()
        ));
    }
    let t = lines.join("\n");
    C::out(
        &ns,
        &dicts(rows),
        if t.is_empty() {
            "no speakers indexed"
        } else {
            &t
        },
    );
    Ok(0)
}

// ------------------------------------------------------------------------------------- name

pub fn name(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "name",
        "Give speakers a name; the name's voiceprint then finds them everywhere.",
    );
    p.add(
        &["voice"],
        Opts::new().nargs(Nargs::Optional).help("the name"),
    );
    p.add(
        &["speakers"],
        Opts::new()
            .nargs(Nargs::ZeroOrMore)
            .help("speaker ids or path:S1 (see fusion speakers)"),
    );
    p.add(
        &["--auto"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("also name every unnamed speaker whose voice matches the name's voiceprint"),
    );
    p.add(
        &["--min"],
        Opts::new()
            .dest("min_sim")
            .typ(Type::Float)
            .default_value(Py::Float(0.65))
            .help("similarity for --auto (default 0.65)"),
    );
    p.add(
        &["--dry-run"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("with --auto: list, don't name"),
    );
    p.add(
        &["--list"],
        Opts::new().kind(Kind::StoreTrue).help("list named voices"),
    );
    p.add(
        &["--rename"],
        Opts::new()
            .metavar("NEW")
            .help("rename the voice (an existing name merges the two)"),
    );
    p.add(
        &["--remove"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("forget the name (its speakers stay, unnamed)"),
    );
    p.add(
        &["--unassign"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("unname the given speakers (no voice name needed)"),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let mut voice = arg(&ns, "voice").clone();
    let mut refs: Vec<String> = match arg(&ns, "speakers") {
        Py::List(v) => v.iter().map(Py::to_str).collect(),
        _ => Vec::new(),
    };
    let unassign = arg(&ns, "unassign").truthy();
    if unassign && voice.truthy() {
        // `pytts name --unassign 12 path:S2`: the first ref parsed as the voice
        refs.insert(0, voice.to_str());
        voice = Py::None;
    }
    let st = Open(C::open_store(&cfg, true)?);
    let ids_of = |refs: &[String]| -> Result<Vec<i64>, Fail> {
        let mut ids = Vec::new();
        for r in refs {
            match st.0.speaker(r)? {
                Some(sp) => ids.push(id_of(get(&sp, "id"))),
                None => {
                    return Err(Fail::System(format!(
                        "no speaker {} (fusion speakers lists them)",
                        pycompat::str_repr(r)
                    )));
                }
            }
        }
        Ok(ids)
    };
    let vname = voice.to_str();
    let vrepr = pycompat::str_repr(&vname);
    let no_voice = || Fail::System(format!("no named voice {vrepr}"));
    let (data, said): (Py, String) = if unassign {
        let ids = ids_of(&refs)?;
        st.0.unname_speakers(&ids)?;
        (
            Py::Dict(d(vec![("unassigned", ints(&ids))])),
            format!("unnamed {} speaker{}", ids.len(), plural(ids.len())),
        )
    } else if arg(&ns, "rename").truthy() && voice.truthy() {
        let to = text(&ns, "rename");
        let how = match st.0.rename_voice(&vname, &to) {
            Ok(how) => how,
            Err(e) if e.is_a("KeyError") => return Err(no_voice()),
            Err(e) => return Err(e.into()),
        };
        let said = format!("{how} {vrepr} -> {}", pycompat::str_repr(&to));
        (
            Py::Dict(d(vec![
                ("voice", voice.clone()),
                ("to", s(&to)),
                ("result", s(&how)),
            ])),
            said,
        )
    } else if arg(&ns, "remove").truthy() && voice.truthy() {
        let n = match st.0.delete_voice(&vname) {
            Ok(n) => n,
            Err(e) if e.is_a("KeyError") => return Err(no_voice()),
            Err(e) => return Err(e.into()),
        };
        let one = matches!(&n, Py::Int(i) if i == &1.into());
        let said = format!(
            "forgot {vrepr} ({} speaker{} now unnamed)",
            n.to_str(),
            if one { "" } else { "s" }
        );
        (
            Py::Dict(d(vec![
                ("voice", voice.clone()),
                ("removed", Py::Bool(true)),
                ("speakers", n),
            ])),
            said,
        )
    } else if arg(&ns, "list").truthy() || !voice.truthy() {
        let rows = st.0.with(|db| {
            db.dicts(
                "SELECT v.name, COUNT(sp.id) AS speakers, ROUND(SUM(sp.seconds) / 60, 1) AS minutes FROM voices v \
                 LEFT JOIN speakers sp ON sp.voice_id = v.id GROUP BY v.id ORDER BY v.name",
                &[],
            )
        })?;
        let mut lines = Vec::new();
        for r in &rows {
            lines.push(format!(
                "{} {} speakers  {} min",
                pf(get(r, "name"), "20s")?,
                pf(get(r, "speakers"), "4d")?,
                pf(or(get(r, "minutes"), &int(0)), "7.1f")?
            ));
        }
        let t = lines.join("\n");
        (
            dicts(rows),
            if t.is_empty() {
                "no named voices".into()
            } else {
                t
            },
        )
    } else {
        let ids = ids_of(&refs)?;
        if !ids.is_empty() {
            st.0.name_speakers(&vname, &ids)?;
        }
        let mut added: Vec<Dict> = Vec::new();
        let dry = arg(&ns, "dry_run").truthy();
        if arg(&ns, "auto").truthy() {
            let v = st.0.voice(&voice)?;
            let centroid = v
                .as_ref()
                .and_then(|v| v.get_str("centroid"))
                .cloned()
                .unwrap_or(Py::None);
            if matches!(centroid, Py::None) {
                return Err(Fail::System(format!(
                    "{vrepr} has no speakers yet: name one first (fusion name {vrepr} SPEAKER)"
                )));
            }
            let (rows, mat) = st.0.centroids()?;
            let q = fusion_catalogue::vec::unit32(&fusion_catalogue::vec::vec(&centroid)?);
            // (numpy compares a float32 with the float as float32)
            let min = match arg(&ns, "min_sim") {
                Py::Float(x) => *x as f32,
                other => num(other, "float")? as f32,
            };
            if mat.is_empty() {
                fusion_catalogue::vec::dot32(&[], &q)?;
            }
            for (r, row) in rows.into_iter().zip(&mat) {
                let sim = fusion_catalogue::vec::dot32(row, &q)?;
                if matches!(get(&r, "voice"), Py::None) && sim >= min {
                    let mut r = r;
                    r.insert(
                        s("similarity"),
                        Py::Float(pycompat::round_float(f64::from(sim), 3)),
                    );
                    added.push(r);
                }
            }
            if !added.is_empty() && !dry {
                let more: Vec<i64> = added.iter().map(|r| id_of(get(r, "id"))).collect();
                st.0.name_speakers(&vname, &more)?;
            }
        }
        let verb = if dry { "would name" } else { "named" };
        let mut lines = Vec::new();
        if !ids.is_empty() {
            lines.push(format!(
                "named {} speaker{} {vrepr}",
                ids.len(),
                plural(ids.len())
            ));
        }
        for r in &added {
            lines.push(format!(
                "{verb} #{} {} ({}) {}",
                get(r, "id").to_str(),
                get(r, "label").to_str(),
                pf(get(r, "similarity"), ".2f")?,
                get(r, "path").to_str()
            ));
        }
        let t = lines.join("\n");
        (
            Py::Dict(d(vec![
                ("voice", voice.clone()),
                ("named", ints(&ids)),
                ("auto", dicts(added)),
            ])),
            if t.is_empty() {
                "nothing to do".into()
            } else {
                t
            },
        )
    };
    drop(st);
    C::out(&ns, &data, &said);
    Ok(0)
}

// ------------------------------------------------------------------------------------- show

/// `_media_doc(cfg, path)`: the recording's catalogue entry, its lines, speakers and turns.
pub(crate) fn media_doc(
    ctx: &Ctx,
    cfg: &fusion_config::settings::Settings,
    path: &str,
) -> Result<Dict, Fail> {
    let st = Open(C::open_store(cfg, true)?);
    let Some(mut m) = st.0.media(&s(absolute(ctx, path)?))? else {
        return Err(Fail::System(format!("{path} isn't in the catalogue")));
    };
    for k in [
        "tags", "probe", "archive", "quality", "speech", "restore", "timings", "outputs",
    ] {
        if let Some(Py::Str(t)) = m.get_str(k)
            && let Ok(v) = pycompat::json_loads(t)
        {
            m.insert(s(k), v);
        }
    }
    let id = get(&m, "id").clone();
    let segs = st.0.segments(&id)?;
    let spk =
        st.0.speakers(get(&m, "path"), &Py::Bool(false), &Py::None)?;
    let turns = st.0.turns(&id, &Py::None)?;
    Ok(d(vec![
        ("media", Py::Dict(m)),
        ("segments", dicts(segs)),
        ("speakers", dicts(spk)),
        ("turns", dicts(turns)),
    ]))
}

/// `q.get(k, default)` of what quality holds (a text there: AttributeError, as `.get` on a str).
fn qget(q: &Py, k: &str, default: Py) -> Result<Py, Fail> {
    match q {
        Py::Dict(q) => Ok(q.get_str(k).cloned().unwrap_or(default)),
        other => Err(Fail::Error(PyError::new(
            "AttributeError",
            format!("'{}' object has no attribute 'get'", other.type_name()),
        ))),
    }
}

pub fn show(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "show",
        "A file's catalogue entry: media facts, quality, and the timed transcript with speakers.",
    );
    p.add(&["path"], Opts::new());
    p.add(
        &["--translation"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("show the English under each line"),
    );
    p.add(
        &["--probe"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("include the full ffprobe document (with --json)"),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let mut doc = media_doc(ctx, &cfg, &text(&ns, "path"))?;
    if !arg(&ns, "probe").truthy()
        && let Some(Py::Dict(mut m)) = doc.get_str("media").cloned()
    {
        m.remove_str("probe");
        doc.insert(s("media"), Py::Dict(m));
    }
    let Some(Py::Dict(m)) = doc.get_str("media") else {
        return Err(Fail::Error(PyError::new("KeyError", "'media'")));
    };
    let list = |k: &str| -> Vec<Dict> {
        match doc.get_str(k) {
            Some(Py::List(v)) => v
                .iter()
                .filter_map(|x| {
                    if let Py::Dict(x) = x {
                        Some(x.clone())
                    } else {
                        None
                    }
                })
                .collect(),
            _ => Vec::new(),
        }
    };
    let speakers = list("speakers");
    let names: Vec<(String, String)> = speakers
        .iter()
        .filter(|sp| get(sp, "voice").truthy())
        .map(|sp| (get(sp, "label").to_str(), get(sp, "voice").to_str()))
        .collect();
    let q = or(get(m, "quality"), &Py::Dict(Dict::new())).clone();
    let size = num(or(get(m, "size"), &int(0)), "float")? / 1e6;
    let created = match get(m, "created") {
        c if c.truthy() => format!(" · recorded {}", c.to_str()),
        _ => String::new(),
    };
    let duration = match get(m, "duration") {
        Py::None => None,
        v => Some(num(v, "int")?),
    };
    let mut head = vec![
        get(m, "path").to_str(),
        format!(
            "  {} {} Hz · {} · {} MB{created}",
            or(get(m, "codec"), &s("?")).to_str(),
            or(get(m, "sample_rate"), &s("?")).to_str(),
            hms(duration, false),
            pf(&Py::Float(size), ".1f")?
        ),
        format!(
            "  result: {} — {}",
            or(get(m, "kind"), &s("not processed")).to_str(),
            or(get(m, "status"), &s("")).to_str()
        ),
    ];
    if q.truthy() {
        head.push(format!(
            "  quality: SNR {} dB · bandwidth {} Hz · clipped {} · clicks/min {} · hum {} dB",
            qget(&q, "snr_db", s("?"))?.to_str(),
            qget(&q, "bandwidth_hz", s("?"))?.to_str(),
            pf(&qget(&q, "clipped_ratio", int(0))?, ".1e")?,
            qget(&q, "clicks_per_min", s("?"))?.to_str(),
            qget(&q, "hum_db", s("?"))?.to_str()
        ));
    }
    if !speakers.is_empty() {
        let mut parts = Vec::new();
        for sp in &speakers {
            let voice = get(sp, "voice");
            let named = if voice.truthy() {
                format!(" ({})", voice.to_str())
            } else {
                String::new()
            };
            let minutes = num(or(get(sp, "seconds"), &int(0)), "int")? / 60.0;
            parts.push(format!(
                "{}{named} {} min",
                get(sp, "label").to_str(),
                pf(&Py::Float(minutes), ".1f")?
            ));
        }
        head.push(format!("  speakers: {}", parts.join(", ")));
    }
    let translation = arg(&ns, "translation").truthy();
    let mut body = Vec::new();
    for seg in list("segments") {
        let mut who = or(get(&seg, "speaker"), &s("")).to_str();
        if let Some((_, v)) = names.iter().find(|(l, _)| *l == who) {
            who = format!("{who} ({v})");
        }
        let t0 = match get(&seg, "t0") {
            Py::None => None,
            v => Some(num(v, "int")?),
        };
        let lead = if who.is_empty() {
            String::new()
        } else {
            format!("{who}: ")
        };
        body.push(format!(
            "[{}] {lead}{}",
            hms(t0, false),
            get(&seg, "text").to_str()
        ));
        if translation && get(&seg, "translation").truthy() {
            body.push(format!("           {}", get(&seg, "translation").to_str()));
        }
    }
    let mut all = head;
    all.push(String::new());
    all.extend(body);
    C::out(&ns, &Py::Dict(doc.clone()), &all.join("\n"));
    Ok(0)
}

// ------------------------------------------------------------------------------------- stats

pub fn stats(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser("stats", "What the catalogue holds.");
    p.add(
        &["--timings"],
        Opts::new().kind(Kind::StoreTrue).help(
            "where the time goes: minutes per hour of audio for each stage, and recent runs' speed",
        ),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let st = Open(C::open_store(&cfg, true)?);
    let timings = arg(&ns, "timings").truthy();
    let res = if timings {
        st.0.timings(&int(5))?
    } else {
        st.0.stats()?
    };
    drop(st);
    let mut lines = Vec::new();
    if timings {
        let h = num(get(&res, "audio_hours"), "float")?;
        lines.push(format!(
            "{} transcribed files, {} h of audio",
            get(&res, "files").to_str(),
            pf(get(&res, "audio_hours"), ".2f")?
        ));
        if h != 0.0 {
            lines.push(
                "minutes per hour of audio (stages overlap across files; whisper is GPU, the rest CPU):".into(),
            );
            let mut stages: Vec<(String, Py)> = match get(&res, "stage_seconds") {
                Py::Dict(st) => st.iter().map(|(k, v)| (k.to_str(), v.clone())).collect(),
                _ => Vec::new(),
            };
            let mut keyed = Vec::new();
            for (k, v) in stages.drain(..) {
                keyed.push((-num(&v, "float")?, k, v));
            }
            keyed.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            for (_, k, v) in keyed {
                let shown = STAGE_NAMES
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map_or(k.clone(), |(_, v)| (*v).to_string());
                lines.push(format!(
                    "  {} {}",
                    pf(&s(shown), "28s")?,
                    pf(&Py::Float(num(&v, "float")? / h / 60.0), "7.1f")?
                ));
            }
        }
        if let Py::List(runs) = get(&res, "runs") {
            for r in runs {
                let Py::Dict(r) = r else { continue };
                let when = match get(r, "started") {
                    t if t.truthy() => {
                        pycompat::datetime::local_strftime("%Y-%m-%d %H:%M", num(t, "float")?)
                    }
                    _ => "?".into(),
                };
                let busy = match get(r, "gpu_busy_pct") {
                    Py::None => String::new(),
                    b => format!(", GPU busy {}%", pf(b, ".0f")?),
                };
                let speed = match get(r, "x_realtime") {
                    x if x.truthy() => format!("{}x realtime", x.to_str()),
                    _ => "no audio".into(),
                };
                lines.push(format!(
                    "run {when}: {} files, {} h, {speed}{busy}",
                    or(get(r, "files"), &int(0)).to_str(),
                    pf(or(get(r, "audio_hours"), &int(0)), ".2f")?
                ));
            }
        }
        C::out(&ns, &Py::Dict(res), &lines.join("\n"));
        return Ok(0);
    }
    lines.push(format!(
        "{} ({} MB)",
        get(&res, "db").to_str(),
        get(&res, "size_mb").to_str()
    ));
    if let Py::Dict(files) = get(&res, "files") {
        let mut kinds: Vec<&(Py, Py)> = files.iter().collect();
        kinds.sort_by_key(|a| a.0.to_str());
        for (kind, v) in kinds {
            let Py::Dict(v) = v else { continue };
            lines.push(format!(
                "  {} {} files  {} h",
                pf(kind, "12s")?,
                pf(get(v, "count"), "6d")?,
                pf(get(v, "hours"), "8.2f")?
            ));
        }
    }
    for k in [
        "segments",
        "speakers",
        "voiceprints",
        "named voices",
        "runs",
    ] {
        lines.push(format!(
            "  {} {}",
            pf(&s(k), "12s")?,
            pf(get(&res, k), "6d")?
        ));
    }
    if let Py::Dict(langs) = get(&res, "languages")
        && !langs.is_empty()
    {
        let parts: Vec<String> = langs
            .iter()
            .map(|(k, v)| format!("{} {}", k.to_str(), v.to_str()))
            .collect();
        lines.push(format!("  languages    {}", parts.join(", ")));
    }
    C::out(&ns, &Py::Dict(res), &lines.join("\n"));
    Ok(0)
}

// ------------------------------------------------------------------------------------- db

pub fn db(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "db",
        "The catalogue's health. check: the file read through and each search index checked against what it \
         indexes. repair: the search indexes built again from the transcripts (nothing is lost; Fusion may be \
         running). repair --salvage: when the file itself is damaged, everything readable copied into a new \
         catalogue that takes its place, the damaged one kept aside (stop Fusion first).",
    );
    p.add(&["action"], Opts::new().str_choices(&["check", "repair"]));
    p.add(
        &["--thorough"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("check: integrity_check, slower than quick_check"),
    );
    p.add(
        &["--salvage"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("repair: copy what can be read into a new catalogue"),
    );
    p.add(
        &["--force"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("salvage though a Fusion process has the catalogue open"),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    let db = fusion_reads::py::str_or_empty(cfg.get("db"));
    if db.is_empty() {
        return Err(Fail::System("fusion: no catalogue (db) is set".into()));
    }
    let db = fusion_config::path::PurePath::new(&db)
        .expanduser(&ctx.env)?
        .to_string();
    if text(&ns, "action") == "check" {
        let mut res = DC::check(&db, arg(&ns, "thorough").truthy())?;
        let side = DC::check_side(&db)?;
        res.insert(s("side"), dicts(side.clone()));
        let bytes = num(get(&res, "bytes"), "float")? / 1e6;
        let file = get(&res, "file");
        let state = if *file == s("ok") {
            "sound".to_string()
        } else {
            let all = match file {
                Py::List(v) => v.iter().map(Py::to_str).collect::<Vec<_>>().join("; "),
                other => other.to_str(),
            };
            format!("DAMAGED: {}", all.chars().take(600).collect::<String>())
        };
        let mut lines = vec![
            format!("{db} ({} MB)", pf(&Py::Float(bytes), ".1f")?),
            format!("the file: {state}"),
        ];
        if let Py::Dict(ix) = get(&res, "indexes") {
            for (n, v) in ix.iter() {
                lines.push(format!(
                    "{}: {}",
                    n.to_str(),
                    if *v == s("ok") {
                        "sound".to_string()
                    } else {
                        format!("DAMAGED: {}", v.to_str())
                    }
                ));
            }
        }
        for sd in &side {
            lines.push(format!(
                "{}: {}",
                get(sd, "what").to_str(),
                if get(sd, "ok").truthy() {
                    "sound".to_string()
                } else {
                    format!(
                        "DAMAGED ({}): stop Fusion and delete {}; Fusion makes it again",
                        get(sd, "problem").to_str(),
                        get(sd, "path").to_str()
                    )
                }
            ));
        }
        if get(&res, "place").truthy() {
            lines.push(format!("warning: {}", get(&res, "place").to_str()));
        }
        let ok = get(&res, "ok").truthy();
        if !ok {
            lines.push(if get(&res, "only_indexes").truthy() {
                "to mend it: fusion db repair".into()
            } else {
                "to mend it: stop Fusion, then fusion db repair --salvage".into()
            });
        }
        let sides_ok = side.iter().all(|x| get(x, "ok").truthy());
        C::out(&ns, &Py::Dict(res), &lines.join("\n"));
        return Ok(if ok && sides_ok { 0 } else { 1 });
    }
    let log = |m: &str| eprintln!("{m}");
    let done: Result<(Py, String), PyError> = (|| {
        if arg(&ns, "salvage").truthy() {
            let res = DC::salvage(&db, arg(&ns, "force").truthy(), &log)?;
            let lost = get(&res, "lost");
            let text = format!(
                "mended ({}): the damaged catalogue is kept as {}{}",
                get(&res, "how").to_str(),
                get(&res, "damaged_kept_as").to_str(),
                if lost.truthy() {
                    format!("; {} unreadable rows left behind", lost.to_str())
                } else {
                    String::new()
                }
            );
            Ok((Py::Dict(res), text))
        } else {
            let rebuilt = DC::rebuild_indexes(&db, None, &log)?;
            let after = DC::check(&db, false)?;
            let still = if get(&after, "ok").truthy() {
                String::new()
            } else if *get(&after, "file") != s("ok") {
                "; the file itself is still damaged: stop Fusion, then fusion db repair --salvage"
                    .into()
            } else {
                format!("; still: {}", get(&after, "indexes").repr())
            };
            let res = d(vec![
                ("rebuilt", Py::Dict(rebuilt)),
                ("after", Py::Dict(after)),
            ]);
            Ok((
                Py::Dict(res),
                format!("the search indexes are rebuilt{still}"),
            ))
        }
    })();
    let (res, said) = match done {
        Ok(x) => x,
        Err(e) if e.is_a("RuntimeError") => {
            return Err(Fail::System(format!("fusion: {}", e.message)));
        }
        Err(e) => return Err(e.into()),
    };
    C::out(&ns, &res, &said);
    Ok(0)
}
