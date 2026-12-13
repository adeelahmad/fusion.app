//! Failed recordings packed as they are (0-byte ones too; for one iCloud took off this computer, its placeholder) into
//! a tar streamed straight to `rclone rcat` on a remote: nothing is copied to disk here first. The tar's last entry,
//! manifest.json, says what was found of each (the diagnostics: the file, iCloud, the probe, the run's error, its
//! transcript files) and what the tar holds of it (its name there, its bytes and sha256, or why it isn't in it). A job,
//! like the app's other long work; when it was asked for before deleting, the delete takes only what it packed in full.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use fusion_config::{PyError, Result};
use fusion_reads::activity::Entry;
use fusion_reads::api::{Api, Reply};
use fusion_reads::jobs::{self, Job};
use fusion_reads::py::{dict, int, s};
use fusion_reads::storage::{self as ST, Ctx};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::inspect::{self, Item};
use super::{Pick, delete, files, ok, pick_of, resolve, value_error};

/// `join(folder, name)` on a remote.
pub fn join(folder: &str, name: &str) -> String {
    if folder.ends_with(':') || folder.ends_with('/') {
        format!("{folder}{name}")
    } else {
        format!("{folder}/{name}")
    }
}

/// The archive's name: as given (a .tar, no folders in it), else failed-files-<when>.tar.
pub fn archive_name(given: Option<&str>) -> Result<String> {
    let name = match given.map(str::trim).filter(|t| !t.is_empty()) {
        None => format!(
            "failed-files-{}.tar",
            fusion_catalogue::clock::strftime("%Y%m%d-%H%M%S")
        ),
        Some(t) => t.to_string(),
    };
    if name.contains(['/', '\\', ':'])
        || name.starts_with('.')
        || name.chars().any(char::is_control)
    {
        return Err(value_error(
            "the archive's name: no / \\ or : in it, and not starting with a dot",
        ));
    }
    Ok(if name.to_lowercase().ends_with(".tar") {
        name
    } else {
        format!("{name}.tar")
    })
}

/// Where a file here goes in the tar: files/ then its whole path (as it is here).
pub fn tar_name_local(p: &Path) -> PathBuf {
    let mut out = PathBuf::from("files");
    for c in p.components() {
        match c {
            Component::Prefix(x) => out.push(
                x.as_os_str()
                    .to_string_lossy()
                    .replace([':', '\\', '/', '?'], ""),
            ),
            Component::Normal(x) => out.push(x),
            _ => {}
        }
    }
    out
}

/// Where a remote's file goes in the tar: remotes/<remote>/<its path there>.
pub fn tar_name_remote(uri: &str) -> PathBuf {
    let (name, rest) = ST::split(uri).unwrap_or_else(|_| ("remote".into(), uri.to_string()));
    let mut out = PathBuf::from("remotes").join(name);
    for part in rest
        .split('/')
        .filter(|p| !p.is_empty() && *p != "." && *p != "..")
    {
        out.push(part);
    }
    out
}

/// A file's bytes as the tar's entry needs them: exactly `size` of them. A file cut short (or that can't be read on)
/// is filled up with zeros so the tar stays whole; what was missing is counted.
pub struct Exact<R: Read> {
    inner: R,
    left: u64,
    ended: bool,
    pub short: u64,
    pub error: Option<String>,
    hash: Sha256,
}

impl<R: Read> Exact<R> {
    pub fn new(inner: R, size: u64) -> Exact<R> {
        Exact {
            inner,
            left: size,
            ended: false,
            short: 0,
            error: None,
            hash: Sha256::new(),
        }
    }

    /// The sha256 of the entry's bytes (as the tar holds them).
    pub fn hex(&self) -> String {
        self.hash
            .clone()
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

impl<R: Read> Read for Exact<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.left == 0 || buf.is_empty() {
            return Ok(0);
        }
        let want = usize::try_from(self.left)
            .unwrap_or(usize::MAX)
            .min(buf.len());
        while !self.ended {
            match self.inner.read(&mut buf[..want]) {
                Ok(0) => self.ended = true,
                Ok(n) => {
                    self.hash.update(&buf[..n]);
                    self.left -= n as u64;
                    return Ok(n);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => {
                    self.error = Some(e.to_string());
                    self.ended = true;
                }
            }
        }
        buf[..want].fill(0);
        self.hash.update(&buf[..want]);
        self.short += want as u64;
        self.left -= want as u64;
        Ok(want)
    }
}

/// rclone rcat's input: what was sent, and the job's Stop (the next write fails).
struct Upload {
    to: Option<ChildStdin>,
    sent: u64,
    job: Arc<Job>,
}

impl Write for Upload {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.job.is_cancelled() {
            return Err(std::io::Error::other("stopped"));
        }
        let to = self
            .to
            .as_mut()
            .ok_or_else(|| std::io::Error::other("rclone's input is closed"))?;
        let n = to.write(buf)?;
        self.sent += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.to.as_mut().map_or(Ok(()), Write::flush)
    }
}

/// What a pipe says, read to its end on a thread of its own.
fn drain(r: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = r {
            let _ = r.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    })
}

fn rclone(c: &Ctx, args: &[&str]) -> Command {
    let mut cmd = Command::new(ST::exe(c));
    cmd.arg("--config")
        .arg(ST::conf(c))
        .args(args)
        .env("PATH", fusion_reads::tools::path())
        .envs(ST::env(c));
    cmd
}

fn event(job: &Job, v: Value) {
    job.add(pycompat::from_json(&v));
}

fn skipped(why: impl Into<String>) -> Value {
    json!({"packed": false, "in_full": false, "why": why.into()})
}

/// One file in the tar: what was packed (or why not). An error is the tar's (its stream to rclone): the end of it.
fn pack_one(
    tar: &mut tar::Builder<Upload>,
    it: &Item,
    c: &Ctx,
    job: &Arc<Job>,
) -> std::io::Result<Value> {
    if !it.row.remote.is_empty() {
        return pack_remote(tar, &it.row.remote, c);
    }
    let src: PathBuf = match (it.found.exists, &it.found.placeholder) {
        (Some(true), _) => PathBuf::from(&it.row.path),
        (Some(false), Some((ph, _))) => ph.clone(),
        _ => {
            return Ok(skipped(
                it.found.error.clone().unwrap_or_else(|| "not there".into()),
            ));
        }
    };
    // only a regular file is opened (a pipe would hold the open, and the archive with it)
    match std::fs::metadata(&src) {
        Ok(m) if m.is_file() => {}
        Ok(_) => return Ok(skipped("not a file")),
        Err(e) => return Ok(skipped(e.to_string())),
    }
    if it.found.dataless {
        event(
            job,
            json!({"type": "note", "text": format!("Downloading {} from iCloud to pack it", it.row.name)}),
        );
    }
    let file = match std::fs::File::open(&src) {
        Ok(f) => f,
        Err(e) => return Ok(skipped(e.to_string())),
    };
    let meta = match file.metadata() {
        Ok(m) if m.is_file() => m,
        Ok(_) => return Ok(skipped("not a file")),
        Err(e) => return Ok(skipped(e.to_string())),
    };
    let size = meta.len();
    let mut header = tar::Header::new_gnu();
    header.set_metadata_in_mode(&meta, tar::HeaderMode::Complete);
    header.set_entry_type(tar::EntryType::Regular);
    header.set_size(size);
    let name = tar_name_local(&src);
    let mut exact = Exact::new(file, size);
    tar.append_data(&mut header, &name, &mut exact)?;
    let changed = std::fs::metadata(&src)
        .map(|m| m.len() != size || inspect::mtime_ns(&m) != inspect::mtime_ns(&meta))
        .unwrap_or(true);
    let in_full = exact.short == 0 && exact.error.is_none() && !changed;
    Ok(
        json!({"packed": true, "in_full": in_full, "as": name.to_string_lossy(), "bytes": size, "sha256": exact.hex(),
              "short": exact.short, "read_error": exact.error, "changed": changed,
              "placeholder": it.found.exists == Some(false)}),
    )
}

fn pack_remote(tar: &mut tar::Builder<Upload>, uri: &str, c: &Ctx) -> std::io::Result<Value> {
    let stat = inspect::remote_stat_now(c, uri);
    if stat.exists != Some(true) {
        return Ok(skipped(
            stat.error.unwrap_or_else(|| "not on the remote".into()),
        ));
    }
    let Some(size) = stat.size.and_then(|n| u64::try_from(n).ok()) else {
        return Ok(skipped("the remote doesn't say its size"));
    };
    let mut child = match rclone(c, &["cat", uri])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(ch) => ch,
        Err(e) => return Ok(skipped(format!("rclone: {e}"))),
    };
    let said = drain(child.stderr.take());
    let Some(out) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Ok(skipped("rclone gave no output"));
    };
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Regular);
    header.set_size(size);
    header.set_mode(0o644);
    let when = stat
        .mtime
        .as_deref()
        .map(|t| ST::epoch(&s(t)))
        .filter(|t| *t > 0.0);
    header.set_mtime(when.unwrap_or_else(fusion_catalogue::clock::time).max(0.0) as u64);
    let name = tar_name_remote(uri);
    let mut exact = Exact::new(out, size);
    let wrote = tar.append_data(&mut header, &name, &mut exact);
    if wrote.is_err() {
        let _ = child.kill();
    }
    let status = child.wait();
    let said = said.join().unwrap_or_default();
    wrote?;
    let read_error = match status {
        Ok(st) if st.success() => exact.error.clone(),
        Ok(st) => Some(match inspect::tail(&said, 1) {
            t if t.is_empty() => format!("rclone cat exit {}", st.code().unwrap_or(-1)),
            t => t,
        }),
        Err(e) => Some(e.to_string()),
    };
    let in_full = exact.short == 0 && read_error.is_none();
    Ok(
        json!({"packed": true, "in_full": in_full, "as": name.to_string_lossy(), "bytes": size, "sha256": exact.hex(),
              "short": exact.short, "read_error": read_error, "changed": false}),
    )
}

/// What the archive did: the ids packed in full, and what the job says.
pub struct Packed {
    pub ok: HashSet<i64>,
    pub view: Value,
}

fn stopped() -> PyError {
    PyError::new("RuntimeError", "stopped")
}

/// rclone stopped now (the tar won't be finished), and what it left on the remote taken away.
fn abandon(child: &mut Child, c: &Ctx, dest: &str) {
    let _ = child.kill();
    let _ = child.wait();
    let there = inspect::remote_stat_now(c, dest);
    if there.exists == Some(true) {
        let _ = ST::run(c, &["deletefile", dest], 120.0, false, None);
    }
}

fn pack(api: &Arc<Api>, ids: &[i64], dest: &str, job: &Arc<Job>) -> Result<Packed> {
    let cfg = api.cfg()?;
    let home = fusion_reads::api::home(api);
    let c = inspect::rclone_ctx(&cfg, api, &home);
    let mut items = resolve(api, &Pick::Ids(ids.to_vec()))?;
    if items.is_empty() {
        return Err(value_error("none of those failed (any more)"));
    }
    let n = items.len();
    let tools = inspect::tools(&cfg);
    // what's known of each, for the manifest: probed (and its remote asked) now
    for (i, it) in items.iter_mut().enumerate() {
        if job.is_cancelled() {
            return Err(stopped());
        }
        inspect::deepen(it, &tools, Some(&c));
        event(
            job,
            json!({"type": "progress", "step": "look", "done": i + 1, "total": n,
                          "text": format!("Looking at {} of {n}: {}", i + 1, it.row.name)}),
        );
    }
    let st = api.store()?;
    let mut child = rclone(&c, &["rcat", dest])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| value_error(format!("rclone: {e}")))?;
    let out_said = drain(child.stdout.take());
    let err_said = drain(child.stderr.take());
    let mut tar = tar::Builder::new(Upload {
        to: child.stdin.take(),
        sent: 0,
        job: job.clone(),
    });
    let mut entries: Vec<Value> = Vec::with_capacity(n);
    let mut ok_ids = HashSet::new();
    let (mut packed, mut content) = (0usize, 0u64);
    let mut failure: Option<String> = None;
    for (i, it) in items.iter().enumerate() {
        let got = match pack_one(&mut tar, it, &c, job) {
            Ok(v) => v,
            Err(e) => {
                failure = Some(if job.is_cancelled() {
                    "stopped".into()
                } else {
                    format!("sending to rclone: {e}")
                });
                break;
            }
        };
        if got["packed"] == true {
            packed += 1;
            content += got["bytes"].as_u64().unwrap_or(0);
        }
        if got["in_full"] == true {
            ok_ids.insert(it.row.id);
        }
        let mut v = it.view();
        let outs = inspect::outputs(Path::new(&it.row.path));
        v["error"] = json!(inspect::trace(&st, it.row.id).ok().flatten());
        v["outputs"] = inspect::outputs_view(&outs);
        v["transcript"] = json!(inspect::transcript_state(&outs));
        v["archived"] = got;
        entries.push(v);
        let sent = tar.get_ref().sent;
        event(
            job,
            json!({"type": "progress", "step": "archive", "done": i + 1, "total": n,
                          "text": format!("Packed {} of {n}: {} ({:.1} MB sent)", i + 1, it.row.name, sent as f64 / 1e6)}),
        );
    }
    if failure.is_none() {
        let now = fusion_catalogue::clock::time();
        let mut reasons = serde_json::Map::new();
        for it in &items {
            let k = it.reason.id();
            let n0 = reasons.get(k).and_then(Value::as_u64).unwrap_or(0);
            reasons.insert(k.to_string(), json!(n0 + 1));
        }
        let manifest = json!({
            "about": "fusion: recordings whose last run failed, what was found of each, and what this archive holds of it",
            "made_by": format!("Fusion {}", fusion_config::VERSION),
            "made": pycompat::datetime::local_strftime("%Y-%m-%dT%H:%M:%S%z", now),
            "made_at": now,
            "archive": dest,
            "count": n,
            "packed": packed,
            "in_full": ok_ids.len(),
            "bytes": content,
            "reasons": reasons,
            "files": entries,
        });
        let text = serde_json::to_vec_pretty(&manifest).unwrap_or_default();
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Regular);
        header.set_size(text.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(now.max(0.0) as u64);
        if let Err(e) = tar.append_data(&mut header, "manifest.json", text.as_slice()) {
            failure = Some(if job.is_cancelled() {
                "stopped".into()
            } else {
                format!("sending to rclone: {e}")
            });
        }
    }
    if let Some(why) = failure {
        abandon(&mut child, &c, dest);
        drop(tar);
        return Err(if why == "stopped" {
            stopped()
        } else {
            value_error(why)
        });
    }
    let mut upload = match tar.into_inner() {
        Ok(u) => u,
        Err(e) => {
            abandon(&mut child, &c, dest);
            return Err(value_error(format!("sending to rclone: {e}")));
        }
    };
    let sent = upload.sent;
    drop(upload.to.take()); // the end of the tar: rclone finishes the upload
    event(job, json!({"type": "note", "text": "Finishing the upload"}));
    let status = {
        use process_control::{ChildExt as _, Control as _};
        child
            .controlled()
            .time_limit(Duration::from_secs(3 * 3600))
            .terminate_for_timeout()
            .wait()
    };
    let _ = out_said.join();
    let said = err_said.join().unwrap_or_default();
    match status {
        Ok(Some(st)) if st.success() => {}
        Ok(Some(st)) => {
            abandon(&mut child, &c, dest);
            return Err(value_error(format!(
                "rclone rcat {dest}: {}",
                match inspect::tail(&said, 1) {
                    t if t.is_empty() => format!("exit {}", st.code().unwrap_or(-1)),
                    t => t,
                }
            )));
        }
        Ok(None) => {
            abandon(&mut child, &c, dest);
            return Err(value_error(format!(
                "rclone rcat {dest} took longer than 3 hours, stopped"
            )));
        }
        Err(e) => return Err(value_error(format!("rclone rcat {dest}: {e}"))),
    }
    // there, and whole
    let there = inspect::remote_stat_now(&c, dest);
    match (there.exists, there.size) {
        (Some(true), Some(n)) if u64::try_from(n).ok() == Some(sent) => {}
        (Some(true), None) => event(
            job,
            json!({"type": "note", "text": "The remote doesn't say the archive's size: not compared"}),
        ),
        (Some(true), Some(n)) => {
            return Err(value_error(format!(
                "the archive on the remote is {n} bytes, {sent} were sent: it isn't whole"
            )));
        }
        _ => {
            return Err(value_error(format!(
                "the archive isn't on the remote after the upload: {}",
                there.error.unwrap_or_else(|| dest.to_string())
            )));
        }
    }
    let not_full: Vec<Value> = items
        .iter()
        .zip(&entries)
        .filter(|(it, _)| !ok_ids.contains(&it.row.id))
        .map(|(it, e)| {
            json!({"id": it.row.id, "path": it.row.path, "name": it.row.name,
                   "why": e["archived"]["why"].as_str().map(str::to_string).or_else(|| {
                       e["archived"]["read_error"].as_str().map(str::to_string)
                   }).unwrap_or_else(|| "cut short or changed while it was packed".into())})
        })
        .collect();
    fusion_reads::logs::info(&format!(
        "failed files: archived {packed} of {} to {dest} ({sent} bytes, {} in full)",
        files(n),
        ok_ids.len()
    ));
    let mut logged: Vec<i64> = ok_ids.iter().copied().collect();
    logged.sort_unstable();
    api.log(
        &st,
        Entry::new("export").many(logged).detail(dict([
            ("archive", s(dest)),
            ("files", int(i64::try_from(n).unwrap_or(0))),
        ])),
    );
    Ok(Packed {
        view: json!({"dest": dest, "count": n, "packed": packed, "in_full": ok_ids.len(), "bytes": sent,
                     "content_bytes": content, "not_in_full": not_full}),
        ok: ok_ids,
    })
}

/// POST /api/triage/archive: {ids | all + filter, dest: "remote:folder", name?} - or {confirm, dest} for the files a
/// delete's first step showed: archived before they're deleted.
pub fn start(api: &Arc<Api>, d: &Value) -> Result<Reply> {
    let cfg = api.cfg()?;
    let home = fusion_reads::api::home(api);
    let c = inspect::rclone_ctx(&cfg, api, &home);
    if ST::exe(&c).is_empty() {
        return Err(value_error(
            "rclone isn't installed (Storage > Install rclone)",
        ));
    }
    let folder = d["dest"]
        .as_str()
        .map(str::trim)
        .unwrap_or_default()
        .to_string();
    let names: Vec<String> = ST::remotes(&c)
        .map_err(|e| value_error(e.message))?
        .iter()
        .map(|r| fusion_reads::py::get_or_none(r, "name").to_str())
        .collect();
    if !ST::is_remote(&folder, Some(&names)) {
        return Err(value_error(
            "where to: a folder on a remote set up here (remote:folder)",
        ));
    }
    let (_, rest) = ST::split(&folder)?;
    if rest.split('/').any(|p| p == "..") {
        return Err(value_error("no .. in the folder"));
    }
    let name = archive_name(d["name"].as_str())?;
    let dest = join(&folder, &name);
    let there = ST::run(&c, &["lsjson", "--stat", &dest], 60.0, false, None)?;
    if there.code == Some(0) {
        return Err(value_error(format!(
            "{dest} is there already: give the archive another name"
        )));
    }
    let link = d["confirm"]
        .as_str()
        .filter(|t| !t.is_empty())
        .map(str::to_string);
    let ids: Vec<i64> = match &link {
        Some(id) => delete::archive_first(id)?,
        None => resolve(api, &pick_of(d)?)?
            .iter()
            .map(|it| it.row.id)
            .collect(),
    };
    if ids.is_empty() {
        return Err(value_error("none of those failed: nothing to archive"));
    }
    let n = ids.len();
    let (a, to, cid) = (api.clone(), dest.clone(), link.clone());
    let work: jobs::Work = Arc::new(move |job: &Arc<Job>| {
        let out = pack(&a, &ids, &to, job);
        if let Some(cid) = &cid {
            let ended = match &out {
                Ok(p) => Ok((p.ok.clone(), to.clone())),
                Err(e) => Err(e.message.clone()),
            };
            delete::archive_ended(cid, &job.id, ended);
        }
        out.map(|p| pycompat::from_json(&p.view))
    });
    let job = jobs::new_job(
        api,
        "archive",
        &format!("Archiving {} to {dest}", files(n)),
        work,
    );
    if let Some(cid) = &link {
        delete::archive_started(cid, &job.id);
    }
    Ok(ok(json!({"job": job.id, "count": n, "dest": dest})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_in_the_tar_and_of_it() {
        assert_eq!(
            tar_name_local(Path::new("/Users/a/iCloud/rec 1.m4a")),
            PathBuf::from("files/Users/a/iCloud/rec 1.m4a")
        );
        assert_eq!(
            tar_name_remote("box:rec/2024/a.m4a"),
            PathBuf::from("remotes/box/rec/2024/a.m4a")
        );
        assert_eq!(join("box:", "a.tar"), "box:a.tar");
        assert_eq!(join("box:old", "a.tar"), "box:old/a.tar");
        assert_eq!(archive_name(Some("mine")).unwrap(), "mine.tar");
        assert_eq!(archive_name(Some("Mine.TAR")).unwrap(), "Mine.TAR");
        assert!(archive_name(Some("../x")).is_err() && archive_name(Some(".x")).is_err());
        assert!(archive_name(None).unwrap().starts_with("failed-files-"));
    }

    #[test]
    fn exactly_the_size_the_header_says() {
        let mut out = Vec::new();
        let mut e = Exact::new(&b"abc"[..], 5);
        e.read_to_end(&mut out).unwrap();
        assert_eq!((out.as_slice(), e.short), (&b"abc\0\0"[..], 2));
        let mut out = Vec::new();
        let mut e = Exact::new(&b"abcdef"[..], 3);
        e.read_to_end(&mut out).unwrap();
        assert_eq!((out.as_slice(), e.short), (&b"abc"[..], 0));
        // sha256("abc")
        assert_eq!(
            e.hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let mut e = Exact::new(&b""[..], 0);
        let mut out = Vec::new();
        e.read_to_end(&mut out).unwrap();
        assert!(out.is_empty() && e.short == 0);
    }

    #[test]
    fn a_tar_of_them_reads_back() {
        let mut tar = tar::Builder::new(Vec::new());
        for (name, data, size) in [
            ("files/a/empty.m4a", &b""[..], 0u64),
            ("files/a/b.m4a", &b"sound"[..], 5),
            ("files/a/cut.m4a", &b"so"[..], 4),
        ] {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Regular);
            h.set_size(size);
            h.set_mode(0o644);
            tar.append_data(&mut h, name, Exact::new(data, size))
                .unwrap();
        }
        let bytes = tar.into_inner().unwrap();
        let mut back = tar::Archive::new(bytes.as_slice());
        let got: Vec<(String, Vec<u8>)> = back
            .entries()
            .unwrap()
            .map(|e| {
                let mut e = e.unwrap();
                let mut v = Vec::new();
                e.read_to_end(&mut v).unwrap();
                (e.path().unwrap().to_string_lossy().into_owned(), v)
            })
            .collect();
        assert_eq!(got[0], ("files/a/empty.m4a".to_string(), Vec::new()));
        assert_eq!(got[1].1, b"sound");
        assert_eq!(got[2].1, b"so\0\0");
    }
}
