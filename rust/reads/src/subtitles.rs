//! Subtitles made elsewhere: a `.srt` or `.vtt` a person or another program wrote for a recording becomes its
//! transcript here. The one there was is kept as a version, so History puts it back.
//!
//! Who's speaking comes from the file where it says so (`<v Clara>` in WebVTT, or a name and a colon that comes back),
//! and otherwise from the lines Fusion had at that time.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::activity::Entry;
use crate::api::{Api, Reply, Request};
use crate::db::{self, at};
use crate::py::{dict, int, list, number, s};
use crate::text as tx;

pub const ROUTES: [&str; 2] = [
    "GET /api/files/{id}/subtitles",
    "POST /api/files/{id}/subtitles",
];

/// The most a subtitle file may have: a day of talk is far less.
const MOST: u64 = 20 << 20;

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub t0: f64,
    pub t1: f64,
    pub speaker: Option<String>,
    pub text: String,
}

/// `1:02:03.450`, `02:03.45` or `02:03,450` as seconds.
fn stamp(t: &str) -> Option<f64> {
    let t = t.trim().replace(',', ".");
    let parts: Vec<&str> = t.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let mut total = 0.0;
    for (n, p) in parts.iter().enumerate() {
        if p.is_empty() || !p.chars().all(|c| c.is_ascii_digit() || c == '.') {
            return None;
        }
        let v: f64 = p.parse().ok()?;
        if n > 0 && v >= 60.0 {
            return None;
        }
        total = total * 60.0 + v;
    }
    Some(total)
}

/// The words of a cue without its markup, and who `<v Name>` says speaks.
fn words(raw: &str) -> (Option<String>, String) {
    let who = pycompat::re!(r"<v(?:\.[^\s>]*)?\s+([^>]+)>")
        .search(raw)
        .and_then(|m| m.group(1).map(|g| g.trim().to_string()))
        .filter(|w| !w.is_empty());
    let mut text = String::new();
    let mut rest = raw;
    // (only what reads like a tag: "2 < 3" stays)
    while let Some(a) = rest.find(['<', '{']) {
        let (before, tail) = rest.split_at(a);
        text.push_str(before);
        let close = if tail.starts_with('<') { '>' } else { '}' };
        let next = tail[1..].chars().next();
        let tag = if close == '>' {
            next.is_some_and(|c| c.is_ascii_alphanumeric() || c == '/')
        } else {
            next == Some('\\')
        };
        match tail.find(close).filter(|_| tag) {
            Some(end) => rest = &tail[end + 1..],
            None => {
                text.push_str(&tail[..1]);
                rest = &tail[1..];
            }
        }
    }
    text.push_str(rest);
    let text = text
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .replace("&lrm;", "")
        .replace("&rlm;", "")
        .replace("&amp;", "&");
    (who, text.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// A `Name: words` line's two halves, where the first looks like a name.
fn named(text: &str) -> Option<(&str, &str)> {
    let (who, said) = text.split_once(": ")?;
    let who = who
        .trim_start_matches(['-', '–', '[', '('])
        .trim_end_matches([']', ')'])
        .trim();
    let short = who.split_whitespace().count() <= 4 && who.chars().count() <= 40;
    (short
        && who.chars().next().is_some_and(char::is_alphabetic)
        && !who.contains(['.', ',', '?', '!'])
        && !said.trim().is_empty())
    .then(|| (who, said.trim()))
}

/// SubRip or WebVTT, told apart by their timing lines alone. Cues with no words are left out.
pub fn parse(file: &str) -> Vec<Line> {
    let file = file
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut out: Vec<Line> = Vec::new();
    for block in pycompat::re!(r"\n[ \t]*\n").split_plain(&file) {
        let lines: Vec<&str> = block.lines().collect();
        let Some(n) = lines.iter().position(|l| l.contains("-->")) else {
            continue;
        };
        let Some((a, b)) = lines[n].split_once("-->") else {
            continue;
        };
        // (after the end a WebVTT cue may say where it stands on the picture)
        let end = b.split_whitespace().next().unwrap_or_default();
        let (Some(t0), Some(t1)) = (stamp(a), stamp(end)) else {
            continue;
        };
        let (speaker, text) = words(&lines[n + 1..].join("\n"));
        if text.is_empty() || t1 < t0 {
            continue;
        }
        // (a live caption shown again with nothing new)
        if out
            .last()
            .is_some_and(|l| l.text == text && t0 - l.t1 < 0.05)
        {
            if let Some(l) = out.last_mut() {
                l.t1 = l.t1.max(t1);
            }
            continue;
        }
        out.push(Line {
            t0,
            t1,
            speaker,
            text,
        });
    }
    out.sort_by(|a, b| a.t0.total_cmp(&b.t0));
    // names written before the words: only when they come back, so "Note: bring boots" stays as said
    if out.iter().all(|l| l.speaker.is_none()) {
        let mut times: HashMap<String, usize> = HashMap::new();
        for (who, _) in out.iter().filter_map(|l| named(&l.text)) {
            *times.entry(who.to_string()).or_default() += 1;
        }
        for l in &mut out {
            if let Some((who, said)) = named(&l.text)
                && times.get(who).is_some_and(|n| *n > 1)
            {
                (l.speaker, l.text) = (Some(who.to_string()), said.to_string());
            }
        }
    }
    out
}

/// The subtitle files beside a recording: `talk.srt`, `talk.en.vtt` or `talk.mp4.srt` for `talk.mp4`. Not the ones
/// Fusion writes.
pub fn beside(src: &Path) -> Vec<PathBuf> {
    let (Some(dir), Some(name), Some(stem)) = (src.parent(), src.file_name(), src.file_stem())
    else {
        return Vec::new();
    };
    let (name, stem) = (name.to_string_lossy(), stem.to_string_lossy());
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase());
            let is = p
                .file_stem()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let ours = is.contains(".transcription");
            let language = is
                .strip_prefix(stem.as_ref())
                .and_then(|r| r.strip_prefix('.'))
                .is_some_and(|l| {
                    (2..=12).contains(&l.len())
                        && l.chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                });
            matches!(ext.as_deref(), Some("srt" | "vtt"))
                && !ours
                && (is == stem || is == name || language)
                && p.is_file()
        })
        .collect();
    found.sort();
    found
}

/// A file's words, whatever it was saved in (UTF-8, UTF-16 or an old Windows code page).
fn read(p: &Path) -> Result<String> {
    let os = |e: std::io::Error| db::value_error(format!("{} can't be read: {e}", p.display()));
    if std::fs::metadata(p).map_err(os)?.len() > MOST {
        return Err(db::value_error("That's too large for a subtitle file."));
    }
    let raw = std::fs::read(p).map_err(os)?;
    Ok(match raw.as_slice() {
        [0xff, 0xfe, rest @ ..] => wide(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => wide(rest, u16::from_be_bytes),
        _ => match String::from_utf8(raw) {
            Ok(t) => t,
            Err(e) => e.into_bytes().iter().map(|b| western(*b)).collect(),
        },
    })
}

/// A byte of Windows' Western code page, where the curly quotes and dashes are.
fn western(b: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    b.checked_sub(0x80)
        .and_then(|i| HIGH.get(usize::from(i)))
        .map_or_else(|| char::from(b), |c| *c)
}

fn wide(raw: &[u8], of: fn([u8; 2]) -> u16) -> String {
    let units: Vec<u16> = raw.as_chunks::<2>().0.iter().map(|c| of(*c)).collect();
    String::from_utf16_lossy(&units)
}

fn media(st: &Store, id: i64) -> Result<Dict> {
    db::one(
        st,
        "SELECT path, name, duration FROM media WHERE id = ?",
        &[int(id)],
    )?
    .ok_or_else(|| db::lookup_error("There's no such recording."))
}

pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    match route {
        "GET /api/files/{id}/subtitles" => Some(look(api, req).map(Reply::ok)),
        "POST /api/files/{id}/subtitles" => Some(take(api, req).map(Reply::ok)),
        _ => None,
    }
}

/// `{files: [{name, lines, speakers, seconds, first}]}`: what's beside the recording and can be read.
fn look(api: &Arc<Api>, req: &Request) -> Result<Py> {
    let st = api.store()?;
    let m = media(&st, req.int_param("id")?)?;
    let files = beside(Path::new(&at(&m, "path").to_str()))
        .iter()
        .filter_map(|p| {
            let lines = parse(&read(p).ok()?);
            let first = lines.first()?;
            let mut who: Vec<&str> = lines.iter().filter_map(|l| l.speaker.as_deref()).collect();
            who.sort_unstable();
            who.dedup();
            Some(dict([
                ("name", s(p.file_name()?.to_string_lossy())),
                ("lines", int(lines.len() as i64)),
                ("speakers", list(who.iter().map(|w| s(*w)).collect())),
                ("seconds", Py::Float(lines.last()?.t1)),
                ("first", s(first.text.clone())),
            ]))
        })
        .collect();
    Ok(dict([("files", list(files))]))
}

/// `{name}` for one beside the recording, or `{name, text}` for one brought from somewhere else.
fn take(api: &Arc<Api>, req: &Request) -> Result<Py> {
    let st = api.store()?;
    let id = req.int_param("id")?;
    let body = req.json()?;
    let m = media(&st, id)?;
    let given = |k: &str| match body.get_str(k) {
        Some(Py::Str(t)) => t.clone(),
        _ => String::new(),
    };
    let name = given("name");
    let text = if given("text").is_empty() {
        let p = beside(Path::new(&at(&m, "path").to_str()))
            .into_iter()
            .find(|p| p.file_name().is_some_and(|n| n.to_string_lossy() == name))
            .ok_or_else(|| {
                db::lookup_error("There's no such subtitle file beside this recording.")
            })?;
        read(&p)?
    } else {
        given("text")
    };
    let changed = put(&st, id, &name, &parse(&text), number(at(&m, "duration")))?;
    api.log(
        &st,
        Entry::new("subtitles")
            .media(id)
            .detail(dict([("name", s(name)), ("lines", int(changed))])),
    );
    Ok(dict([("lines", int(changed))]))
}

/// The recording's transcript is these lines from now on. Keeps the one it had as a version, and these as one too.
pub fn put(
    st: &Arc<Store>,
    id: i64,
    name: &str,
    lines: &[Line],
    duration: Option<f64>,
) -> Result<i64> {
    if lines.is_empty() {
        return Err(db::value_error(
            "No lines with times were found in it. A .srt or .vtt file has them.",
        ));
    }
    // (another recording's, most likely: a transcript that runs past the end helps nobody)
    if let Some(d) = duration.filter(|d| *d > 0.0)
        && let Some(late) = lines.iter().find(|l| l.t0 > d + 5.0)
    {
        return Err(db::value_error(format!(
            "These subtitles aren't this recording's: a line starts at {} and it ends at {}.",
            tx::hms(Some(late.t0), false),
            tx::hms(Some(d), false)
        )));
    }
    let had: Vec<(f64, f64, String)> = db::rows(
        st,
        "SELECT t0, t1, speaker FROM segments WHERE media_id = ? AND speaker IS NOT NULL AND speaker != '' ORDER BY t0",
        &[int(id)],
    )?
    .iter()
    .filter_map(|r| Some((number(&r[0])?, number(&r[1])?, r[2].to_str())))
    .collect();
    let same: HashMap<String, String> = db::rows(
        st,
        "SELECT v.name, sp.label FROM speakers sp JOIN voices v ON v.id = sp.voice_id WHERE sp.media_id = ?",
        &[int(id)],
    )?
    .iter()
    .map(|r| (r[0].to_str().to_lowercase(), r[1].to_str()))
    .collect();
    // a name the recording's voices already have is that voice's label, so it stays the same person
    let who = |l: &Line| match &l.speaker {
        Some(w) => Some(
            same.get(&w.to_lowercase())
                .cloned()
                .unwrap_or_else(|| w.clone()),
        ),
        None => most(&had, l.t0, l.t1),
    };
    crate::versions::ensure_original(st, id)?;
    crate::versions::snapshot(
        st,
        id,
        &format!("Before the subtitles of {name}"),
        "auto",
        None,
        None,
    )?;
    let segs: Vec<Py> = lines
        .iter()
        .map(|l| Py::Tuple(vec![Py::Float(l.t0), Py::Float(l.t1), s(l.text.clone())]))
        .collect();
    let speakers: Vec<Py> = lines.iter().map(|l| who(l).map_or(Py::None, s)).collect();
    let languages: Vec<Py> = lines
        .iter()
        .map(|l| tx::segment_language(&l.text).map_or(Py::None, s))
        .collect();
    st.save_segments(&int(id), &segs, &speakers, &languages, None)?;
    let now = fusion_catalogue::clock::time();
    db::exec(
        st,
        "INSERT INTO results(media_id, kind, status, updated) VALUES (?, 'ok', 'from subtitles', ?) \
         ON CONFLICT(media_id) DO UPDATE SET kind = 'ok', translation = NULL",
        &[int(id), Py::Float(now)],
    )?;
    crate::catalog::touch(st, id, Some(now))?;
    db::commit(st)?;
    crate::versions::snapshot(
        st,
        id,
        &format!("Subtitles from {name}"),
        "subtitles",
        None,
        None,
    )?;
    crate::catalog::write_sidecars(st, id)?;
    Ok(lines.len() as i64)
}

/// Who spoke most of the time from `t0` to `t1`.
fn most(had: &[(f64, f64, String)], t0: f64, t1: f64) -> Option<String> {
    let mut time: Vec<(&str, f64)> = Vec::new();
    for (a, b, who) in had {
        let both = b.min(t1) - a.max(t0);
        if both > 0.0 {
            match time.iter_mut().find(|(w, _)| w == who) {
                Some((_, t)) => *t += both,
                None => time.push((who, both)),
            }
        }
    }
    time.into_iter()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(w, _)| w.to_string())
}

#[cfg(test)]
#[path = "subtitles_tests.rs"]
mod tests;
