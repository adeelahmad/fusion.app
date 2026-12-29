//! Invented pictures only, in a copy of the fixture's catalogue.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Once, PoisonError};

use fusion_catalogue::Store;
use fusion_images::image::{DynamicImage, Rgb, RgbImage};
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use serde_json::{Value, json};

use crate::edit::Edit;
use crate::when;

struct Home {
    dir: PathBuf,
    api: Arc<Api>,
    st: Arc<Store>,
    // (what's read is kept once for the whole process, so one home at a time)
    _one: MutexGuard<'static, ()>,
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

static N: AtomicU32 = AtomicU32::new(0);
static SET_UP: Once = Once::new();
static ONE: Mutex<()> = Mutex::new(());

fn home() -> Home {
    let one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    SET_UP.call_once(|| {
        fusion_reads::api::add_handler(crate::api::route);
        crate::register();
    });
    let dir = std::env::temp_dir().join(format!(
        "fusion-gallery-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let fx = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home"));
    for f in ["pytts.db", "config.yml"] {
        std::fs::copy(fx.join(f), home.join(f)).unwrap();
    }
    let mut env = fusion_config::Env::default();
    env.set("HOME", &dir.to_string_lossy());
    env.set("PYTTS_HOME", &home.to_string_lossy());
    env.set("PYTTS_CACHE", &dir.join("cache").to_string_lossy());
    env.set("PYTTS_PYTHON", "/nonexistent/python");
    let api = Arc::new(Api::new(env, None, None));
    let st = api.store().unwrap();
    fusion_resources::schema::ensure(&st).unwrap();
    run(&st, "UPDATE media SET has_video = 0");
    Home {
        dir,
        api,
        st,
        _one: one,
    }
}

fn run(st: &Store, sql: &str) {
    st.with(|db| {
        db.execute(sql, &[])?;
        db.commit()
    })
    .unwrap();
}

impl Home {
    /// A picture on disk and in the catalogue; its ref. `dated`: local time, or NULL.
    fn photo(&self, name: &str, dated: Option<&str>) -> String {
        let p = self.dir.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        // left half red, right half blue, wider than high
        let img = RgbImage::from_fn(400, 200, |x, _| {
            if x < 200 {
                Rgb([200, 30, 30])
            } else {
                Rgb([30, 30, 200])
            }
        });
        DynamicImage::ImageRgb8(img).save(&p).unwrap();
        let file = p.file_name().unwrap().to_string_lossy();
        let when = dated.map_or("NULL".into(), |d| format!("strftime('%s', '{d}', 'utc')"));
        run(
            &self.st,
            &format!(
                "INSERT INTO resources(uid, kind, path, name, width, height, size, mtime_ns, dated, first_seen, updated) \
                 VALUES (lower(hex(randomblob(8))), 'image', '{}', '{file}', 400, 200, 1, \
                 strftime('%s', '2020-01-01 08:00:00', 'utc') * 1000000000, {when}, 1, {})",
                p.display(),
                N.fetch_add(1, Ordering::SeqCst)
            ),
        );
        let id = db::scalar(&self.st, "SELECT MAX(id) FROM resources", &[]).unwrap();
        crate::index::stale();
        format!("x{}", id.to_str())
    }

    fn ask(&self, route: &str, param: &str, query: &str, body: Value) -> Reply {
        let mut req = Request {
            method: route.split(' ').next().unwrap().into(),
            body: serde_json::to_vec(&body).unwrap(),
            query: query
                .split('&')
                .filter_map(|p| p.split_once('='))
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            ..Request::default()
        };
        req.params.insert("ref".into(), param.into());
        match fusion_reads::api::handle(&self.api, route, &req) {
            Ok(r) => r,
            Err(e) => fusion_reads::api::failure(&e, ""),
        }
    }

    fn get(&self, path: &str, query: &str) -> Value {
        json_of(&self.ask(&format!("GET /api/gallery{path}"), "", query, Value::Null))
    }

    /// The refs of a choice, in order.
    fn refs(&self, query: &str) -> Vec<String> {
        self.get("/items", query)["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["r"].as_str().unwrap().to_string())
            .collect()
    }
}

fn json_of(r: &Reply) -> Value {
    serde_json::from_slice(&r.bytes()).unwrap()
}

fn picture_of(r: &Reply) -> RgbImage {
    assert_eq!(r.status(), 200, "{}", String::from_utf8_lossy(&r.bytes()));
    fusion_images::image::load_from_memory(&r.bytes())
        .unwrap()
        .to_rgb8()
}

#[test]
fn a_name_says_the_day() {
    for (name, want) in [
        ("IMG-20240712-WA0003.jpg", Some(20240712120000)),
        ("PXL_20230105_101112345.jpg", Some(20230105101112)),
        ("IMG_20190228_235959.jpg", Some(20190228235959)),
        (
            "Screenshot 2024-05-06 at 12.13.14.png",
            Some(20240506121314),
        ),
        (
            "Screenshot 2024-05-06 at 1.13.14 PM.png",
            Some(20240506120000),
        ),
        ("20210304153000.jpg", Some(20210304153000)),
        ("signal-2022-08-09-101112.jpeg", Some(20220809101112)),
        ("IMG_1234.JPG", None),
        ("20241399_nope.jpg", None),
        ("20230229.jpg", None),
        ("invoice 12345678.png", None),
        ("", None),
    ] {
        assert_eq!(when::in_name(name), want, "{name}");
    }
    assert!(when::screenshot("Screenshot_20240101.png"));
    assert!(!when::screenshot("beach.jpg"));
}

#[test]
fn photos_come_by_the_day_they_were_taken() {
    let h = home();
    let beach = h.photo("beach.jpg", Some("2024-07-12 15:30:00"));
    let chat = h.photo("IMG-20240712-WA0003.jpg", None);
    let plain = h.photo("plain.png", None);
    let shot = h.photo("Screenshot 2024-05-06 at 12.13.14.png", None);
    let all = h.get("", "");
    assert_eq!(
        all["days"],
        json!([[20240712, 2], [20240506, 1], [20200101, 1]])
    );
    assert_eq!(
        (all["photos"].as_i64(), all["any"].as_bool()),
        (Some(4), Some(true))
    );
    assert_eq!(h.refs(""), [&*beach, &chat, &shot, &plain]);
    assert_eq!(h.refs("kind=photo"), [&*beach, &chat, &plain]);
    assert_eq!(h.refs("kind=screenshot"), [&*shot]);
    assert_eq!(h.refs("from=20240501&to=20240531"), [&*shot]);
    assert_eq!(h.refs("offset=1&limit=2"), [&*chat, &shot]);
    assert_eq!(h.get("/items", &format!("limit=1&find={shot}"))["at"], 2);
    // a search's answers, in its own order; what isn't there is left out
    let of = h.ask(
        "POST /api/gallery/of",
        "",
        "",
        json!({"refs": [plain, beach, "x999999", plain]}),
    );
    assert_eq!(json_of(&of)["total"], 2);
    assert_eq!(json_of(&of)["items"][0]["r"], json!(plain));
    assert_eq!(
        h.ask("POST /api/gallery/of", "", "", json!({"refs": ["?"]}))
            .status(),
        400
    );
}

#[test]
fn what_is_put_away_leaves_the_days_and_stays_in_its_album() {
    let h = home();
    let a = h.photo("a.jpg", Some("2024-07-12 15:30:00"));
    let b = h.photo("b.jpg", Some("2024-07-13 15:30:00"));
    run(
        &h.st,
        "INSERT INTO collections(name, created, updated) VALUES ('Lake', 1, 1)",
    );
    run(
        &h.st,
        &format!(
            "INSERT INTO collection_resources(collection_id, resource_id, how, at) SELECT MAX(id), {}, 'added', 1 FROM \
             collections",
            &a[1..]
        ),
    );
    let album = db::scalar(&h.st, "SELECT MAX(id) FROM collections", &[])
        .unwrap()
        .to_str();
    let r = h.ask(
        "POST /api/gallery/archive",
        "",
        "",
        json!({"refs": [a], "on": true}),
    );
    assert_eq!(json_of(&r)["done"], json!([a]));
    assert_eq!(h.refs(""), [&*b]);
    assert_eq!(h.refs("archived=1"), [&*a]);
    assert_eq!(h.refs(&format!("album={album}")), [&*a]);
    let e = h.get("/explore", "");
    assert_eq!(e["archived"], 1);
    assert_eq!(e["albums"][0]["name"], "Lake");
    assert_eq!(e["albums"][0]["count"], 1);
    h.ask(
        "POST /api/gallery/archive",
        "",
        "",
        json!({"refs": [a], "on": false}),
    );
    assert_eq!(h.refs(""), [&*b, &a]);
}

#[test]
fn this_day_in_earlier_years() {
    let h = home();
    let old = h.photo("old.jpg", Some("2021-12-29 10:00:00"));
    h.photo("other.jpg", Some("2021-12-28 10:00:00"));
    h.photo("today.jpg", Some("2024-12-29 10:00:00"));
    h.photo("Screenshot 2022-12-29 at 12.13.14.png", None);
    let m = h.get("/memories", "day=20241229");
    assert_eq!(m["years"].as_array().unwrap().len(), 1);
    assert_eq!(m["years"][0]["ago"], 3);
    assert_eq!(m["years"][0]["day"], 20211229);
    assert_eq!(m["years"][0]["cover"]["r"], json!(old));
}

#[test]
fn places_and_people_have_names() {
    let h = home();
    let a = h.photo("canal.jpg", Some("2024-07-12 15:30:00"));
    let sea = h.photo("sea.jpg", Some("2024-07-13 15:30:00"));
    run(
        &h.st,
        &format!(
            "UPDATE resources SET lat = 52.37, lon = 4.89 WHERE id = {}",
            &a[1..]
        ),
    );
    run(&h.st, "INSERT INTO voices(name, auto) VALUES ('John', 0)");
    run(
        &h.st,
        &format!(
            "INSERT INTO resource_people(resource_id, voice_id) SELECT {}, id FROM voices WHERE name = 'John'",
            &sea[1..]
        ),
    );
    crate::index::stale();
    let e = h.get("/explore", "");
    assert_eq!(e["places"][0]["name"], "Amsterdam, The Netherlands");
    let place = e["places"][0]["key"].as_str().unwrap();
    assert_eq!(h.refs(&format!("place={place}")), [&*a]);
    assert_eq!(e["people"][0]["name"], "John");
    assert_eq!(h.refs("person=john"), [&*sea]);
    assert_eq!(
        h.ask("GET /api/gallery/items", "", "person=Nobody", Value::Null)
            .status(),
        404
    );
    let one = json_of(&h.ask("GET /api/gallery/item/{ref}", &a, "", Value::Null));
    assert_eq!(one["place"], "Amsterdam, The Netherlands");
}

#[test]
fn a_photo_and_its_moving_part_are_one() {
    let h = home();
    let a = h.photo("IMG_0001.jpg", Some("2024-07-12 15:30:00"));
    let clip = h.dir.join("IMG_0001.MOV");
    std::fs::write(&clip, b"a clip").unwrap();
    run(
        &h.st,
        &format!(
            "INSERT INTO media(path, name, duration, has_video, dated, tags, first_seen, updated) VALUES ('{}', \
             'IMG_0001.MOV', 2.4, 1, 1, NULL, 1, 1), ('/v/party.mp4', 'party.mp4', 62.04, 1, strftime('%s', \
             '2024-07-14 09:00:00', 'utc'), '{{\"location\": \"+52.3702+004.8952/\"}}', 1, 1)",
            clip.display()
        ),
    );
    crate::index::stale();
    let v = h.get("/items", "");
    assert_eq!(v["total"], 2, "{v}");
    assert_eq!(v["items"][0]["v"], 62.0);
    assert_eq!(v["items"][1]["r"], json!(a));
    assert!(v["items"][1]["l"].is_string());
    assert_eq!(h.get("/explore", "")["places"][0]["count"], 1);
    let moves = h.ask("GET /api/gallery/live/{ref}", &a, "", Value::Null);
    assert_eq!(moves.bytes(), b"a clip");
}

#[test]
fn small_copies_are_kept_and_follow_the_changes() {
    let h = home();
    let a = h.photo("a.jpg", Some("2024-07-12 15:30:00"));
    let small = |q: &str| h.ask("GET /api/gallery/small/{ref}", &a, q, Value::Null);
    let Reply::File { path, headers } = small("side=300&v=1") else {
        panic!("a file");
    };
    assert!(headers.iter().any(|(_, v)| v.contains("immutable")));
    let img = picture_of(&small("side=300"));
    assert_eq!(img.dimensions(), (320, 160));
    let Reply::File { path: again, .. } = small("side=300") else {
        panic!("a file");
    };
    assert_eq!(path, again);

    let before = h.get("/items", "")["items"][0]["z"].clone();
    let edit = json!({"edit": {"turn": 1, "crop": [0.0, 0.0, 1.0, 0.5]}});
    let r = h.ask("PUT /api/gallery/edit/{ref}", &a, "", edit);
    assert_eq!(json_of(&r)["ok"], true);
    assert_ne!(json_of(&r)["item"]["z"], before);
    // a quarter turn to the right puts the red half at the top, and the top half is kept
    let img = picture_of(&small("side=300"));
    assert_eq!(img.dimensions(), (200, 200));
    assert!(img.pixels().all(|p| p.0[0] > 150 && p.0[2] < 90));
    let full = h.ask("GET /api/gallery/full/{ref}", &a, "", Value::Null);
    assert_eq!(picture_of(&full).dimensions(), (200, 200));
    let first = h.ask("GET /api/gallery/full/{ref}", &a, "original=1", Value::Null);
    assert_eq!(picture_of(&first).dimensions(), (400, 200));

    h.ask("PUT /api/gallery/edit/{ref}", &a, "", json!({"edit": null}));
    assert_eq!(h.get("/items", "")["items"][0]["z"], before);
    assert_eq!(small("side=0").status(), 200);
    let gone = h.ask("GET /api/gallery/small/{ref}", "x99999", "", Value::Null);
    assert_eq!(gone.status(), 404);
}

#[test]
fn a_look_keeps_nothing() {
    let h = home();
    let a = h.photo("a.jpg", Some("2024-07-12 15:30:00"));
    let r = h.ask(
        "POST /api/gallery/look/{ref}",
        &a,
        "side=400",
        json!({"edit": {"grey": true}}),
    );
    let img = picture_of(&r);
    assert!(img.pixels().all(|p| p.0[0].abs_diff(p.0[2]) < 6));
    let one = json_of(&h.ask("GET /api/gallery/item/{ref}", &a, "", Value::Null));
    assert!(one["edit"].is_null());
    let bad = h.ask(
        "PUT /api/gallery/edit/{ref}",
        &a,
        "",
        json!({"edit": {"turn": "left"}}),
    );
    assert_eq!(bad.status(), 400);
}

fn grey(v: u8) -> DynamicImage {
    DynamicImage::ImageRgb8(RgbImage::from_pixel(120, 80, Rgb([v; 3])))
}

fn first(e: &Edit, img: DynamicImage) -> [u8; 3] {
    e.apply(img).to_rgb8().get_pixel(5, 5).0
}

#[test]
fn light_and_colour_go_the_way_they_say() {
    let e = |f: fn(&mut Edit)| {
        let mut e = Edit::default();
        f(&mut e);
        e.tidy()
    };
    assert!(e(|_| ()).nothing());
    assert!(first(&e(|e| e.light = 50.0), grey(100))[0] > 120);
    assert!(first(&e(|e| e.light = -50.0), grey(100))[0] < 80);
    // black and white stay what they are
    assert_eq!(first(&e(|e| e.light = 100.0), grey(0)), [0; 3]);
    assert_eq!(first(&e(|e| e.light = -100.0), grey(255)), [255; 3]);
    assert!(first(&e(|e| e.contrast = 80.0), grey(200))[0] > 205);
    assert!(first(&e(|e| e.contrast = 80.0), grey(50))[0] < 45);
    assert!(first(&e(|e| e.contrast = -80.0), grey(200))[0] < 195);
    let warm = first(&e(|e| e.warmth = 100.0), grey(100));
    assert!(warm[0] > warm[2], "{warm:?}");
    // numbers out of range, and ones that aren't numbers, are brought back
    let odd = e(|e| {
        e.light = f32::NAN;
        e.angle = 400.0;
        e.crop = Some([0.0, 0.0, 1.0, 1.0]);
    });
    assert_eq!((odd.light, odd.angle, odd.crop), (0.0, 45.0, None));
}

#[test]
fn straightened_pictures_have_no_empty_corners() {
    let e = Edit {
        angle: 10.0,
        ..Edit::default()
    };
    let img = e.apply(grey(200)).to_rgb8();
    assert!(img.width() < 120 && img.width() > 80);
    let shape = img.width() as f32 / img.height() as f32;
    assert!((shape - 1.5).abs() < 0.05, "{shape}");
    assert!(img.pixels().all(|p| p.0[0] > 190));
}

#[test]
fn the_oldest_copies_go_first() {
    let dir = std::env::temp_dir().join(format!("fusion-gallery-trim-{}", std::process::id()));
    let d = dir.join("320");
    std::fs::create_dir_all(&d).unwrap();
    for i in 0..5u64 {
        let f = std::fs::File::create(d.join(format!("{i}.jpg"))).unwrap();
        f.set_len(100).unwrap();
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1000 + i);
        f.set_modified(at).unwrap();
    }
    crate::small::trim(&dir, 1000, 100);
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 5);
    crate::small::trim(&dir, 400, 200);
    let mut left: Vec<_> = std::fs::read_dir(&d)
        .unwrap()
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(left, ["3.jpg", "4.jpg"]);
    std::fs::remove_dir_all(dir).unwrap();
}
