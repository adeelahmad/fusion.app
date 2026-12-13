//! The local storage limit, on invented files: an rclone stand-in (a shell script that copies `disk:<path>` as
//! `<path>`) plays the default store.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use fusion_config::{Env, Settings};
use serde_json::json;

use super::*;

const MB: u64 = 1024 * 1024;

fn scratch(name: &str) -> PathBuf {
    let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
    let d = base.join(format!(
        "budget-{name}-{}-{:08x}",
        std::process::id(),
        fastrand::u32(..)
    ));
    std::fs::create_dir_all(&d).unwrap_or_else(|e| panic!("{e}"));
    d
}

/// A file of `n` bytes, last used `ago` ago.
fn file(p: &Path, n: u64, ago: Duration) {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).unwrap_or_else(|e| panic!("{e}"));
    }
    std::fs::write(p, vec![7u8; n as usize]).unwrap_or_else(|e| panic!("{e}"));
    let t = SystemTime::now() - ago;
    let f = std::fs::File::options()
        .write(true)
        .open(p)
        .unwrap_or_else(|e| panic!("{e}"));
    f.set_times(std::fs::FileTimes::new().set_accessed(t).set_modified(t))
        .unwrap_or_else(|e| panic!("{e}"));
}

const HOUR: Duration = Duration::from_secs(3600);

struct World {
    home: PathBuf,
    cfg: Settings,
    env: Env,
    vault: PathBuf,
}

impl World {
    fn new(name: &str) -> World {
        let root = scratch(name);
        let home = root.join("home");
        let vault = root.join("vault");
        std::fs::create_dir_all(&home).unwrap_or_else(|e| panic!("{e}"));
        let mut cfg = Settings::defaults(&fusion_config::settings::PATHS);
        cfg.set("remote_cache_dir", Py::Str(String::new()));
        cfg.set(
            "node_inbox",
            Py::Str(root.join("inbox").to_string_lossy().into()),
        );
        World {
            home,
            cfg,
            env: Env::default(),
            vault,
        }
    }

    fn ctx(&self) -> ST::Ctx<'_> {
        ST::Ctx {
            cfg: &self.cfg,
            env: &self.env,
            home: &self.home,
        }
    }

    /// The default store set to `disk:<vault>`, played by a stand-in rclone (`fail`: every copy fails).
    fn with_store(&mut self, fail: bool) {
        let rc = self.home.join("fake-rclone");
        let body = if fail {
            "#!/bin/sh\necho 'ERROR : the store is down' >&2\nexit 1\n".to_string()
        } else {
            "#!/bin/sh\nshift 2\n[ \"$1\" = copyto ] || exit 2\nsrc=${2#disk:}\ndst=${3#disk:}\n\
             mkdir -p \"$(dirname \"$dst\")\" && cp -p \"$src\" \"$dst\"\n"
                .to_string()
        };
        std::fs::write(&rc, body).unwrap_or_else(|e| panic!("{e}"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&rc, std::fs::Permissions::from_mode(0o755))
                .unwrap_or_else(|e| panic!("{e}"));
        }
        self.cfg
            .set("rclone_path", Py::Str(rc.to_string_lossy().into()));
        self.cfg.set(
            "archive_store",
            Py::Str(format!("disk:{}", self.vault.display())),
        );
    }

    fn limit(&self, mb: u64, more: serde_json::Value) {
        let mut v = json!({"local_gb": mb as f64 / 1024.0});
        if let (Some(a), Some(b)) = (v.as_object_mut(), more.as_object()) {
            a.extend(b.clone());
        }
        save(&self.home, &v).unwrap_or_else(|e| panic!("{e:?}"));
    }

    fn derived(&self, memo: char, name: &str) -> PathBuf {
        let key: String = std::iter::repeat_n(memo, 64).collect();
        self.home
            .join("derived")
            .join(&key[..2])
            .join(&key)
            .join(name)
    }
}

#[test]
fn no_file_no_limit_nothing_changes() {
    let w = World::new("none");
    file(&w.home.join("remote_cache/r/a.wav"), 3 * MB, HOUR);
    assert_eq!(load(&w.home), Limit::default());
    let room = make_room(&w.ctx(), u64::MAX / 2, &[]).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(room, Room::default());
    assert!(w.home.join("remote_cache/r/a.wav").is_file());
    assert!(check(&w.ctx(), 10 * MB).is_ok());
}

#[test]
fn settings_are_checked_and_kept() {
    let w = World::new("settings");
    assert!(save(&w.home, &json!({"local_gb": -1})).is_err());
    assert!(save(&w.home, &json!({"local_gb": "ten"})).is_err());
    assert!(save(&w.home, &json!({"pinned": ["nope"]})).is_err());
    let key: String = std::iter::repeat_n('A', 64).collect();
    let l = save(
        &w.home,
        &json!({"local_gb": 2.5, "offload": false, "pinned": [key, key]}),
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(l.local_gb, 2.5);
    assert!(!l.offload);
    assert_eq!(l.pinned, vec![key.to_lowercase()]);
    assert_eq!(load(&w.home), l);
    // a patch changes only what it names; null is no limit
    let l = save(&w.home, &json!({"local_gb": null})).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(l.local_gb, 0.0);
    assert!(!l.offload);
}

#[test]
fn without_a_store_work_stops_at_the_limit_with_a_plain_error() {
    let w = World::new("full");
    file(&w.derived('a', "frame.jpg"), 6 * MB, HOUR);
    file(&w.home.join("datasets/d1/rows.jsonl"), 3 * MB, HOUR);
    // databases, indexes and models don't count
    file(&w.home.join("pytts.db"), 50 * MB, HOUR);
    file(&w.home.join("lancedb/x.lance"), 50 * MB, HOUR);
    file(&w.home.join("cache/models/m.onnx"), 50 * MB, HOUR);
    w.limit(10, json!({}));
    let Py::Dict(u) = usage(&w.ctx()) else {
        panic!("not a dict")
    };
    let used = u.get_str("used").and_then(crate::db::i).unwrap_or(-1);
    assert_eq!(used as u64, 9 * MB);
    assert!(check(&w.ctx(), 0).is_ok());
    let e = check(&w.ctx(), 2 * MB)
        .err()
        .unwrap_or_else(|| panic!("fit"));
    assert_eq!(e.kind, "StorageFull");
    assert!(e.message.contains("Local storage is full"), "{}", e.message);
    assert!(e.message.contains("set a default store"), "{}", e.message);
    // nothing was touched
    assert!(w.derived('a', "frame.jpg").is_file());
}

#[test]
fn the_mirror_goes_first_least_recently_used_and_never_what_is_in_use() {
    let w = World::new("mirror");
    let old = w.home.join("remote_cache/r/old.wav");
    let mid = w.home.join("remote_cache/r/mid.wav");
    let now = w.home.join("remote_cache/r/now.wav");
    let kept = w.home.join("remote_cache/r/kept.wav");
    file(&old, 4 * MB, 3 * HOUR);
    file(&kept, 4 * MB, 4 * HOUR);
    file(&mid, 4 * MB, 2 * HOUR);
    file(&now, 4 * MB, Duration::from_secs(5));
    w.limit(12, json!({}));
    let room =
        make_room(&w.ctx(), 0, std::slice::from_ref(&kept)).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(room.dropped, 1);
    assert!(!old.exists() && mid.is_file() && now.is_file() && kept.is_file());
    // more room: mid goes; the one in use and the kept one can't, so it's full
    let e = make_room(&w.ctx(), 8 * MB, std::slice::from_ref(&kept))
        .err()
        .unwrap_or_else(|| panic!("fit"));
    assert_eq!(e.kind, "StorageFull");
    assert!(!mid.exists() && now.is_file() && kept.is_file());
}

#[test]
fn derived_files_move_to_the_store_and_come_back_when_read() {
    let mut w = World::new("offload");
    w.with_store(false);
    let a = w.derived('a', "a.jpg");
    let b = w.derived('b', "b.jpg");
    let pinned = w.derived('c', "c.jpg");
    file(&a, 4 * MB, 3 * HOUR);
    file(&b, 4 * MB, 2 * HOUR);
    file(&pinned, 4 * MB, 5 * HOUR);
    let key: String = std::iter::repeat_n('c', 64).collect();
    w.limit(9, json!({"pinned": [key]}));
    let room = make_room(&w.ctx(), 0, &[]).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(room.offloaded, 1, "{room:?}");
    assert!(!a.exists() && b.is_file() && pinned.is_file());
    let copy = w.vault.join(PREFIX).join("derived").join(
        a.strip_prefix(w.home.join("derived"))
            .unwrap_or_else(|e| panic!("{e}")),
    );
    assert_eq!(std::fs::metadata(&copy).map(|m| m.len()).ok(), Some(4 * MB));
    // read again: fetched back, b offloaded to make room for it
    assert!(bring_back(&w.ctx(), &a).unwrap_or_else(|e| panic!("{e:?}")));
    assert_eq!(std::fs::metadata(&a).map(|m| m.len()).ok(), Some(4 * MB));
    assert!(!b.exists());
    // not an offloaded file, or here already: nothing to do
    assert!(!bring_back(&w.ctx(), &pinned).unwrap_or_else(|e| panic!("{e:?}")));
    assert!(
        !bring_back(&w.ctx(), &w.derived('d', "never.jpg")).unwrap_or_else(|e| panic!("{e:?}"))
    );
}

#[test]
fn a_store_that_is_down_leaves_files_here_and_says_so() {
    let mut w = World::new("down");
    w.with_store(true);
    let a = w.derived('a', "a.jpg");
    file(&a, 8 * MB, 3 * HOUR);
    w.limit(4, json!({}));
    let e = check(&w.ctx(), 0).err().unwrap_or_else(|| panic!("fit"));
    assert_eq!(e.kind, "StorageFull");
    assert!(
        e.message.contains("Copying to the default store failed"),
        "{}",
        e.message
    );
    assert!(a.is_file());
}

#[test]
fn offloading_off_keeps_derived_files_here() {
    let mut w = World::new("off");
    w.with_store(false);
    let a = w.derived('a', "a.jpg");
    file(&a, 8 * MB, 3 * HOUR);
    w.limit(4, json!({"offload": false}));
    assert!(check(&w.ctx(), 0).is_err());
    assert!(a.is_file());
}

#[test]
fn the_streaming_cache_gets_what_the_limit_leaves_and_keeps_it_until_then() {
    let w = World::new("stream");
    assert_eq!(stream_cap_gb(&w.ctx(), 10.0), 10.0);
    assert_eq!(stream_hours(&w.ctx(), 72.0), 72.0);
    file(&w.derived('a', "a.jpg"), 4 * MB, HOUR);
    w.limit(20, json!({}));
    let gb = stream_cap_gb(&w.ctx(), 10.0);
    assert!((gb - 16.0 / 1024.0).abs() < 1e-6, "{gb}");
    assert_eq!(stream_hours(&w.ctx(), 72.0), 24.0 * 365.0);
    // nearly full with other things: still a tenth of the limit
    file(&w.derived('b', "b.jpg"), 15 * MB, HOUR);
    forget();
    let gb = stream_cap_gb(&w.ctx(), 10.0);
    assert!((gb - 2.0 / 1024.0).abs() < 1e-6, "{gb}");
}

#[test]
fn an_offloaded_file_says_where_it_streams_from() {
    let mut w = World::new("remote-of");
    w.with_store(false);
    let a = w.derived('a', "a.mp4");
    file(&a, 4 * MB, 3 * HOUR);
    assert_eq!(remote_of(&a), None);
    w.limit(2, json!({}));
    let _ = make_room(&w.ctx(), 0, &[]);
    let r = remote_of(&a).unwrap_or_default();
    assert!(r.starts_with("disk:") && r.ends_with("/a.mp4"), "{r}");
}

#[test]
fn the_streaming_cache_is_dropped_when_nothing_streams() {
    let w = World::new("stream-drop");
    let v = w.home.join("vfs-cache/vfs/r/a.mp3");
    file(&v, 6 * MB, HOUR);
    w.limit(4, json!({}));
    let room = make_room(&w.ctx(), 0, &[]).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(room.dropped, 1);
    assert!(!v.exists());
}

#[test]
fn datasets_and_fine_tuning_move_their_big_files_and_keep_what_is_in_use() {
    let mut w = World::new("tune");
    w.with_store(false);
    let export = w.home.join("datasets/work/v1/train.jsonl");
    let small = w.home.join("datasets/work/v1/card.json");
    let old_model = w.home.join("tune/speech/models/old/model.bin");
    let active_model = w.home.join("tune/speech/models/now/model.bin");
    let adapter = w.home.join("tune/adapters/mine/weights.bin");
    file(&export, 3 * MB, 5 * HOUR);
    file(&small, 1000, 6 * HOUR);
    file(&old_model, 3 * MB, 4 * HOUR);
    file(&active_model, 3 * MB, 9 * HOUR);
    file(&adapter, 3 * MB, 9 * HOUR);
    std::fs::write(
        w.home.join("tune/speech/active.json"),
        r#"{"name": "now", "previous": ""}"#,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    std::fs::write(
        w.home.join("tune/active.json"),
        r#"{"base": "b", "adapter": "mine"}"#,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    w.limit(7, json!({}));
    let room = make_room(&w.ctx(), 0, &[]).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(room.offloaded, 2, "{room:?}");
    assert!(!export.exists() && !old_model.exists());
    assert!(small.is_file() && active_model.is_file() && adapter.is_file());
    // listed as items, with what's away
    let its = items(&w.ctx(), 50);
    let get = |id: &str| its.iter().find(|i| i.id == id).cloned();
    assert_eq!(get("datasets/work/v1").map(|i| i.away), Some(1));
    assert_eq!(
        get("tune/speech/models/old").map(|i| (i.bytes, i.away)),
        Some((0, 1))
    );
    // opened again: the folder comes back
    w.limit(20, json!({}));
    assert_eq!(
        ensure(&w.ctx(), &w.home.join("datasets/work/v1")).unwrap_or_else(|e| panic!("{e:?}")),
        1
    );
    assert!(export.is_file());
}

#[test]
fn pinning_keeps_a_folder_here_and_brings_it_back() {
    let mut w = World::new("pin");
    w.with_store(false);
    let model = w.home.join("tune/speech/models/old/model.bin");
    let other = w.home.join("tune/speech/models/other/model.bin");
    file(&model, 3 * MB, 4 * HOUR);
    file(&other, 3 * MB, 2 * HOUR);
    w.limit(4, json!({}));
    make_room(&w.ctx(), 0, &[]).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(!model.exists() && other.is_file());
    w.limit(8, json!({}));
    assert!(pin(&w.ctx(), "../etc", true).is_err());
    let l = pin(&w.ctx(), "tune/speech/models/old", true).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(l.pinned, vec!["tune/speech/models/old".to_string()]);
    assert!(model.is_file(), "brought back when pinned");
    // room needed again: the pinned one stays, the other goes
    w.limit(4, json!({}));
    make_room(&w.ctx(), 0, &[]).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(model.is_file() && !other.exists());
    let l = pin(&w.ctx(), "tune/speech/models/old", false).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(l.pinned.is_empty());
}
