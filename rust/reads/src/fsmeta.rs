//! pytts/fsmeta.py: everything the filesystem says about a recording, kept when it's catalogued: its
//! inode and device, link count, owner and group (ids and names), permissions, flags (macOS / BSD),
//! times to the nanosecond, block use, the symlink the path may be and where it really is, its mount
//! point, its extended attributes and, on macOS, its Spotlight attributes. A recording fetched from
//! an rclone remote also keeps what the remote says of it (its "source").
//!
//! One row per recording in media_fs (made when first needed): inode and device as columns, the rest
//! as JSON, the same JSON the original writes.

#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;
use std::sync::Arc;

use base64::Engine;
use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use pycompat::{Dict, Py};

use crate::db::{self, at};
use crate::py::{dict, int, s};

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS media_fs (
  media_id INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE, inode INTEGER, device INTEGER,
  data TEXT, at REAL);
CREATE INDEX IF NOT EXISTS media_fs_inode ON media_fs(device, inode);";

/// An attribute bigger than this (a resource fork) keeps only its size.
const VALUE_MAX: usize = 65536;

#[cfg(unix)]
const FLAGS: [(u32, &str); 17] = [
    (0x1, "nodump"),
    (0x2, "uchg"),
    (0x4, "uappnd"),
    (0x8, "opaque"),
    (0x10, "uunlnk"),
    (0x20, "compressed"),
    (0x40, "tracked"),
    (0x80, "datavault"),
    (0x8000, "hidden"),
    (0x10000, "arch"),
    (0x20000, "schg"),
    (0x40000, "sappnd"),
    (0x80000, "restricted"),
    (0x100000, "sunlnk"),
    (0x200000, "snapshot"),
    (0x800000, "firmlink"),
    (0x40000000, "dataless"),
];

fn os_error(e: &std::io::Error, path: &str) -> PyError {
    fusion_config::path::os_error(e, path)
}

#[cfg(unix)]
fn kind(ft: std::fs::FileType) -> &'static str {
    if ft.is_file() {
        "file"
    } else if ft.is_dir() {
        "directory"
    } else if ft.is_symlink() {
        "symlink"
    } else if ft.is_socket() {
        "socket"
    } else if ft.is_fifo() {
        "fifo"
    } else if ft.is_block_device() {
        "block device"
    } else if ft.is_char_device() {
        "char device"
    } else {
        "other"
    }
}

/// `stat.filemode(mode)`: "-rw-r--r--".
pub fn filemode(mode: u32) -> String {
    let typ = match mode & 0o170000 {
        0o120000 => 'l',
        0o140000 => 's',
        0o100000 => '-',
        0o060000 => 'b',
        0o040000 => 'd',
        0o020000 => 'c',
        0o010000 => 'p',
        0o160000 => 'w',
        _ => '?',
    };
    let mut out = String::from(typ);
    let triple = |r: u32, w: u32, x: u32, special: u32, on_x: char, off_x: char| -> [char; 3] {
        [
            if mode & r != 0 { 'r' } else { '-' },
            if mode & w != 0 { 'w' } else { '-' },
            match (mode & x != 0, mode & special != 0) {
                (true, true) => on_x,
                (false, true) => off_x,
                (true, false) => 'x',
                (false, false) => '-',
            },
        ]
    };
    out.extend(triple(0o400, 0o200, 0o100, 0o4000, 's', 'S'));
    out.extend(triple(0o040, 0o020, 0o010, 0o2000, 's', 'S'));
    out.extend(triple(0o004, 0o002, 0o001, 0o1000, 't', 'T'));
    out
}

/// `os.major(dev)` and `os.minor(dev)`.
#[cfg(unix)]
fn major_minor(dev: u64) -> (u64, u64) {
    if cfg!(target_os = "macos") {
        ((dev >> 24) & 0xff, dev & 0xff_ffff)
    } else {
        (
            ((dev >> 8) & 0xfff) | ((dev >> 32) & !0xfff),
            (dev & 0xff) | ((dev >> 12) & !0xff),
        )
    }
}

#[cfg(unix)]
fn user(uid: u32) -> Py {
    match nix::unistd::User::from_uid(nix::unistd::Uid::from_raw(uid)) {
        Ok(Some(u)) => s(u.name),
        _ => Py::None,
    }
}

#[cfg(unix)]
fn group(gid: u32) -> Py {
    match nix::unistd::Group::from_gid(nix::unistd::Gid::from_raw(gid)) {
        Ok(Some(g)) => s(g.name),
        _ => Py::None,
    }
}

#[cfg(unix)]
fn ns(sec: i64, nsec: i64) -> Py {
    Py::Int(num_bigint::BigInt::from(sec) * 1_000_000_000 + nsec)
}

#[cfg(unix)]
fn stat_of(m: &std::fs::Metadata) -> Dict {
    let mut d = Dict::new();
    let (maj, min) = major_minor(m.dev());
    let put = |d: &mut Dict, k: &str, v: Py| d.insert(s(k), v);
    put(&mut d, "type", s(kind(m.file_type())));
    put(&mut d, "inode", Py::Int(m.ino().into()));
    put(&mut d, "device", Py::Int(m.dev().into()));
    put(&mut d, "device_major", Py::Int(maj.into()));
    put(&mut d, "device_minor", Py::Int(min.into()));
    put(&mut d, "links", Py::Int(m.nlink().into()));
    put(&mut d, "mode", int(i64::from(m.mode())));
    put(&mut d, "permissions", s(filemode(m.mode())));
    put(&mut d, "uid", int(i64::from(m.uid())));
    put(&mut d, "user", user(m.uid()));
    put(&mut d, "gid", int(i64::from(m.gid())));
    put(&mut d, "group", group(m.gid()));
    put(&mut d, "size", Py::Int(m.size().into()));
    put(&mut d, "blocks", Py::Int(m.blocks().into()));
    put(&mut d, "block_size", Py::Int(m.blksize().into()));
    put(&mut d, "rdev", Py::Int(m.rdev().into()));
    put(&mut d, "atime_ns", ns(m.atime(), m.atime_nsec()));
    put(&mut d, "mtime_ns", ns(m.mtime(), m.mtime_nsec()));
    put(&mut d, "ctime_ns", ns(m.ctime(), m.ctime_nsec()));
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt as Mac;
        put(
            &mut d,
            "birthtime",
            Py::Float(m.st_birthtime() as f64 + 1e-9 * m.st_birthtime_nsec() as f64),
        );
        let flags = m.st_flags();
        put(&mut d, "flags", int(i64::from(flags)));
        put(
            &mut d,
            "flag_names",
            crate::py::strs(
                &FLAGS
                    .iter()
                    .filter(|(bit, _)| flags & bit != 0)
                    .map(|(_, n)| *n)
                    .collect::<Vec<_>>(),
            ),
        );
    }
    let _ = FLAGS;
    d
}

// Windows. The original never gets there (its capture stops at os.major, which Windows' Python lacks),
// so this is what os.stat says there, in the same keys: st_mode as CPython makes it from the file's
// attributes, no owner, blocks or rdev (uid and gid 0, as CPython's), device_major and device_minor
// None, ctime the creation time (as CPython's), birthtime too (Python 3.12's st_birthtime); the volume,
// index and links come from the file itself (`windows_ids`).

#[cfg(not(unix))]
fn kind(ft: std::fs::FileType) -> &'static str {
    if ft.is_file() {
        "file"
    } else if ft.is_dir() {
        "directory"
    } else if ft.is_symlink() {
        "symlink"
    } else {
        "other"
    }
}

/// CPython's st_mode on Windows: a folder (with run bits) or a file, read-only (0444) or not (0666),
/// a link; a file named .exe, .bat, .cmd or .com runs (0111).
#[cfg(not(unix))]
fn windows_mode(m: &std::fs::Metadata, path: &str) -> u32 {
    use std::os::windows::fs::MetadataExt;
    const READONLY: u32 = 0x1;
    const DIRECTORY: u32 = 0x10;
    let attrs = m.file_attributes();
    let mut mode = if attrs & DIRECTORY != 0 {
        0o040111
    } else {
        0o100000
    };
    mode |= if attrs & READONLY != 0 { 0o444 } else { 0o666 };
    if m.file_type().is_symlink() {
        mode = (mode & !0o170000) | 0o120000;
    }
    let lower = path.to_lowercase();
    if attrs & DIRECTORY == 0
        && [".exe", ".bat", ".cmd", ".com"]
            .iter()
            .any(|e| lower.ends_with(e))
    {
        mode |= 0o111;
    }
    mode
}

#[cfg(not(unix))]
fn stat_of(m: &std::fs::Metadata) -> Dict {
    use std::os::windows::fs::MetadataExt;
    let ns = |ft: u64| Py::Int(fusion_config::win::filetime_ns(ft).into());
    let mode = windows_mode(m, "");
    let mut d = Dict::new();
    let put = |d: &mut Dict, k: &str, v: Py| d.insert(s(k), v);
    put(&mut d, "type", s(kind(m.file_type())));
    for k in ["inode", "device", "device_major", "device_minor", "links"] {
        put(&mut d, k, Py::None);
    }
    put(&mut d, "mode", int(i64::from(mode)));
    put(&mut d, "permissions", s(filemode(mode)));
    put(&mut d, "uid", int(0));
    put(&mut d, "user", Py::None);
    put(&mut d, "gid", int(0));
    put(&mut d, "group", Py::None);
    put(&mut d, "size", Py::Int(m.file_size().into()));
    for k in ["blocks", "block_size", "rdev"] {
        put(&mut d, k, Py::None);
    }
    put(&mut d, "atime_ns", ns(m.last_access_time()));
    put(&mut d, "mtime_ns", ns(m.last_write_time()));
    put(&mut d, "ctime_ns", ns(m.creation_time()));
    let born = fusion_config::win::filetime_ns(m.creation_time());
    let (sec, nsec) = (
        born.div_euclid(1_000_000_000),
        born.rem_euclid(1_000_000_000),
    );
    put(
        &mut d,
        "birthtime",
        Py::Float(sec as f64 + nsec as f64 * 1e-9),
    );
    d
}

/// Windows: what its os.stat (follow) or os.lstat also reads from the file itself: the volume's serial
/// number, the file's index and its links; and the run bits of its name.
#[cfg(not(unix))]
fn windows_ids(d: &mut Dict, m: &std::fs::Metadata, path: &str, follow: bool) {
    if let Ok((device, inode, links)) = fusion_config::win::file_ids(Path::new(path), follow) {
        d.insert(s("inode"), Py::Int(inode.into()));
        d.insert(s("device"), Py::Int(device.into()));
        d.insert(s("links"), Py::Int(links.into()));
    }
    let mode = windows_mode(m, path);
    d.insert(s("mode"), int(i64::from(mode)));
    d.insert(s("permissions"), s(filemode(mode)));
}

/// A plist's values as JSON holds them: dates as ISO text (UTC), bytes as base64.
fn plain(v: &plist::Value) -> Py {
    match v {
        plist::Value::Dictionary(d) => {
            let mut out = Dict::new();
            for (k, x) in d {
                out.insert(s(k.clone()), plain(x));
            }
            Py::Dict(out)
        }
        plist::Value::Array(a) => Py::List(a.iter().map(plain).collect()),
        plist::Value::Data(b) => dict([(
            "base64",
            s(base64::engine::general_purpose::STANDARD.encode(b)),
        )]),
        plist::Value::Date(t) => {
            let st: std::time::SystemTime = (*t).into();
            let secs = match st.duration_since(std::time::UNIX_EPOCH) {
                Ok(d) => d.as_secs() as i64,
                Err(e) => -(e.duration().as_secs_f64().ceil() as i64),
            };
            let days = secs.div_euclid(86_400);
            let rest = secs.rem_euclid(86_400);
            let (y, m, dd) = pycompat::datetime::ord_to_ymd(days + 719_163);
            s(format!(
                "{y:04}-{m:02}-{dd:02}T{:02}:{:02}:{:02}Z",
                rest / 3600,
                rest % 3600 / 60,
                rest % 60
            ))
        }
        plist::Value::Real(x) if !x.is_finite() => s(pycompat::float_repr(*x)),
        plist::Value::Real(x) => Py::Float(*x),
        plist::Value::Integer(i) => match (i.as_signed(), i.as_unsigned()) {
            (Some(n), _) => int(n),
            (None, Some(n)) => Py::Int(n.into()),
            _ => Py::None,
        },
        plist::Value::Boolean(b) => Py::Bool(*b),
        plist::Value::String(t) => s(t.clone()),
        plist::Value::Uid(u) => Py::Int(u.get().into()),
        _ => Py::None,
    }
}

fn value(raw: &[u8]) -> Py {
    let mut out = Dict::new();
    out.insert(s("size"), int(raw.len() as i64));
    if raw.len() > VALUE_MAX {
        return Py::Dict(out);
    }
    if raw.starts_with(b"bplist00")
        && let Ok(v) = plist::Value::from_reader(std::io::Cursor::new(raw))
    {
        out.insert(s("plist"), plain(&v));
        return Py::Dict(out);
    }
    if let Ok(text) = std::str::from_utf8(raw)
        && !text.contains('\0')
    {
        out.insert(s("text"), s(text));
        return Py::Dict(out);
    }
    out.insert(
        s("base64"),
        s(base64::engine::general_purpose::STANDARD.encode(raw)),
    );
    Py::Dict(out)
}

#[cfg(unix)]
fn xattrs(path: &str) -> std::io::Result<Vec<(String, Vec<u8>)>> {
    let mut out = Vec::new();
    // (following a symlink, as os.listxattr does)
    for name in xattr::list_deref(path)? {
        if let Ok(Some(v)) = xattr::get_deref(path, &name) {
            out.push((name.to_string_lossy().into_owned(), v));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// Windows: none (the original's `_xattrs` has no way there: os.listxattr is Linux's, the rest macOS's).
#[cfg(not(unix))]
fn xattrs(_path: &str) -> std::io::Result<Vec<(String, Vec<u8>)>> {
    Ok(Vec::new())
}

/// macOS: every Spotlight attribute of the file (mdls).
fn spotlight(path: &str) -> Option<Py> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let exe = ["/usr/bin/mdls"]
        .into_iter()
        .find(|p| Path::new(p).is_file())?;
    let mut child = std::process::Command::new(exe)
        .args(["-plist", "-", path])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let out = child.wait_with_output().ok()?;
    if !out.status.success() || out.stdout.iter().all(u8::is_ascii_whitespace) {
        return None;
    }
    plist::Value::from_reader(std::io::Cursor::new(out.stdout))
        .ok()
        .map(|v| plain(&v))
}

#[cfg(unix)]
fn mount(path: &str) -> std::io::Result<String> {
    let mut p = std::fs::canonicalize(path)?;
    let dev = std::fs::metadata(&p)?.dev();
    loop {
        let Some(parent) = p.parent().map(Path::to_path_buf) else {
            return Ok(p.to_string_lossy().into_owned());
        };
        match std::fs::metadata(&parent) {
            Ok(m) if m.dev() == dev => p = parent,
            _ => return Ok(p.to_string_lossy().into_owned()),
        }
    }
}

/// Windows: the same walk up the real path, the volume's serial number for st_dev (`C:\` for most).
#[cfg(not(unix))]
fn mount(path: &str) -> std::io::Result<String> {
    let dev_of = |p: &Path| fusion_config::win::file_ids(p, true).map(|(dev, _, _)| dev);
    let mut p = fusion_config::win::plain(&std::fs::canonicalize(path)?);
    let dev = dev_of(&p)?;
    loop {
        let Some(parent) = p.parent().map(Path::to_path_buf) else {
            return Ok(p.to_string_lossy().into_owned());
        };
        match dev_of(&parent) {
            Ok(d) if d == dev => p = parent,
            _ => return Ok(p.to_string_lossy().into_owned()),
        }
    }
}

/// `capture(path)`: what the filesystem says about the file at path (following a symlink to it; the
/// link is told too).
pub fn capture(path: &str) -> Result<Py> {
    let lst = std::fs::symlink_metadata(path).map_err(|e| os_error(&e, path))?;
    let is_link = lst.file_type().is_symlink();
    let st = if is_link {
        std::fs::metadata(path).map_err(|e| os_error(&e, path))?
    } else {
        lst.clone()
    };
    let mut out = Dict::new();
    out.insert(s("path"), s(path));
    let real = std::fs::canonicalize(path)
        .map_or_else(|_| path.to_string(), |p| p.to_string_lossy().into_owned());
    #[cfg(not(unix))]
    let real = fusion_config::win::plain(Path::new(&real))
        .to_string_lossy()
        .into_owned();
    out.insert(s("realpath"), s(real));
    for (k, v) in stat_of(&st).iter() {
        out.insert(k.clone(), v.clone());
    }
    #[cfg(not(unix))]
    windows_ids(&mut out, &st, path, true);
    if is_link {
        let target = std::fs::read_link(path).map_err(|e| os_error(&e, path))?;
        let mut link = Dict::new();
        link.insert(s("target"), s(target.to_string_lossy().into_owned()));
        for (k, v) in stat_of(&lst).iter() {
            link.insert(k.clone(), v.clone());
        }
        #[cfg(not(unix))]
        windows_ids(&mut link, &lst, path, false);
        out.insert(s("link"), Py::Dict(link));
    }
    if let Ok(m) = mount(path) {
        out.insert(s("mount"), s(m));
    }
    let attrs = match xattrs(path) {
        Ok(a) => a,
        Err(e) => {
            out.insert(s("xattr_error"), s(os_error(&e, path).message));
            Vec::new()
        }
    };
    let mut xs = Dict::new();
    for (k, v) in &attrs {
        xs.insert(s(k.clone()), value(v));
    }
    let get =
        |name: &str, part: &str| -> Option<Py> { crate::py::get(xs.get_str(name)?, part).cloned() };
    let list_of = |name: &str, tags: bool| -> Option<Py> {
        let Some(Py::List(items)) = get(name, "plist") else {
            return None;
        };
        Some(Py::List(
            items
                .into_iter()
                .map(|x| match &x {
                    Py::Str(t) if tags => s(t.split('\n').next().unwrap_or("")),
                    _ => x,
                })
                .collect(),
        ))
    };
    let where_from = list_of("com.apple.metadata:kMDItemWhereFroms", false);
    let tags = list_of("com.apple.metadata:_kMDItemUserTags", true);
    let quarantine = get("com.apple.quarantine", "text")
        .map(|q| q.to_str())
        .filter(|q| !q.is_empty());
    out.insert(s("xattrs"), Py::Dict(xs.clone()));
    if let Some(w) = where_from {
        out.insert(s("where_from"), w);
    }
    if let Some(t) = tags {
        out.insert(s("finder_tags"), t);
    }
    if let Some(q) = quarantine {
        let parts: Vec<&str> = q.split(';').collect();
        let mut qd = Dict::new();
        qd.insert(s("flags"), s(parts[0]));
        qd.insert(s("agent"), parts.get(2).map_or(Py::None, |x| s(*x)));
        qd.insert(s("id"), parts.get(3).map_or(Py::None, |x| s(*x)));
        if let Some(when) = parts.get(1).and_then(|h| {
            let h = pycompat::strip(h);
            let h = h
                .strip_prefix("0x")
                .or_else(|| h.strip_prefix("0X"))
                .unwrap_or(h);
            i64::from_str_radix(h, 16).ok()
        }) {
            qd.insert(s("when"), int(when));
        }
        out.insert(s("quarantine"), Py::Dict(qd));
    }
    if let Some(sp) = spotlight(path) {
        out.insert(s("spotlight"), sp);
    }
    out.insert(s("captured"), Py::Float(fusion_catalogue::clock::time()));
    Ok(Py::Dict(out))
}

pub fn ensure_schema(st: &Store) -> Result<()> {
    st.with(|d| d.executescript(SCHEMA))
}

fn loads(v: &Py) -> Option<Py> {
    db::loads(v)
}

/// `save(store, media_id, data)`: the file's facts (a remote's own, under "source", are kept when a
/// new capture comes).
pub fn save(st: &Store, media_id: i64, data: &Py, commit: bool) -> Result<()> {
    ensure_schema(st)?;
    let mut data = data.clone();
    if !crate::py::has(&data, "source")
        && let Some(old) = db::one(
            st,
            "SELECT data FROM media_fs WHERE media_id = ?",
            &[int(media_id)],
        )?
        && let Some(src) =
            loads(at(&old, "data")).and_then(|d| crate::py::get(&d, "source").cloned())
        && src.truthy()
    {
        crate::py::set(&mut data, "source", src);
    }
    db::exec(
        st,
        "INSERT INTO media_fs(media_id, inode, device, data, at) VALUES (?, ?, ?, ?, ?) ON CONFLICT(media_id) DO \
         UPDATE SET inode = excluded.inode, device = excluded.device, data = excluded.data, at = excluded.at",
        &[
            int(media_id),
            crate::py::get_or_none(&data, "inode").clone(),
            crate::py::get_or_none(&data, "device").clone(),
            s(db::dumps_u(&data)),
            Py::Float(fusion_catalogue::clock::time()),
        ],
    )?;
    if commit {
        db::commit(st)?;
    }
    Ok(())
}

/// `save_source(store, media_id, source)`: what a remote says of the recording (kept with the mirror
/// copy's facts).
pub fn save_source(st: &Store, media_id: i64, source: &Py, commit: bool) -> Result<()> {
    ensure_schema(st)?;
    let old = db::one(
        st,
        "SELECT data FROM media_fs WHERE media_id = ?",
        &[int(media_id)],
    )?;
    let mut data = match old.as_ref().map(|o| at(o, "data").clone()) {
        Some(v) if v.truthy() => match loads(&v) {
            Some(d @ Py::Dict(_)) => d,
            _ => Py::Dict(pycompat::Dict::new()),
        },
        _ => Py::Dict(pycompat::Dict::new()),
    };
    crate::py::set(&mut data, "source", source.clone());
    db::exec(
        st,
        "INSERT INTO media_fs(media_id, inode, device, data, at) VALUES (?, ?, ?, ?, ?) ON CONFLICT(media_id) DO \
         UPDATE SET data = excluded.data, at = excluded.at",
        &[
            int(media_id),
            crate::py::get_or_none(&data, "inode").clone(),
            crate::py::get_or_none(&data, "device").clone(),
            s(db::dumps_u(&data)),
            Py::Float(fusion_catalogue::clock::time()),
        ],
    )?;
    if commit {
        db::commit(st)?;
    }
    Ok(())
}

/// `remote_stat(cfg, uri)`: what an rclone remote says of one file (its metadata too, where the
/// backend keeps any).
pub fn remote_stat(c: &crate::storage::Ctx, uri: &str) -> Py {
    let mut out = pycompat::Dict::new();
    out.insert(s("uri"), s(uri));
    match crate::storage::run_json(c, &["lsjson", "--stat", "--metadata", uri], 120.0, None) {
        Ok(got) => {
            out.insert(s("stat"), got);
        }
        Err(e) => {
            let text = pycompat::strip(&e.message).to_string();
            let last = pycompat::splitlines(&text).last().map(|l| l.to_string());
            let short = e.kind.rsplit('.').next().unwrap_or(e.kind).to_string();
            out.insert(
                s("error"),
                s(if text.is_empty() {
                    short
                } else {
                    last.unwrap_or_default()
                }),
            );
        }
    }
    out.insert(s("captured"), Py::Float(fusion_catalogue::clock::time()));
    Py::Dict(out)
}

/// `get(store, media_id, capture_now)`: a recording's filesystem facts; capture_now: read them again
/// from the file (when it's here).
pub fn get(st: &Arc<Store>, media_id: i64, capture_now: bool) -> Result<Py> {
    let Some(m) = db::one(
        st,
        "SELECT id, path, remote FROM media WHERE id = ?",
        &[int(media_id)],
    )?
    else {
        return Err(db::key_error("no such file"));
    };
    ensure_schema(st)?;
    let row = |st: &Store| {
        db::one(
            st,
            "SELECT data, at FROM media_fs WHERE media_id = ?",
            &[int(media_id)],
        )
    };
    let mut got = row(st)?;
    let path = at(&m, "path").to_str();
    if capture_now {
        if !Path::new(&path).exists() {
            return Err(db::lookup_error(format!("{path} isn't here to read")));
        }
        save(st, media_id, &capture(&path)?, true)?;
        got = row(st)?;
    }
    let data = got.as_ref().and_then(|r| {
        let d = at(r, "data");
        if d.truthy() { loads(d) } else { None }
    });
    Ok(dict([
        ("media_id", int(media_id)),
        ("path", s(path)),
        ("remote", at(&m, "remote").clone()),
        ("at", got.as_ref().map_or(Py::None, |r| at(r, "at").clone())),
        ("fs", data.unwrap_or(Py::None)),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_modes_as_python_writes_them() {
        assert_eq!(filemode(0o100644), "-rw-r--r--");
        assert_eq!(filemode(0o040755), "drwxr-xr-x");
        assert_eq!(filemode(0o120777), "lrwxrwxrwx");
        assert_eq!(filemode(0o104755), "-rwsr-xr-x");
        assert_eq!(filemode(0o041777), "drwxrwxrwt");
        assert_eq!(filemode(0o102644), "-rw-r-Sr--");
    }

    /// FSMETA_FILES=<path,path,...>: the capture of each, as JSON lines (rust/tools/fsmeta_parity.py
    /// compares them with the original's).
    #[test]
    #[ignore = "needs FSMETA_FILES"]
    fn the_files_given() {
        let Ok(files) = std::env::var("FSMETA_FILES") else {
            return;
        };
        for f in files.split(',') {
            match capture(f) {
                Ok(v) => println!("{}", db::dumps_u(&v)),
                Err(e) => println!(
                    "{}",
                    db::dumps_u(&dict([("error", s(format!("{}: {}", e.kind, e.message)))]))
                ),
            }
        }
    }
}
