//! Exports (export.py): one recording's transcript as text, subtitles, dialog, Markdown, JSON or
//! PDF, its audio as the original file or WAV, its AI notes. Speaker names come from the
//! catalogue as they are now.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::path::PurePath;
use fusion_config::{PyError, Result};
use pycompat::{Dict, Py};

use crate::db::{self, at};
use crate::py::{int, join, s};
use crate::text::hms;

pub const TEXT_FORMATS: [&str; 9] = [
    "txt", "srt", "vtt", "dialog", "md", "json", "pdf", "notes", "iiif",
];
pub const AUDIO_FORMATS: [&str; 2] = ["wav", "audio"];

/// `FORMATS`: the text formats, then the audio ones.
pub fn formats() -> Vec<&'static str> {
    TEXT_FORMATS.iter().chain(&AUDIO_FORMATS).copied().collect()
}

/// `TYPES[fmt]`.
pub fn mime(fmt: &str) -> Option<&'static str> {
    Some(match fmt {
        "txt" | "dialog" => "text/plain",
        "srt" => "application/x-subrip",
        "vtt" => "text/vtt",
        "md" | "notes" => "text/markdown",
        "json" => "application/json",
        "pdf" => "application/pdf",
        "wav" => "audio/wav",
        "zip" => "application/zip",
        "iiif" => "application/ld+json",
        _ => return None,
    })
}

/// `EXT[fmt]`.
pub fn ext(fmt: &str) -> Option<&'static str> {
    Some(match fmt {
        "txt" => ".txt",
        "srt" => ".srt",
        "vtt" => ".vtt",
        "dialog" => ".dialog.txt",
        "md" => ".md",
        "json" => ".json",
        "pdf" => ".pdf",
        "notes" => ".notes.md",
        "wav" => ".wav",
        "iiif" => ".iiif.json",
        _ => return None,
    })
}

pub const FONT_CANDIDATES: [&str; 9] = [
    "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
    "/Library/Fonts/Arial Unicode.ttf",
    "/System/Library/Fonts/Supplemental/Arial.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "C:\\Windows\\Fonts\\arial.ttf",
    "C:\\Windows\\Fonts\\segoeui.ttf",
];

/// A name fit for a file: what file systems refuse becomes spaces; "recording" when nothing's left.
pub fn safe_name(name: &str, limit: usize) -> String {
    let n = pycompat::re!(r#"[\\/:*?"<>|\x00-\x1f]+"#).sub_with(name, 0, |_| " ".into());
    let n = n.trim_matches([' ', '.']);
    let n = if n.is_empty() { "recording" } else { n };
    n.chars().take(limit).collect()
}

/// Everything an export needs about one recording, names as the catalogue has them now.
pub struct Rec {
    pub media: Dict,
    pub segments: Vec<Dict>,
    pub speakers: Vec<Dict>,
    pub notes: Vec<Dict>,
    pub collections: Vec<Py>,
    pub fields: Vec<Dict>,
    pub line_notes: Vec<Dict>,
}

pub fn record(st: &Arc<Store>, media_id: i64) -> Result<Rec> {
    let id = [int(media_id)];
    let Some(media) = db::one(
        st,
        "SELECT m.*, r.kind, r.language, r.model, r.edited, r.updated AS processed FROM media m \
         LEFT JOIN results r ON r.media_id = m.id WHERE m.id = ?",
        &id,
    )?
    else {
        return Err(db::lookup_error(format!("no recording #{media_id}")));
    };
    let segments = db::all(
        st,
        "SELECT s.idx, s.t0, s.t1, s.speaker, COALESCE(v.name, s.speaker) AS who, s.language, s.text, s.translation \
         FROM segments s LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker \
         LEFT JOIN voices v ON v.id = sp.voice_id WHERE s.media_id = ? AND s.text != '' ORDER BY s.idx",
        &id,
    )?;
    let speakers = db::all(
        st,
        "SELECT sp.label, COALESCE(v.name, sp.label) AS name, sp.seconds, sp.turns FROM speakers sp \
         LEFT JOIN voices v ON v.id = sp.voice_id WHERE sp.media_id = ? ORDER BY sp.seconds DESC",
        &id,
    )?;
    let notes = db::all(
        st,
        "SELECT title, content, created, model FROM ai_docs WHERE media_id = ? ORDER BY created DESC",
        &id,
    )?;
    let collections = db::all(
        st,
        "SELECT c.name FROM collection_members cm JOIN collections c ON c.id = cm.collection_id \
         WHERE cm.media_id = ? ORDER BY c.name",
        &id,
    )?
    .iter()
    .map(|c| at(c, "name").clone())
    .collect();
    let mut fields = Vec::new();
    for f in crate::metadata::values(st, media_id)? {
        let value = at(&f, "value");
        if matches!(value, Py::None) {
            continue;
        }
        let label = if at(&f, "label").truthy() {
            at(&f, "label")
        } else {
            at(&f, "name")
        };
        let text = crate::metadata::shown(&at(&f, "type").to_str(), &s(db::dumps_u(value)));
        let mut d = Dict::new();
        db::set(&mut d, "name", at(&f, "name").clone());
        db::set(&mut d, "label", label.clone());
        db::set(&mut d, "value", value.clone());
        db::set(&mut d, "text", s(text));
        fields.push(d);
    }
    let line_notes = crate::metadata::notes(st, media_id)?;
    Ok(Rec {
        media,
        segments,
        speakers,
        notes,
        collections,
        fields,
        line_notes,
    })
}

/// `_date(ts)`: local "YYYY-MM-DD HH:MM", "" for none.
fn date(ts: &Py) -> String {
    match crate::py::number(ts) {
        Some(t) if t != 0.0 => pycompat::datetime::local_strftime("%Y-%m-%d %H:%M", t),
        _ => String::new(),
    }
}

fn num(v: &Py) -> Option<f64> {
    crate::py::number(v)
}

/// `_vtt_time(t)`.
fn vtt_time(t: Option<f64>) -> String {
    hms(Some(t.unwrap_or(0.0)), true).replace(',', ".")
}

/// The facts line of md and PDF: date, length, language, the first eight speakers.
fn facts(rec: &Rec) -> Result<Vec<String>> {
    let m = &rec.media;
    let names: Vec<Py> = rec
        .speakers
        .iter()
        .take(8)
        .map(|s| at(s, "name").clone())
        .collect();
    let duration = if at(m, "duration").truthy() {
        hms(num(at(m, "duration")), false)
    } else {
        String::new()
    };
    Ok([
        date(at(m, "dated")),
        duration,
        crate::py::str_or_empty(at(m, "language")),
        join(", ", &names)?,
    ]
    .into_iter()
    .filter(|x| !x.is_empty())
    .collect())
}

/// A text format for one recording.
pub fn render(rec: &Rec, fmt: &str) -> Result<String> {
    let (m, segs) = (&rec.media, &rec.segments);
    let text = |s: &Dict| at(s, "text").to_str();
    match fmt {
        "txt" => {
            let lines: Vec<Py> = segs.iter().map(|s| at(s, "text").clone()).collect();
            let mut out = join("\n", &lines)?;
            if !segs.is_empty() {
                out.push('\n');
            }
            Ok(out)
        }
        "srt" => {
            let plain: Vec<crate::text::Seg> = segs
                .iter()
                .map(|s| (num(at(s, "t0")), num(at(s, "t1")), text(s)))
                .collect();
            Ok(crate::text::to_srt(&plain))
        }
        "vtt" => {
            let mut out = vec!["WEBVTT".to_string(), String::new()];
            for s in segs {
                let who = if at(s, "who").truthy() {
                    format!("<v {}>", at(s, "who").to_str())
                } else {
                    String::new()
                };
                let t0 = num(at(s, "t0"));
                let end = num(at(s, "t1")).unwrap_or(t0.unwrap_or(0.0) + 2.0);
                out.push(format!("{} --> {}", vtt_time(t0), vtt_time(Some(end))));
                out.push(who + &text(s));
                out.push(String::new());
            }
            Ok(out.join("\n"))
        }
        "dialog" => Ok(segs
            .iter()
            .map(|s| {
                let who = if at(s, "who").truthy() {
                    at(s, "who").to_str()
                } else {
                    "?".into()
                };
                format!("[{}] {who}: {}\n", hms(num(at(s, "t0")), false), text(s))
            })
            .collect()),
        "json" => {
            let mut fields = Dict::new();
            for f in &rec.fields {
                fields.insert(at(f, "name").clone(), at(f, "value").clone());
            }
            let line_notes = rec
                .line_notes
                .iter()
                .map(|n| {
                    crate::py::dict([
                        ("line", at(n, "idx").clone()),
                        ("at", at(n, "t").clone()),
                        ("text", at(n, "text").clone()),
                    ])
                })
                .collect();
            let segments = segs
                .iter()
                .map(|s| {
                    crate::py::dict([
                        ("i", at(s, "idx").clone()),
                        ("start", at(s, "t0").clone()),
                        ("end", at(s, "t1").clone()),
                        ("speaker", at(s, "who").clone()),
                        ("label", at(s, "speaker").clone()),
                        ("text", at(s, "text").clone()),
                        ("translation", at(s, "translation").clone()),
                    ])
                })
                .collect();
            let doc = crate::py::dict([
                ("file", at(m, "path").clone()),
                ("name", at(m, "name").clone()),
                ("title", at(m, "title").clone()),
                ("date", s(date(at(m, "dated")))),
                ("duration", at(m, "duration").clone()),
                ("language", at(m, "language").clone()),
                ("description", at(m, "description").clone()),
                ("notes", at(m, "notes").clone()),
                ("fields", Py::Dict(fields)),
                ("line_notes", Py::List(line_notes)),
                (
                    "speakers",
                    Py::List(rec.speakers.iter().cloned().map(Py::Dict).collect()),
                ),
                ("collections", Py::List(rec.collections.clone())),
                ("segments", Py::List(segments)),
            ]);
            Ok(crate::iiif::text(&doc) + "\n")
        }
        "notes" => {
            let parts: Vec<String> = rec
                .notes
                .iter()
                .map(|n| {
                    let model = if at(n, "model").truthy() {
                        format!(", {}", at(n, "model").to_str())
                    } else {
                        String::new()
                    };
                    format!(
                        "# {}\n\n_{}{model}_\n\n{}",
                        at(n, "title").to_str(),
                        date(at(n, "created")),
                        at(n, "content").to_str()
                    )
                })
                .collect();
            Ok(parts.join("\n\n---\n\n") + "\n")
        }
        "md" => markdown(rec),
        _ => Err(db::value_error(format!(
            "unknown format {}: {}",
            pycompat::str_repr(fmt),
            formats().join(", ")
        ))),
    }
}

fn markdown(rec: &Rec) -> Result<String> {
    let (m, segs) = (&rec.media, &rec.segments);
    let title = if at(m, "title").truthy() {
        at(m, "title")
    } else {
        at(m, "name")
    };
    let mut out: Vec<Py> = vec![
        s(format!("# {}", title.to_str())),
        s(""),
        s(facts(rec)?.join(" | ")),
        s(""),
    ];
    if !rec.collections.is_empty() {
        out.push(s(format!("Collections: {}", join(", ", &rec.collections)?)));
        out.push(s(""));
    }
    if at(m, "description").truthy() {
        out.extend([at(m, "description").clone(), s("")]);
    }
    if !rec.fields.is_empty() {
        for f in &rec.fields {
            out.push(s(format!(
                "- **{}**: {}",
                at(f, "label").to_str(),
                at(f, "text").to_str()
            )));
        }
        out.push(s(""));
    }
    if at(m, "notes").truthy() {
        out.extend([s("## Notes"), s(""), at(m, "notes").clone(), s("")]);
    }
    if !rec.line_notes.is_empty() {
        out.extend([s("## Notes on lines"), s("")]);
        for n in &rec.line_notes {
            out.push(s(if matches!(at(n, "t"), Py::None) {
                format!("- {}", at(n, "text").to_str())
            } else {
                format!(
                    "- [{}] {}",
                    hms(num(at(n, "t")), false),
                    at(n, "text").to_str()
                )
            }));
        }
        out.push(s(""));
    }
    let mut last: Option<String> = None;
    for seg in segs {
        let who = crate::py::str_or_empty(at(seg, "who"));
        if last.as_deref() != Some(who.as_str()) {
            out.push(s(""));
            let shown = if who.is_empty() { "Unknown" } else { &who };
            out.push(s(format!(
                "**{shown}** [{}]",
                hms(num(at(seg, "t0")), false)
            )));
            last = Some(who);
        }
        let tr = if at(seg, "translation").truthy() {
            format!("  \n_{}_", at(seg, "translation").to_str())
        } else {
            String::new()
        };
        out.push(s(format!("{}{tr}  ", at(seg, "text").to_str())));
    }
    if !rec.notes.is_empty() {
        out.extend([s(""), s("---"), s(""), s("## AI notes"), s("")]);
        for n in &rec.notes {
            out.extend([
                s(format!("### {}", at(n, "title").to_str())),
                s(""),
                at(n, "content").clone(),
                s(""),
            ]);
        }
    }
    Ok(pycompat::strip(&join("\n", &out)?).to_string() + "\n")
}

/// `find_font(setting)`: the font set, else the first of the usual ones there is.
pub fn find_font(setting: &str) -> Option<String> {
    let env = fusion_config::env::Env::process();
    std::iter::once(setting)
        .filter(|p| !p.is_empty())
        .chain(FONT_CANDIDATES)
        .map(|p| fusion_config::path::expanduser(p, &env))
        .find(|p| fusion_config::path::is_file(p))
        .map(|p| PurePath::new(&p).to_string())
}

/// Text in the core font: typographic quotes and dashes as ASCII, the rest as Latin-1 ('?').
fn latin1(text: &str) -> String {
    text.replace(['\u{2019}', '\u{2018}'], "'")
        .replace(['\u{201c}', '\u{201d}'], "\"")
        .replace(['\u{2014}', '\u{2013}'], "-")
        .replace('\u{2026}', "...")
        .chars()
        .map(|c| if u32::from(c) < 256 { c } else { '?' })
        .collect()
}

/// The transcript as a PDF: title, facts, then each line with its time, speaker and translation.
pub fn render_pdf(rec: &Rec, font_path: Option<&str>) -> Result<Vec<u8>> {
    use crate::pdf::{Pdf, Style};
    let m = &rec.media;
    let mut pdf = Pdf::new(font_path);
    pdf.set_margins(18.0, 16.0, 18.0);
    pdf.set_auto_page_break(true, 16.0);
    let core = pdf.is_core();
    let txt = |t: &str| if core { latin1(t) } else { t.to_string() };
    let name = at(m, "name").to_str();
    pdf.set_title(&txt(&name));
    pdf.set_creator("pytts");
    pdf.add_page();
    pdf.set_font(Style::Bold, 16.0);
    pdf.multi_cell(0.0, 8.0, &txt(&name));
    pdf.set_font(Style::Regular, 9.5);
    pdf.set_text_color(90, 101, 106);
    pdf.multi_cell(0.0, 5.0, &txt(&facts(rec)?.join("   ")));
    pdf.ln(3.0);
    for seg in &rec.segments {
        if pdf.will_page_break(6.2) {
            // a line's time, name and first words go onto the next page together
            pdf.add_page();
        }
        let y = pdf.get_y();
        pdf.set_font(Style::Regular, 8.5);
        pdf.set_text_color(138, 149, 153);
        pdf.set_xy(18.0, y + 0.6);
        pdf.cell(17.0, 5.0, &hms(num(at(seg, "t0")), false));
        pdf.set_font(Style::Bold, 8.5);
        pdf.set_text_color(26, 33, 36);
        pdf.set_xy(35.0, y + 0.6);
        let who: String = crate::py::str_or_empty(at(seg, "who"))
            .chars()
            .take(22)
            .collect();
        pdf.cell(30.0, 5.0, &txt(&who));
        pdf.set_xy(66.0, y);
        pdf.set_font(Style::Regular, 10.5);
        pdf.multi_cell(0.0, 5.6, &txt(&at(seg, "text").to_str()));
        if at(seg, "translation").truthy() {
            pdf.set_x(66.0);
            pdf.set_font(Style::Italic, 9.5);
            pdf.set_text_color(90, 101, 106);
            pdf.multi_cell(0.0, 5.0, &txt(&at(seg, "translation").to_str()));
            pdf.set_text_color(26, 33, 36);
        }
        pdf.ln(1.2);
    }
    if !rec.notes.is_empty() {
        pdf.add_page();
        let heading = pycompat::re!(r"^#+\s*", pycompat::re::MULTILINE);
        let cite = pycompat::re!(r"\[#(\d+)(?:\s*@\s*([\d:]+))?\]");
        for n in &rec.notes {
            pdf.set_font(Style::Bold, 13.0);
            pdf.multi_cell(0.0, 7.0, &txt(&at(n, "title").to_str()));
            pdf.set_font(Style::Regular, 10.5);
            let content = crate::py::str_or_empty(at(n, "content"));
            let plain = heading.sub_with(&content, 0, |_| String::new());
            let plain = cite.sub_with(&plain, 0, |x| match x.group(2) {
                Some(t) if !t.is_empty() => format!("[{t}]"),
                _ => format!("[#{}]", x.group(1).unwrap_or_default()),
            });
            pdf.multi_cell(0.0, 5.6, &txt(&plain.replace("**", "")));
            pdf.ln(4.0);
        }
    }
    Ok(pdf.output())
}

/// `to_wav(src, dest)`: the recording as 16-bit WAV at its own sample rate (video dropped).
pub fn to_wav(ffmpeg: &str, src: &str, dest: &Path) -> Result<PathBuf> {
    let served = crate::vault::served(src)?;
    let src = served.source();
    let r = std::process::Command::new(ffmpeg)
        .args(["-nostdin", "-hide_banner", "-y", "-v", "error", "-i", src])
        .args(["-vn", "-c:a", "pcm_s16le"])
        .arg(dest)
        .env("PATH", crate::tools::path())
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| fusion_config::path::os_error(&e, ffmpeg))?;
    if !r.status.success() || !dest.is_file() {
        let err = String::from_utf8_lossy(&r.stderr);
        let err: Vec<char> = pycompat::strip(&err).chars().collect();
        let tail: String = err[err.len().saturating_sub(300)..].iter().collect();
        return Err(PyError::new(
            "RuntimeError",
            format!(
                "couldn't convert {} to WAV: {tail}",
                PurePath::new(src).name()
            ),
        ));
    }
    Ok(dest.to_path_buf())
}

/// `Path(name)`: the TypeError Python raises for what isn't text.
fn path_of(v: &Py) -> Result<PurePath> {
    match v {
        Py::Str(t) => Ok(PurePath::new(t)),
        other => Err(PyError::new(
            "TypeError",
            format!(
                "expected str, bytes or os.PathLike object, not {}",
                other.type_name()
            ),
        )),
    }
}

/// One recording in one format -> (download name, file).
pub fn one(
    st: &Arc<Store>,
    media_id: i64,
    fmt: &str,
    tmp: &Path,
    font: &str,
    ffmpeg: &str,
) -> Result<(String, PathBuf)> {
    let rec = record(st, media_id)?;
    let stem = safe_name(path_of(at(&rec.media, "name"))?.stem(), 120);
    let write = |name: String, data: &[u8]| -> Result<(String, PathBuf)> {
        let dest = tmp.join(&name);
        std::fs::write(&dest, data)
            .map_err(|e| fusion_config::path::os_error(&e, &dest.to_string_lossy()))?;
        Ok((name, dest))
    };
    match fmt {
        "audio" => {
            let src = path_of(at(&rec.media, "path"))?;
            if !fusion_config::path::is_file(&src.to_string()) {
                return Err(db::lookup_error(format!(
                    "{} isn't there any more",
                    at(&rec.media, "name").to_str()
                )));
            }
            Ok((src.name().to_string(), PathBuf::from(src.to_string())))
        }
        "wav" => {
            let dest = tmp.join(format!("{stem}.wav"));
            let ff = crate::tools::need_ffmpeg(ffmpeg)?;
            to_wav(&ff, &at(&rec.media, "path").to_str(), &dest)?;
            Ok((format!("{stem}.wav"), dest))
        }
        "pdf" => {
            let data = render_pdf(&rec, find_font(font).as_deref())?;
            write(format!("{stem}.pdf"), &data)
        }
        _ => {
            let Some(e) = ext(fmt) else {
                return Err(db::key_error(pycompat::str_repr(fmt)));
            };
            let body = render(&rec, fmt)?;
            write(format!("{stem}{e}"), body.as_bytes())
        }
    }
}

/// What `bundle` is asked for: the recordings, the formats, the zip, what goes with them.
pub struct Bundle<'a> {
    pub ids: &'a [i64],
    pub formats: &'a [String],
    pub dest: &'a Path,
    /// `audio` as given: "none", "original" or "wav".
    pub audio: &'a Py,
    pub font: &'a str,
    pub ffmpeg: &'a str,
    pub title: &'a str,
    pub base: &'a str,
    /// The collection the recordings came from (its IIIF collection goes in), or None.
    pub collection: &'a Py,
}

/// A zip entry's time, as zipfile stamps it: local time, whole seconds.
fn zip_time(t: f64) -> zip::DateTime {
    let parts: Vec<u16> = pycompat::datetime::local_strftime("%Y %m %d %H %M %S", t)
        .split(' ')
        .map(|x| x.parse().unwrap_or(0))
        .collect();
    let get = |i: usize| parts.get(i).copied().unwrap_or(0);
    let (h, mi, sec) = (get(3), get(4), get(5));
    zip::DateTime::from_date_and_time(
        get(0).max(1980),
        u8::try_from(get(1)).unwrap_or(1),
        u8::try_from(get(2)).unwrap_or(1),
        u8::try_from(h).unwrap_or(0),
        u8::try_from(mi).unwrap_or(0),
        u8::try_from(sec).unwrap_or(0),
    )
    .unwrap_or_default()
}

fn zip_error(e: impl std::fmt::Display) -> PyError {
    PyError::new("OSError", e.to_string())
}

/// The zip `bundle` writes, entry by entry, as zipfile.ZipFile(dest, "w", ZIP_DEFLATED) does.
struct Zip {
    z: zip::ZipWriter<std::fs::File>,
}

impl Zip {
    fn opts(t: f64, large: bool) -> zip::write::SimpleFileOptions {
        zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .last_modified_time(zip_time(t))
            .large_file(large)
    }

    /// `z.writestr(name, data)`.
    fn writestr(&mut self, name: &str, data: &[u8]) -> Result<()> {
        use std::io::Write;
        let large = data.len() as u64 >= 0xFFFF_FFFF;
        self.z
            .start_file(name, Zip::opts(fusion_catalogue::clock::time(), large))
            .map_err(zip_error)?;
        self.z.write_all(data).map_err(zip_error)
    }

    /// `z.write(path, name)`: the file streamed in, stamped with its own time.
    fn write(&mut self, path: &Path, name: &str) -> Result<()> {
        let os = |e: std::io::Error| fusion_config::path::os_error(&e, &path.to_string_lossy());
        let meta = std::fs::metadata(path).map_err(os)?;
        let t = meta
            .modified()
            .ok()
            .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0.0, |d| d.as_secs_f64());
        let mut f = std::fs::File::open(path).map_err(os)?;
        self.z
            .start_file(name, Zip::opts(t, meta.len() >= 0xFFFF_FFFF))
            .map_err(zip_error)?;
        std::io::copy(&mut f, &mut self.z).map_err(os)?;
        Ok(())
    }
}

/// `dict.fromkeys(formats)` kept to the text formats.
fn text_formats(formats: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for f in formats {
        if TEXT_FORMATS.contains(&f.as_str()) && !out.contains(f) {
            out.push(f.clone());
        }
    }
    out
}

/// `bundle(...)`: many recordings in one zip - a folder each with the chosen formats (and audio), an
/// index.md and index.csv; {file, recordings, problems, bytes}.
pub fn bundle(st: &Arc<Store>, b: &Bundle, progress: &dyn Fn(Py)) -> Result<Py> {
    let formats = text_formats(b.formats);
    let audio = match b.audio {
        Py::Str(a) if ["none", "original", "wav"].contains(&a.as_str()) => a.as_str(),
        _ => return Err(db::value_error("audio: none, original or wav")),
    };
    if b.ids.is_empty() {
        return Err(db::value_error("nothing selected"));
    }
    let font_path = find_font(b.font);
    let root = safe_name(
        &format!(
            "{} {}",
            b.title,
            fusion_catalogue::clock::strftime("%Y-%m-%d %H%M")
        ),
        120,
    );
    let mut rows: Vec<Dict> = Vec::new();
    let mut problems: Vec<String> = Vec::new();
    let os = |e: std::io::Error, p: &Path| fusion_config::path::os_error(&e, &p.to_string_lossy());
    if let Some(parent) = b.dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| os(e, parent))?;
    }
    let tmp = std::env::temp_dir().join(format!(
        "pytts_export_{}_{}",
        std::process::id(),
        fastrand::u64(..)
    ));
    std::fs::create_dir_all(&tmp).map_err(|e| os(e, &tmp))?;
    let file = std::fs::File::create(b.dest).map_err(|e| os(e, b.dest));
    let file = match file {
        Ok(f) => f,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(e);
        }
    };
    let mut z = Zip {
        z: zip::ZipWriter::new(file),
    };
    let res = fill(
        st,
        b,
        &formats,
        audio,
        font_path.as_deref(),
        &root,
        &tmp,
        &mut z,
        &mut rows,
        &mut problems,
        progress,
    );
    let _ = std::fs::remove_dir_all(&tmp);
    let finished = z.z.finish().map_err(zip_error);
    res?;
    finished?;
    let size = std::fs::metadata(b.dest).map_err(|e| os(e, b.dest))?.len();
    Ok(crate::py::dict([
        ("file", s(b.dest.to_string_lossy())),
        (
            "recordings",
            int(i64::try_from(rows.len()).unwrap_or(i64::MAX)),
        ),
        ("problems", Py::List(problems.into_iter().map(s).collect())),
        ("bytes", int(i64::try_from(size).unwrap_or(i64::MAX))),
    ]))
}

#[expect(
    clippy::too_many_arguments,
    reason = "the bundle's state, as bundle() keeps it in its locals"
)]
fn fill(
    st: &Arc<Store>,
    b: &Bundle,
    formats: &[String],
    audio: &str,
    font_path: Option<&str>,
    root: &str,
    tmp: &Path,
    z: &mut Zip,
    rows: &mut Vec<Dict>,
    problems: &mut Vec<String>,
    progress: &dyn Fn(Py),
) -> Result<()> {
    let total = b.ids.len();
    for (n, &mid) in b.ids.iter().enumerate() {
        let n = n + 1;
        let rec = match record(st, mid) {
            Ok(r) => r,
            Err(e) if e.is_a("LookupError") => {
                problems.push(e.message);
                continue;
            }
            Err(e) => return Err(e),
        };
        let m = &rec.media;
        let mname = crate::graph::pstr(at(m, "name"));
        let stem = safe_name(path_of(at(m, "name"))?.stem(), 90);
        let folder = format!("{root}/{n:04} {stem}");
        let mut files: Vec<Py> = Vec::new();
        for fmt in formats {
            let data: Result<Vec<u8>> = match fmt.as_str() {
                "pdf" => render_pdf(&rec, font_path),
                "iiif" => crate::iiif::manifest(st, mid, b.base, false).and_then(|doc| {
                    pycompat::json_dumps_opts(
                        &doc,
                        &pycompat::JsonOpts {
                            ensure_ascii: false,
                            indent: Some(1),
                            ..Default::default()
                        },
                    )
                    .map(String::into_bytes)
                    .map_err(|e| PyError::parse(&e, "TypeError"))
                }),
                "notes" if rec.notes.is_empty() => continue,
                other => render(&rec, other).map(String::into_bytes),
            };
            let name = format!("{stem}{}", ext(fmt).unwrap_or(""));
            match data.and_then(|d| z.writestr(&format!("{folder}/{name}"), &d)) {
                Ok(()) => files.push(s(name)),
                Err(e) => problems.push(format!("{mname} ({fmt}): {}", e.message)),
            }
        }
        let src_name = crate::graph::pstr(at(m, "path"));
        let src = PathBuf::from(&src_name);
        if audio != "none" {
            if !src.is_file() {
                problems.push(format!("{mname}: the audio isn't there any more"));
            } else if audio == "original" {
                let base = PurePath::new(&src_name).name().to_string();
                z.write(&src, &format!("{folder}/{base}"))?;
                files.push(s(base));
            } else {
                let wav = tmp.join(format!("{n}.wav"));
                let made =
                    crate::tools::need_ffmpeg(b.ffmpeg).and_then(|ff| to_wav(&ff, &src_name, &wav));
                match made {
                    Ok(w) => {
                        z.write(&w, &format!("{folder}/{stem}.wav"))?;
                        files.push(s(format!("{stem}.wav")));
                        let _ = std::fs::remove_file(&w);
                    }
                    Err(e) if e.is_a("RuntimeError") => problems.push(e.message),
                    Err(e) => return Err(e),
                }
            }
        }
        let names: Vec<Py> = rec.speakers.iter().map(|x| at(x, "name").clone()).collect();
        let duration = if at(m, "duration").truthy() {
            hms(num(at(m, "duration")), false)
        } else {
            String::new()
        };
        let language = if at(m, "language").truthy() {
            at(m, "language").clone()
        } else {
            s("")
        };
        let mut row = Dict::new();
        for (k, v) in [
            ("n", int(i64::try_from(n).unwrap_or(i64::MAX))),
            ("id", int(mid)),
            ("name", at(m, "name").clone()),
            ("date", s(date(at(m, "dated")))),
            ("duration", s(duration)),
            ("language", language),
            ("speakers", s(join(", ", &names)?)),
            ("collections", s(join(", ", &rec.collections)?)),
            ("folder", s(folder.split_once('/').map_or("", |x| x.1))),
            ("files", Py::List(files)),
            ("path", at(m, "path").clone()),
        ] {
            row.insert(s(k), v);
        }
        rows.push(row);
        progress(crate::py::dict([
            ("type", s("progress")),
            ("done", int(i64::try_from(n).unwrap_or(i64::MAX))),
            ("total", int(i64::try_from(total).unwrap_or(i64::MAX))),
            ("name", at(m, "name").clone()),
        ]));
    }
    let mut md = vec![
        format!("# {}", b.title),
        String::new(),
        format!(
            "{} recordings, exported {} by Fusion.",
            rows.len(),
            fusion_catalogue::clock::strftime("%Y-%m-%d %H:%M")
        ),
        String::new(),
        "| # | Recording | Date | Length | Speakers | Files |".into(),
        "|---|---|---|---|---|---|".into(),
    ];
    let txt = |r: &Dict, k: &str| crate::graph::pstr(at(r, k));
    for r in rows.iter() {
        let folder = txt(r, "folder");
        let links: Vec<String> = match at(r, "files") {
            Py::List(fs) => fs
                .iter()
                .map(|f| {
                    let f = crate::graph::pstr(f);
                    format!("[{f}](<{folder}/{f}>)")
                })
                .collect(),
            _ => Vec::new(),
        };
        md.push(format!(
            "| {} | {} | {} | {} | {} | {} |",
            txt(r, "n"),
            txt(r, "name"),
            txt(r, "date"),
            txt(r, "duration"),
            txt(r, "speakers"),
            links.join(", ")
        ));
    }
    if !problems.is_empty() {
        md.extend([String::new(), "## Not exported".into(), String::new()]);
        md.extend(problems.iter().map(|p| format!("- {p}")));
    }
    z.writestr(
        &format!("{root}/index.md"),
        (md.join("\n") + "\n").as_bytes(),
    )?;
    let keys = [
        "n",
        "id",
        "name",
        "date",
        "duration",
        "language",
        "speakers",
        "collections",
        "folder",
        "path",
    ];
    let mut csv = crate::graph::csv_row(&keys.map(String::from));
    for r in rows.iter() {
        let row: Vec<String> = keys
            .iter()
            .map(|k| crate::graph::csv_value(at(r, k)))
            .collect();
        csv.push_str(&crate::graph::csv_row(&row));
    }
    z.writestr(&format!("{root}/index.csv"), csv.as_bytes())?;
    if formats.iter().any(|f| f == "iiif") && !matches!(b.collection, Py::None) {
        match crate::iiif::collection(st, b.collection, b.base) {
            Ok(doc) => {
                let text = pycompat::json_dumps_opts(
                    &doc,
                    &pycompat::JsonOpts {
                        ensure_ascii: false,
                        indent: Some(1),
                        ..Default::default()
                    },
                )
                .map_err(|e| PyError::parse(&e, "TypeError"))?;
                z.writestr(&format!("{root}/collection.iiif.json"), text.as_bytes())?;
            }
            Err(e) if e.is_a("LookupError") => problems.push(e.message),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// `cleanup(folder)`: export zips older than six hours go.
pub fn cleanup(folder: &Path, older_than: f64) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let now = fusion_catalogue::clock::time();
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().is_none_or(|x| x != "zip") {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&p) else {
            continue;
        };
        let t = meta
            .modified()
            .ok()
            .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(now, |d| d.as_secs_f64());
        if now - t > older_than {
            let _ = std::fs::remove_file(&p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_fit_for_files() {
        assert_eq!(safe_name("a/b:c?.", 120), "a b c");
        assert_eq!(safe_name(" .. ", 120), "recording");
        assert_eq!(safe_name("x".repeat(130).as_str(), 120).len(), 120);
        assert_eq!(latin1("\u{2018}hi\u{2019} \u{2014} \u{0628}"), "'hi' - ?");
    }

    fn dict(pairs: &[(&str, Py)]) -> Dict {
        let mut d = Dict::new();
        for (k, v) in pairs {
            d.insert(s(*k), v.clone());
        }
        d
    }

    /// The record tests/test_original_bugs.py renders: 160 lines of one to three wrapped lines each.
    fn long_call() -> Rec {
        let words = "we went to the market and then to see Nani because the shop by the station was closed again \
                     and nobody knew when it would open";
        let segments = (0..160)
            .map(|i| {
                dict(&[
                    ("t0", Py::Float(30.0 * f64::from(i))),
                    ("who", s(if i % 2 == 1 { "Hina" } else { "Omar" })),
                    (
                        "text",
                        s(format!("{i}: {}", words.repeat(1 + (i % 3) as usize))),
                    ),
                    ("translation", s("")),
                ])
            })
            .collect();
        Rec {
            media: dict(&[
                ("name", s("A long call")),
                ("dated", Py::None),
                ("duration", Py::Float(4800.0)),
                ("language", s("en")),
            ]),
            segments,
            speakers: vec![dict(&[("name", s("Hina"))]), dict(&[("name", s("Omar"))])],
            notes: vec![],
            collections: vec![],
            fields: vec![],
            line_notes: vec![],
        }
    }

    #[test]
    fn a_lines_time_name_and_words_start_a_page_together() {
        // fpdf (Python) lays this out on 15 pages; before the fix a line that didn't fit left its time on one
        // page and its name on the next, its words on a third (25 pages)
        let pdf = render_pdf(&long_call(), None).unwrap();
        let text = String::from_utf8_lossy(&pdf);
        let count = text
            .split("/Type /Pages")
            .nth(1)
            .and_then(|r| r.split("/Count ").nth(1));
        let pages: String = count
            .unwrap_or("")
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        assert_eq!(pages, "15");
    }
}
