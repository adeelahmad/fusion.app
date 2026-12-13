//! The files a run takes (pipeline.py's `select_files`, select.py's `by_media`): discovery under the
//! inputs, then the duration / recording-date limits, from the catalogue when it has the file at its
//! current size, else from ffprobe.

use std::collections::HashMap;
use std::path::PathBuf;

use fusion_audio as A;
use fusion_config::Settings;
use fusion_reads::select::{Counts, Discovery, Filters, file_date};
use pycompat::Py;

/// select.py's `summary`: "12 ignored, 3 by date, 1 by size" (empty when nothing was left out).
pub fn summary(counts: &Counts) -> String {
    let get = |k: &str| counts.iter().find(|(x, _)| x == k).map_or(0, |(_, n)| *n);
    ["ignored", "date", "size", "duration"]
        .iter()
        .filter_map(|k| {
            let n = get(k);
            (n != 0).then(|| {
                if *k == "ignored" {
                    format!("{n} ignored")
                } else {
                    format!("{n} by {k}")
                }
            })
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn count(counts: &mut Counts, why: &str) {
    match counts.iter_mut().find(|(k, _)| k == why) {
        Some(e) => e.1 += 1,
        None => counts.push((why.to_string(), 1)),
    }
}

/// `parse_media_date`: a container's creation tag ('2023-05-02T10:11:12.000000Z', '2023-05-02
/// 10:11:12', '2023') as seconds since the epoch.
pub fn parse_media_date(value: &Py) -> Option<f64> {
    if !value.truthy() {
        return None;
    }
    let text = value.to_str();
    let s = pycompat::strip(&text);
    let iso = if !s.contains('T') && s.contains(' ') {
        s.replace('Z', "+00:00").replacen(' ', "T", 1)
    } else {
        s.replace('Z', "+00:00")
    };
    if let Ok(m) = pycompat::datetime::fromisoformat(&iso) {
        return m.timestamp().ok();
    }
    let digits = |t: &str, n: usize| t.len() >= n && t[..n].bytes().all(|b| b.is_ascii_digit());
    if !digits(s, 4) {
        return None;
    }
    let year: i64 = s[..4].parse().ok()?;
    let mut rest = &s[4..];
    let mut part = || -> Option<i64> {
        let sep = rest.chars().next()?;
        if !matches!(sep, '-' | ':' | '/') || !digits(&rest[1..], 2) {
            return None;
        }
        let v = rest[1..3].parse().ok();
        rest = &rest[3..];
        v
    };
    let month = part();
    let day = month.and_then(|_| part());
    pycompat::datetime::date_checked(year, month.unwrap_or(1), day.unwrap_or(1))
        .ok()?
        .timestamp()
        .ok()
}

/// `Filters.media_reason`: why a file is left out by its length or recording date ("" when it isn't).
pub fn media_reason(
    f: &Filters,
    duration: Option<f64>,
    recorded: Option<f64>,
    meta: &std::fs::Metadata,
) -> &'static str {
    if let Some(d) = duration
        && (f.dur_lo.is_some_and(|lo| d < lo) || f.dur_hi.is_some_and(|hi| d > hi))
    {
        return "duration";
    }
    if f.dates() && f.field == "recorded" {
        // no recording date in the file: fall back to its created date
        let when = recorded.unwrap_or_else(|| file_date(meta, "created"));
        if !f.date_ok(Some(when)) {
            return "date";
        }
    }
    ""
}

/// The discovery settings of a run.
fn discovery(cfg: &Settings) -> fusion_config::Result<Discovery<'static>> {
    let list = |k: &str| -> fusion_config::Result<Vec<String>> {
        Ok(fusion_reads::py::iter_or_empty(Some(cfg.get(k)))?
            .iter()
            .map(Py::to_str)
            .collect())
    };
    Ok(Discovery {
        inputs: list("inputs")?,
        ignore: list("ignore")?,
        extensions: list("extensions")?,
        include_hidden: cfg.get("include_hidden").truthy(),
        filters: Filters::new(cfg, None)?,
        output_suffixes: &fusion_reads::outputs::OUTPUT_SUFFIXES,
        own_dirs: &fusion_reads::outputs::OWN_DIRS,
    })
}

/// `discover`: media files under the inputs that the ignore globs and the size / date limits keep.
pub fn discover(cfg: &Settings, counts: &mut Counts) -> fusion_config::Result<Vec<PathBuf>> {
    fusion_reads::select::discover(&discovery(cfg)?, counts)
}

/// (files, left out by reason, durations learnt on the way).
pub type Selected = (Vec<PathBuf>, Counts, HashMap<PathBuf, f64>);

/// `select_files`: discover() plus the duration / recording-date limits.
pub async fn select_files(cfg: &Settings, log: &dyn Fn(&str)) -> fusion_config::Result<Selected> {
    let mut counts = Counts::new();
    let files = discover(cfg, &mut counts)?;
    let flt = Filters::new(cfg, None)?;
    if !flt.needs_media() || files.is_empty() {
        return Ok((files, counts, HashMap::new()));
    }
    let db = crate::work::text(cfg.get("db"));
    let store = if !db.is_empty() && std::path::Path::new(&db).is_file() {
        fusion_catalogue::Store::new(&db)
            .and_then(fusion_catalogue::Store::open)
            .ok()
    } else {
        None
    };
    let setting = crate::work::text(cfg.get("ffmpeg_path"));
    let (kept, durations) = by_media(&flt, files, &mut counts, store.as_ref(), &setting, log).await;
    if let Some(st) = store {
        let _ = st.close();
    }
    Ok((kept, counts, durations))
}

/// The length and recording date of a file: the catalogue's when it has the file at its current size,
/// else ffprobe's (a .whisper archive's own metadata).
async fn info(
    src: &std::path::Path,
    store: Option<&fusion_catalogue::Store>,
    setting: &str,
) -> std::io::Result<(Option<f64>, Option<f64>)> {
    let st = std::fs::metadata(src)?;
    if let Some(store) = store
        && let Ok(Some(row)) = store.media(&Py::Str(crate::batch::resolve(src)))
    {
        let size_ok =
            fusion_reads::db::i(row.get_str("size").unwrap_or(&Py::None)) == Some(st.len() as i64);
        let duration = row
            .get_str("duration")
            .filter(|d| d.truthy())
            .map(crate::work::number);
        if size_ok && duration.is_some() {
            return Ok((
                duration,
                parse_media_date(row.get_str("created").unwrap_or(&Py::None)),
            ));
        }
    }
    let suffix =
        pycompat::lower(fusion_config::path::PurePath::new(&src.to_string_lossy()).suffix());
    if suffix == ".whisper" {
        let meta = A::archive_meta(src).ok().flatten();
        let dur = meta.and_then(|m| match m.get_str("duration") {
            Some(Py::Int(i)) => Some(pycompat::int_to_f64(i)),
            Some(Py::Float(x)) => Some(*x),
            _ => None,
        });
        return Ok((dur, None));
    }
    let Some(cmd) = A::probe_cmd(&src.to_string_lossy(), setting) else {
        return Ok((None, None));
    };
    let out = tokio::process::Command::new(&cmd[0])
        .args(&cmd[1..])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .await?;
    let text = String::from_utf8_lossy(&out.stdout);
    let Ok(doc) = pycompat::json_loads(if text.is_empty() { "{}" } else { &text }) else {
        return Ok((None, None));
    };
    let Ok(mi) = A::media_info(&doc) else {
        return Ok((None, None));
    };
    let duration = match mi.get_str("duration") {
        Some(Py::None) | None => None,
        Some(v) => Some(crate::work::number(v)),
    };
    Ok((
        duration,
        parse_media_date(mi.get_str("created").unwrap_or(&Py::None)),
    ))
}

/// `by_media`: the duration / recording-date limits (8 files looked at at once). The files kept, and
/// the durations learnt.
pub async fn by_media(
    flt: &Filters,
    files: Vec<PathBuf>,
    counts: &mut Counts,
    store: Option<&fusion_catalogue::Store>,
    setting: &str,
    log: &dyn Fn(&str),
) -> (Vec<PathBuf>, HashMap<PathBuf, f64>) {
    let mut durations = HashMap::new();
    if files.len() > 50 {
        log(&format!(
            "checking the duration{} of {} files for the filters",
            if files.len() != 1 { "s" } else { "" },
            files.len()
        ));
    }
    let (mut done, mut last) = (0usize, std::time::Instant::now());
    let mut kept = Vec::new();
    for chunk in files.chunks(8) {
        let got =
            crate::batch::futures_join_all(chunk.iter().map(|f| info(f, store, setting))).await;
        for (src, r) in chunk.iter().zip(got) {
            let Ok((dur, rec)) = r else {
                continue;
            };
            let Ok(st) = std::fs::metadata(src) else {
                continue;
            };
            done += 1;
            if last.elapsed().as_secs_f64() > 15.0 {
                last = std::time::Instant::now();
                log(&format!("  {done}/{} checked", files.len()));
            }
            if let Some(d) = dur {
                durations.insert(src.clone(), d);
            }
            let why = media_reason(flt, dur, rec, &st);
            if why.is_empty() {
                kept.push(src.clone());
            } else {
                count(counts, why);
            }
        }
    }
    (kept, durations)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn left_out_in_the_original_words() {
        let counts: Counts = vec![
            ("size".into(), 1),
            ("ignored".into(), 12),
            ("date".into(), 3),
        ];
        assert_eq!(summary(&counts), "12 ignored, 3 by date, 1 by size");
        assert_eq!(summary(&Counts::new()), "");
    }

    #[test]
    fn media_dates() {
        let s = |v: &str| Py::Str(v.into());
        assert_eq!(
            parse_media_date(&s("2023-05-02T10:11:12.000000Z")),
            Some(1683022272.0)
        );
        assert!(parse_media_date(&s("2023")).is_some());
        assert!(parse_media_date(&s("2023:05")).is_some());
        assert_eq!(parse_media_date(&s("")), None);
        assert_eq!(parse_media_date(&s("soon")), None);
    }
}
