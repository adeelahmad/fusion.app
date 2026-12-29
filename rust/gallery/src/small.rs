//! Small copies of pictures and videos' posters: made the first time one is asked for, kept in the cache folder, and
//! never larger than needed. A page of sixty photos is about 1 MB instead of 200.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_crypt::door;
use fusion_images::decode;
use fusion_images::image::DynamicImage;
use fusion_reads::api::Api;
use fusion_reads::db;
use fusion_reads::py::int;
use pycompat::Py;

use crate::edit::Edit;
use crate::schema;

/// The sizes kept: a tile, a tile on a sharp screen, a whole screen, a large sharp one.
const SIDES: [u32; 4] = [320, 640, 1600, 2560];
/// The cache is brought back to [`KEEP`] once it's past this.
const MOST: u64 = 3 << 30;
const KEEP: u64 = 2 << 30;

/// The kept size that fits what was asked for.
pub fn side(asked: i64) -> u32 {
    SIDES
        .into_iter()
        .find(|s| i64::from(*s) >= asked)
        .unwrap_or(SIDES[SIDES.len() - 1])
}

/// A picture's file and what tells one version of it from another.
#[derive(Debug, Clone)]
pub struct Picture {
    pub id: i64,
    pub path: String,
    pub name: String,
    pub edit: Edit,
    pub stamp: String,
}

pub fn key_error(m: &str) -> PyError {
    db::key_error(m)
}

/// The picture `x<id>` is.
pub fn picture(st: &Store, id: i64) -> Result<Picture> {
    let row = db::one(
        st,
        "SELECT path, COALESCE(name, '') AS name, COALESCE(mtime_ns, 0) AS t, COALESCE(size, 0) AS size FROM resources \
         WHERE id = ? AND kind = 'image'",
        &[int(id)],
    )?
    .ok_or_else(|| key_error("no such picture"))?;
    let path = match db::at(&row, "path") {
        Py::Str(p) if !p.is_empty() => p.clone(),
        _ => return Err(key_error("this picture has no file of its own")),
    };
    Ok(Picture {
        id,
        name: db::at(&row, "name").to_str(),
        edit: edit_of(st, id)?,
        stamp: format!(
            "{}-{}",
            db::at(&row, "t").to_str(),
            db::at(&row, "size").to_str()
        ),
        path,
    })
}

/// How a picture is shown.
pub fn edit_of(st: &Store, id: i64) -> Result<Edit> {
    Ok(schema::of(st, &format!("x{id}"))?
        .edit
        .and_then(|e| serde_json::from_str::<Edit>(&e).ok())
        .map(Edit::tidy)
        .unwrap_or_default())
}

/// Pictures being opened at once: each takes a core and up to 200 MB for a moment.
struct Turns {
    free: Mutex<usize>,
    freed: Condvar,
}

static TURNS: std::sync::LazyLock<Turns> = std::sync::LazyLock::new(|| Turns {
    free: Mutex::new(
        std::thread::available_parallelism()
            .map_or(2, usize::from)
            .saturating_sub(1)
            .clamp(1, 6),
    ),
    freed: Condvar::new(),
});

struct Turn;

impl Turn {
    fn take() -> Turn {
        let mut free = TURNS.free.lock().unwrap_or_else(PoisonError::into_inner);
        while *free == 0 {
            free = TURNS
                .freed
                .wait(free)
                .unwrap_or_else(PoisonError::into_inner);
        }
        *free -= 1;
        Turn
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        *TURNS.free.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        TURNS.freed.notify_one();
    }
}

/// A picture opened, at most `side` pixels a side (0: full size), with its colour profile.
pub fn open(api: &Api, path: &str, side: u32) -> Result<decode::Shown> {
    let side = if side == 0 { u32::MAX } else { side };
    let file = Path::new(path);
    let gone = |e: std::io::Error| fusion_config::path::os_error(&e, path);
    let bytes = door::read(file).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            key_error("its file isn't there any more (moved, or its drive isn't connected)")
        } else {
            gone(e)
        }
    })?;
    if let Some(shown) = decode::shown(&bytes, side) {
        return Ok(shown);
    }
    drop(bytes);
    let here = door::Readable::new(file, &std::env::temp_dir()).map_err(gone)?;
    let ffmpeg = if decode::needs_ffmpeg(here.path()) {
        let cfg = api.cfg()?;
        fusion_reads::tools::find(
            "ffmpeg",
            &fusion_reads::py::str_or_empty(cfg.get("ffmpeg_path")),
        )
        .map(PathBuf::from)
    } else {
        None
    };
    let img =
        decode::first(here.path(), ffmpeg.as_deref()).map_err(|e| db::value_error(e.message))?;
    Ok((decode::fit(img, side), None))
}

/// A picture as it's shown, at most `side` pixels a side (0: full size).
pub fn made(api: &Api, p: &Picture, side: u32) -> Result<decode::Shown> {
    let _turn = Turn::take();
    let (img, icc) = open(api, &p.path, p.edit.reads(side))?;
    let img = p.edit.apply(img);
    Ok((fit(img, side), icc))
}

pub fn fit(img: DynamicImage, side: u32) -> DynamicImage {
    if side == 0 {
        img
    } else {
        decode::fit(img, side)
    }
}

pub fn jpeg(shown: decode::Shown, quality: u8) -> Result<Vec<u8>> {
    decode::jpeg(&shown.0, quality, shown.1)
        .ok_or_else(|| db::value_error("this picture couldn't be made small"))
}

fn folder(api: &Api) -> PathBuf {
    api.cache_dir().join("gallery")
}

/// A picture's small copy, made if it isn't there yet.
pub fn copy(api: &Api, p: &Picture, side: u32) -> Result<PathBuf> {
    let edit = if p.edit.nothing() {
        String::new()
    } else {
        serde_json::to_string(&p.edit).unwrap_or_default()
    };
    let to = place(api, &format!("x{}", p.id), &[&p.stamp, &edit], side);
    if there(&to) {
        return Ok(to);
    }
    let bytes = jpeg(made(api, p, side)?, quality(side))?;
    keep(api, &to, &bytes)?;
    Ok(to)
}

/// A video's poster made small.
pub fn of_poster(api: &Api, r: &str, poster: &Path, side: u32) -> Result<PathBuf> {
    // (a poster made again has a new name, since its name carries its video's stamp)
    let name = poster.to_string_lossy();
    let to = place(api, r, &[&name], side);
    if there(&to) {
        return Ok(to);
    }
    let bytes = {
        let _turn = Turn::take();
        jpeg(open(api, &name, side)?, quality(side))?
    };
    keep(api, &to, &bytes)?;
    Ok(to)
}

fn quality(side: u32) -> u8 {
    if side <= 640 { 78 } else { 86 }
}

fn place(api: &Api, r: &str, of: &[&str], side: u32) -> PathBuf {
    folder(api)
        .join(side.to_string())
        .join(format!("{r}-{}.jpg", crate::index::stamp(of)))
}

fn there(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0)
}

fn keep(api: &Api, to: &Path, bytes: &[u8]) -> Result<()> {
    static N: AtomicU32 = AtomicU32::new(0);
    let io = |e: std::io::Error| fusion_config::path::os_error(&e, &to.to_string_lossy());
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d).map_err(io)?;
    }
    let part = to.with_extension(format!(
        "{}-{}.part",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    // (locked, when what Fusion keeps is)
    door::write(&part, bytes).map_err(io)?;
    std::fs::rename(&part, to).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        io(e)
    })?;
    static WROTE: AtomicU64 = AtomicU64::new(0);
    let before = WROTE.fetch_add(bytes.len() as u64, Ordering::Relaxed);
    // (looked at every 64 MB written, and the first time)
    if before == 0 || (before >> 26) != ((before + bytes.len() as u64) >> 26) {
        let dir = folder(api);
        std::thread::spawn(move || trim(&dir, MOST, KEEP));
    }
    Ok(())
}

/// Takes the oldest copies away once there are more than `most` bytes of them.
pub fn trim(dir: &Path, most: u64, keep: u64) {
    let mut all = Vec::new();
    for side in SIDES {
        let Ok(files) = std::fs::read_dir(dir.join(side.to_string())) else {
            continue;
        };
        for f in files.flatten() {
            if let Ok(m) = f.metadata() {
                all.push((m.modified().ok(), m.len(), f.path()));
            }
        }
    }
    let mut total: u64 = all.iter().map(|f| f.1).sum();
    if total <= most {
        return;
    }
    all.sort();
    for (_, size, p) in all {
        if total <= keep {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            total -= size;
        }
    }
}
