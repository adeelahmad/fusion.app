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
            r#"#!/bin/sh
shift 2
case "$1" in
copyto)
  src=${2#disk:}; dst=${3#disk:}
  mkdir -p "$(dirname "$dst")" && cp -p "$src" "$dst" ;;
lsjson)
  if [ "$2" = --stat ]; then
    f=${3#disk:}; [ -f "$f" ] || exit 3
    printf '{"Path":"x","Size":%s}' "$(($(wc -c < "$f")))"; exit 0
  fi
  d=${5#disk:}; [ -d "$d" ] || exit 3
  cd "$d" || exit 1
  printf '['; sep=
  find . -type f | sed 's|^\./||' | { while read -r f; do
    printf '%s{"Path":"%s","Size":%s}' "$sep" "$f" "$(($(wc -c < "$f")))"; sep=,; done; }
  printf ']' ;;
delete)
  cd "${2#disk:}" || exit 3
  while read -r f; do rm "$f" || exit 1; done < "$4" ;;
*) exit 2 ;;
esac
"#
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
    file(&mid, 4 * MB, HOUR * 2);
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
    file(&b, 4 * MB, HOUR * 2);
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
    file(&other, 3 * MB, HOUR * 2);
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

/// The catalogue the settings name, with these rows run.
fn catalogue(w: &mut World, sql: &[String]) -> fusion_catalogue::Store {
    let db = w.home.join("pytts.db").to_string_lossy().to_string();
    w.cfg.set("db", Py::Str(db.clone()));
    let st = fusion_catalogue::Store::new(&db)
        .and_then(fusion_catalogue::Store::open)
        .unwrap_or_else(|e| panic!("{e:?}"));
    for q in sql {
        crate::db::exec(&st, q, &[]).unwrap_or_else(|e| panic!("{q}: {e:?}"));
    }
    crate::db::commit(&st).unwrap_or_else(|e| panic!("{e:?}"));
    st
}

#[test]
fn leftovers_are_only_this_homes_copies_that_nothing_points_to() {
    let mut w = World::new("leftovers");
    w.with_store(false);
    let st = catalogue(
        &mut w,
        &[
            "CREATE TABLE IF NOT EXISTS resources (id INTEGER PRIMARY KEY, path TEXT)".into(),
            "CREATE TABLE IF NOT EXISTS derivatives (id INTEGER PRIMARY KEY, file TEXT, memo TEXT)"
                .into(),
            format!(
                "INSERT INTO derivatives (file, memo) VALUES ('x', '{}')",
                "b".repeat(64)
            ),
        ],
    );
    // no copies yet, nothing made there yet
    let none = leftovers::find(&w.ctx(), &st).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(none.copies.is_empty() && none.unknown == 0);
    let away = w.derived('a', "a.jpg"); // moved, still used
    let rowed = w.derived('b', "b.jpg"); // its note is lost, a row still names its step
    let orphan = w.derived('c', "c.jpg"); // thrown away with its folder
    let model = w.home.join("tune/speech/models/old/model.bin");
    for f in [&away, &rowed, &orphan, &model] {
        file(f, 3 * MB, 3 * HOUR);
    }
    w.limit(1, json!({}));
    let room = make_room(&w.ctx(), 0, &[]).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(room.offloaded, 4, "{room:?}");
    for f in [&rowed, &orphan] {
        std::fs::remove_dir_all(f.parent().unwrap_or(f)).unwrap_or_else(|e| panic!("{e}"));
    }
    std::fs::remove_dir_all(w.home.join("tune/speech/models/old"))
        .unwrap_or_else(|e| panic!("{e}"));
    // another computer's copy in the same store
    let theirs = w.vault.join(PREFIX).join("derived/dd/theirs.jpg");
    file(&theirs, MB, HOUR);

    let found = leftovers::find(&w.ctx(), &st).unwrap_or_else(|e| panic!("{e:?}"));
    let mut rels: Vec<&str> = found.copies.iter().map(|x| x.rel.as_str()).collect();
    rels.sort_unstable();
    assert_eq!(
        rels,
        vec![
            format!("cc/{}/c.jpg", "c".repeat(64)).as_str(),
            "speech/models/old/model.bin"
        ]
    );
    assert_eq!((found.bytes(), found.unknown), (6 * MB, 1));

    let gone = leftovers::remove(&w.ctx(), &st).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(gone.copies.len(), 2);
    let copy = |p: &Path| {
        w.vault
            .join(PREFIX)
            .join(p.strip_prefix(&w.home).unwrap_or_else(|e| panic!("{e}")))
    };
    assert!(!copy(&orphan).exists() && !copy(&model).exists());
    assert!(copy(&away).is_file() && copy(&rowed).is_file() && theirs.is_file());
    let after = leftovers::find(&w.ctx(), &st).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(after.copies.is_empty());
    w.limit(20, json!({}));
    assert!(bring_back(&w.ctx(), &away).unwrap_or_else(|e| panic!("{e:?}")));
}

#[test]
fn leftovers_say_so_when_the_store_cant_be_listed_and_delete_nothing() {
    let mut w = World::new("leftovers-down");
    w.with_store(true);
    let st = catalogue(&mut w, &[]);
    let e = leftovers::remove(&w.ctx(), &st)
        .err()
        .unwrap_or_else(|| panic!("listed"));
    assert!(e.message.contains("the store is down"), "{}", e.message);
    assert!(e.message.contains("nothing was looked at"), "{}", e.message);
}

#[test]
fn inbox_recordings_move_once_transcribed_and_play_from_the_store() {
    let mut w = World::new("inbox");
    w.with_store(false);
    let inbox = w
        .home
        .parent()
        .unwrap_or(&w.home)
        .join("inbox/laptop/Calls");
    let done = inbox.join("done.m4a"); // transcribed
    let copied = inbox.join("copied.m4a"); // transcribed, and the store has it already
    let waiting = inbox.join("waiting.m4a"); // not transcribed yet
    let marker = inbox.join(".pytts-node.json");
    for f in [&done, &copied, &waiting] {
        file(f, 3 * MB, 5 * HOUR);
    }
    file(&marker, 100, 9 * HOUR);
    let there = w.vault.join("2026/copied.m4a");
    file(&there, 3 * MB, HOUR);
    let store = format!("disk:{}", w.vault.display());
    let real = |p: &Path| {
        p.canonicalize()
            .unwrap_or_else(|e| panic!("{e}"))
            .display()
            .to_string()
    };
    let rows = [
        format!("INSERT INTO media (id, path) VALUES (1, '{}')", real(&done)),
        format!(
            "INSERT INTO media (id, path) VALUES (2, '{}')",
            real(&copied)
        ),
        format!(
            "INSERT INTO media (id, path) VALUES (3, '{}')",
            real(&waiting)
        ),
        "INSERT INTO results (media_id, kind) VALUES (1, 'ok'), (2, 'ok'), (3, 'failed')".into(),
        format!(
            "INSERT INTO copies (media_id, store, path, size) VALUES (2, '{store}', 'disk:{}', {})",
            there.display(),
            3 * MB
        ),
    ];
    let st = std::sync::Arc::new(catalogue(&mut w, &rows));
    w.limit(4, json!({}));
    let room = make_room(&w.ctx(), 0, &[]).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(room.offloaded, 2, "{room:?}");
    assert!(!done.exists() && !copied.exists());
    assert!(waiting.is_file() && marker.is_file());
    // the one the store had wasn't copied twice
    assert_eq!(
        remote_of(&copied),
        Some(format!("disk:{}", there.display()))
    );
    assert!(
        !w.vault
            .join(PREFIX)
            .join("inbox/laptop/Calls/copied.m4a")
            .exists()
    );
    // the player asks where it is
    let at = crate::copies::where_(&st, 1, &w.cfg).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(
        at.as_deref()
            .is_some_and(|u| u.ends_with(".fusion/offload/inbox/laptop/Calls/done.m4a")),
        "{at:?}"
    );
    // still in the catalogue: not a leftover; out of it: one
    let found = leftovers::find(&w.ctx(), &st).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(found.copies.is_empty(), "{found:?}");
    crate::db::exec(&st, "DELETE FROM media WHERE id = 1", &[]).unwrap_or_else(|e| panic!("{e:?}"));
    crate::db::commit(&st).unwrap_or_else(|e| panic!("{e:?}"));
    let gone = leftovers::remove(&w.ctx(), &st).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(gone.copies.len(), 1);
    assert_eq!(remote_of(&done), None);
    assert!(there.is_file());
}

fn total(w: &World, mb: u64) {
    save(&w.home, &json!({"total_gb": mb as f64 / 1024.0})).unwrap_or_else(|e| panic!("{e:?}"));
}

#[test]
fn one_limit_counts_everything_and_says_what_takes_the_most() {
    let w = World::new("total");
    file(&w.home.join("pytts.db"), MB, HOUR);
    file(&w.home.join("lancedb/a/b.lance"), MB, HOUR);
    file(&w.home.join("cache/models--x/blobs/m"), 3 * MB, HOUR);
    file(&w.home.join("cache/backup/repositories/i"), MB, HOUR);
    file(&w.home.join("mail/a.eml"), MB, HOUR);
    file(&w.home.join("before-updates/1/pytts.db"), MB, HOUR);
    let c = w.ctx();
    let got: Vec<(&str, u64)> = whole::groups(&c)
        .into_iter()
        .filter(|g| g.bytes >= MB)
        .map(|g| (g.name, g.bytes / MB))
        .collect();
    assert_eq!(
        got,
        [
            ("mail", 1),
            ("databases", 1),
            ("search", 1),
            ("models", 3),
            ("updates", 1),
            ("backup", 1)
        ]
    );
    // no limit: nothing is asked
    assert!(check(&c, 100 * MB).is_ok());
    // the backups' cache is enough
    total(&w, 9);
    assert!(check(&c, MB).is_ok());
    assert!(!w.home.join("cache/backup/repositories/i").exists());
    // nothing else may go: it stops, and the person's files are all there
    let e = check(&c, 5 * MB).err().unwrap_or_else(|| panic!("fits"));
    assert_eq!(e.kind, "StorageFull");
    assert!(e.message.contains("AI models"), "{}", e.message);
    assert!(e.message.contains("nothing of yours was deleted"));
    for f in [
        "pytts.db",
        "mail/a.eml",
        "before-updates/1/pytts.db",
        "cache/models--x/blobs/m",
    ] {
        assert!(w.home.join(f).is_file(), "{f}");
    }
}

#[test]
fn the_total_limit_drops_the_mirror_too_and_a_copy_in_use_stays() {
    let w = World::new("total-mirror");
    let c = w.ctx();
    let old = ST::mirror_dir(&c).join("old.wav");
    let new = w.home.join("cache/backup/repositories/now");
    file(&old, 2 * MB, HOUR);
    file(&new, MB, Duration::from_secs(5));
    file(&w.home.join("added/mine.wav"), 2 * MB, HOUR);
    total(&w, 5);
    let r = make_room(&c, MB, &[]).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!((r.dropped, r.freed / MB), (1, 2));
    assert!(!old.exists() && new.exists() && w.home.join("added/mine.wav").exists());
}

// --------------------------------------------------------------------------- features (ADR-213)

use super::features as F;

fn owned(at: &str) -> (&'static str, F::Kind) {
    F::owner(at)
}

#[test]
fn every_file_is_one_features_and_what_is_yours_is_never_deletable() {
    use F::Kind::{Downloads, Kept, Made};
    for (at, id, kind) in [
        ("models/music-codec.onnx", "music", Downloads),
        (
            "models/face_recognition_sface_2021dec.onnx",
            "faces",
            Downloads,
        ),
        ("models/face_landmarker.task", "bodies", Downloads),
        ("models/ocr-scripts/arabic/rec.onnx", "ocr", Downloads),
        ("models/fastembed/x/model.onnx", "meaning", Downloads),
        ("cache/models/whisper/ggml.bin", "recordings", Downloads),
        (
            "cache/models--csukuangfj--kokoro-int8/a",
            "speak",
            Downloads,
        ),
        (
            "cache/models--csukuangfj--sherpa-onnx-nemo-parakeet-tdt/a",
            "recordings",
            Downloads,
        ),
        ("cache/models--someone--else/a", "system", Kept),
        ("cache/chat/model.gguf", "ai", Downloads),
        ("cache/gallery/12/small.jpg", "photos", Made),
        ("lancedb/vectors.db-wal", "meaning", Made),
        ("lancedb/folders.db", "meaning", Kept),
        ("mail/a/1.eml", "email", Kept),
        ("inbox/call.wav", "recordings", Kept),
        ("whisper.cpp/models/ggml-large-v3.bin", "recordings", Kept),
        ("added/letter.pdf", "files", Kept),
        ("derived/ab/1.jpg", "made", Kept),
        ("remote_cache/drive/a.mp3", "stores", Made),
        ("before-updates/1/pytts.db", "copies", Kept),
        ("pytts.db", "library", Kept),
        ("flows.db-wal", "library", Kept),
        ("cache/web/1", "working", Made),
        ("cache/flows/1/a.wav", "working", Kept),
        ("storage.json", "system", Kept),
        ("a folder of theirs/x.db", "system", Kept),
    ] {
        assert_eq!(owned(at), (id, kind), "{at}");
    }
    let ids: HashSet<&str> = F::FEATURES.iter().map(|f| f.id).collect();
    assert_eq!(ids.len(), F::FEATURES.len());
    for f in F::FEATURES {
        assert!(!f.name.is_empty() && !f.about.is_empty(), "{}", f.id);
        assert_eq!(f.switch == F::Switch::None, f.off.is_empty(), "{}", f.id);
    }
}

#[test]
fn a_features_size_and_what_removing_it_leaves() {
    let w = World::new("features");
    let c = w.ctx();
    let h = &w.home;
    file(&h.join("models/music-codec.onnx"), 3 * MB, HOUR);
    file(&h.join("models/clip-text.onnx"), MB, HOUR);
    file(&h.join("cache/gallery/1/a.jpg"), MB, HOUR);
    file(&h.join("cache/web/old"), MB, HOUR * 2);
    file(&h.join("cache/web/now"), MB, Duration::ZERO);
    file(&h.join("mail/a/1.eml"), 2 * MB, HOUR);
    let of = |id: &str| F::taken(&c).get(id).copied().unwrap_or_default();
    assert_eq!(of("music"), [3 * MB, 0, 0]);
    assert_eq!(of("photos"), [0, MB, 0]);
    assert_eq!(of("email"), [0, 0, 2 * MB]);
    // the features together are everything Fusion takes
    let all: u64 = F::taken(&c).values().flatten().sum();
    assert_eq!(all, whole::used(&c));

    let gone = F::remove_downloads(&c, "music").unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!((gone.files, gone.bytes, gone.left), (1, 3 * MB, 0));
    assert_eq!(of("music"), [0, 0, 0]);
    assert!(h.join("models/clip-text.onnx").is_file());
    // what's the person's isn't deletable here
    assert!(F::remove_downloads(&c, "email").is_err());
    let st = fusion_catalogue::Store::new(&h.join("pytts.db").to_string_lossy())
        .and_then(fusion_catalogue::Store::open)
        .unwrap_or_else(|e| panic!("{e:?}"));
    let e = F::remove_made(&c, &st, "email").err().map(|e| e.message);
    assert!(e.is_some_and(|e| e.contains("yours")));
    assert!(h.join("mail/a/1.eml").is_file());
    // small copies go, and the folders they were alone in; a working copy in use stays
    F::remove_made(&c, &st, "photos").unwrap_or_else(|e| panic!("{e:?}"));
    assert!(!h.join("cache/gallery").exists());
    let gone = F::remove_made(&c, &st, "working").unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(gone.files, 1);
    assert!(h.join("cache/web/now").is_file() && !h.join("cache/web/old").exists());
    assert!(F::remove_downloads(&c, "nothing").is_err());
}

#[test]
fn off_is_kept_and_says_what_to_do() {
    let w = World::new("off");
    let h = &w.home;
    assert!(!F::is_off(h, "music") && F::step_off(h, "make.music").is_none());
    F::turn(h, "music", false).unwrap_or_else(|e| panic!("{e:?}"));
    F::turn(h, "bodies", false).unwrap_or_else(|e| panic!("{e:?}"));
    F::turn(h, "writing", false).unwrap_or_else(|e| panic!("{e:?}"));
    let said = F::step_off(h, "make.music").unwrap_or_default();
    assert!(
        said.contains("Music from words is off") && said.contains("Storage"),
        "{said}"
    );
    assert!(F::step_off(h, "image.pose3d").is_some() && F::step_off(h, "decide.yes_no").is_some());
    assert!(F::step_off(h, "make.speech").is_none());
    assert!(F::request_off(h, "POST", "/api/write").is_some());
    assert!(F::request_off(h, "GET", "/api/write").is_none());
    let cache = h.join("cache");
    let to = |p: &str| F::download_off(h, &cache, &h.join(p)).is_some();
    assert!(to("models/music-codec.onnx") && !to("models/clip-text.onnx") && !to("cache/chat/m"));
    // the ones with a switch of their own, or none, aren't set here
    assert!(F::turn(h, "faces", false).is_err() && F::turn(h, "library", false).is_err());
    F::turn(h, "music", true).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(F::step_off(h, "make.music").is_none());
    // a file from a newer Fusion turns nothing else off
    std::fs::write(
        h.join(F::OFF_FILE),
        r#"{"off": ["later", "library", "ocr"]}"#,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    std::thread::sleep(Duration::from_millis(2100));
    assert_eq!(F::off(h).into_iter().collect::<Vec<_>>(), ["ocr"]);
}
