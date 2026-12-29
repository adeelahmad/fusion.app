//! Documents in a watched folder on a storage remote (Google Drive, OneDrive, S3…), when the folder takes them: copied
//! here, so they're read, searched and backed up like any other file. Google's own Docs, Sheets and Slides come as Word,
//! Excel and PowerPoint files: rclone turns them into those as it copies. One that changes there is copied again; one
//! deleted here stays deleted, and one deleted there stays here.
//!
//! `gdrive:Work/Plan.docx` becomes `<home>/added/gdrive/Work/Plan.docx`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use fusion_reads::{db, storage};
use fusion_watch::Papers;
use pycompat::Py;
use serde_json::json;

use crate::added::{FOLDER, KINDS};

/// The room left on the disk.
const ROOM: u64 = 2 << 30;
static BUSY: AtomicBool = AtomicBool::new(false);

/// Where a remote file goes; none for a name that can't be one here.
fn place(added: &Path, uri: &str) -> Option<PathBuf> {
    let (remote, path) = storage::split(uri).ok()?;
    let mut to = added.join(crate::added::safe_name(&remote));
    for part in path.split('/').filter(|p| !p.is_empty()) {
        if matches!(part, "." | "..") {
            return None;
        }
        to.push(crate::added::safe_name(part));
    }
    Some(to)
}

fn seconds(p: &Path) -> Option<f64> {
    let t = std::fs::metadata(p).ok()?.modified().ok()?;
    Some(
        t.duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64()),
    )
}

/// Called at every look at a remote folder: returns at once, and copies what isn't here yet, one after the other.
pub fn take(papers: Papers) {
    if BUSY.swap(true, Ordering::SeqCst) {
        return; // (the next look asks again)
    }
    let started = std::thread::Builder::new()
        .name("remote documents".into())
        .spawn(move || {
            if let Err(e) = copy(papers) {
                eprintln!("fusion: documents of a watched folder on a remote: {e}");
            }
            BUSY.store(false, Ordering::SeqCst);
        });
    if started.is_err() {
        BUSY.store(false, Ordering::SeqCst);
    }
}

fn copy(papers: Papers) -> Result<(), String> {
    let api = crate::added::api();
    let home = fusion_reads::api::home(&api);
    let added = home.join(FOLDER);
    let added = fusion_config::homeplace::real(&added).unwrap_or(added);
    let mut new = Vec::new();
    for (uri, size, modified) in papers {
        let Some(to) = place(&added, &uri) else {
            continue;
        };
        // (rclone gives a copy the date it has there)
        if seconds(&to).is_none_or(|t| (t - modified).abs() > 2.0) {
            new.push((uri, size, modified, to));
        }
    }
    if new.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(&added).map_err(|e| e.to_string())?;
    crate::added::take_in(&api, &added, &json!({"kinds": KINDS}))?;
    let st = api.store().map_err(|e| e.message)?;
    let cfg = api.cfg().map_err(|e| e.message)?;
    let c = storage::Ctx {
        cfg: &cfg,
        env: &api.env,
        home: &home,
    };
    for (uri, size, modified, to) in new {
        let gone = !to.exists()
            && db::one(
                &st,
                "SELECT id FROM resources WHERE path = ?",
                &[Py::Str(to.to_string_lossy().into_owned())],
            )
            .map_err(|e| e.message)?
            .is_some();
        if gone {
            continue;
        }
        if storage::disk_free(&added).is_some_and(|f| f < ROOM + size.max(0) as u64) {
            return Err("there are less than 2 GB free, so no more are copied".into());
        }
        if fusion_reads::rest::held() {
            return Ok(()); // (Fusion is paused, or the computer busy: the next pass goes on)
        }
        // (beside the folder, so what's half copied is never taken in)
        let part = home.join("imports/papers.part");
        let _ = std::fs::remove_file(&part);
        for d in [part.parent(), to.parent()].into_iter().flatten() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let ran = storage::run(
            &c,
            &["copyto", &uri, &part.to_string_lossy()],
            1800.0,
            true,
            Some("remote-papers"),
        );
        if let Err(e) = ran {
            eprintln!("fusion: {uri} isn't copied: {}", e.message);
            continue;
        }
        let dated = std::fs::File::options()
            .write(true)
            .open(&part)
            .and_then(|f| {
                f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs_f64(modified.max(0.0)))
            })
            .and_then(|()| std::fs::rename(&part, &to));
        if let Err(e) = dated {
            eprintln!("fusion: {uri} isn't kept: {e}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_for_each() {
        let at = |u: &str| place(Path::new("/h/added"), u);
        assert_eq!(
            at("gdrive:Work/Plan 2.docx"),
            Some("/h/added/gdrive/Work/Plan 2.docx".into())
        );
        assert_eq!(
            at("s3:/bucket/a: b.pdf"),
            Some("/h/added/s3/bucket/a b.pdf".into())
        );
        assert_eq!(at("gdrive:../../x.docx"), None);
    }
}
