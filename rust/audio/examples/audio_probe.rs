//! For rust/tools/audio_parity.py: reads a JSON list of calls (`[name, [args...]]`) from the file given
//! and prints one JSON line per call: `{"ok": value}` or `{"err": [kind, message]}`. Raw audio for
//! `resample` and `clicks` comes and goes as files of float32 / float64 samples.

use std::path::{Path, PathBuf};

use fusion_audio as a;
use fusion_config::{PyError, Result};
use pycompat::{Dict, Py};

fn bad(m: &str) -> PyError {
    PyError::new("ProbeError", m)
}

fn arg(args: &[Py], i: usize) -> &Py {
    args.get(i).unwrap_or(&Py::None)
}

fn text(args: &[Py], i: usize) -> Result<String> {
    match arg(args, i) {
        Py::Str(s) => Ok(s.clone()),
        other => Err(bad(&format!("argument {i} isn't text: {}", other.repr()))),
    }
}

fn float(args: &[Py], i: usize) -> Result<f64> {
    fusion_reads::py::number(arg(args, i))
        .ok_or_else(|| bad(&format!("argument {i} isn't a number")))
}

fn opt_float(args: &[Py], i: usize) -> Result<Option<f64>> {
    match arg(args, i) {
        Py::None => Ok(None),
        _ => float(args, i).map(Some),
    }
}

fn int(args: &[Py], i: usize) -> Result<i64> {
    match arg(args, i) {
        Py::Int(n) => n.to_string().parse().map_err(|_| bad("an int too large")),
        other => Err(bad(&format!("argument {i} isn't an int: {}", other.repr()))),
    }
}

fn list(args: &[Py], i: usize) -> Result<Vec<Py>> {
    match arg(args, i) {
        Py::List(v) | Py::Tuple(v) => Ok(v.clone()),
        other => Err(bad(&format!("argument {i} isn't a list: {}", other.repr()))),
    }
}

fn strings(args: &[Py], i: usize) -> Result<Vec<String>> {
    list(args, i)?
        .iter()
        .map(|v| {
            v.str_value()
                .map(str::to_string)
                .ok_or_else(|| bad("not text"))
        })
        .collect()
}

fn pairs_f(args: &[Py], i: usize) -> Result<Vec<(f64, f64)>> {
    list(args, i)?
        .iter()
        .map(|p| {
            let v = [p.clone()];
            let inner = list(&v, 0)?;
            Ok((float(&inner, 0)?, float(&inner, 1)?))
        })
        .collect()
}

fn pairs_i(args: &[Py], i: usize) -> Result<Vec<(i64, i64)>> {
    list(args, i)?
        .iter()
        .map(|p| {
            let v = [p.clone()];
            let inner = list(&v, 0)?;
            Ok((int(&inner, 0)?, int(&inner, 1)?))
        })
        .collect()
}

fn f(x: f64) -> Py {
    Py::Float(x)
}

fn i(x: i64) -> Py {
    Py::Int(x.into())
}

fn s(x: impl Into<String>) -> Py {
    Py::Str(x.into())
}

fn pair_list_f(v: &[(f64, f64)]) -> Py {
    Py::List(
        v.iter()
            .map(|(a, b)| Py::List(vec![f(*a), f(*b)]))
            .collect(),
    )
}

fn pair_list_i(v: &[(i64, i64)]) -> Py {
    Py::List(
        v.iter()
            .map(|(a, b)| Py::List(vec![i(*a), i(*b)]))
            .collect(),
    )
}

fn opt(v: Option<f64>) -> Py {
    v.map_or(Py::None, f)
}

fn strs(v: &[String]) -> Py {
    Py::List(v.iter().map(|x| s(x.as_str())).collect())
}

fn read_f32(p: &str) -> Result<Vec<f32>> {
    let bytes = std::fs::read(p).map_err(|e| bad(&format!("{p}: {e}")))?;
    Ok(bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect())
}

fn read_f64(p: &str) -> Result<Vec<f64>> {
    let bytes = std::fs::read(p).map_err(|e| bad(&format!("{p}: {e}")))?;
    Ok(bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|c| f64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]))
        .collect())
}

fn call(name: &str, x: &[Py]) -> Result<Py> {
    Ok(match name {
        "level_filter" => a::level_filter(&text(x, 0)?).map_or(Py::None, s),
        "auto_lift" => s(a::auto_lift(opt_float(x, 0)?, opt_float(x, 1)?)),
        "noise_floor_from_astats" => opt(a::noise_floor_from_astats(&text(x, 0)?)?),
        "speech_level_from_astats" => opt(a::speech_level_from_astats(&text(x, 0)?)?),
        "speech_segments_from_silencedetect" => pair_list_f(
            &a::speech_segments_from_silencedetect(&text(x, 0)?, float(x, 1)?)?,
        ),
        "silence_filter" => {
            // pipeline.py: margin, shortest = A.SILENCE.get(cut, ...); thresh = min(max(...)); the filter
            let (margin, shortest) = a::silence(&text(x, 1)?);
            let thresh = a::silence_threshold(float(x, 0)?, margin);
            Py::List(vec![
                thresh.to_py(),
                s(a::silencedetect_filter(thresh, shortest)),
            ])
        }
        "timemap" => {
            let m = a::TimeMap::new(pairs_f(x, 0)?);
            let mut out = Vec::new();
            for q in list(x, 1)? {
                let v = [q];
                let t = list(&v, 0)?;
                out.push(f(m.call(float(&t, 0)?, arg(&t, 1).truthy())));
            }
            let inv = list(x, 2)?
                .iter()
                .map(|t| fusion_reads::py::number(t).map_or(Py::None, |t| f(m.inverse(t))))
                .collect();
            Py::List(vec![Py::List(out), Py::List(inv), f(m.total)])
        }
        "speech_pieces" => {
            let spans = if matches!(arg(x, 0), Py::None) {
                None
            } else {
                Some(pairs_i(x, 0)?)
            };
            pair_list_i(&a::speech_pieces(spans.as_deref(), int(x, 1)?, int(x, 2)?))
        }
        "choose_split" => {
            let cuts = list(x, 2)?
                .iter()
                .map(|c| int(std::slice::from_ref(c), 0))
                .collect::<Result<Vec<i64>>>()?;
            i(a::choose_split(int(x, 0)?, int(x, 1)?, cuts))
        }
        "media_info" => Py::Dict(a::media_info(arg(x, 0))?),
        "media_info_from_ffmpeg" => Py::Dict(a::media_info_from_ffmpeg(&text(x, 0)?)?),
        "mp4_boxes" => strs(&a::mp4_boxes(Path::new(&text(x, 0)?), int(x, 1)? as usize)?),
        "sniff" => s(a::sniff(Path::new(&text(x, 0)?))?),
        "fs_info" => Py::Dict(a::fs_info(Path::new(&text(x, 0)?))?),
        "content_key" => {
            let size = match arg(x, 1) {
                Py::None => None,
                _ => Some(int(x, 1)? as u64),
            };
            s(a::content_key(Path::new(&text(x, 0)?), size)?)
        }
        "audio_key" => s(a::audio_key(Path::new(&text(x, 0)?))?),
        "archive_meta" => a::archive_meta(Path::new(&text(x, 0)?))?.map_or(Py::None, Py::Dict),
        "quality" => Py::Dict(a::quality(Path::new(&text(x, 0)?))?),
        "quality_unrounded" => Py::Dict(a::quality::quality_unrounded(Path::new(&text(x, 0)?))?),
        "clicks" => i(a::clicks(&read_f64(&text(x, 0)?)?, int(x, 1)? as u32)),
        "parse_steps" => strs(&a::parse_steps(&text(x, 0)?)?),
        "plan_steps" => strs(&a::plan_steps(
            &text(x, 0)?,
            arg(x, 1),
            &strings(x, 2)?,
            &text(x, 3)?,
        )?),
        "dsp_filter" => a::dsp_filter(&strings(x, 0)?, arg(x, 1))?.map_or(Py::None, s),
        "model_steps" => strs(&a::model_steps(&strings(x, 0)?)),
        "prep_clean" => Py::Dict(a::prep::clean(arg(x, 0))?),
        "prep_values" => Py::Dict(a::prep::values(arg(x, 0))?),
        "prep_flags" => strs(&a::prep::flags(arg(x, 0))),
        "resample" => {
            let inp = text(x, 0)?;
            let y = a::resample(&read_f32(&inp)?, int(x, 1)? as u32, int(x, 2)? as u32)?;
            let bytes: Vec<u8> = y.iter().flat_map(|v| v.to_le_bytes()).collect();
            std::fs::write(format!("{inp}.out"), bytes).map_err(|e| bad(&e.to_string()))?;
            i(y.len() as i64)
        }
        "fit_length" => {
            let v: Vec<f64> = list(x, 0)?
                .iter()
                .filter_map(fusion_reads::py::number)
                .collect();
            Py::List(
                a::fit_length(&v, int(x, 1)? as usize)
                    .into_iter()
                    .map(f)
                    .collect(),
            )
        }
        "cut_spans" => pair_list_i(&a::cut_spans(
            Path::new(&text(x, 0)?),
            &pairs_f(x, 1)?,
            Path::new(&text(x, 2)?),
        )?),
        "write_pieces" => f(a::write_pieces(
            Path::new(&text(x, 0)?),
            Path::new(&text(x, 1)?),
            &pairs_i(x, 2)?,
        )?),
        "frames" => i(a::frames(Path::new(&text(x, 0)?))? as i64),
        "duration" => f(a::duration(Path::new(&text(x, 0)?))?),
        "read_f32" => {
            // soundfile's sf.read(path, dtype="float32") written as raw float32 to <out>
            let mut sf = a::sound::SoundFile::open(Path::new(&text(x, 0)?))?;
            let y = sf.read_f32(-1)?;
            let bytes: Vec<u8> = y.iter().flat_map(|v| v.to_le_bytes()).collect();
            std::fs::write(text(x, 1)?, bytes).map_err(|e| bad(&e.to_string()))?;
            Py::List(vec![
                i(i64::from(sf.info.samplerate)),
                i(i64::from(sf.info.channels)),
                i(sf.info.frames as i64),
            ])
        }
        "read_i16" => {
            let mut sf = a::sound::SoundFile::open(Path::new(&text(x, 0)?))?;
            let y = sf.read_i16(-1)?;
            let bytes: Vec<u8> = y.iter().flat_map(|v| v.to_le_bytes()).collect();
            std::fs::write(text(x, 1)?, bytes).map_err(|e| bad(&e.to_string()))?;
            i(y.len() as i64)
        }
        "ffmpeg_exe" => a::ffmpeg_exe(&text(x, 0)?).map_or(Py::None, s),
        "ffprobe_exe" => a::ffprobe_exe(&text(x, 0)?).map_or(Py::None, s),
        "need_ffmpeg" => s(a::need_ffmpeg(&text(x, 0)?)?),
        "tool_report" => Py::Dict(a::tool_report(&text(x, 0)?)),
        "probe_cmd" => a::probe_cmd(&text(x, 0)?, &text(x, 1)?).map_or(Py::None, |v| strs(&v)),
        "run" => {
            let p = a::run(&strings(x, 0)?, arg(x, 1).truthy())?;
            Py::List(vec![i(i64::from(p.returncode)), s(p.stdout), s(p.stderr)])
        }
        "rescue" => {
            let r = a::rescue(
                Path::new(&text(x, 0)?),
                Path::new(&text(x, 1)?),
                &text(x, 2)?,
                &|m| eprintln!("{m}"),
            )?;
            Py::List(vec![
                r.args.as_deref().map_or(Py::None, strs),
                s(r.file.to_string_lossy()),
                s(r.what),
            ])
        }
        "preflight" => Py::Dict(a::restore::preflight(&text(x, 0)?)?),
        "available" => {
            let mut d = Dict::new();
            for (k, v) in a::restore::available() {
                d.insert(s(k), s(v));
            }
            Py::Dict(d)
        }
        "run_steps" => {
            let o = a::restore::Options {
                device: "cpu".into(),
                cache: PathBuf::from(text(x, 3)?),
                audiosep_dir: String::new(),
                bandwidth_hz: match arg(x, 4) {
                    Py::None => None,
                    _ => Some(int(x, 4)?),
                },
                threads: 1,
                hum_hz: opt_float(x, 5)?,
            };
            Py::Dict(a::restore::run_steps(
                Path::new(&text(x, 0)?),
                Path::new(&text(x, 1)?),
                &strings(x, 2)?,
                &o,
            )?)
        }
        other => return Err(bad(&format!("no such call: {other}"))),
    })
}

fn main() {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: audio_probe CALLS.json");
        std::process::exit(2);
    };
    let calls = std::fs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|t| pycompat::json_loads(&t));
    let calls = match calls {
        Ok(Py::List(v)) => v,
        other => {
            eprintln!("{path}: not a list of calls ({other:?})");
            std::process::exit(2);
        }
    };
    for c in calls {
        let one = [c];
        let (name, args) = match list(&one, 0) {
            Ok(parts) => (
                text(&parts, 0).unwrap_or_default(),
                list(&parts, 1).unwrap_or_default(),
            ),
            Err(_) => (String::new(), Vec::new()),
        };
        let mut d = Dict::new();
        match call(&name, &args) {
            Ok(v) => d.insert(s("ok"), v),
            Err(e) => d.insert(s("err"), Py::List(vec![s(e.kind), s(e.message)])),
        }
        println!(
            "{}",
            pycompat::json_dumps(&Py::Dict(d), false)
                .unwrap_or_else(|e| format!("{{\"err\": [\"ProbeError\", {e:?}]}}"))
        );
    }
}
