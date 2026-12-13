//! audio.py's restoration plan: the steps a run's `enhance` setting names (or `auto` picks from the
//! quality measurements) and the ffmpeg filter chain of the DSP ones.
//!
//! Two additions over the original, asked for by the user (2026-12-02): `dereverb` (cathar's de-reverb),
//! a step of its own that runs only when named (`auto` never picks it), and a `:cathar` option on each
//! DSP step (`declick:cathar`, `declip:cathar`, `dehum:cathar`) that runs cathar's version of it with the
//! model steps instead of ffmpeg's filter, so the two can be compared. Without them, every answer is
//! the original's.

use fusion_config::{PyError, Result};
use pycompat::Py;

/// Repairs ffmpeg's filters make (dsp_filter).
pub const DSP_STEPS: [&str; 3] = ["declick", "declip", "dehum"];
/// Repairs run on the samples (restore::run_steps); `dereverb` is this port's addition (cathar).
pub const MODEL_STEPS: [&str; 6] = [
    "gtcrn", "isolate", "lavasr", "vocals", "audiosep", "dereverb",
];
/// What `auto` uses on noisy audio: GTCRN (fast, 16 kHz) or the isolator.
pub const DENOISERS: [&str; 2] = ["gtcrn", "isolate"];
/// Every step, in the order the original lists them (and `dereverb` last).
pub const ALL_STEPS: [&str; 9] = [
    "declick", "declip", "dehum", "gtcrn", "isolate", "lavasr", "vocals", "audiosep", "dereverb",
];
/// The option that runs cathar's version of a DSP step (`declick:cathar`).
pub const CATHAR: &str = "cathar";

/// A step's name and option: `"audiosep:a woman speaking"` -> ("audiosep", "a woman speaking").
pub fn split_step(step: &str) -> (&str, &str) {
    step.split_once(':').unwrap_or((step, ""))
}

/// A DSP step asked for in cathar's version (`declick:cathar`).
pub fn uses_cathar(step: &str) -> bool {
    let (name, arg) = split_step(step);
    DSP_STEPS.contains(&name) && pycompat::lower(pycompat::strip(arg)) == CATHAR
}

/// `parse_steps(spec)`: `'declip, gtcrn, audiosep:a woman speaking'` -> `['declip', 'gtcrn',
/// 'audiosep:a woman speaking']`, the aliases made the steps' names; ValueError for a name it doesn't
/// know.
pub fn parse_steps(spec: &str) -> Result<Vec<String>> {
    let mut steps = Vec::new();
    for raw in spec.split(',') {
        let raw = pycompat::strip(raw);
        let low = pycompat::lower(raw);
        if raw.is_empty() || matches!(low.as_str(), "off" | "none" | "auto") {
            continue;
        }
        let (name, arg) = raw.split_once(':').unwrap_or((raw, ""));
        let mut name = pycompat::lower(pycompat::strip(name));
        let alias = match name.as_str() {
            "denoise" | "nr" => Some("gtcrn"),
            "superres" | "sr" | "bwe" => Some("lavasr"),
            "demucs" | "voice" => Some("vocals"),
            "isolator" | "voice-isolator" | "inworld" => Some("isolate"),
            _ => None,
        };
        if let Some(a) = alias {
            name = a.to_string();
        }
        if !ALL_STEPS.contains(&name.as_str()) {
            return Err(PyError::new(
                "ValueError",
                format!(
                    "unknown enhance step {}; choose from {} or auto",
                    pycompat::str_repr(&name),
                    ALL_STEPS.join(", ")
                ),
            ));
        }
        let arg = pycompat::strip(arg);
        steps.push(if arg.is_empty() {
            name
        } else {
            format!("{name}:{arg}")
        });
    }
    Ok(steps)
}

/// `q.get(key, default) <op> limit`'s left side as a number: TypeError as Python raises it for what
/// isn't one (`limit_type` is the limit's type: `int` or `float`).
fn measure(q: &Py, key: &str, default: f64, op: &str, limit_type: &str) -> Result<f64> {
    match fusion_reads::py::get_attr(q, key)? {
        Py::None if !fusion_reads::py::has(q, key) => Ok(default),
        Py::Bool(b) => Ok(f64::from(u8::from(*b))),
        Py::Int(i) => Ok(pycompat::int_to_f64(i)),
        Py::Float(x) => Ok(*x),
        other => Err(PyError::new(
            "TypeError",
            format!(
                "'{op}' not supported between instances of '{}' and '{limit_type}'",
                other.type_name()
            ),
        )),
    }
}

/// `plan_steps(spec, q, available, denoiser)`: the steps to run: the explicit list, or for `auto` what
/// the measurements call for (noisy audio goes through `denoiser` when it's available, else GTCRN).
/// `auto` never picks `dereverb` or a `:cathar` version: those run only when named.
pub fn plan_steps<S: AsRef<str>>(
    spec: &str,
    q: &Py,
    available: &[S],
    denoiser: &str,
) -> Result<Vec<String>> {
    let spec = pycompat::strip(if spec.is_empty() { "off" } else { spec });
    let low = pycompat::lower(spec);
    if matches!(low.as_str(), "" | "off" | "none") {
        return Ok(Vec::new());
    }
    if low != "auto" {
        return parse_steps(spec);
    }
    let have = |s: &str| available.iter().any(|a| a.as_ref() == s);
    let mut steps = Vec::new();
    if measure(q, "clipped_ratio", 0.0, ">", "float")? > 1e-4 {
        steps.push("declip".to_string());
    }
    if measure(q, "clicks_per_min", 0.0, ">", "int")? > 8.0 {
        steps.push("declick".to_string());
    }
    if measure(q, "hum_db", 0.0, ">", "int")? > 10.0 {
        steps.push("dehum".to_string());
    }
    if measure(q, "snr_db", 99.0, "<", "int")? < 18.0 {
        let pick = if have(denoiser) {
            Some(denoiser)
        } else if have("gtcrn") {
            Some("gtcrn")
        } else {
            None
        };
        if let Some(p) = pick {
            steps.push(p.to_string());
        }
    }
    if measure(q, "bandwidth_hz", 8000.0, "<", "int")? < 5000.0 && have("lavasr") {
        steps.push("lavasr".to_string());
    }
    Ok(steps)
}

/// `float(q.get("hum_hz") or 50.0)`.
fn hum_hz(q: &Py) -> Result<f64> {
    let v = fusion_reads::py::get_attr(q, "hum_hz")?.clone();
    if !v.truthy() {
        return Ok(50.0);
    }
    fusion_reads::py::py_float(&v).map_err(|e| PyError::parse(&e, "ValueError"))
}

/// `dsp_filter(steps, q)`: the ffmpeg -af chain for the DSP steps (in a fixed, sensible order), or
/// None. A step asked for in cathar's version isn't in it (restore::run_steps runs that one).
pub fn dsp_filter<S: AsRef<str>>(steps: &[S], q: &Py) -> Result<Option<String>> {
    let names: Vec<&str> = steps
        .iter()
        .map(AsRef::as_ref)
        .filter(|s| !uses_cathar(s))
        .map(|s| split_step(s).0)
        .collect();
    let mut parts = Vec::new();
    if names.contains(&"dehum") {
        let f0 = hum_hz(q)?;
        for k in 1..5 {
            parts.push(format!(
                "bandreject=f={}:width_type=q:w=25",
                pycompat::format_g(f0 * f64::from(k))
            ));
        }
    }
    if names.contains(&"declip") {
        parts.push("adeclip".to_string());
    }
    if names.contains(&"declick") {
        parts.push("adeclick".to_string());
    }
    Ok((!parts.is_empty()).then(|| parts.join(",")))
}

/// The steps restore::run_steps runs, in order: the model steps (pipeline.py's `[s for s in steps if
/// s.split(":")[0] in A.MODEL_STEPS]`) and the DSP steps asked for in cathar's version.
pub fn model_steps<S: AsRef<str>>(steps: &[S]) -> Vec<String> {
    steps
        .iter()
        .map(AsRef::as_ref)
        .filter(|s| MODEL_STEPS.contains(&split_step(s).0) || uses_cathar(s))
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_parse_with_their_aliases() {
        assert_eq!(
            parse_steps(" Declip , NR, audiosep: a woman speaking ,off").unwrap_or_default(),
            vec!["declip", "gtcrn", "audiosep:a woman speaking"]
        );
        let e = parse_steps("x")
            .err()
            .map(|e| e.message)
            .unwrap_or_default();
        assert_eq!(
            e,
            "unknown enhance step 'x'; choose from declick, declip, dehum, gtcrn, isolate, lavasr, vocals, audiosep, dereverb or auto"
        );
    }

    #[test]
    fn auto_follows_the_measurements() {
        let q = pycompat::json_loads(r#"{"clipped_ratio": 0.001, "clicks_per_min": 9.0, "hum_db": 12.0, "hum_hz": 60.0, "snr_db": 10.0, "bandwidth_hz": 3000}"#).unwrap_or(Py::None);
        let got = plan_steps("auto", &q, &ALL_STEPS, "isolate").unwrap_or_default();
        assert_eq!(got, vec!["declip", "declick", "dehum", "isolate", "lavasr"]);
        let got = plan_steps("auto", &q, &["gtcrn"], "isolate").unwrap_or_default();
        assert_eq!(got, vec!["declip", "declick", "dehum", "gtcrn"]);
        assert_eq!(
            dsp_filter(&got, &q).unwrap_or_default().as_deref(),
            Some(
                "bandreject=f=60:width_type=q:w=25,bandreject=f=120:width_type=q:w=25,bandreject=f=180:width_type=q:w=25,bandreject=f=240:width_type=q:w=25,adeclip,adeclick"
            )
        );
        assert_eq!(
            dsp_filter(&["declick:cathar", "declip"], &q)
                .unwrap_or_default()
                .as_deref(),
            Some("adeclip")
        );
        assert_eq!(
            model_steps(&["declick:cathar", "declip", "gtcrn", "dereverb"]),
            vec!["declick:cathar", "gtcrn", "dereverb"]
        );
    }
}
