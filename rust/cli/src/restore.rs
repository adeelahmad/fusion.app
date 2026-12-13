//! `pytts restore` (commands.py): recordings repaired for listening, each written as
//! `<file>.restored.flac` (48 kHz where the steps allow, loudness-normalised). The same steps as the
//! pipeline's restore (fusion-audio): the recording is measured at 16 kHz, the steps planned from the
//! measures (or the list given), the DSP steps run through ffmpeg's filters on a 48 kHz decode, the
//! model steps through fusion-audio's `restore::run_steps` (GTCRN through fusion-ml, cathar's DSP for the
//! original's PyTorch-only models), and ffmpeg's loudnorm writes the FLAC.
//!
//! Before running, the original's preflight also made sure of every pipeline feature (VAD, the voice
//! model...); here only what restoring needs is checked: ffmpeg, and which steps this build has.

use std::path::{Path, PathBuf};

use fusion_audio as A;
use fusion_config::PyError;
use pycompat::argparse::{Kind, Nargs, Opts};
use pycompat::{Dict, Py};

use crate::common::{self as C, Ctx, Done, Fail, arg, d, s, text};

/// A temporary folder (tempfile.TemporaryDirectory), gone when dropped.
struct Tmp(PathBuf);

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn path_text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// `subprocess.run([ffmpeg, "-nostdin", "-y", "-v", "error", ...], check=True)`.
fn ffmpeg(ff: &str, args: &[&str]) -> Result<(), PyError> {
    let mut cmd: Vec<String> = [ff, "-nostdin", "-y", "-v", "error"]
        .iter()
        .map(|x| (*x).to_string())
        .collect();
    cmd.extend(args.iter().map(|x| (*x).to_string()));
    A::tools::run(&cmd, true).map(|_| ())
}

/// Python's `format(x, ".1e")` (fusion-reads' format-spec mini-language).
fn sci1(v: &Py) -> String {
    fusion_reads::pyfmt::format(v, ".1e").unwrap_or_else(|_| v.to_str())
}

/// `q.get(k, default)` as str() shows it.
fn shown(q: &Dict, k: &str, default: &str) -> String {
    q.get_str(k).map_or_else(|| default.to_string(), Py::to_str)
}

/// One file restored (or why not): the row the original's loop fills.
fn one(
    f: &str,
    ns_force: bool,
    out: Option<&str>,
    cfg: &fusion_config::Settings,
    available: &[String],
    ff: &str,
) -> Dict {
    let src = PathBuf::from(fusion_config::path::expanduser(
        f,
        &fusion_config::Env::process(),
    ));
    let mut row = d(vec![("file", s(path_text(&src)))]);
    let got = (|| -> Result<(), PyError> {
        let tmp = Tmp(fusion_reads::files_api::mkdtemp("pytts_r_")?);
        let is_whisper = src
            .extension()
            .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("whisper"));
        let media = if is_whisper {
            A::extract_whisper_audio(&src, &tmp.0)?
        } else {
            src.clone()
        };
        let raw16 = tmp.0.join("raw16.wav");
        let sr = A::prepare::SR.to_string();
        ffmpeg(
            ff,
            &[
                "-i",
                &path_text(&media),
                "-vn",
                "-ar",
                &sr,
                "-ac",
                "1",
                "-c:a",
                "pcm_s16le",
                &path_text(&raw16),
            ],
        )?;
        let q = A::quality(&raw16)?;
        let qp = Py::Dict(q.clone());
        let enhance = cfg.get("enhance").to_str();
        let denoiser = cfg.get("denoiser").to_str();
        let steps = A::plan_steps(&enhance, &qp, available, &denoiser)?;
        row.insert(s("quality"), qp.clone());
        row.insert(
            s("steps"),
            Py::List(steps.iter().map(|x| s(x.as_str())).collect()),
        );
        if steps.is_empty() && !ns_force {
            row.insert(s("result"), s("nothing to fix"));
            return Ok(());
        }
        let mut cur = tmp.0.join("r48.wav");
        ffmpeg(
            ff,
            &[
                "-i",
                &path_text(&media),
                "-vn",
                "-ar",
                "48000",
                "-ac",
                "1",
                "-c:a",
                "pcm_s16le",
                &path_text(&cur),
            ],
        )?;
        if let Some(flt) = A::dsp_filter(&steps, &qp)? {
            let nxt = tmp.0.join("rdsp.wav");
            ffmpeg(
                ff,
                &[
                    "-i",
                    &path_text(&cur),
                    "-af",
                    &flt,
                    "-c:a",
                    "pcm_s16le",
                    &path_text(&nxt),
                ],
            )?;
            cur = nxt;
        }
        let model_steps = A::model_steps(&steps);
        let mut rate: i64 = 48_000;
        if !model_steps.is_empty() {
            let nxt = tmp.0.join("rmodel.wav");
            let num = |k: &str| q.get_str(k).cloned().unwrap_or(Py::None);
            let o = A::restore::Options {
                device: cfg.get("device").to_str(),
                cache: fusion_pipeline::work::cache_dir(),
                audiosep_dir: cfg.get("audiosep_dir").to_str(),
                bandwidth_hz: fusion_reads::db::i(&num("bandwidth_hz")),
                threads: usize::try_from(
                    fusion_reads::db::i(cfg.get("threads")).unwrap_or(1).max(1),
                )
                .unwrap_or(1),
                hum_hz: match num("hum_hz") {
                    Py::None => None,
                    v => Some(fusion_pipeline::work::number(&v)),
                },
            };
            let rep = A::restore::run_steps(&cur, &nxt, &model_steps, &o)?;
            rate = rep
                .get_str("sample_rate")
                .and_then(fusion_reads::db::i)
                .unwrap_or(rate);
            cur = nxt;
        }
        let out_dir = match out {
            Some(o) => PathBuf::from(fusion_config::path::expanduser(
                o,
                &fusion_config::Env::process(),
            )),
            None => src.parent().map(Path::to_path_buf).unwrap_or_default(),
        };
        std::fs::create_dir_all(&out_dir)
            .map_err(|e| fusion_config::path::os_error(&e, &path_text(&out_dir)))?;
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let dest = out_dir.join(format!("{name}.restored.flac"));
        let out_rate = rate.max(16_000).to_string();
        ffmpeg(
            ff,
            &[
                "-i",
                &path_text(&cur),
                "-af",
                "loudnorm=I=-18:TP=-1.5:LRA=11",
                "-ar",
                &out_rate,
                "-c:a",
                "flac",
                &path_text(&dest),
            ],
        )?;
        row.insert(s("result"), s("restored"));
        row.insert(s("output"), s(path_text(&dest)));
        Ok(())
    })();
    if let Err(e) = got {
        row.insert(s("result"), s(format!("failed: {}: {}", e.kind, e.message)));
    }
    row
}

pub fn restore(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "restore",
        "Repair recordings for listening: writes <file>.restored.flac (48 kHz where the steps allow, loudness-normalised).",
    );
    p.add(&["files"], Opts::new().nargs(Nargs::OneOrMore));
    p.add(
        &["--steps"],
        Opts::new().default_value(s("auto")).help(
            "auto (measure, then fix what's wrong) or a list: declick,declip,dehum,gtcrn,isolate,lavasr,vocals,audiosep:<what to keep>",
        ),
    );
    p.add(
        &["--denoiser"],
        Opts::new().choices(vec![s("gtcrn"), s("isolate")]).help(
            "what auto uses on noisy audio: gtcrn (fast) or isolate (Inworld voice isolator, GPU)",
        ),
    );
    p.add(
        &["--out"],
        Opts::new().help("folder for the results (default: next to each file)"),
    );
    p.add(
        &["--force"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("write a copy even when auto finds nothing to fix"),
    );
    p.add(
        &["--device"],
        Opts::new().choices(vec![s("auto"), s("cuda"), s("mps"), s("cpu")]),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(
        ctx,
        &ns,
        &[
            ("device", arg(&ns, "device").clone()),
            ("enhance", arg(&ns, "steps").clone()),
            ("denoiser", arg(&ns, "denoiser").clone()),
        ],
    )?;
    let setting = cfg.get("ffmpeg_path").to_str();
    if let Err(e) = A::tools::need_ffmpeg(&setting) {
        return Err(Fail::System(e.message));
    }
    let restore = A::restore::preflight(&cfg.get("enhance").to_str()).map_err(Fail::Error)?;
    let available: Vec<String> = restore
        .iter()
        .filter(|(_, why)| !why.truthy())
        .map(|(k, _)| k.to_str())
        .collect();
    let ff = A::tools::need_ffmpeg(&setting).map_err(Fail::Error)?;
    let force = arg(&ns, "force").truthy();
    let out = Some(text(&ns, "out")).filter(|o| !o.is_empty());
    let files: Vec<String> = match arg(&ns, "files") {
        Py::List(v) => v.iter().map(Py::to_str).collect(),
        _ => Vec::new(),
    };
    let results: Vec<Dict> = files
        .iter()
        .map(|f| one(f, force, out.as_deref(), &cfg, &available, &ff))
        .collect();
    let mut lines = Vec::new();
    for r in &results {
        let q = match r.get_str("quality") {
            Some(Py::Dict(q)) => q.clone(),
            _ => Dict::new(),
        };
        let meas = format!(
            "SNR {} dB, bandwidth {} Hz, clipped {}, clicks/min {}, hum {} dB",
            shown(&q, "snr_db", "?"),
            shown(&q, "bandwidth_hz", "?"),
            sci1(q.get_str("clipped_ratio").unwrap_or(&Py::Int(0.into()))),
            shown(&q, "clicks_per_min", "?"),
            shown(&q, "hum_db", "?"),
        );
        let steps = match r.get_str("steps") {
            Some(Py::List(v)) if !v.is_empty() => {
                v.iter().map(Py::to_str).collect::<Vec<_>>().join(", ")
            }
            _ => "no steps".into(),
        };
        let result = r.get_str("result").map_or_else(String::new, Py::to_str);
        let mut line = format!("{}\n  {meas}\n  {steps} -> {result}", shown(r, "file", ""));
        if let Some(o) = r.get_str("output").filter(|o| o.truthy()) {
            line.push_str(&format!("\n  {}", o.to_str()));
        }
        lines.push(line);
    }
    let failed = results.iter().any(|r| {
        r.get_str("result")
            .is_some_and(|x| x.to_str().starts_with("failed"))
    });
    C::out(
        &ns,
        &Py::List(results.into_iter().map(Py::Dict).collect()),
        &lines.join("\n"),
    );
    Ok(i32::from(failed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scientific_like_python() {
        assert_eq!(sci1(&Py::Float(0.00012)), "1.2e-04");
        assert_eq!(sci1(&Py::Float(0.0)), "0.0e+00");
        assert_eq!(sci1(&Py::Int(0.into())), "0.0e+00");
        assert_eq!(sci1(&Py::Float(1234.0)), "1.2e+03");
        assert_eq!(sci1(&Py::Float(1.25e-100)), "1.3e-100");
        assert_eq!(sci1(&Py::Float(0.125)), "1.2e-01");
        assert_eq!(sci1(&Py::Float(f64::NAN)), "nan");
    }
}
