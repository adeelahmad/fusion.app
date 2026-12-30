//! A whole export of an invented library, in a copy of the fixture's catalogue.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_reads::api::Api;
use serde_json::{Value, json};
use sha2::Digest as _;

use crate::{Chats, PARTS, Source, Wanted, Watch, api};

struct Home {
    dir: tempfile::TempDir,
    api: Arc<Api>,
    st: Arc<Store>,
}

struct Two;

impl Chats for Two {
    fn list(&self) -> std::result::Result<Vec<(i64, String)>, String> {
        Ok(vec![(1, "Plans / Oslo".into()), (2, "Plans / Oslo".into())])
    }
    fn markdown(&self, id: i64) -> std::result::Result<Vec<u8>, String> {
        Ok(format!("# Chat {id}\n").into_bytes())
    }
    fn jsonl(&self) -> std::result::Result<Vec<u8>, String> {
        Ok(b"{\"messages\":[]}\n{\"messages\":[]}\n".to_vec())
    }
}

/// Goes on for `left` more questions.
struct For {
    left: Cell<usize>,
    said: RefCell<Vec<(String, u64, u64)>>,
}

fn for_(left: usize) -> For {
    For {
        left: Cell::new(left),
        said: RefCell::default(),
    }
}

impl Watch for For {
    fn go_on(&self) -> bool {
        let n = self.left.get();
        self.left.set(n.saturating_sub(1));
        n > 0
    }
    fn says(&self, part: &str, done: u64, total: u64) {
        self.said.borrow_mut().push((part.into(), done, total));
    }
}

fn run(st: &Store, sql: &str) {
    st.with(|db| {
        db.execute(sql, &[])?;
        db.commit()
    })
    .unwrap();
}

const EML: &str =
    "From: Mara <mara@example.org>\r\nTo: me@example.org\r\nSubject: Lunch\r\n\r\nFrom noon?\r\n";
const SECRET: &str = "never-in-an-export-93d1";

fn home() -> Home {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let fx = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home"));
    let put = |rel: &str, b: &[u8]| {
        let p = home.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b).unwrap();
        p
    };
    for f in ["pytts.db", "config.yml"] {
        put(f, &std::fs::read(fx.join(f)).unwrap());
    }
    let mut env = fusion_config::Env::default();
    env.set("HOME", &dir.path().to_string_lossy());
    env.set("PYTTS_HOME", &home.to_string_lossy());
    env.set("PYTTS_CACHE", &dir.path().join("cache").to_string_lossy());
    let api = Arc::new(Api::new(env, None, None));
    let st = api.store().unwrap();
    fusion_resources::schema::ensure(&st).unwrap();
    // (the fixture's recordings aren't on this disk)
    let nowhere = dir.path().join("nowhere");
    run(
        &st,
        &format!("UPDATE media SET path = '{}/' || name", nowhere.display()),
    );
    // a picture of the person's own, one Fusion keeps, and one it could make again
    let own = dir.path().join("Pictures/trip.jpg");
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    std::fs::write(&own, b"own picture").unwrap();
    let kept = put("uploads/kept.jpg", b"kept picture");
    let made = put("derived/ab/small.jpg", b"small");
    for (n, (p, origin)) in [(&own, "found"), (&kept, "imported"), (&made, "made")]
        .into_iter()
        .enumerate()
    {
        let size = std::fs::metadata(p).unwrap().len();
        run(
            &st,
            &format!(
                "INSERT INTO resources (id, uid, kind, origin, path, name, size, dated, lat, lon, state, first_seen, updated) \
                 VALUES ({}, 'uid{n}', 'image', '{origin}', '{}', 'p{n}', {size}, 1767607200, 59.9, 10.7, 'ok', 1, 1)",
                9000 + n,
                p.display()
            ),
        );
    }
    run(
        &st,
        "INSERT INTO resource_facts (resource_id, source, producer, data, at) VALUES (9000, 'user', 'user', \
         '{\"tags\": [\"fjord\"]}', 1)",
    );
    run(
        &st,
        &format!(
            "INSERT INTO watches (path) VALUES ('{}')",
            own.parent().unwrap().display()
        ),
    );
    // links anyone can open don't leave
    run(
        &st,
        "CREATE TABLE IF NOT EXISTS files_links (id TEXT PRIMARY KEY, password TEXT)",
    );
    run(
        &st,
        &format!("INSERT INTO files_links VALUES ('{SECRET}', '{SECRET}')"),
    );
    put(
        "ask-secrets.json",
        format!("{{\"key\": \"{SECRET}\"}}").as_bytes(),
    );
    put(
        "hook-secrets.json",
        format!("{{\"key\": \"{SECRET}\"}}").as_bytes(),
    );
    // an email
    let eml = put("mail/inbox/1.eml", EML.as_bytes());
    run(
        &st,
        "CREATE TABLE IF NOT EXISTS mail_inbox (id INTEGER PRIMARY KEY, account TEXT, path TEXT, url TEXT, size INTEGER, \
         subject TEXT, from_address TEXT, from_name TEXT, dated REAL, at REAL, seen INTEGER, starred INTEGER)",
    );
    run(
        &st,
        &format!(
            "INSERT INTO mail_inbox VALUES (1, 'a', '{}', NULL, {}, 'Lunch', 'mara@example.org', 'Mara', 1767607200, 1, 0, 1)",
            eml.display(),
            EML.len()
        ),
    );
    run(
        &st,
        "CREATE TABLE IF NOT EXISTS moments (id INTEGER PRIMARY KEY AUTOINCREMENT, media_id INTEGER NOT NULL, \
         t0 REAL NOT NULL, t1 REAL NOT NULL, title TEXT NOT NULL, note TEXT NOT NULL DEFAULT '', created REAL, updated REAL)",
    );
    run(
        &st,
        "INSERT INTO moments (media_id, t0, t1, title, note, created) \
         SELECT MIN(media_id), 1, 4, 'The good bit', 'keep', 1767607200 FROM segments",
    );
    put("flows/mine.json", b"{\"name\": \"Mine\"}");
    put(
        "feeds.json",
        b"{\"feeds\": [{\"url\": \"https://example.org/f.xml\", \"title\": \"News\"}]}",
    );
    put(
        "routines/r1.json",
        br#"{"id": "r1", "title": "Weekly note", "goal": "Send the weekly note", "steps": [{"n": 1, "step": {"do": "keys", "keys": "cmd+n"}}]}"#,
    );
    put("ask-chats/2/files/map.v2.png", b"a map");
    put("ask-chats/2/files/.fusion", b"its own note");
    put("ask-chats/2/sandbox/x", b"not a file of the chat");
    put("ask-chats/77/files/gone.png", b"no such chat");
    put("tune/mine/one/adapter_model.safetensors", b"weights");
    put("tune/speech/base/big.bin", b"not mine");
    Home { dir, api, st }
}

impl Home {
    fn to(&self) -> PathBuf {
        let p = self.dir.path().join("usb");
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn export(
        &self,
        want: &Wanted,
        watch: &dyn Watch,
    ) -> (PathBuf, std::result::Result<crate::Done, Option<String>>) {
        let folder = api::prepare(&self.api, want, true).unwrap();
        let from = Source {
            api: self.api.clone(),
            chats: Some(Arc::new(Two)),
        };
        let done = crate::run(&from, want, &folder, "", watch);
        (folder, done)
    }
}

fn all_files(dir: &Path) -> Vec<PathBuf> {
    let (mut out, mut dirs) = (Vec::new(), vec![dir.to_path_buf()]);
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            if e.path().is_dir() {
                dirs.push(e.path());
            } else {
                out.push(e.path());
            }
        }
    }
    out.sort();
    out
}

fn about(folder: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(folder.join(crate::ABOUT)).unwrap()).unwrap()
}

/// Every checksum is right, every file has one, and nothing has a secret in it.
fn whole(folder: &Path) {
    let sums = std::fs::read_to_string(folder.join(crate::out::SUMS)).unwrap();
    let mut listed: Vec<PathBuf> = sums
        .lines()
        .map(|l| {
            let (sum, name) = l.split_once("  ").unwrap();
            let b = std::fs::read(folder.join(name)).unwrap();
            assert_eq!(crate::out::hex(&sha2::Sha256::digest(&b)), sum, "{name}");
            assert!(
                !b.windows(SECRET.len()).any(|w| w == SECRET.as_bytes()),
                "{name} has a secret in it"
            );
            folder.join(name)
        })
        .collect();
    listed.extend([folder.join(crate::ABOUT), folder.join(crate::out::SUMS)]);
    listed.sort();
    assert_eq!(all_files(folder), listed);
}

#[test]
fn everything_comes_out_whole() {
    let h = home();
    let want = Wanted {
        to: h.to(),
        ..Wanted::default()
    };
    let watch = for_(usize::MAX);
    let (folder, done) = h.export(&want, &watch);
    let done = done.unwrap();
    whole(&folder);
    let a = about(&folder);
    assert_eq!(a["complete"], true);
    assert_eq!(a["missing"].as_array().unwrap().len(), done.missing);
    let read = |rel: &str| {
        std::fs::read_to_string(folder.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    };
    assert_eq!(read("Files/Pictures/trip.jpg"), "own picture");
    assert!(read("Files/Pictures/trip.jpg.xmp").contains("fjord"));
    assert_eq!(read("Files/Fusion/uploads/kept.jpg"), "kept picture");
    assert!(
        !all_files(&folder)
            .iter()
            .any(|p| p.ends_with("small.jpg") || p.ends_with("big.bin"))
    );
    let photos = read("Photos/photos.csv");
    assert!(
        photos.contains("Files/Pictures/trip.jpg,image,2026-01-05T10:00:00Z,59.9,10.7"),
        "{photos}"
    );
    assert!(read("Collections/tags.csv").contains("fjord,p0,Files/Pictures/trip.jpg"));
    let mbox = read("Email/a/Inbox.mbox");
    assert!(
        mbox.starts_with(
            "From mara@example.org Mon Jan  5 10:00:00 2026\nStatus: O\nX-Status: F\n"
        )
    );
    assert!(mbox.contains("\n>From noon?\n"));
    assert_eq!(read("Chats/Plans - Oslo.md"), "# Chat 1\n");
    assert_eq!(
        read("Chats/Plans - Oslo (2).md"),
        "# Chat 2\n\n## Files\n\n- [map.v2.png](<Plans - Oslo (2) files/map.v2.png>)\n"
    );
    assert_eq!(read("Chats/Plans - Oslo (2) files/map.v2.png"), "a map");
    assert_eq!(all_files(&folder.join("Chats")).len(), 4);
    assert_eq!(read("Workflows/mine.json"), "{\"name\": \"Mine\"}");
    assert!(read("Workflows/feeds.opml").contains("xmlUrl=\"https://example.org/f.xml\""));
    assert!(
        read("Tasks/Weekly note.md").starts_with("# Weekly note\n\nSend the weekly note\n\n1. ")
    );
    assert!(read("Tasks/Weekly note.json").contains("\"r1\""));
    assert_eq!(read("Models/Chat/one/adapter_model.safetensors"), "weights");
    assert!(read("People/contacts.vcf").starts_with("BEGIN:VCARD\r\n"));
    assert!(read("Transcripts/clips.csv").contains("The good bit,keep,"));
    assert!(read("Transcripts/transcripts.csv").lines().count() > 1);
    let page = read("Start here.html");
    assert!(page.contains("Clipboard history. It may have passwords you copied."));
    // the database opens, with everything but the links
    let db = fusion_db::open_plain(folder.join("Databases/pytts.db")).unwrap();
    let n = |q: &str| db.query_row(q, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(n("SELECT COUNT(*) FROM files_links"), 0);
    assert_eq!(n("SELECT COUNT(*) FROM resources WHERE id >= 9000"), 3);
    // (and Fusion's own still has them)
    let there = crate::sql::all(&h.st, "SELECT COUNT(*) AS n FROM files_links", &[]).unwrap();
    assert_eq!(crate::sql::int(&there[0], "n"), Some(1));
    let said = watch.said.borrow();
    assert!(
        said.windows(2).all(|w| w[0].1 <= w[1].1),
        "it only goes forward"
    );
    assert!(said.iter().all(|s| s.1 <= s.2));
    // a finished one is left alone: the next has a folder of its own
    let (second, _) = h.export(&want, &for_(usize::MAX));
    assert_ne!(second, folder);
}

#[test]
fn a_stopped_one_goes_on_in_the_same_folder() {
    let h = home();
    let want = Wanted {
        to: h.to(),
        ..Wanted::default()
    };
    let mut folder = PathBuf::new();
    let mut stops = 0;
    // stopped later each time, until it isn't
    for n in (0..).map(|i| i * 7) {
        let (f, done) = h.export(&want, &for_(n));
        assert!(folder.as_os_str().is_empty() || folder == f);
        folder = f;
        match done {
            Ok(_) => break,
            Err(None) => {
                stops += 1;
                assert_eq!(about(&folder)["complete"], false);
                assert!(
                    !all_files(&folder)
                        .iter()
                        .any(|p| p.extension().is_some_and(|e| e == "part"))
                );
            }
            Err(Some(e)) => panic!("{e}"),
        }
    }
    assert!(stops > 1);
    whole(&folder);
}

#[test]
fn parts_left_out_are_left_out() -> Result<()> {
    let h = home();
    let want = Wanted {
        to: h.to(),
        without: ["email", "databases", "graph"].map(String::from).to_vec(),
        with: Vec::new(),
        own_files: false,
    };
    let (folder, done) = h.export(&want, &for_(usize::MAX));
    done.unwrap();
    whole(&folder);
    for p in &PARTS {
        if ["email", "databases", "graph", "clipboard"].contains(&p.id) {
            assert!(!folder.join(p.folder).exists(), "{}", p.id);
        }
    }
    assert!(!folder.join("Files/Pictures").exists());
    // where it stays is said
    let own = h.dir.path().join("Pictures/trip.jpg");
    let photos = std::fs::read_to_string(folder.join("Photos/photos.csv")).unwrap();
    assert!(photos.contains(&*own.to_string_lossy()));
    Ok(())
}

#[test]
fn a_bad_place_is_refused_before_anything_is_written() {
    let h = home();
    let no = |to: PathBuf, readable: bool, with: &[&str]| {
        let w = Wanted {
            to,
            with: with.iter().map(|s| s.to_string()).collect(),
            ..Wanted::default()
        };
        api::prepare(&h.api, &w, readable).unwrap_err().message
    };
    let at = h.dir.path();
    assert!(no(PathBuf::new(), true, &[]).contains("Pick the folder"));
    assert!(no("usb".into(), true, &[]).contains("whole path"));
    assert!(no(at.join("nowhere"), true, &[]).contains("no folder"));
    assert!(no(at.join("home"), true, &[]).contains("inside Fusion's own folder"));
    assert!(no(at.join("home/flows"), true, &[]).contains("inside Fusion's own folder"));
    assert!(no(at.join("Pictures"), true, &[]).contains("Fusion watches"));
    assert!(no(h.to(), false, &[]).contains("can read all of it"));
    assert!(no(h.to(), true, &["nonsense"]).contains("no part called"));
    assert!(std::fs::read_dir(h.to()).unwrap().next().is_none());
}

#[test]
fn a_part_that_fails_is_on_the_list_and_the_rest_goes_on() {
    let h = home();
    run(&h.st, "UPDATE mail_inbox SET path = '/nowhere/1.eml'");
    std::fs::remove_file(h.dir.path().join("Pictures/trip.jpg")).unwrap();
    let want = Wanted {
        to: h.to(),
        ..Wanted::default()
    };
    let (folder, done) = h.export(&want, &for_(usize::MAX));
    assert!(done.unwrap().missing >= 2);
    let missing = std::fs::read_to_string(folder.join("What's missing.csv")).unwrap();
    assert!(
        missing.contains("Lunch") && missing.contains("trip.jpg"),
        "{missing}"
    );
    whole(&folder);
}

#[test]
fn parts_have_their_own_names_and_folders() {
    let ids: std::collections::HashSet<_> = PARTS.iter().map(|p| p.id).collect();
    let folders: std::collections::HashSet<_> = PARTS.iter().map(|p| p.folder).collect();
    assert_eq!((ids.len(), folders.len()), (PARTS.len(), PARTS.len()));
    assert_eq!(json!(Wanted::default())["own_files"], true);
}
