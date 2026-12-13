//! `pytts voice` (commands.py): the recordings (and the moments in them) where a voice speaks - the voice
//! from a clip (its voiceprints made as the pipeline makes them: decoded at 16 kHz, denoised and levelled
//! by ffmpeg, CAM++ windows clustered into speakers, through fusion-pipeline's `work`), from a speaker in
//! the catalogue, or from a named voice; matched against every speaker's print in the catalogue, then
//! against the matching speakers' windows for the stretches where they speak. `--assign` names them.

use fusion_config::PyError;
use fusion_config::path::PurePath;
use fusion_reads::text::hms;
use pycompat::Py;
use pycompat::argparse::{Kind, Nargs, Opts, Type};

use crate::common::{self as C, Ctx, Done, Fail, arg, d, get, int, s, text};
use crate::extract::Tmp;

/// voice.py's MATCH_SIM: a voice "matches" from this cosine.
const MATCH_SIM: f64 = 0.45;

/// One voice to look for: what it's called, its print, and (from a clip) about how long it speaks.
struct Query {
    label: String,
    vector: Vec<f32>,
    seconds: f64,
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

/// `parse_time(v)`: '83', '1:23', '00:01:23.5' -> seconds (None for none or '').
fn parse_time(v: &Py) -> Result<Option<f64>, Fail> {
    let t = match v {
        Py::None => return Ok(None),
        v => v.to_str(),
    };
    if t.is_empty() {
        return Ok(None);
    }
    let mut total = 0.0;
    for part in t.split(':') {
        let x = pycompat::float_from_str(part)
            .map_err(|m| Fail::Error(PyError::new("ValueError", m)))?;
        total = total * 60.0 + x;
    }
    Ok(Some(total))
}

/// A number from the catalogue (None as 0 where the original says `or 0`).
fn number(v: &Py) -> f64 {
    fusion_reads::py::number(v).unwrap_or(0.0)
}

/// `_prepare_clip`: the clip decoded through the chain the catalogue's voiceprints saw (16 kHz mono,
/// denoised and levelled), as `qp.wav` in `tmp`.
fn prepare_clip(
    cfg: &fusion_config::settings::Settings,
    path: &str,
    t_from: Option<f64>,
    t_to: Option<f64>,
    tmp: &std::path::Path,
) -> Result<std::path::PathBuf, Fail> {
    let ff = fusion_audio::need_ffmpeg(&fusion_reads::py::str_or_empty(cfg.get("ffmpeg_path")))?;
    let mut cut: Vec<String> = Vec::new();
    if let Some(t) = t_from {
        cut.extend(["-ss".to_string(), pycompat::float_repr(t)]);
    }
    if let Some(t) = t_to {
        cut.extend(["-to".to_string(), pycompat::float_repr(t)]);
    }
    let (raw, out) = (tmp.join("q.wav"), tmp.join("qp.wav"));
    let head = [ff.as_str(), "-nostdin", "-hide_banner", "-y", "-v", "error"].map(String::from);
    let mut first: Vec<String> = head.to_vec();
    first.extend(cut);
    first.extend(
        [
            "-i",
            path,
            "-vn",
            "-ar",
            &fusion_audio::SR.to_string(),
            "-ac",
            "1",
            "-c:a",
            "pcm_s16le",
            &raw.to_string_lossy(),
        ]
        .map(String::from),
    );
    fusion_audio::run(&first, true)?;
    let mut second: Vec<String> = head.to_vec();
    second.extend(
        [
            "-i",
            &raw.to_string_lossy(),
            "-af",
            &format!("{},{}", fusion_audio::DENOISE, fusion_audio::LEVEL),
            "-c:a",
            "pcm_s16le",
            &out.to_string_lossy(),
        ]
        .map(String::from),
    );
    fusion_audio::run(&second, true)?;
    Ok(out)
}

/// `clip_queries(cfg, path, t_from, t_to)`: the voiceprint of each speaker found in the clip, the one
/// who speaks most first.
fn clip_queries(
    ctx: &Ctx,
    cfg: &fusion_config::settings::Settings,
    path: &str,
    t_from: Option<f64>,
    t_to: Option<f64>,
) -> Result<Vec<Query>, Fail> {
    let cache = match ctx.env.non_empty("PYTTS_CACHE") {
        Some(c) => std::path::PathBuf::from(fusion_config::path::expanduser(c, &ctx.env)),
        None => ctx.home().join("cache"),
    };
    let model = fusion_pipeline::preflight::ensure_voice_model(
        &fusion_reads::py::str_or_empty(cfg.get("voice_model")),
        &cache,
        &fusion_reads::logs::warning,
    )
    .map_err(|e| {
        // ("Kind: message", as the pipeline's preflight words it)
        let missing = e.strip_prefix("FileNotFoundError: ");
        let failed = e.strip_prefix("RuntimeError: ");
        Fail::Error(match (missing, failed) {
            (Some(m), _) => PyError::new("FileNotFoundError", m),
            (_, Some(m)) => PyError::new("RuntimeError", m),
            _ => PyError::new("RuntimeError", e.as_str()),
        })
    })?;
    let vp = {
        let t = Tmp::new("pytts_q_")?;
        let wav = prepare_clip(cfg, path, t_from, t_to, &t.0)?;
        let models = fusion_pipeline::work::Models::new(cfg, &model.to_string_lossy());
        fusion_pipeline::work::voiceprint(&models, &wav, None)?
    };
    if vp.windows.is_empty() {
        let range = if t_from.is_some_and(|t| t != 0.0) || t_to.is_some_and(|t| t != 0.0) {
            " in that range"
        } else {
            ""
        };
        return Err(Fail::System(format!("no voice found in {path}{range}")));
    }
    // (the prints as the catalogue keeps them, float16, and the centroids made from those)
    let cents = fusion_ml::voice::centroids(&vp.embs, &vp.labels);
    let mut out: Vec<Query> = cents
        .into_iter()
        .map(|(label, vector)| {
            let n = vp.labels.iter().filter(|l| **l == label).count();
            Query {
                seconds: pycompat::round_float(n as f64 * 1.5 + 1.5, 1),
                label,
                vector,
            }
        })
        .collect();
    // (sorted by how much each speaks; a tie keeps the order they first speak in)
    out.sort_by(|a, b| b.seconds.total_cmp(&a.seconds));
    Ok(out)
}

/// `_ranges(times, sims, threshold, gap)`: the stretches where the stored windows (3 s apart) match, one
/// miss bridged.
fn ranges(times: &[(Py, Py)], sims: &[f32], threshold: f64) -> Result<Py, Fail> {
    const GAP: f64 = 3.2;
    // (numpy compares a float32 with the float as float32)
    let threshold = threshold as f32;
    let mut out: Vec<[f64; 3]> = Vec::new();
    for ((a, b), sim) in times.iter().zip(sims) {
        if *sim < threshold {
            continue;
        }
        let (a, b) = (number_of(a, "-")?, number_of(b, "-")?);
        match out.last_mut() {
            Some(last) if a - last[1] <= GAP => {
                last[1] = if b > last[1] { b } else { last[1] };
                last[2] = last[2].max(f64::from(*sim));
            }
            _ => out.push([a, b, f64::from(*sim)]),
        }
    }
    Ok(Py::List(
        out.iter()
            .map(|[a, b, sim]| {
                Py::List(vec![
                    Py::Float(pycompat::round_float(*a, 2)),
                    Py::Float(pycompat::round_float(*b, 2)),
                    Py::Float(pycompat::round_float(*sim, 3)),
                ])
            })
            .collect(),
    ))
}

/// A window's time as Python takes it into arithmetic (None: TypeError).
fn number_of(v: &Py, op: &str) -> Result<f64, Fail> {
    fusion_reads::py::number(v).ok_or_else(|| {
        Fail::Error(PyError::new(
            "TypeError",
            format!(
                "unsupported operand type(s) for {op}: '{}' and 'float'",
                v.type_name()
            ),
        ))
    })
}

/// `voice_search(cfg, q, top, min_sim, exclude)`: the speakers whose print is closest to `q`, best first,
/// with the stretches of each recording where they match.
fn voice_search(
    cfg: &fusion_config::settings::Settings,
    q: &[f32],
    top: i64,
    min_sim: f64,
    exclude: Option<&Py>,
) -> Result<Vec<Py>, Fail> {
    let st = C::open_store(cfg, true)?;
    let done = (|| -> Result<Vec<Py>, Fail> {
        let (rows, mat) = st.centroids()?;
        if rows.is_empty() {
            return Err(Fail::System(
                "the catalogue has no voiceprints yet (run Fusion with diarize on; for folders done before: Fusion \
                 --backfill-voices FOLDER)"
                    .into(),
            ));
        }
        let qv = fusion_catalogue::vec::unit32(q);
        if mat.first().map_or(0, Vec::len) != qv.len() {
            return Err(Fail::System(
                "voiceprint size mismatch: the catalogue was built with a different voice model"
                    .into(),
            ));
        }
        let mut sims: Vec<(usize, f32)> = Vec::with_capacity(mat.len());
        for (i, row) in mat.iter().enumerate() {
            sims.push((i, fusion_catalogue::vec::dot32(row, &qv)?));
        }
        // (best first; equal ones in the catalogue's order)
        sims.sort_by(|a, b| b.1.total_cmp(&a.1));
        let min = min_sim as f32;
        let mut hits: Vec<Py> = Vec::new();
        for (i, sim) in sims {
            let r = &rows[i];
            if exclude.is_some_and(|x| get(r, "id") == x) {
                continue;
            }
            if sim < min || hits.len() as i64 >= top {
                break;
            }
            let mut hit = d(vec![
                ("speaker_id", get(r, "id").clone()),
                ("path", get(r, "path").clone()),
                ("label", get(r, "label").clone()),
                ("voice", get(r, "voice").clone()),
                (
                    "similarity",
                    Py::Float(pycompat::round_float(f64::from(sim), 3)),
                ),
                ("seconds", get(r, "seconds").clone()),
                ("turns", get(r, "turns").clone()),
            ]);
            let (times, w) = st.windows(get(r, "id"))?;
            let found = if times.is_empty() {
                Py::List(Vec::new())
            } else {
                let mut ws = Vec::with_capacity(w.len());
                for row in &w {
                    ws.push(fusion_catalogue::vec::dot32(row, &qv)?);
                }
                ranges(&times, &ws, MATCH_SIM.min(f64::from(sim) - 0.05))?
            };
            hit.insert(s("ranges"), found);
            hits.push(Py::Dict(hit));
        }
        Ok(hits)
    })();
    let _ = st.close();
    done
}

/// `store.speaker(ref)` / `store.voice(name)`: the print to look for, and the speaker to leave out.
fn lookup(
    ns: &pycompat::argparse::Namespace,
    cfg: &fusion_config::settings::Settings,
) -> Result<(Query, Option<Py>), Fail> {
    let st = C::open_store(cfg, true)?;
    let done = (|| -> Result<(Query, Option<Py>), Fail> {
        let like = arg(ns, "like");
        if like.truthy() {
            let reference = like.to_str();
            let Some(sp) = st.speaker(&reference)? else {
                return Err(Fail::System(format!(
                    "no speaker {} (fusion speakers lists them)",
                    pycompat::str_repr(&reference)
                )));
            };
            let label = format!(
                "{}:{}",
                get(&sp, "path").to_str(),
                get(&sp, "label").to_str()
            );
            let vector = fusion_catalogue::vec::vec(get(&sp, "centroid"))?;
            return Ok((
                Query {
                    label,
                    vector,
                    seconds: 0.0,
                },
                Some(get(&sp, "id").clone()),
            ));
        }
        let name = arg(ns, "name");
        let shown = match name {
            Py::Str(n) => pycompat::str_repr(n),
            other => other.repr(),
        };
        let v = st.voice(name)?;
        let centroid = v
            .as_ref()
            .and_then(|v| v.get_str("centroid"))
            .cloned()
            .unwrap_or(Py::None);
        if v.as_ref().is_none_or(|v| !Py::Dict(v.clone()).truthy()) || matches!(centroid, Py::None)
        {
            return Err(Fail::System(format!(
                "no named voice {shown} (fusion name --list)"
            )));
        }
        Ok((
            Query {
                label: name.to_str(),
                vector: fusion_catalogue::vec::vec(&centroid)?,
                seconds: 0.0,
            },
            None,
        ))
    })();
    let _ = st.close();
    done
}

pub fn voice(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "voice",
        "Find recordings (and the moments in them) where a voice speaks.",
    );
    p.add(
        &["clip"],
        Opts::new()
            .nargs(Nargs::Optional)
            .help("audio/video with the voice to look for"),
    );
    p.add(
        &["--from"],
        Opts::new()
            .dest("t_from")
            .help("start of the voice in the clip (83, 1:23, 00:01:23.5)"),
    );
    p.add(
        &["--to"],
        Opts::new()
            .dest("t_to")
            .help("end of the voice in the clip"),
    );
    p.add(
        &["--like"],
        Opts::new()
            .help("an indexed speaker instead of a clip: id or path:S1 (see fusion speakers)"),
    );
    p.add(
        &["--name"],
        Opts::new().help("a named voice (see fusion name)"),
    );
    p.add(
        &["--all-speakers"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("search for every voice in the clip, not just the main one"),
    );
    p.add(
        &["--top"],
        Opts::new().typ(Type::Int).default_value(int(20)),
    );
    p.add(
        &["--min"],
        Opts::new()
            .dest("min_sim")
            .typ(Type::Float)
            .default_value(Py::Float(MATCH_SIM))
            .help(&format!(
                "cosine similarity that counts as a match (default {})",
                pycompat::float_repr(MATCH_SIM)
            )),
    );
    p.add(
        &["--assign"],
        Opts::new()
            .metavar("NAME")
            .help("name every matching speaker NAME"),
    );
    p.add(
        &["--device"],
        Opts::new().str_choices(&["auto", "cuda", "mps", "cpu"]),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let given = ["clip", "like", "name"]
        .iter()
        .filter(|k| !matches!(arg(&ns, k), Py::None))
        .count();
    if given != 1 {
        return Err(Fail::Parse(p.error(
            "give one of: CLIP, --like SPEAKER, --name VOICE",
            ctx.width,
        )));
    }
    let cfg = C::settings(ctx, &ns, &[("device", arg(&ns, "device").clone())])?;
    let clip = arg(&ns, "clip");
    let (queries, exclude): (Vec<Query>, Option<Py>) = if clip.truthy() {
        if let Err(e) = fusion_ml::environment() {
            return Err(Fail::System(format!("voice search needs onnxruntime: {e}")));
        }
        let mut qs = clip_queries(
            ctx,
            &cfg,
            &clip.to_str(),
            parse_time(arg(&ns, "t_from"))?,
            parse_time(arg(&ns, "t_to"))?,
        )?;
        if !arg(&ns, "all_speakers").truthy() {
            qs.truncate(1);
        }
        (qs, None)
    } else {
        let (q, ex) = lookup(&ns, &cfg)?;
        (vec![q], ex)
    };
    let top =
        fusion_reads::py::py_int(arg(&ns, "top")).map_err(|e| PyError::new("ValueError", e))?;
    let min_sim = match arg(&ns, "min_sim") {
        Py::Float(x) => *x,
        other => number(other),
    };
    let mut results: Vec<Py> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    let mut matched: Vec<Py> = Vec::new();
    let clip_name = PurePath::new(&clip.to_str()).name().to_string();
    for (k, q) in queries.iter().enumerate() {
        let hits = voice_search(&cfg, &q.vector, top, min_sim, exclude.as_ref())?;
        if clip.truthy() {
            let nth = if queries.len() > 1 {
                format!("voice {} of {}", k + 1, queries.len())
            } else {
                "main voice".into()
            };
            lines.push(format!(
                "{nth} in {clip_name} (~{}s):",
                pf(&Py::Float(q.seconds), ".0f")?
            ));
        } else {
            lines.push(format!("like {}:", q.label));
        }
        for h in &hits {
            let Py::Dict(h) = h else { continue };
            let voice = get(h, "voice");
            let named = if voice.truthy() {
                format!(" ({})", voice.to_str())
            } else {
                String::new()
            };
            let secs = get(h, "seconds");
            let minutes = if secs.truthy() { number(secs) } else { 0.0 } / 60.0;
            lines.push(format!(
                "  {}  #{} {}{named}  {} min  {}",
                pf(get(h, "similarity"), ".2f")?,
                pf(get(h, "speaker_id"), "<5")?,
                get(h, "label").to_str(),
                pf(&Py::Float(minutes), "5.1f")?,
                get(h, "path").to_str()
            ));
            if let Py::List(rs) = get(h, "ranges")
                && !rs.is_empty()
            {
                let shown: Vec<String> = rs
                    .iter()
                    .take(6)
                    .map(|r| match r {
                        Py::List(v) if v.len() >= 2 => format!(
                            "{}-{}",
                            hms(fusion_reads::py::number(&v[0]), false),
                            hms(fusion_reads::py::number(&v[1]), false)
                        ),
                        _ => String::new(),
                    })
                    .collect();
                let more = if rs.len() > 6 {
                    format!("  (+{} more)", rs.len() - 6)
                } else {
                    String::new()
                };
                lines.push(format!("         {}{more}", shown.join("  ")));
            }
            if !matched.contains(get(h, "speaker_id")) {
                matched.push(get(h, "speaker_id").clone());
            }
        }
        if hits.is_empty() {
            lines.push("  no match".into());
        }
        results.push(Py::Dict(d(vec![
            ("query", s(&q.label)),
            ("matches", Py::List(hits)),
        ])));
    }
    let any = results.iter().any(|r| match r {
        Py::Dict(r) => get(r, "matches").truthy(),
        _ => false,
    });
    if arg(&ns, "assign").truthy() {
        let name = text(&ns, "assign");
        let mut ids: Vec<i64> = matched
            .iter()
            .filter_map(|v| fusion_reads::py::py_int(v).ok())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        if !ids.is_empty() {
            let st = C::open_store(&cfg, true)?;
            let named = st.name_speakers(&name, &ids);
            let _ = st.close();
            named?;
            lines.push(format!(
                "named {} speaker{} {}",
                ids.len(),
                if ids.len() != 1 { "s" } else { "" },
                pycompat::str_repr(&name)
            ));
        }
    }
    C::out(&ns, &Py::List(results), &lines.join("\n"));
    Ok(if any { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_parse_as_the_original() {
        assert_eq!(parse_time(&s("83")).ok().flatten(), Some(83.0));
        assert_eq!(parse_time(&s("1:23")).ok().flatten(), Some(83.0));
        assert_eq!(parse_time(&s("00:01:23.5")).ok().flatten(), Some(83.5));
        assert_eq!(parse_time(&s("")).ok().flatten(), None);
        assert_eq!(parse_time(&Py::None).ok().flatten(), None);
        assert!(parse_time(&s("x")).is_err());
    }

    #[test]
    fn matching_windows_join_into_stretches() {
        let t = |a: f64, b: f64| (Py::Float(a), Py::Float(b));
        let times = [t(0.0, 3.0), t(3.0, 6.0), t(6.0, 9.0), t(20.0, 23.0)];
        let got = ranges(&times, &[0.5, 0.1, 0.6, 0.7], 0.45).ok();
        let want = Py::List(vec![
            Py::List(vec![Py::Float(0.0), Py::Float(9.0), Py::Float(0.6)]),
            Py::List(vec![Py::Float(20.0), Py::Float(23.0), Py::Float(0.7)]),
        ]);
        assert_eq!(got, Some(want));
    }
}
