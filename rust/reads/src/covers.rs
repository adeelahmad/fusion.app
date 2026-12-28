//! pytts/covers.py: a recording's cover (album art), from the first place that has one: a picture
//! you uploaded (kept in the catalogue), the picture the file holds (copied out by ffmpeg), or a
//! picture beside it in its folder.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use base64::Engine;
use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::db::{self, at};
use crate::py::{dict, int, s};

pub const MAX_BYTES: usize = 10 * 1024 * 1024;
const FOLDER_NAMES: [&str; 7] = [
    "cover",
    "folder",
    "front",
    "album",
    "albumart",
    "albumartlarge",
    "albumartsmall",
];
const FOLDER_EXTS: [&str; 5] = [".jpg", ".jpeg", ".png", ".webp", ".gif"];

/// The picture's type from its first bytes (JPEG, PNG, GIF, WebP).
pub fn sniff(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

/// The index of the file's attached picture in ffprobe's JSON.
pub fn picture_stream(probe: &Py) -> Result<Option<i64>> {
    let doc = match probe {
        Py::Str(t) if !t.is_empty() => match pycompat::json_loads(t) {
            Ok(v) => v,
            Err(_) => return Ok(None),
        },
        other if other.truthy() => other.clone(),
        _ => Py::Dict(Dict::new()),
    };
    let streams = match &doc {
        Py::Dict(d) => d.get_str("streams").cloned().unwrap_or(Py::None),
        _ => Py::None,
    };
    let items = if streams.truthy() {
        crate::py::iter_or_empty(Some(&streams))?
    } else {
        Vec::new()
    };
    for st in &items {
        let Py::Dict(d) = st else { continue };
        if !matches!(d.get_str("codec_type"), Some(Py::Str(t)) if t == "video") {
            continue;
        }
        let disposition = d.get_str("disposition").cloned().unwrap_or(Py::None);
        let disposition = if disposition.truthy() {
            disposition
        } else {
            Py::Dict(Dict::new())
        };
        if crate::py::get_attr(&disposition, "attached_pic")?.truthy() {
            return Ok(match d.get_str("index") {
                Some(Py::Int(_)) => d.get_str("index").and_then(db::i),
                Some(Py::Bool(b)) => Some(i64::from(*b)),
                _ => None,
            });
        }
    }
    Ok(None)
}

/// A cover picture beside the recording: cover, folder, front, album... in that order, any case.
pub fn folder_picture(path: &str) -> Option<PathBuf> {
    let d = Path::new(path).parent()?;
    let mut names: Vec<(String, String)> = Vec::new();
    for e in std::fs::read_dir(d).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !e.path().is_file() {
            continue;
        }
        let low = pycompat::lower(&name);
        match names.iter_mut().find(|(k, _)| *k == low) {
            Some(slot) => slot.1 = name,
            None => names.push((low, name)),
        }
    }
    for stem in FOLDER_NAMES {
        for ext in FOLDER_EXTS {
            let want = format!("{stem}{ext}");
            if let Some((_, real)) = names.iter().find(|(k, _)| *k == want) {
                return Some(d.join(real));
            }
        }
    }
    None
}

/// The file's attached picture as it is stored (copied out, not re-encoded).
pub fn embedded(ffmpeg_setting: &str, path: &str, index: i64) -> Option<Vec<u8>> {
    let ff = crate::tools::find("ffmpeg", ffmpeg_setting)?;
    if !Path::new(path).is_file() {
        return None;
    }
    let served = crate::vault::served(path).ok()?;
    let mut cmd = Command::new(ff);
    cmd.args([
        "-v",
        "error",
        "-nostdin",
        "-i",
        served.source(),
        "-map",
        &format!("0:{index}"),
        "-c",
        "copy",
        "-frames:v",
        "1",
        "-f",
        "image2pipe",
        "-",
    ])
    .env("PATH", crate::tools::path());
    let (ok, data) = run_for(&mut cmd, Duration::from_secs(30))?;
    (ok && !data.is_empty() && sniff(&data).is_some()).then_some(data)
}

/// The command's output, when it ends within `limit` (killed past it: None).
fn run_for(cmd: &mut Command, limit: Duration) -> Option<(bool, Vec<u8>)> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some((status.success(), reader.join().ok()?)),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn row(st: &Store, media_id: i64) -> Result<Dict> {
    db::one(
        st,
        "SELECT m.path, m.probe, c.mime, c.size, c.at FROM media m LEFT JOIN media_covers c \
         ON c.media_id = m.id WHERE m.id = ?",
        &[int(media_id)],
    )?
    .ok_or_else(|| db::key_error("no such file"))
}

/// Where its cover comes from and what each place has.
pub fn info(st: &Store, media_id: i64) -> Result<Py> {
    let r = row(st, media_id)?;
    let idx = picture_stream(at(&r, "probe"))?;
    let pic = folder_picture(&at(&r, "path").to_str());
    let uploaded = at(&r, "mime").truthy();
    let mut sources: Vec<&str> = Vec::new();
    if uploaded {
        sources.push("uploaded");
    }
    if idx.is_some() {
        sources.push("embedded");
    }
    if pic.is_some() {
        sources.push("folder");
    }
    Ok(dict([
        ("id", int(media_id)),
        ("source", sources.first().map_or(Py::None, |x| s(*x))),
        ("sources", crate::py::strs(&sources)),
        (
            "uploaded",
            if uploaded {
                dict([
                    ("type", at(&r, "mime").clone()),
                    ("size", at(&r, "size").clone()),
                    ("at", at(&r, "at").clone()),
                ])
            } else {
                Py::None
            },
        ),
        ("embedded_stream", idx.map_or(Py::None, int)),
        (
            "folder_file",
            pic.and_then(|p| p.file_name().map(|n| s(n.to_string_lossy())))
                .unwrap_or(Py::None),
        ),
    ]))
}

/// (picture, its type, where it came from); LookupError when no place has one.
pub fn get(
    st: &Store,
    media_id: i64,
    ffmpeg_setting: &str,
) -> Result<(Vec<u8>, String, &'static str)> {
    let r = row(st, media_id)?;
    if at(&r, "mime").truthy() {
        let data = db::one(
            st,
            "SELECT data FROM media_covers WHERE media_id = ?",
            &[int(media_id)],
        )?
        .map(|d| at(&d, "data").clone())
        .unwrap_or(Py::None);
        let bytes = match data {
            Py::Bytes(b) => b,
            Py::Str(t) => t.into_bytes(),
            _ => Vec::new(),
        };
        return Ok((bytes, at(&r, "mime").to_str(), "uploaded"));
    }
    let path = at(&r, "path").to_str();
    if let Some(idx) = picture_stream(at(&r, "probe"))?
        && let Some(data) = embedded(ffmpeg_setting, &path, idx)
    {
        let kind = sniff(&data)
            .unwrap_or("application/octet-stream")
            .to_string();
        return Ok((data, kind, "embedded"));
    }
    if let Some(pic) = folder_picture(&path) {
        let data = std::fs::read(&pic).unwrap_or_default();
        if let Some(kind) = sniff(&data)
            && data.len() <= MAX_BYTES
        {
            return Ok((data, kind.to_string(), "folder"));
        }
    }
    Err(db::lookup_error(
        "no cover: none uploaded, none in the file and none beside it",
    ))
}

/// `{data: a data: URL or base64}`: the picture's bytes.
pub fn decode(body: &Dict) -> Result<Vec<u8>> {
    let raw = match body.get_str("data") {
        Some(Py::Str(t)) if !t.is_empty() => t.clone(),
        _ => {
            return Err(db::value_error(
                "send the picture: {data: a data: URL or base64}, or the picture itself as the body",
            ));
        }
    };
    let raw = match raw.strip_prefix("data:") {
        Some(rest) => rest.split_once(',').map_or("", |(_, b)| b).to_string(),
        None => raw,
    };
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true),
    );
    engine
        .decode(raw.as_bytes())
        .map_err(|_| db::value_error("that isn't base64"))
}

pub fn upload(st: &Store, media_id: i64, data: &[u8]) -> Result<Py> {
    row(st, media_id)?;
    if data.len() > MAX_BYTES {
        return Err(db::value_error(format!(
            "too big: a cover is at most {} MB",
            MAX_BYTES / (1024 * 1024)
        )));
    }
    let Some(kind) = sniff(data) else {
        return Err(db::value_error(
            "a cover is a JPEG, PNG, GIF or WebP picture",
        ));
    };
    db::exec(
        st,
        "INSERT INTO media_covers(media_id, mime, size, data, at) VALUES (?, ?, ?, ?, ?) ON CONFLICT(media_id) DO \
         UPDATE SET mime = excluded.mime, size = excluded.size, data = excluded.data, at = excluded.at",
        &[
            int(media_id),
            s(kind),
            int(data.len() as i64),
            Py::Bytes(data.to_vec()),
            Py::Float(fusion_catalogue::clock::time()),
        ],
    )?;
    db::commit(st)?;
    info(st, media_id)
}

pub fn remove(st: &Store, media_id: i64) -> Result<Py> {
    row(st, media_id)?;
    db::exec(
        st,
        "DELETE FROM media_covers WHERE media_id = ?",
        &[int(media_id)],
    )?;
    db::commit(st)?;
    info(st, media_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_by_their_first_bytes() {
        assert_eq!(sniff(b"\xff\xd8\xff\xe0rest"), Some("image/jpeg"));
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(sniff(b"GIF89a"), Some("image/gif"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WAVE"), None);
        assert_eq!(sniff(b""), None);
    }

    #[test]
    fn the_attached_picture_in_a_probe() {
        let probe = s(
            r#"{"streams": [{"index": 0, "codec_type": "audio"}, {"index": 1, "codec_type": "video", "disposition": {"attached_pic": 1}}]}"#,
        );
        assert_eq!(picture_stream(&probe).ok().flatten(), Some(1));
        let video = s(
            r#"{"streams": [{"index": 0, "codec_type": "video", "disposition": {"attached_pic": 0}}]}"#,
        );
        assert_eq!(picture_stream(&video).ok().flatten(), None);
        assert_eq!(picture_stream(&s("not json")).ok().flatten(), None);
        assert_eq!(picture_stream(&Py::None).ok().flatten(), None);
    }

    #[test]
    fn a_picture_beside_it_by_name_then_type() {
        let d = std::env::temp_dir().join(format!("covers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).ok();
        let rec = d.join("song.mp3");
        std::fs::write(&rec, b"x").ok();
        assert!(folder_picture(&rec.to_string_lossy()).is_none());
        std::fs::write(d.join("Front.PNG"), b"x").ok();
        std::fs::write(d.join("folder.webp"), b"x").ok();
        assert_eq!(
            folder_picture(&rec.to_string_lossy())
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())),
            Some("folder.webp".to_string())
        );
        std::fs::write(d.join("COVER.jpeg"), b"x").ok();
        assert_eq!(
            folder_picture(&rec.to_string_lossy())
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())),
            Some("COVER.jpeg".to_string())
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn data_urls_and_base64() {
        let mut d = Dict::new();
        d.insert(s("data"), s("data:image/png;base64,iVBORw0KGgo="));
        assert_eq!(decode(&d).ok(), Some(b"\x89PNG\r\n\x1a\n".to_vec()));
        d.insert(s("data"), s("%%%"));
        assert!(decode(&d).is_err());
        d.insert(s("data"), s("QR=="));
        assert_eq!(decode(&d).ok(), Some(b"A".to_vec()));
        assert!(decode(&Dict::new()).is_err());
    }
}
