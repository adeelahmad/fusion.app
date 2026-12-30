//! Downloads saved by pytts itself, for the desktop app (downloads_api.py): its window (a system web view)
//! doesn't always download what a link or an export gives, so the app asks pytts, on the same computer, to save
//! it to the Downloads folder (downloads_dir) - a link of the API (fetched here with the token, streamed to the
//! file) or bytes the page made. Show in Finder opens the folder on one saved here.

use std::collections::HashSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fusion_config::{PyError, Result};
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::py::{dict, int, s};
use pycompat::Py;

use crate::runtime::Runtime;

/// The files saved here (only these are shown in the file manager on request).
static SAVED: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

/// `downloads_dir(cfg)`: downloads_dir, else this user's Downloads folder (made when there's none).
fn downloads_dir(api: &Api) -> Result<PathBuf> {
    let cfg = api.cfg()?;
    let raw =
        pycompat::strip(&fusion_reads::py::str_or_empty(cfg.get("downloads_dir"))).to_string();
    let d = if raw.is_empty() {
        PathBuf::from(api.env.get("HOME").unwrap_or_default()).join("Downloads")
    } else {
        PathBuf::from(fusion_config::path::expanduser(&raw, &api.env))
    };
    std::fs::create_dir_all(&d)
        .map_err(|e| fusion_config::path::os_error(&e, &d.to_string_lossy()))?;
    Ok(d)
}

/// `clean_name(name, fallback)`: a file name safe on every system.
pub fn clean_name(name: &str, fallback: &str) -> String {
    let base = name.replace('\\', "/");
    let base = base.rsplit('/').next().unwrap_or_default();
    let base = pycompat::strip(base).trim_matches('.').to_string();
    let mut out: String = base
        .chars()
        .map(|c| {
            if c < '\x20' || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    if out.is_empty() {
        out = fallback.to_string();
    }
    if let Some((stem, ext)) = out.rsplit_once('.')
        && ext.chars().count() <= 12
        && !stem.is_empty()
    {
        return format!("{}.{ext}", stem.chars().take(180).collect::<String>());
    }
    out.chars().take(200).collect()
}

/// `os.path.splitext(name)`: leading dots are no extension.
fn splitext(name: &str) -> (&str, &str) {
    let lead = name.len() - name.trim_start_matches('.').len();
    match name[lead..].rfind('.') {
        Some(i) => name.split_at(lead + i),
        None => (name, ""),
    }
}

/// `free_path(folder, name)`: `name`, or `name (2)`, `name (3)`... when it's taken.
fn free_path(folder: &Path, name: &str) -> PathBuf {
    let p = folder.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = splitext(name);
    for n in 2..10000 {
        let p = folder.join(format!("{stem} ({n}){ext}"));
        if !p.exists() {
            return p;
        }
    }
    folder.join(format!(
        "{stem} ({}){ext}",
        fusion_catalogue::clock::time() as i64
    ))
}

/// `urllib.parse.unquote`.
fn unquote(v: &str) -> String {
    let b = v.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && b[i + 1].is_ascii_hexdigit()
            && b[i + 2].is_ascii_hexdigit()
            && let Ok(x) =
                u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16)
        {
            out.push(x);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `name_from(disposition)`: the file name a Content-Disposition gives (filename*=UTF-8''... first).
fn name_from(disposition: &str) -> Option<String> {
    if let Some(m) = pycompat::re!(r"(?i)filename\*\s*=\s*([^;]+)").search(disposition) {
        let v = pycompat::strip(m.group(1).unwrap_or_default())
            .trim_matches('"')
            .to_string();
        let v = match v.split_once("''") {
            Some((_, rest)) => rest.to_string(),
            None => v,
        };
        return Some(unquote(&v));
    }
    let m = pycompat::re!(r#"(?i)filename\s*=\s*"([^"]*)""#)
        .search(disposition)
        .or_else(|| pycompat::re!(r"(?i)filename\s*=\s*([^;]+)").search(disposition))?;
    Some(pycompat::strip(m.group(1).unwrap_or_default()).to_string())
}

/// Saving onto this computer is for the desktop app here (its requests carry the token; a browser - maybe on
/// another computer - has the cookie, and downloads the usual way).
fn desktop_only(req: &Request) -> Result<()> {
    let bearer = req
        .header("authorization")
        .is_some_and(|a| a.starts_with("Bearer "));
    let desktop = (req.header("x-fusion-desktop") == Some("1")
        || req.header("x-pytts-desktop") == Some("1"))
        || (bearer && !crate::server_api::has_sign_in_cookie(req));
    if desktop {
        Ok(())
    } else {
        Err(PyError::new(
            "PermissionError",
            "a browser downloads the file itself; this saves files for the desktop app",
        ))
    }
}

/// `_write(target, stream)`: into target.part, then the real name (a half-saved download never has it).
fn write(target: &Path, stream: &mut dyn std::io::Read) -> Result<u64> {
    let part = target.with_file_name(format!(
        "{}.part",
        target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    ));
    let os = |e: std::io::Error, p: &Path| fusion_config::path::os_error(&e, &p.to_string_lossy());
    let res = (|| {
        let mut f = std::fs::File::create(&part).map_err(|e| os(e, &part))?;
        let size = std::io::copy(stream, &mut f).map_err(|e| os(e, &part))?;
        f.flush().map_err(|e| os(e, &part))?;
        drop(f);
        std::fs::rename(&part, target).map_err(|e| os(e, target))?;
        Ok(size)
    })();
    let _ = std::fs::remove_file(&part);
    res
}

/// The link, asked of this API (where it listens), with the token.
fn fetch(me: &Runtime, url: &str, folder: &Path, name: &Py) -> Result<(PathBuf, u64)> {
    let host = match me.host.as_str() {
        "0.0.0.0" | "" => "127.0.0.1".to_string(),
        "::" => "::1".to_string(),
        h => h.to_string(),
    };
    let shown = if host.contains(':') {
        format!("[{host}]")
    } else {
        host
    };
    let token = std::fs::read_to_string(fusion_reads::api::home(&me.api).join("web.token"))
        .unwrap_or_default();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(std::time::Duration::from_secs(10)))
        .timeout_recv_response(Some(std::time::Duration::from_secs(600)))
        .build()
        .into();
    let mut up = agent
        .get(&format!("http://{shown}:{}{url}", me.port))
        .header("Authorization", &format!("Bearer {}", token.trim()))
        .header(fusion_config::brand::HEADER, "1")
        .header("X-Pytts", "1")
        .call()
        .map_err(|e| PyError::new("OSError", e.to_string()))?;
    let status = up.status().as_u16();
    if status != 200 {
        let why = up
            .body_mut()
            .read_to_string()
            .ok()
            .and_then(|t| pycompat::json_loads(&t).ok())
            .map(|d| fusion_reads::py::get_or_none(&d, "error").clone())
            .filter(Py::truthy);
        return Err(value_error(why.map_or_else(
            || format!("that link answered {status}"),
            |w| w.to_str(),
        )));
    }
    let before = url
        .split('?')
        .next()
        .unwrap_or_default()
        .trim_end_matches('/');
    let fallback = match before.rsplit('/').next() {
        Some(x) if !x.is_empty() => x.to_string(),
        _ => "download".to_string(),
    };
    let disposition = up
        .headers()
        .get("content-disposition")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let wanted = if name.truthy() {
        fusion_reads::graph::pstr(name)
    } else {
        name_from(&disposition)
            .filter(|n| !n.is_empty())
            .unwrap_or(fallback)
    };
    let target = free_path(folder, &clean_name(&wanted, "download"));
    let size = write(&target, &mut up.body_mut().as_reader())?;
    Ok((target, size))
}

/// POST /api/downloads/save: {url: /api/... (fetched here, with the token), name?} or the file's bytes
/// (?name=...), saved to the Downloads folder; {path, name, folder, bytes}.
fn save(me: &Runtime, req: &Request) -> Result<Reply> {
    desktop_only(req)?;
    let folder = downloads_dir(&me.api)?;
    let ctype = req
        .header("content-type")
        .unwrap_or("application/octet-stream")
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let (target, size) = if ctype == "application/json" {
        let d = req.json()?;
        let url = match d.get_str("url") {
            Some(v) if v.truthy() => fusion_reads::graph::pstr(v),
            _ => String::new(),
        };
        if pycompat::re!(r"^/(api|media)/").search(&url).is_none()
            || url.starts_with("/api/downloads/")
        {
            return Err(value_error(
                "url: a link of this Fusion (/api/... or /media/...)",
            ));
        }
        fetch(me, &url, &folder, d.get_str("name").unwrap_or(&Py::None))?
    } else {
        let target = free_path(
            &folder,
            &clean_name(req.q("name").unwrap_or(""), "download"),
        );
        let size = write(&target, &mut req.body.as_slice())?;
        (target, size)
    };
    let shown = target.to_string_lossy().into_owned();
    SAVED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashSet::new)
        .insert(shown.clone());
    fusion_reads::logs::info(&format!("downloads: saved {shown} ({size} bytes)"));
    Ok(Reply::ok(dict([
        ("path", s(shown)),
        (
            "name",
            s(target
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()),
        ),
        ("folder", s(folder.to_string_lossy())),
        ("bytes", int(i64::try_from(size).unwrap_or(i64::MAX))),
    ])))
}

/// `reveal(path)`: the file shown in the file manager (Finder, Explorer, or its folder on Linux).
pub fn show(path: &Path) -> Result<()> {
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        c.arg("-R").arg(path);
        c
    } else if cfg!(windows) {
        let mut c = std::process::Command::new("explorer");
        c.arg(format!("/select,{}", path.display()));
        c
    } else {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(path.parent().unwrap_or(path));
        c
    };
    let prog = cmd.get_program().to_string_lossy().into_owned();
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|e| fusion_config::path::os_error(&e, &prog))
}

/// POST /api/downloads/reveal: {path}, a file saved here.
fn reveal(req: &Request) -> Result<Reply> {
    desktop_only(req)?;
    let d = req.json()?;
    let p = match d.get_str("path") {
        Some(v) if v.truthy() => fusion_reads::graph::pstr(v),
        _ => String::new(),
    };
    let known = SAVED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|set| set.contains(&p));
    if !known || !Path::new(&p).exists() {
        return Err(PyError::new(
            "KeyError",
            "that download isn't there (only ones saved here can be shown)",
        ));
    }
    show(Path::new(&p))?;
    Ok(Reply::done())
}

pub fn route(me: &Arc<Runtime>, route: &str, req: &Request) -> Option<Result<Reply>> {
    Some(match route {
        "POST /api/downloads/save" => save(me, req),
        "POST /api/downloads/reveal" => reveal(req),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_as_the_original_makes_them() {
        assert_eq!(clean_name("../a/b:c?.txt", "x"), "b_c_.txt");
        assert_eq!(clean_name("  ..  ", "download"), "download");
        assert_eq!(clean_name("C:\\dir\\file.zip", "x"), "file.zip");
        assert_eq!(splitext(".bashrc"), (".bashrc", ""));
        assert_eq!(splitext("a.tar.gz"), ("a.tar", ".gz"));
        assert_eq!(
            name_from("attachment; filename=\"a b.zip\""),
            Some("a b.zip".into())
        );
        assert_eq!(
            name_from("attachment; filename*=UTF-8''r%C3%A9sum%C3%A9.pdf"),
            Some("résumé.pdf".into())
        );
        assert_eq!(unquote("%zz%41"), "%zzA");
    }
}
