//! Where backups can go: the places this computer has now, and one taken into use with a single press (the key is made
//! with the first).

use std::path::{Path, PathBuf};

use fusion_config::Result;
use fusion_reads::py::{dict, get_or_none as at, int, list, s, set};
use fusion_reads::storage as ST;
use pycompat::Py;

use crate::backup::{self as BK, text_of};
use crate::offsite::{self, Here};

/// The folder made on a drive or a cloud drive.
const FOLDER: &str = "Fusion backups";

/// A place for backups, checked, with the key made when there's none: the place, and the recovery key to show (once).
pub fn add(h: &Here, given: &Py) -> Result<(Py, Option<String>)> {
    let dest = BK::clean_destination(given, false)?;
    let target = text_of(&dest, "target");
    let mut all = BK::destinations(h);
    let plain = |t: &str| t.trim_end_matches('/').to_string();
    if all
        .iter()
        .any(|x| plain(&text_of(x, "target")) == plain(&target))
    {
        return Err(BK::err(format!("backups go to {target} already")));
    }
    let mut key = BK::start(h)?;
    if key.is_none() && BK::unshown(h) {
        key = Some(BK::renew_recovery(h)?);
    }
    let Some(have) = BK::local(h) else {
        return Err(BK::err(
            "the key for the backups couldn't be kept on this computer",
        ));
    };
    BK::ensure_place(
        &BK::Target::new(h, &target),
        at(&have, "doc"),
        &text_of(&have, "key_id"),
        &offsite::machine(h),
    )
    .or_else(|e| {
        if key.is_some() {
            BK::mark_unshown(h)?;
        }
        Err(e)
    })?;
    all.push(dest.clone());
    BK::save_destinations(h, all)?;
    Ok((dest, key))
}

/// The drives plugged in: other disks than the one the home is on.
pub fn drives(home: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut inside = |d: &Path| {
        if let Ok(all) = std::fs::read_dir(d) {
            out.extend(all.flatten().map(|e| e.path()));
        }
    };
    if cfg!(windows) {
        out.extend((b'A'..=b'Z').map(|c| PathBuf::from(format!("{}:\\", char::from(c)))));
    } else if cfg!(target_os = "macos") {
        inside(Path::new("/Volumes"));
    } else {
        inside(Path::new("/mnt"));
        for d in ["/media", "/run/media"] {
            inside(Path::new(d));
            for user in std::fs::read_dir(d).into_iter().flatten().flatten() {
                inside(&user.path());
            }
        }
    }
    let disk = |p: &Path| -> Option<u64> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            std::fs::metadata(p).ok().map(|m| m.dev())
        }
        #[cfg(not(unix))]
        {
            use std::hash::{Hash as _, Hasher as _};
            let c = std::fs::canonicalize(p).ok()?;
            let mut x = std::collections::hash_map::DefaultHasher::new();
            c.components().next()?.hash(&mut x);
            Some(x.finish())
        }
    };
    // (a folder that's part of the system's own disk isn't a drive)
    let ours = [disk(home), disk(Path::new("/")), disk(Path::new("/mnt"))];
    out.retain(|p| {
        let d = disk(p);
        p.is_dir() && d.is_some() && !ours.contains(&d)
    });
    out
}

/// What a backup of everything takes, and of everything but the recordings: from the sizes the catalogue has.
fn needs(h: &Here) -> (u64, u64) {
    let Some(db) = offsite::catalogue(h) else {
        return (0, 0);
    };
    let own = std::fs::metadata(&db).map_or(0, |m| m.len());
    let recordings = fusion_db::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .and_then(|c| c.query_row("SELECT COALESCE(SUM(size), 0) FROM media", [], |r| r.get(0)))
        .ok()
        .and_then(|n: i64| u64::try_from(n).ok())
        .unwrap_or(0);
    (own.saturating_mul(2) + recordings, own.saturating_mul(2))
}

/// `{places: [{name, target, kind, free, contents, fits}], everything, small}`: the ones backups don't go to yet, the one
/// with the most room first. `contents` leaves the recordings out where they don't fit; a cloud drive's room isn't asked
/// here (it takes seconds).
pub fn suggested(h: &Here) -> Result<Py> {
    let (all, small) = needs(h);
    let used: Vec<String> = BK::destinations(h)
        .iter()
        .map(|d| text_of(d, "target"))
        .collect();
    let num = |n: u64| int(i64::try_from(n).unwrap_or(i64::MAX));
    let mut rows: Vec<(u64, Py)> = Vec::new();
    let everything: Vec<Py> = BK::CONTENTS.iter().map(|c| s(*c)).collect();
    let but: Vec<Py> = BK::CONTENTS
        .iter()
        .filter(|c| **c != "recordings")
        .map(|c| s(*c))
        .collect();
    for d in drives(&h.home) {
        let target = d.join(FOLDER).to_string_lossy().into_owned();
        let free = ST::disk_free(&d).unwrap_or(0);
        let read_only = std::fs::metadata(&d).is_ok_and(|m| m.permissions().readonly());
        if read_only || free < small + (1 << 30) || used.contains(&target) {
            continue;
        }
        let fits = free > all + all / 5;
        let name = d
            .file_name()
            .map_or_else(|| d.display().to_string(), |n| n.to_string_lossy().into());
        rows.push((
            free,
            dict([
                ("name", s(name)),
                ("target", s(target)),
                ("kind", s("drive")),
                ("free", num(free)),
                ("fits", Py::Bool(fits)),
                (
                    "contents",
                    list(if fits {
                        everything.clone()
                    } else {
                        but.clone()
                    }),
                ),
            ]),
        ));
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.0));
    let mut places: Vec<Py> = rows.into_iter().map(|r| r.1).collect();
    let c = ST::Ctx {
        cfg: &h.cfg,
        env: &h.env,
        home: &h.home,
    };
    // (no rclone, or no remotes: only the drives)
    for r in ST::remotes(&c).unwrap_or_default() {
        let name = text_of(&r, "name");
        let target = format!("{name}:{FOLDER}");
        if name.is_empty() || used.iter().any(|u| u.starts_with(&format!("{name}:"))) {
            continue;
        }
        let mut row = dict([
            ("name", s(name.as_str())),
            ("target", s(target)),
            ("kind", s("cloud")),
            ("free", Py::None),
            ("fits", Py::None),
            ("contents", list(everything.clone())),
        ]);
        set(&mut row, "provider", at(&r, "type").clone());
        places.push(row);
    }
    Ok(dict([
        ("places", list(places)),
        ("everything", num(all)),
        ("small", num(small)),
    ]))
}
