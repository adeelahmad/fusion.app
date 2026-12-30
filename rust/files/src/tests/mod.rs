//! Invented files in a home of their own, and a watched folder beside it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Once};

use fusion_catalogue::Store;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use pycompat::Py;
use serde_json::{Value, json};

use crate::{change, roots, trash, versions};

struct Home {
    dir: PathBuf,
    docs: PathBuf,
    api: Arc<Api>,
    st: Arc<Store>,
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

static N: AtomicU32 = AtomicU32::new(0);
static SET_UP: Once = Once::new();

fn home() -> Home {
    SET_UP.call_once(|| {
        fusion_reads::api::add_handler(crate::api::route);
        crate::register();
    });
    let dir = std::env::temp_dir().join(format!(
        "fusion-files-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let (home, docs) = (dir.join("home"), dir.join("Papers"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(docs.join("Taxes")).unwrap();
    let dir = std::fs::canonicalize(&dir).unwrap();
    let docs = dir.join("Papers");
    let fx = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home"));
    std::fs::copy(fx.join("pytts.db"), home.join("pytts.db")).unwrap();
    std::fs::copy(fx.join("config.yml"), home.join("config.yml")).unwrap();
    let mut env = fusion_config::Env::default();
    env.set("HOME", &dir.to_string_lossy());
    env.set("PYTTS_HOME", &home.to_string_lossy());
    env.set("PYTTS_CACHE", &dir.join("cache").to_string_lossy());
    env.set("PYTTS_PYTHON", "/nonexistent/python");
    let api = Arc::new(Api::new(env, None, None));
    let st = api.store().unwrap();
    run(&st, "DELETE FROM watches", &[]);
    run(
        &st,
        "INSERT INTO watches(path, enabled) VALUES (?, 1)",
        &[t(&docs)],
    );
    run(
        &st,
        "INSERT INTO watches(path, enabled) VALUES ('gdrive:Family', 1)",
        &[],
    );
    Home { dir, docs, api, st }
}

fn t(p: &Path) -> Py {
    Py::Str(p.to_string_lossy().into())
}

fn run(st: &Store, sql: &str, args: &[Py]) {
    st.with(|db| {
        db.execute(sql, args)?;
        db.commit()
    })
    .unwrap();
}

fn one(h: &Home, sql: &str) -> String {
    db::scalar(&h.st, sql, &[]).unwrap().to_str()
}

fn call(h: &Home, route: &str, q: &[(&str, &str)], body: &Value) -> (u16, Value) {
    let own = |l: &[(&str, &str)]| {
        l.iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect::<Vec<_>>()
    };
    let req = Request {
        method: route.split(' ').next().unwrap_or("GET").to_string(),
        params: own(q).into_iter().collect(),
        query: own(q),
        body: body.to_string().into_bytes(),
        ..Request::default()
    };
    let reply = fusion_reads::api::handle(&h.api, route, &req)
        .unwrap_or_else(|e| fusion_reads::api::failure(&e, ""));
    let json = match &reply {
        Reply::Json { body, .. } => pycompat::to_json(body),
        _ => Value::Null,
    };
    (reply.status(), json)
}

fn ok(h: &Home, route: &str, q: &[(&str, &str)], body: &Value) -> Value {
    let (code, v) = call(h, route, q, body);
    assert_eq!(code, 200, "{route}: {v}");
    v
}

fn write(p: &Path, words: &str) -> PathBuf {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, words).unwrap();
    p.to_path_buf()
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap()
}

fn names(v: &Value) -> Vec<&str> {
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["name"].as_str().unwrap())
        .collect()
}

fn see(h: &Home, p: &Path) -> Value {
    ok(
        h,
        "GET /api/files/in",
        &[("path", &p.to_string_lossy())],
        &json!({}),
    )
}

/// A file Fusion knows. Its ref.
fn known(h: &Home, p: &Path) -> String {
    let r = fusion_resources::model::find_path(&h.st, &p.to_string_lossy(), true).unwrap();
    fusion_reads::py::get_or_none(&r, "ref").to_str()
}

/// A transcribed recording, with its transcript beside it. Its id.
fn recording(h: &Home, p: &Path) -> i64 {
    write(p, "sound");
    let out = write(
        &PathBuf::from(format!("{}.transcription.txt", p.display())),
        "Hello from Lahore",
    );
    run(
        &h.st,
        "INSERT INTO media(path, name, ext, dir, size, mtime_ns) VALUES (?, ?, 'mp3', ?, 5, 1)",
        &[t(p), Py::Str(roots::name_of(p)), t(p.parent().unwrap())],
    );
    let id = db::i(&db::scalar(&h.st, "SELECT max(id) FROM media", &[]).unwrap()).unwrap();
    let outputs = db::dumps(&Py::List(vec![t(&out)]));
    run(
        &h.st,
        "INSERT INTO results(media_id, kind, status, outputs) VALUES (?, 'ok', 'done', ?)",
        &[Py::Int(id.into()), Py::Str(outputs)],
    );
    id
}

fn outputs(h: &Home, id: i64) -> Vec<String> {
    serde_json::from_str(&one(
        h,
        &format!("SELECT outputs FROM results WHERE media_id = {id}"),
    ))
    .unwrap()
}

#[test]
fn a_folder_shows_what_is_in_it() {
    let h = home();
    let v = ok(&h, "GET /api/files/places", &[], &json!({}));
    assert_eq!(v["places"][0]["name"], "My files");
    assert_eq!(v["places"][1]["name"], "Papers");
    assert_eq!(v["away"], json!(["gdrive:Family"]));
    for n in ["Scan 10.pdf", "scan 9.pdf", "b.txt", ".hidden"] {
        write(&h.docs.join(n), n);
    }
    let id = recording(&h, &h.docs.join("call.mp3"));
    let v = see(&h, &h.docs);
    assert_eq!(
        names(&v),
        ["Taxes", "b.txt", "call.mp3", "scan 9.pdf", "Scan 10.pdf"]
    );
    assert_eq!(v["transcripts"], 1);
    assert_eq!(v["items"][2]["ref"], format!("m{id}"));
    assert_eq!(v["items"][0]["kind"], "folder");
    let v = see(&h, &h.docs.join("Taxes"));
    assert_eq!(v["trail"].as_array().unwrap().len(), 2);
    std::fs::create_dir_all(h.docs.join("Taxes/2026")).unwrap();
    let v = ok(&h, "GET /api/files/folders", &[], &json!({}));
    let l: Vec<_> = v["folders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["name"].as_str().unwrap(), f["in"].as_str().unwrap()))
        .collect();
    assert_eq!(
        l,
        [
            ("My files", ""),
            ("Papers", ""),
            ("Taxes", "Papers"),
            ("2026", "Papers › Taxes")
        ]
    );
}

#[test]
fn only_the_persons_folders_open() {
    let h = home();
    write(&h.dir.join("secret.txt"), "x");
    for p in [
        h.dir.join("secret.txt"),
        h.dir.join("home"),
        h.dir.clone(),
        h.docs.join("..").join("home"),
        PathBuf::from("/etc"),
        PathBuf::from("Taxes"),
    ] {
        let (code, v) = call(
            &h,
            "GET /api/files/in",
            &[("path", &p.to_string_lossy())],
            &json!({}),
        );
        assert_eq!(code, 400, "{}: {v}", p.display());
        let v = ok(&h, "POST /api/files/trash", &[], &json!({"paths": [p]}));
        assert_eq!(v["done"], json!([]), "{}", p.display());
    }
    assert!(h.dir.join("secret.txt").exists());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&h.dir, h.docs.join("out")).unwrap();
        let p = h.docs.join("out").join("secret.txt");
        let v = ok(
            &h,
            "POST /api/files/trash",
            &[],
            &json!({"paths": [p, h.docs.join("out")]}),
        );
        assert_eq!(v["left"].as_array().unwrap().len(), 2);
        assert!(h.dir.join("secret.txt").exists());
    }
    // a folder Fusion looks in stays where it is, and so does what holds one
    run(
        &h.st,
        "INSERT INTO watches(path) VALUES (?)",
        &[t(&h.docs.join("Taxes"))],
    );
    let v = ok(
        &h,
        "POST /api/files/trash",
        &[],
        &json!({"paths": [h.docs, h.docs.join("Taxes")]}),
    );
    assert_eq!(v["left"].as_array().unwrap().len(), 2, "{v}");
}

#[test]
fn a_moved_recording_keeps_its_transcript() {
    let h = home();
    let id = recording(&h, &h.docs.join("ملاقات call.mp3"));
    let from = h.docs.join("ملاقات call.mp3");
    let v = ok(
        &h,
        "POST /api/files/move",
        &[],
        &json!({"refs": [format!("m{id}")], "to": h.docs.join("Taxes")}),
    );
    let to = h.docs.join("Taxes").join("ملاقات call.mp3");
    assert_eq!(v["done"][0]["path"], json!(to), "{v}");
    assert!(!from.exists());
    let out = PathBuf::from(&outputs(&h, id)[0]);
    assert_eq!(out.parent(), Some(h.docs.join("Taxes").as_path()));
    assert_eq!(read(&out), "Hello from Lahore");
    // and renamed, with its ending kept
    let v = ok(
        &h,
        "POST /api/files/rename",
        &[],
        &json!({"path": to, "name": "Mum"}),
    );
    assert_eq!(v["name"], "Mum.mp3");
    assert_eq!(
        one(&h, &format!("SELECT name FROM media WHERE id = {id}")),
        "Mum.mp3"
    );
    assert_eq!(
        outputs(&h, id),
        [h.docs
            .join("Taxes/Mum.mp3.transcription.txt")
            .to_string_lossy()]
    );
    assert!(Path::new(&outputs(&h, id)[0]).exists());
    assert_eq!(one(&h, "SELECT count(*) FROM files_moving"), "0");
}

#[test]
fn a_folder_moves_with_everything_in_it() {
    let h = home();
    let bill = write(&h.docs.join("Taxes/2026/bill.pdf"), "bill");
    let x = known(&h, &bill);
    let id = recording(&h, &h.docs.join("Taxes/2026/call.mp3"));
    let v = ok(
        &h,
        "POST /api/files/star",
        &[],
        &json!({"paths": [h.docs.join("Taxes/2026")], "refs": [x]}),
    );
    let folder = v["done"][1].as_str().unwrap().to_string();
    assert!(folder.starts_with("folder:"), "{v}");
    ok(
        &h,
        "POST /api/files/rename",
        &[],
        &json!({"path": h.docs.join("Taxes"), "name": "Tax"}),
    );
    let now = h.docs.join("Tax/2026/bill.pdf");
    assert!(now.exists());
    assert_eq!(known(&h, &now), x);
    assert!(Path::new(&outputs(&h, id)[0]).exists());
    assert_eq!(
        one(&h, &format!("SELECT dir FROM media WHERE id = {id}")),
        h.docs.join("Tax/2026").to_string_lossy()
    );
    // to another place, under a name that's taken there
    let mine = h.dir.join("home/added");
    write(&mine.join("Tax/other.txt"), "o");
    let v = ok(
        &h,
        "POST /api/files/move",
        &[],
        &json!({"paths": [h.docs.join("Tax")], "to": mine}),
    );
    assert_eq!(v["done"][0]["path"], json!(mine.join("Tax (2)")), "{v}");
    let v = ok(&h, "GET /api/files/starred", &[], &json!({}));
    assert_eq!(v["items"][0]["ref"], folder.as_str());
    assert_eq!(v["items"][0]["path"], json!(mine.join("Tax (2)/2026")));
    assert_eq!(v["items"][0]["in"], "Tax (2)");
    let v = ok(
        &h,
        "GET /api/files/in",
        &[("folder", &folder[7..])],
        &json!({}),
    );
    assert_eq!(names(&v), ["bill.pdf", "call.mp3"]);
    // no folder named is My files
    let v = ok(&h, "GET /api/files/in", &[], &json!({}));
    assert_eq!(v, see(&h, &mine));
    // not into itself
    let v = ok(
        &h,
        "POST /api/files/move",
        &[],
        &json!({"paths": [mine.join("Tax (2)")], "to": mine.join("Tax (2)/2026")}),
    );
    assert!(
        v["left"][0]["why"]
            .as_str()
            .unwrap()
            .contains("inside itself")
    );
}

#[test]
fn the_trash_gives_back_what_it_was_given() {
    let h = home();
    let id = recording(&h, &h.docs.join("Taxes/call.mp3"));
    run(
        &h.st,
        "INSERT OR REPLACE INTO media_class(media_id, chosen) VALUES (?, 'mixed')",
        &[Py::Int(id.into())],
    );
    let x = known(&h, &write(&h.docs.join("Taxes/bill.pdf"), "bill"));
    let n: i64 = x[1..].parse().unwrap();
    let shown = |h: &Home| {
        let req = Request {
            query: vec![("q".into(), String::new())],
            ..Request::default()
        };
        let v = match fusion_reads::api::handle(&h.api, "GET /api/search", &req) {
            Ok(Reply::Json { body, .. }) => pycompat::to_json(&body).to_string(),
            Ok(_) => panic!("not a list"),
            Err(e) => panic!("{}", e.message),
        };
        v.contains("call.mp3")
    };
    let seen = shown(&h);
    assert!(seen);
    let v = ok(
        &h,
        "POST /api/files/trash",
        &[],
        &json!({"paths": [h.docs.join("Taxes")]}),
    );
    let entry = v["entries"][0].as_str().unwrap().to_string();
    assert!(!h.docs.join("Taxes").exists());
    assert_eq!(
        one(&h, &format!("SELECT state FROM resources WHERE id = {n}")),
        "trashed"
    );
    assert_eq!(
        one(&h, &format!("SELECT {id} IN {}", fusion_catalogue::MUSIC)),
        "1"
    );
    assert!(!shown(&h));
    assert!(trash::is(&h.st, &x).unwrap() && trash::is(&h.st, &format!("m{id}")).unwrap());
    assert!(names(&see(&h, &h.docs)).is_empty());
    let v = ok(&h, "GET /api/files/trash", &[], &json!({}));
    assert_eq!(v["items"][0]["files"], 3);
    // something else took its name meanwhile
    std::fs::create_dir(h.docs.join("Taxes")).unwrap();
    let v = ok(
        &h,
        "POST /api/files/restore",
        &[],
        &json!({"paths": [h.docs.join("Taxes")]}),
    );
    assert_eq!(v["done"][0]["path"], json!(h.docs.join("Taxes (2)")), "{v}");
    assert_eq!(read(&h.docs.join("Taxes (2)/bill.pdf")), "bill");
    assert_eq!(known(&h, &h.docs.join("Taxes (2)/bill.pdf")), x);
    assert_eq!(
        one(&h, &format!("SELECT state FROM resources WHERE id = {n}")),
        "ok"
    );
    assert_eq!(
        one(
            &h,
            &format!("SELECT chosen FROM media_class WHERE media_id = {id}")
        ),
        "mixed"
    );
    assert_eq!(shown(&h), seen);
    assert!(Path::new(&outputs(&h, id)[0]).exists());
    assert!(!h.docs.join(".fusion-trash").join(entry).exists());
}

#[test]
fn deleting_for_good_asks_first_and_takes_only_that() {
    let h = home();
    let (a, b) = (h.docs.join("a.pdf"), h.docs.join("b.pdf"));
    let (x, y) = (known(&h, &write(&a, "a")), known(&h, &write(&b, "b")));
    ok(&h, "POST /api/files/trash", &[], &json!({"refs": [x, y]}));
    assert_eq!(
        call(&h, "POST /api/files/empty", &[], &json!({"refs": [x]})).0,
        400
    );
    ok(
        &h,
        "POST /api/files/empty",
        &[],
        &json!({"refs": [x], "confirm": true}),
    );
    assert_eq!(
        one(
            &h,
            &format!("SELECT count(*) FROM resources WHERE id = {}", &x[1..])
        ),
        "0"
    );
    ok(&h, "POST /api/files/restore", &[], &json!({"refs": [y]}));
    assert!(b.exists() && !a.exists());
    // after thirty days, by itself
    ok(&h, "POST /api/files/trash", &[], &json!({"refs": [y]}));
    assert_eq!(trash::sweep(&h.st).unwrap(), 0);
    run(
        &h.st,
        "UPDATE files_trash_entries SET at = at - 31 * 86400",
        &[],
    );
    assert_eq!(trash::sweep(&h.st).unwrap(), 1);
    assert_eq!(one(&h, "SELECT count(*) FROM files_trash"), "0");
}

#[test]
fn a_replaced_file_keeps_its_id_and_its_earlier_versions() {
    let h = home();
    let p = write(&h.docs.join("cv.pdf"), "first");
    let x = known(&h, &p);
    let r = roots::roots(&h.api, &h.st).unwrap();
    versions::replace(
        &h.st,
        &r,
        &p.to_string_lossy(),
        &write(&h.docs.join(".new"), "second!"),
    )
    .unwrap();
    assert_eq!(read(&p), "second!");
    assert_eq!(known(&h, &p), x);
    ok(
        &h,
        "POST /api/files/rename",
        &[],
        &json!({"path": p, "name": "cv 2026"}),
    );
    let p = h.docs.join("cv 2026.pdf");
    let v = ok(
        &h,
        "GET /api/files/one",
        &[("path", &p.to_string_lossy())],
        &json!({}),
    );
    assert_eq!(v["versions"].as_array().unwrap().len(), 1, "{v}");
    let by_ref = ok(
        &h,
        "GET /api/files/one",
        &[("ref", &p.to_string_lossy())],
        &json!({}),
    );
    assert_eq!(by_ref, v, "its path does as its ref");
    let id = v["versions"][0]["id"].as_str().unwrap();
    ok(
        &h,
        "POST /api/files/versions/{version}/restore",
        &[("version", id)],
        &json!({}),
    );
    assert_eq!(read(&p), "first");
    let l = versions::list(&h.st, &p).unwrap();
    assert_eq!(l.len(), 1);
    let kept = versions::file_of(&h.st, l[0]["id"].as_str().unwrap())
        .unwrap()
        .0;
    assert_eq!(read(&kept), "second!");
    ok(
        &h,
        "DELETE /api/files/versions/{version}",
        &[("version", l[0]["id"].as_str().unwrap())],
        &json!({}),
    );
    assert!(!kept.exists() && p.exists());
}

#[test]
fn what_cannot_be_done_changes_nothing() {
    let h = home();
    let (a, b) = (
        write(&h.docs.join("a.txt"), "a"),
        write(&h.docs.join("b.txt"), "b"),
    );
    let (code, v) = call(
        &h,
        "POST /api/files/rename",
        &[],
        &json!({"path": a, "name": "b"}),
    );
    assert_eq!(code, 400, "{v}");
    assert_eq!((read(&a), read(&b)), ("a".into(), "b".into()));
    for bad in ["", "a/b", ".x", "what?", "CON", "com1.txt", "x."] {
        assert!(change::good_name(bad).is_err(), "{bad}");
    }
    assert_eq!(
        change::good_name(" Käse 2026.pdf ").unwrap(),
        "Käse 2026.pdf"
    );
    assert_eq!(change::good_name("Comics").unwrap(), "Comics");
    // being transcribed
    let id = recording(&h, &h.docs.join("Taxes/call.mp3"));
    run(
        &h.st,
        "INSERT INTO processing(path, state, since) VALUES (?, 'transcribing', 1)",
        &[t(&h.docs.join("Taxes/call.mp3"))],
    );
    let v = ok(
        &h,
        "POST /api/files/trash",
        &[],
        &json!({"paths": [h.docs.join("Taxes")]}),
    );
    assert!(
        v["left"][0]["why"]
            .as_str()
            .unwrap()
            .contains("being transcribed")
    );
    assert!(h.docs.join("Taxes/call.mp3").exists());
    assert_ne!(
        one(
            &h,
            &format!("SELECT COALESCE(chosen, '') FROM media_class WHERE media_id = {id}")
        ),
        "trashed"
    );
}

#[test]
fn a_move_stopped_halfway_is_undone() {
    let h = home();
    let a = write(&h.docs.join("a.txt"), "a");
    crate::schema::ensure(&h.st).unwrap();
    let b = h.docs.join("Taxes/a.txt");
    std::fs::rename(&a, &b).unwrap();
    let steps = json!([[a, b]]).to_string();
    run(
        &h.st,
        "INSERT INTO files_moving(id, steps, at) VALUES ('1', ?, 1)",
        &[Py::Str(steps)],
    );
    assert_eq!(change::finish(&h.st).unwrap(), 1);
    assert!(a.exists() && !b.exists());
    assert_eq!(change::finish(&h.st).unwrap(), 0);
}

#[test]
fn a_dropped_folder_keeps_its_shape() {
    let h = home();
    let r = roots::roots(&h.api, &h.st).unwrap();
    let docs = h.docs.to_string_lossy();
    let p = change::folders_for(&r, &docs, "Trip/Day 1").unwrap();
    assert_eq!(p, h.docs.join("Trip/Day 1"));
    assert!(p.is_dir());
    assert_eq!(change::folders_for(&r, &docs, "Trip/Day 1").unwrap(), p);
    assert!(change::folders_for(&r, &docs, "../up").is_err());
}

/// What a download answers with, read to its end.
fn sent(h: &Home, q: &[(&str, &str)]) -> (Vec<(String, String)>, Vec<u8>) {
    let req = Request {
        method: "GET".into(),
        query: q
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        ..Request::default()
    };
    match crate::api::route(&h.api, "GET /api/files/download", &req) {
        Some(Ok(Reply::File { path, headers })) => (headers, std::fs::read(path).unwrap()),
        Some(Ok(Reply::Stream { headers, rx })) => {
            let rx = rx.lock().unwrap().take().unwrap();
            (headers, rx.iter().flatten().collect())
        }
        _ => panic!("not a download"),
    }
}

#[test]
fn one_file_is_saved_as_it_is_and_a_folder_as_a_zip() {
    let h = home();
    let bill = h.docs.join("Taxes/bill.txt");
    std::fs::write(&bill, "forty").unwrap();
    std::fs::write(h.docs.join("Taxes/.hidden"), "no").unwrap();
    std::fs::write(h.docs.join("list.txt"), "x".repeat(700_000)).unwrap();
    let (headers, body) = sent(&h, &[("path", &bill.to_string_lossy())]);
    assert_eq!(body, b"forty");
    assert!(headers[0].1.contains("bill.txt"), "{headers:?}");
    let taxes = h.docs.join("Taxes").to_string_lossy().into_owned();
    let list = h.docs.join("list.txt").to_string_lossy().into_owned();
    let (headers, body) = sent(&h, &[("path", &taxes), ("path", &list)]);
    assert!(headers[0].1.contains("Files.zip"), "{headers:?}");
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(body)).unwrap();
    let mut names: Vec<String> = z.file_names().map(|n| n.unwrap().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["Taxes/", "Taxes/bill.txt", "list.txt"]);
    let mut got = String::new();
    std::io::Read::read_to_string(&mut z.by_name("Taxes/bill.txt").unwrap(), &mut got).unwrap();
    assert_eq!(got, "forty");
}

/// A visit to a link: its status, headers and words (a file's are its bytes).
fn visit(
    h: &Home,
    route: &str,
    link: &str,
    q: &[(&str, &str)],
    cookie: &str,
    body: &str,
) -> (u16, Vec<(String, String)>, String) {
    let own = |l: &[(&str, &str)]| -> Vec<(String, String)> {
        l.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect()
    };
    let req = Request {
        method: route.split(' ').next().unwrap().into(),
        params: own(&[("link", link)]).into_iter().collect(),
        query: own(q),
        headers: own(&[("cookie", cookie)]),
        body: body.as_bytes().to_vec(),
        ..Request::default()
    };
    match fusion_reads::api::handle(&h.api, route, &req).unwrap() {
        Reply::Raw {
            status,
            headers,
            body,
        } => (status, headers, String::from_utf8(body).unwrap()),
        Reply::File { path, headers } => (200, headers, std::fs::read_to_string(path).unwrap()),
        Reply::Stream { headers, rx } => {
            let rx = rx.lock().unwrap().take().unwrap();
            let bytes: Vec<u8> = rx.iter().flatten().collect();
            (
                200,
                headers,
                format!(
                    "{} {}",
                    bytes.starts_with(b"PK"),
                    String::from_utf8_lossy(&bytes)
                ),
            )
        }
        _ => panic!("an answer of another kind"),
    }
}

const OPEN: &str = "GET /s/{link}";
const SAVE: &str = "GET /s/{link}/file";
const PIECES: &str = "GET /s/{link}/stream/{part}";

#[test]
fn a_link_opens_one_thing_and_nothing_beside_it() {
    let h = home();
    let (taxes, secret) = (h.docs.join("Taxes"), h.docs.join("secret.txt"));
    std::fs::write(taxes.join("2026 <b>.txt"), "the return").unwrap();
    std::fs::write(taxes.join(".hidden"), "no").unwrap();
    std::fs::write(taxes.join("page.html"), "<script>1</script>").unwrap();
    std::fs::write(taxes.join("walk.mkv"), "a video").unwrap();
    std::fs::write(taxes.join("short.mp4"), "a video").unwrap();
    std::fs::write(&secret, "not shared").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&secret, taxes.join("way out")).unwrap();
        std::os::unix::fs::symlink(&h.docs, taxes.join("up")).unwrap();
    }
    let v = ok(
        &h,
        "POST /api/files/share",
        &[],
        &json!({"path": taxes, "days": 7}),
    );
    let id = v["made"]["id"].as_str().unwrap().to_string();
    assert!(
        crate::links::is_visit(&format!("/s/{id}"))
            && crate::links::is_visit(&format!("/s/{id}/file"))
            && crate::links::is_visit(&format!("/s/{id}/stream/480-1.ts"))
    );
    for p in [
        "/s/",
        "/s/abc",
        "/s",
        &format!("/s/{id}/other"),
        &format!("/s/{id}/file/x"),
        &format!("/s/{id}/stream/"),
        &format!("/s/{id}/stream/a/b"),
        &format!("/s/{}", id.to_uppercase()),
    ] {
        assert!(!crate::links::is_visit(p), "{p}");
    }
    let (code, headers, page) = visit(&h, OPEN, &id, &[], "", "");
    assert_eq!(code, 200);
    assert!(
        page.contains("2026 &lt;b&gt;.txt") && !page.contains("<b>.txt"),
        "{page}"
    );
    assert!(!page.contains(".hidden") && !page.contains("way out") && !page.contains("secret"));
    assert!(
        !page.contains(&*h.dir.to_string_lossy()),
        "where it is on the computer is told"
    );
    assert!(
        headers
            .iter()
            .any(|(k, v)| k == "Referrer-Policy" && v == "no-referrer")
    );
    assert_eq!(
        visit(&h, SAVE, &id, &[("p", "2026 <b>.txt")], "", "").2,
        "the return"
    );
    for p in [
        "../secret.txt",
        "..",
        ".hidden",
        "way out",
        "up/secret.txt",
        "../Taxes/page.html",
        "/etc/passwd",
        "C:\\x",
        "nothing",
    ] {
        assert_eq!(visit(&h, SAVE, &id, &[("p", p)], "", "").0, 404, "{p}");
        assert_eq!(visit(&h, OPEN, &id, &[("p", p)], "", "").0, 404, "{p}");
        assert_eq!(visit(&h, PIECES, &id, &[("p", p)], "", "").0, 404, "{p}");
    }
    // a video no browser plays comes in pieces, a small one that plays as it is; nothing else has pieces
    let (_, _, page) = visit(&h, OPEN, &id, &[("p", "walk.mkv")], "", "");
    assert!(
        page.contains(&format!("/s/{id}/stream/index.m3u8?p=walk.mkv"))
            && !page.contains("<script"),
        "{page}"
    );
    let (_, _, page) = visit(&h, OPEN, &id, &[("p", "short.mp4")], "", "");
    assert!(
        page.contains("<video") && !page.contains("/stream/"),
        "{page}"
    );
    for p in ["", "page.html", "2026 <b>.txt"] {
        assert_eq!(visit(&h, PIECES, &id, &[("p", p)], "", "").0, 404, "{p}");
    }
    // a page never runs here, however it's asked for
    let (_, headers, _) = visit(&h, SAVE, &id, &[("p", "page.html"), ("look", "1")], "", "");
    assert!(
        headers
            .iter()
            .any(|(k, v)| k == "Content-Disposition" && v.starts_with("attachment"))
    );
    let (_, _, zip) = visit(&h, SAVE, &id, &[], "", "");
    assert!(
        zip.starts_with("true")
            && zip.contains("the return")
            && !zip.contains("not shared")
            && !zip.contains(".hidden")
    );
    // moved, it still opens; in the trash it doesn't, and back out of it does
    let v = ok(
        &h,
        "POST /api/files/rename",
        &[],
        &json!({"path": taxes, "name": "Tax"}),
    );
    assert!(visit(&h, OPEN, &id, &[], "", "").2.contains("<h1>Tax</h1>"));
    let v = ok(
        &h,
        "POST /api/files/trash",
        &[],
        &json!({"paths": [v["path"]]}),
    );
    assert_eq!(visit(&h, OPEN, &id, &[], "", "").0, 404);
    assert_eq!(
        ok(&h, "GET /api/files/shared", &[], &json!({}))["links"][0]["there"],
        false
    );
    ok(
        &h,
        "POST /api/files/restore",
        &[],
        &json!({"entries": v["entries"]}),
    );
    let l = &ok(&h, "GET /api/files/shared", &[], &json!({}))["links"][0];
    assert_eq!((&l["there"], &l["opened"]), (&json!(true), &json!(4)));
    ok(
        &h,
        "DELETE /api/files/share/{link}",
        &[("link", &id)],
        &json!({}),
    );
    assert_eq!(visit(&h, OPEN, &id, &[], "", "").0, 404);
}

#[test]
fn a_link_ends_and_asks_for_its_password() {
    let h = home();
    let f = h.docs.join("plan.txt");
    std::fs::write(&f, "the plan").unwrap();
    let v = ok(
        &h,
        "POST /api/files/share",
        &[],
        &json!({"path": f, "days": 1, "password": "rose garden"}),
    );
    let id = v["made"]["id"].as_str().unwrap().to_string();
    assert_eq!(v["made"]["password"], true);
    assert!(
        !v.to_string().contains("argon2")
            && !one(&h, "SELECT password FROM files_links").contains("rose")
    );
    let (_, _, page) = visit(&h, OPEN, &id, &[], "", "");
    assert!(
        page.contains("password") && !page.contains("plan.txt"),
        "its name is told before the password"
    );
    assert!(!visit(&h, SAVE, &id, &[], "", "").2.contains("the plan"));
    assert!(
        visit(&h, PIECES, &id, &[], "", "").2.contains("password"),
        "its password is asked for first"
    );
    let (code, headers, _) = visit(&h, "POST /s/{link}", &id, &[], "", "password=rose+garden");
    assert_eq!(code, 303);
    let cookie = headers
        .iter()
        .find(|(k, _)| k == "Set-Cookie")
        .unwrap()
        .1
        .split(';')
        .next()
        .unwrap()
        .to_string();
    assert_eq!(visit(&h, SAVE, &id, &[], &cookie, "").2, "the plan");
    assert!(
        !visit(&h, SAVE, &id, &[], "fusion_link=0", "")
            .2
            .contains("the plan")
    );
    // guessing stops, the right one too until the minute is over
    for _ in 0..10 {
        assert_eq!(
            visit(&h, "POST /s/{link}", &id, &[], "", "password=x").0,
            403
        );
    }
    assert_eq!(
        visit(&h, "POST /s/{link}", &id, &[], "", "password=rose+garden").0,
        429
    );
    // its day passes
    run(&h.st, "UPDATE files_links SET until = 5", &[]);
    assert_eq!(visit(&h, SAVE, &id, &[], &cookie, "").0, 404);
    assert_eq!(
        ok(&h, "GET /api/files/shared", &[], &json!({}))["links"],
        json!([])
    );
    assert_eq!(
        call(
            &h,
            "POST /api/files/share",
            &[],
            &json!({"path": f, "days": 9999})
        )
        .0,
        400
    );
}

#[test]
fn what_a_phone_sent_is_in_a_folder_of_its_own_and_moves_out_of_it() {
    let h = home();
    let sent = h.dir.join("home/from-devices/2026-12-29");
    let names = |h: &Home| -> Vec<String> {
        let r = roots::roots(&h.api, &h.st).unwrap();
        r.all.iter().map(|r| r.name.clone()).collect()
    };
    assert_eq!(names(&h), ["My files", "Papers"]);
    std::fs::create_dir_all(&sent).unwrap();
    std::fs::write(sent.join("tides.txt"), "High water at six.").unwrap();
    assert_eq!(names(&h), ["My files", "From your devices", "Papers"]);
    let r = roots::roots(&h.api, &h.st).unwrap();
    let to = r.folder(&h.docs.join("Taxes").to_string_lossy()).unwrap();
    let at = change::move_to(&h.st, &r, &sent.join("tides.txt").to_string_lossy(), &to).unwrap();
    assert_eq!(at, h.docs.join("Taxes/tides.txt"));
    assert!(at.is_file() && !sent.join("tides.txt").exists());
}
