//! A round of the default store's copier over an invented catalogue and files, with a fake rclone (a shell script
//! that copies `remote:/path` as `/path`): recordings and files of other kinds go with Fusion's metadata inside or
//! beside them, the originals stay as they were, their checksums are kept.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use fusion_catalogue::Store;
use fusion_config::settings::Settings;
use fusion_config::{Env, PyError, Result};
use fusion_reads::db::{self, at};
use fusion_reads::py::s;
use fusion_reads::storage as ST;
use pycompat::Py;

use crate::copies::{self, Hooks};

fn io(e: std::io::Error) -> PyError {
    PyError::new("OSError", e.to_string())
}

fn jpeg() -> Vec<u8> {
    let mut v = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 16];
    v.extend_from_slice(b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    v.extend_from_slice(&[0xFF, 0xDA, 0, 4, 1, 2, 0x12, 0x34, 0xFF, 0xD9]);
    v
}

fn wav() -> Vec<u8> {
    let mut body = b"WAVEfmt ".to_vec();
    body.extend_from_slice(&16u32.to_le_bytes());
    body.extend_from_slice(&[1, 0, 1, 0, 0x80, 0x3E, 0, 0, 0, 0x7D, 0, 0, 2, 0, 16, 0]);
    body.extend_from_slice(b"data");
    body.extend_from_slice(&4u32.to_le_bytes());
    body.extend_from_slice(&[1, 2, 3, 4]);
    let mut v = b"RIFF".to_vec();
    v.extend_from_slice(&(body.len() as u32).to_le_bytes());
    v.extend(body);
    v
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS resources (id INTEGER PRIMARY KEY AUTOINCREMENT, uid TEXT NOT NULL UNIQUE, kind TEXT NOT NULL,
  origin TEXT NOT NULL DEFAULT 'found', media_id INTEGER UNIQUE, parent_id INTEGER, part TEXT, path TEXT, name TEXT,
  size INTEGER, content_key TEXT, title TEXT, dated REAL, state TEXT NOT NULL DEFAULT 'ok', first_seen REAL NOT NULL
  DEFAULT 0, updated REAL NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS resource_facts (resource_id INTEGER NOT NULL, source TEXT NOT NULL, producer TEXT NOT NULL,
  data TEXT NOT NULL, confidence REAL, at REAL NOT NULL, PRIMARY KEY (resource_id, source, producer));
CREATE TABLE IF NOT EXISTS face_prints (id INTEGER PRIMARY KEY, resource_id INTEGER NOT NULL, voice_id INTEGER);
CREATE TABLE IF NOT EXISTS homes (id INTEGER PRIMARY KEY, kind TEXT NOT NULL, name TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS filings (target TEXT PRIMARY KEY, home_id INTEGER NOT NULL, by TEXT NOT NULL, score REAL,
  confirmed INTEGER NOT NULL DEFAULT 1, at REAL);
CREATE TABLE IF NOT EXISTS collection_resources (collection_id INTEGER NOT NULL, resource_id INTEGER NOT NULL,
  how TEXT NOT NULL, at REAL, PRIMARY KEY (collection_id, resource_id));
";

fn exec(st: &Store, sql: &str, args: &[Py]) -> Result<()> {
    db::exec(st, sql, args).map(|_| ())
}

#[test]
fn copier_writes_fusion_metadata_into_copies() -> Result<()> {
    let base = std::env::var_os("TMPDIR").map_or_else(|| PathBuf::from("target"), PathBuf::from);
    let root = base.join(format!(
        "archive-meta-{}-{:08x}",
        std::process::id(),
        fastrand::u32(..)
    ));
    let (home, here, vault) = (root.join("home"), root.join("files"), root.join("vault"));
    for d in [&home, &here, &vault] {
        std::fs::create_dir_all(d).map_err(io)?;
    }
    let rc = root.join("fake-rclone");
    std::fs::write(
        &rc,
        "#!/bin/sh\nwhile [ $# -gt 0 ] && [ \"$1\" != copyto ]; do shift; done\n[ \"$1\" = copyto ] || exit 0\n\
         src=$2\ndst=${3#*:}\nmkdir -p \"$(dirname \"$dst\")\" && cp \"$src\" \"$dst\"\n",
    )
    .map_err(io)?;
    std::fs::set_permissions(&rc, std::fs::Permissions::from_mode(0o755)).map_err(io)?;

    let rec_path = here.join("call.wav");
    let pic = here.join("beach.jpg");
    let dup = here.join("beach copy.jpg");
    let notes = here.join("notes.txt");
    std::fs::write(&rec_path, wav()).map_err(io)?;
    std::fs::write(&pic, jpeg()).map_err(io)?;
    std::fs::write(&dup, jpeg()).map_err(io)?;
    std::fs::write(&notes, b"invented notes\n").map_err(io)?;
    let originals: Vec<(PathBuf, Vec<u8>)> = [&rec_path, &pic, &dup, &notes]
        .iter()
        .map(|p| (p.to_path_buf(), std::fs::read(p).unwrap_or_default()))
        .collect();

    let st = Store::new(&root.join("catalogue.db").to_string_lossy())?.open()?;
    st.with(|d| d.executescript(SCHEMA))?;
    let t = 1_765_700_000.0;
    let p = |x: &Path| s(x.to_string_lossy().to_string());
    exec(
        &st,
        "INSERT INTO voices(id, name, auto) VALUES (3, 'Sara Khan', 0), (4, 'Speaker 9', 1)",
        &[],
    )?;
    exec(
        &st,
        "INSERT INTO media(id, path, name, dated, content_key, size) VALUES (1, ?, 'call.wav', ?, 'k1', 52)",
        &[p(&rec_path), Py::Float(t)],
    )?;
    exec(
        &st,
        "INSERT INTO results(media_id, kind) VALUES (1, 'ok')",
        &[],
    )?;
    exec(
        &st,
        "INSERT INTO speakers(media_id, label, voice_id) VALUES (1, 'A', 3), (1, 'B', 4)",
        &[],
    )?;
    exec(
        &st,
        "INSERT INTO resources(id, uid, kind, media_id, path, name, content_key, dated) VALUES \
         (1, 'aaaaaaaaaaaaaaaa', 'audio', 1, NULL, 'call.wav', 'k1', ?), \
         (2, 'bbbbbbbbbbbbbbbb', 'image', NULL, ?, 'beach.jpg', 'k2', ?), \
         (3, 'cccccccccccccccc', 'image', NULL, ?, 'beach copy.jpg', 'k2', ?), \
         (4, 'dddddddddddddddd', 'document', NULL, ?, 'notes.txt', 'k4', ?), \
         (6, 'ffffffffffffffff', 'image', NULL, ?, 'gone.jpg', 'k6', ?)",
        &[
            Py::Float(t),
            p(&pic),
            Py::Float(t),
            p(&dup),
            Py::Float(t),
            p(&notes),
            Py::Float(t),
            p(&here.join("gone.jpg")),
            Py::Float(t),
        ],
    )?;
    // a part of another file: never copied on its own
    exec(
        &st,
        "INSERT INTO resources(id, uid, kind, parent_id, part, path, name) VALUES (5, 'eeeeeeeeeeeeeeee', 'image', 2, \
         'att:1', ?, 'part.jpg')",
        &[p(&pic)],
    )?;
    exec(
        &st,
        "INSERT INTO resource_facts(resource_id, source, producer, data, at) VALUES (2, 'user', 'user', \
         '{\"tags\": [\"holiday\", \"family\"]}', 1)",
        &[],
    )?;
    exec(
        &st,
        "INSERT INTO face_prints(resource_id, voice_id) VALUES (2, 3)",
        &[],
    )?;
    exec(
        &st,
        "INSERT INTO homes(id, kind, name) VALUES (7, 'area', 'Travel')",
        &[],
    )?;
    exec(
        &st,
        "INSERT INTO filings(target, home_id, by, confirmed) VALUES ('x2', 7, 'you', 1), ('m1', 7, 'graph', 0)",
        &[],
    )?;
    exec(
        &st,
        "INSERT INTO collections(id, name) VALUES (2, 'Best of 2026')",
        &[],
    )?;
    exec(
        &st,
        "INSERT INTO collection_resources(collection_id, resource_id, how) VALUES (2, 2, 'added')",
        &[],
    )?;
    exec(
        &st,
        "INSERT INTO collection_members(collection_id, media_id) VALUES (2, 1)",
        &[],
    )?;
    db::commit(&st)?;

    let mut cfg = Settings::defaults(&fusion_config::settings::PATHS);
    cfg.set("rclone_path", s(rc.to_string_lossy().to_string()));
    cfg.set(
        "archive_store",
        s(format!("disk:{}", vault.to_string_lossy())),
    );
    cfg.set("archive_layout", s("{name}"));
    let env = Env::default();
    let c = ST::Ctx {
        cfg: &cfg,
        env: &env,
        home: &home,
    };
    let got = copies::run(&st, &c, &Hooks::default(), 10)?;
    assert_eq!(db::i(at(&got, "copied")), Some(3), "{got:?}");
    assert_eq!(
        db::i(at(&got, "failed")),
        Some(1),
        "the file that's gone: {got:?}"
    );

    // the originals weren't touched
    for (path, bytes) in &originals {
        assert_eq!(&std::fs::read(path).map_err(io)?, bytes, "{path:?} changed");
    }
    // the recording: XMP inside, people only the named ones, the original's checksum
    let packets = fusion_xmp::read_back(&vault.join("call.wav")).map_err(io)?;
    let live = packets.last().cloned().unwrap_or_default();
    assert_eq!(fusion_xmp::value(&live, "mediaId").as_deref(), Some("1"));
    assert_eq!(
        fusion_xmp::value(&live, "resourceUid").as_deref(),
        Some("aaaaaaaaaaaaaaaa")
    );
    assert!(live.contains("<fusion:name>Sara Khan</fusion:name>"));
    assert!(
        !live.contains("Speaker 9"),
        "people Fusion named by itself are left out"
    );
    assert!(
        !live.contains("Travel"),
        "a home Fusion only guessed is left out"
    );
    assert!(live.contains("Best of 2026"));
    let (wav_sha, _) = fusion_xmp::sha256_of(&rec_path).map_err(io)?;
    assert_eq!(
        fusion_xmp::value(&live, "originalSha256"),
        Some(wav_sha.clone())
    );
    // the picture: tags, the face's person, its home and collection
    let pic_packets = fusion_xmp::read_back(&vault.join("beach.jpg")).map_err(io)?;
    assert_eq!(pic_packets.len(), 1);
    let x = &pic_packets[0];
    for want in [
        "<rdf:li>holiday</rdf:li>",
        "Sara Khan",
        "<fusion:how>face</fusion:how>",
        "Travel",
        "Best of 2026",
    ] {
        assert!(x.contains(want), "{want} missing in {x}");
    }
    assert_eq!(fusion_xmp::value(x, "resourceId").as_deref(), Some("2"));
    // the copy of the same picture isn't copied again; the part isn't copied; the document has its packet beside it
    assert!(!vault.join("beach copy.jpg").exists());
    assert!(!vault.join("part.jpg").exists());
    assert_eq!(
        std::fs::read(vault.join("notes.txt")).map_err(io)?,
        b"invented notes\n"
    );
    let side = std::fs::read_to_string(vault.join("notes.txt.xmp")).map_err(io)?;
    assert_eq!(fusion_xmp::value(&side, "resourceId").as_deref(), Some("4"));
    // the checksums kept, where the metadata went, the failure noted
    let rows = db::all(
        &st,
        "SELECT resource_id, sha256, format, error, tries FROM archive_copies ORDER BY resource_id",
        &[],
    )?;
    let got_rows: Vec<(Option<i64>, String, String)> = rows
        .iter()
        .map(|r| {
            (
                db::i(at(r, "resource_id")),
                at(r, "format").to_str(),
                at(r, "error").truthy().to_string(),
            )
        })
        .collect();
    assert_eq!(
        got_rows,
        vec![
            (Some(1), "wav".into(), "false".into()),
            (Some(2), "jpeg".into(), "false".into()),
            (Some(4), "None".into(), "false".into()),
            (Some(6), "None".into(), "true".into()),
        ]
    );
    assert_eq!(at(&rows[0], "sha256").to_str(), wav_sha);
    // nothing left in staging
    let left = std::fs::read_dir(home.join("archive-staging"))
        .map_err(io)?
        .count();
    assert_eq!(left, 0);
    // the status
    let status = copies::status(&st, &cfg)?;
    assert_eq!(db::i(at(&status, "metadata_inside")), Some(2), "{status:?}");
    assert_eq!(db::i(at(&status, "metadata_beside")), Some(1));
    assert_eq!(db::i(at(&status, "other_copied")), Some(2));
    assert_eq!(db::i(at(&status, "other_failing")), Some(1));
    // a second round: nothing waiting (the failure waits a while before it's tried again)
    let again = copies::run(&st, &c, &Hooks::default(), 10)?;
    assert_eq!(db::i(at(&again, "copied")), Some(0), "{again:?}");
    assert_eq!(
        db::i(at(&again, "refreshed")).or(Some(0)),
        Some(0),
        "{again:?}"
    );

    // the picture gets a new tag and the recording a new person: both copies are written again with it; the
    // document (a copy made before fingerprints were kept) takes today's and isn't sent again
    exec(
        &st,
        "UPDATE resource_facts SET data = '{\"tags\": [\"holiday\", \"family\", \"sunset\"]}' WHERE resource_id = 2",
        &[],
    )?;
    exec(
        &st,
        "INSERT INTO voices(id, name, auto) VALUES (5, 'Omar Ali', 0)",
        &[],
    )?;
    exec(
        &st,
        "INSERT INTO speakers(media_id, label, voice_id) VALUES (1, 'C', 5)",
        &[],
    )?;
    exec(
        &st,
        "UPDATE archive_copies SET record = NULL WHERE resource_id = 4",
        &[],
    )?;
    db::commit(&st)?;
    std::fs::write(vault.join("notes.txt.xmp"), b"left as it was").map_err(io)?;
    let third = copies::run(&st, &c, &Hooks::default(), 10)?;
    assert_eq!(
        db::i(at(&third, "refreshed")).or(Some(0)),
        Some(2),
        "{third:?}"
    );
    let x = fusion_xmp::read_back(&vault.join("beach.jpg")).map_err(io)?;
    assert_eq!(x.len(), 1, "one packet, replaced: {x:?}");
    assert!(x[0].contains("<rdf:li>sunset</rdf:li>"), "{}", x[0]);
    let live = fusion_xmp::read_back(&vault.join("call.wav"))
        .map_err(io)?
        .last()
        .cloned()
        .unwrap_or_default();
    assert!(live.contains("Omar Ali"), "{live}");
    assert_eq!(
        std::fs::read(vault.join("notes.txt.xmp")).map_err(io)?,
        b"left as it was"
    );
    let unset = db::one(
        &st,
        "SELECT COUNT(*) AS n FROM archive_copies WHERE error IS NULL AND (record IS NULL OR checked IS NULL)",
        &[],
    )?
    .and_then(|r| db::i(at(&r, "n")));
    assert_eq!(unset, Some(0));
    // the originals still weren't touched; nothing changed since, nothing goes again
    for (path, bytes) in &originals {
        assert_eq!(&std::fs::read(path).map_err(io)?, bytes, "{path:?} changed");
    }
    let fourth = copies::run(&st, &c, &Hooks::default(), 10)?;
    assert_eq!(
        db::i(at(&fourth, "refreshed")).or(Some(0)),
        Some(0),
        "{fourth:?}"
    );
    let _ = st.close();
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}
