//! Screen capture (SC): settings checked and saved, the grabber per OS, the front app read from the OS's tools'
//! output, exclusion, and a recorder over ffmpeg's test picture: files made and handed on, an excluded app stopping
//! and restarting it, pause and resume, off, old files swept (and only its own).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde_json::json;

use super::*;

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dir(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!(
        "fusion-capture-{name}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos())
    ));
    let _ = std::fs::create_dir_all(&d);
    Dir(d)
}

#[test]
fn settings_checked_saved_and_read_back() {
    let d = dir("settings");
    let s = Settings::load(&d.0);
    assert_eq!(s, Settings::default());
    assert!(!s.on, "off until the owner turns it on");
    assert!(s.exclude_apps.iter().any(|a| a == "1Password"));
    let s2 = s
        .patched(&json!({"fps": 2, "audio": true, "keep_days": 7, "exclude_apps": ["Signal", " ", "Bank"],
                         "folder": "~/rec", "display": 1}))
        .expect("good settings");
    assert_eq!(
        (s2.fps, s2.audio, s2.keep_days, s2.display),
        (2.0, true, 7, Some(1))
    );
    assert_eq!(s2.exclude_apps, ["Signal", "Bank"]);
    s2.save(&d.0).expect("saved");
    assert_eq!(Settings::load(&d.0), s2);
    for bad in [
        json!({"fps": 100}),
        json!({"segment_min": 0}),
        json!({"keep_days": -1}),
        json!({"on": "yes"}),
        json!({"source": "testsrc"}),
        json!({"colour": 1}),
        json!([1]),
    ] {
        assert!(s.patched(&bad).is_err(), "{bad}");
    }
    assert_eq!(s.folder_in(&d.0), d.0.join("capture").join("screen"));
    let abs = s.patched(&json!({"folder": "/x/y"})).expect("a folder");
    assert_eq!(abs.folder_in(&d.0), PathBuf::from("/x/y"));
}

#[test]
fn the_grabber_per_computer() {
    let s = Settings::default();
    let out = Path::new("/c/screen.mkv");
    let mac = ffmpeg_args(&s, "macos", true, 300.0, out);
    let at = |a: &[String], k: &str| a.iter().position(|x| x == k).map(|i| a[i + 1].clone());
    assert_eq!(at(&mac, "-f").as_deref(), Some("avfoundation"));
    assert_eq!(at(&mac, "-i").as_deref(), Some("Capture screen 0:none"));
    assert_eq!(at(&mac, "-framerate").as_deref(), Some("1"));
    assert_eq!(at(&mac, "-t").as_deref(), Some("300"));
    assert_eq!(at(&mac, "-c:v").as_deref(), Some("libx264"));
    assert!(mac.contains(&"-an".to_string()));
    assert_eq!(mac.last().map(String::as_str), Some("/c/screen.mkv"));

    let meeting = s
        .patched(&json!({"audio": true, "display": 1}))
        .expect("ok");
    let mac = ffmpeg_args(&meeting, "macos", false, 60.0, out);
    assert_eq!(at(&mac, "-i").as_deref(), Some("Capture screen 1:default"));
    assert_eq!(at(&mac, "-c:v").as_deref(), Some("mjpeg"));
    assert_eq!(at(&mac, "-c:a").as_deref(), Some("aac"));

    let lin = ffmpeg_args(&meeting, "linux", true, 60.0, out);
    assert_eq!(at(&lin, "-f").as_deref(), Some("x11grab"));
    assert_eq!(at(&lin, "-i").as_deref(), Some(":1"));
    assert!(
        lin.windows(4)
            .any(|w| w == ["-f", "pulse", "-i", "default"])
    );

    let win = ffmpeg_args(&meeting, "windows", true, 60.0, out);
    assert_eq!(at(&win, "-f").as_deref(), Some("gdigrab"));
    assert!(
        win.contains(&"-an".to_string()),
        "no microphone on Windows yet"
    );

    let test = s
        .patched(&json!({"source": "lavfi:testsrc2=size=320x240:rate=2"}))
        .expect("ok");
    let a = ffmpeg_args(&test, "macos", true, 5.0, out);
    assert_eq!(
        &a[5..10],
        ["-re", "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=2"]
    );
}

#[test]
fn the_front_app_and_exclusion() {
    assert_eq!(
        lsappinfo_value("\"LSDisplayName\"=\"1Password 7\"\n").as_deref(),
        Some("1Password 7")
    );
    assert_eq!(lsappinfo_value("\"name\"=[ NULL ]"), None);
    let f = xprop_front(
        "WM_CLASS(STRING) = \"navigator\", \"firefox\"\n_NET_WM_NAME(UTF8_STRING) = \"Mozilla Firefox Private Browsing\"\n",
    );
    assert_eq!(
        f,
        Front {
            app: "firefox".into(),
            title: "Mozilla Firefox Private Browsing".into()
        }
    );
    let s = Settings::default();
    assert!(
        s.excludes(&f)
            .is_some_and(|w| w.contains("Private Browsing"))
    );
    let pw = Front {
        app: "1password".into(),
        title: String::new(),
    };
    assert_eq!(s.excludes(&pw).as_deref(), Some("1Password"));
    let code = Front {
        app: "Code".into(),
        title: "main.rs - Fusion".into(),
    };
    assert_eq!(s.excludes(&code), None);
    assert!(
        explain("[AVFoundation indev] Not authorized to capture screen")
            .contains("Screen Recording")
    );
    assert!(explain("Cannot open display :0").contains("X11"));
}

#[test]
fn file_names_sort_by_time() {
    let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_733_300_000);
    let (day, name) = file_name(t, "mkv");
    assert_eq!(day, "2024-12-04");
    assert_eq!(name, "screen-20241204-081320.mkv");
    assert_eq!(file_name(t, "mp4").1, "screen-20241204-081320.mp4");
}

#[test]
fn private_windows_cut_out_and_the_engine() {
    let s = Settings::default();
    assert_eq!((s.engine.as_str(), s.system_audio), ("auto", false));
    let w = |id, app: &str, title: &str| Window {
        id,
        app: app.into(),
        title: title.into(),
    };
    let windows = [
        w(9, "1Password", "Vault"),
        w(3, "Safari", "Bank - Private Browsing"),
        w(4, "Safari", "News"),
        w(5, "1Password", "Settings"),
        w(7, "Notes", ""),
    ];
    let (ids, why) = left_out(&s, &windows);
    assert_eq!(ids, [3, 5, 9], "only the private ones, sorted");
    assert_eq!(
        why,
        ["1Password", "a window titled with \"Private Browsing\""],
        "each said once"
    );
    let none = s
        .patched(&json!({"exclude_apps": [], "exclude_titles": []}))
        .expect("ok");
    assert_eq!(left_out(&none, &windows), (vec![], vec![]));
    // ScreenCaptureKit only on a Mac that has it, with no source of the owner's own and not turned off
    assert!(uses_sck(&s, "macos", true));
    assert!(!uses_sck(&s, "macos", false), "older Macs keep ffmpeg");
    assert!(!uses_sck(&s, "linux", true));
    let ff = s.patched(&json!({"engine": "ffmpeg"})).expect("ok");
    assert!(!uses_sck(&ff, "macos", true));
    let src = s.patched(&json!({"source": "lavfi:testsrc2"})).expect("ok");
    assert!(!uses_sck(&src, "macos", true));
    assert!(s.patched(&json!({"engine": "gstreamer"})).is_err());
    assert!(s.patched(&json!({"system_audio": "yes"})).is_err());
    // sound: the computer's own only through ScreenCaptureKit
    let sys = s.patched(&json!({"system_audio": true})).expect("ok");
    assert!(has_sound(&sys, "macos", true));
    assert!(!has_sound(&sys, "macos", false), "ffmpeg can't record it");
    assert!(!has_sound(&s, "macos", true));
    let mic = s.patched(&json!({"audio": true})).expect("ok");
    assert!(has_sound(&mic, "macos", true) && has_sound(&mic, "macos", false));
    let v = sys.to_json();
    assert_eq!(
        (v["system_audio"].clone(), v["engine"].clone()),
        (json!(true), json!("auto"))
    );
    assert!(
        explain("The user declined TCCs for application, window, display capture")
            .contains("Screen Recording")
    );
}

fn ffmpeg() -> Option<String> {
    fusion_reads::tools::find("ffmpeg", "")
}

fn wait_until(what: &str, secs: u64, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(secs), "waited for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn records_files_and_stops_for_what_the_owner_says() {
    let Some(ff) = ffmpeg() else {
        eprintln!("no ffmpeg here: skipped");
        return;
    };
    let d = dir("record");
    // 6-second files of ffmpeg's test picture
    Settings::default()
        .patched(&json!({"on": true, "segment_min": 0.1, "fps": 2,
                         "source": "lavfi:testsrc2=size=320x240:rate=2"}))
        .expect("ok")
        .save(&d.0)
        .expect("saved");
    let secret = Arc::new(AtomicBool::new(false));
    let s2 = secret.clone();
    let front: Frontmost = Arc::new(move || {
        Some(Front {
            app: if s2.load(Ordering::SeqCst) {
                "Bitwarden"
            } else {
                "Code"
            }
            .into(),
            title: String::new(),
        })
    });
    let handed: Arc<Mutex<Vec<PathBuf>>> = Arc::new(Mutex::new(Vec::new()));
    let h2 = handed.clone();
    let r = Recorder::new(
        &d.0,
        &ff,
        front,
        Arc::new(move |p: &Path, sound| {
            assert!(!sound, "the test picture has no sound");
            h2.lock().expect("lock").push(p.to_path_buf());
        }),
    );
    let me = r.clone();
    let thread = std::thread::spawn(move || me.run());

    // recording; a file finished after its length and handed on
    wait_until("recording", 10, || {
        matches!(r.state(), State::Recording { .. })
    });
    wait_until("a whole file", 20, || {
        !handed.lock().expect("lock").is_empty()
    });
    let first = handed.lock().expect("lock")[0].clone();
    assert!(first.starts_with(d.0.join("capture/screen")));
    assert!(std::fs::metadata(&first).map_or(0, |m| m.len()) > 0);

    // a password manager comes to the front: the file is closed, handed on, nothing recorded until it goes
    wait_until("recording again", 10, || {
        matches!(r.state(), State::Recording { .. })
    });
    std::thread::sleep(Duration::from_millis(1500));
    let before = handed.lock().expect("lock").len();
    secret.store(true, Ordering::SeqCst);
    wait_until("excluded", 15, || {
        r.state() == State::Excluded("Bitwarden".into())
    });
    wait_until("the cut file handed on", 15, || {
        handed.lock().expect("lock").len() == before + 1
    });
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(r.state(), State::Excluded("Bitwarden".into()));
    assert_eq!(
        handed.lock().expect("lock").len(),
        before + 1,
        "nothing while it's in front"
    );
    secret.store(false, Ordering::SeqCst);
    wait_until("recording after it went", 10, || {
        matches!(r.state(), State::Recording { .. })
    });

    // paused for a while, resumed
    r.pause(Some(10.0));
    wait_until("paused", 15, || {
        matches!(r.state(), State::Paused { until: Some(_) })
    });
    r.resume();
    wait_until("resumed", 10, || {
        matches!(r.state(), State::Recording { .. })
    });

    // off
    let off = r.settings().patched(&json!({"on": false})).expect("ok");
    r.set(off).expect("saved");
    wait_until("off", 15, || r.state() == State::Off);
    assert!(!Settings::load(&d.0).on);
    r.stop();
    let _ = thread.join();
    assert_eq!(
        r.made.lock().expect("lock").len(),
        handed.lock().expect("lock").len()
    );
}

#[test]
fn old_files_swept_and_only_its_own() {
    let d = dir("sweep");
    let r = Recorder::new(&d.0, "", Arc::new(|| None), Arc::new(|_: &Path, _| {}));
    let day = d.0.join("capture/screen/2020-01-01");
    std::fs::create_dir_all(&day).expect("made");
    let old = day.join("screen-20200101-000000.mkv");
    let old_mac = day.join("screen-20200101-000500.mp4");
    let mine_not = day.join("notes.txt");
    std::fs::write(&old, b"x").expect("w");
    std::fs::write(&old_mac, b"x").expect("w");
    std::fs::write(&mine_not, b"x").expect("w");
    let long_ago = SystemTime::now() - Duration::from_secs(40 * 86400);
    for p in [&old, &old_mac, &mine_not] {
        std::fs::File::options()
            .write(true)
            .open(p)
            .and_then(|f| f.set_modified(long_ago))
            .expect("dated");
    }
    let today = d.0.join("capture/screen/2099-01-01");
    std::fs::create_dir_all(&today).expect("made");
    let new = today.join("screen-20990101-000000.mkv");
    std::fs::write(&new, b"x").expect("w");

    assert_eq!(r.sweep(true), 2);
    assert!(!old.exists() && !old_mac.exists() && mine_not.exists() && new.exists());
    // kept forever when keep_days is 0
    std::fs::write(&old, b"x").expect("w");
    std::fs::File::options()
        .write(true)
        .open(&old)
        .and_then(|f| f.set_modified(long_ago))
        .expect("dated");
    r.set(r.settings().patched(&json!({"keep_days": 0})).expect("ok"))
        .expect("saved");
    assert_eq!(r.sweep(true), 0);
    assert!(old.exists());
}

#[test]
fn the_routes() {
    let d = dir("routes");
    let r = Recorder::new(&d.0, "", Arc::new(|| None), Arc::new(|_: &Path, _| {}));
    let req = |body: &str| Request {
        body: body.as_bytes().to_vec(),
        ..Request::default()
    };
    let get = |reply: Reply| match reply {
        Reply::Json { body, .. } => pycompat::to_json(&body),
        _ => json!(null),
    };
    let v = get(answer(&r, "GET /api/capture", &req("")).expect("ok"));
    assert_eq!(v["settings"]["on"], json!(false));
    assert_eq!(v["status"]["state"], json!("off"));
    let v = get(answer(&r, "POST /api/capture/start", &req("{\"audio\": true}")).expect("ok"));
    assert_eq!(
        (v["settings"]["on"].clone(), v["settings"]["audio"].clone()),
        (json!(true), json!(true))
    );
    assert!(Settings::load(&d.0).on, "saved");
    answer(&r, "POST /api/capture/pause", &req("{\"minutes\": 15}")).expect("ok");
    assert!(matches!(
        r.hold(false),
        Some(State::Paused { until: Some(_) })
    ));
    assert!(answer(&r, "POST /api/capture/pause", &req("{\"minutes\": -1}")).is_err());
    answer(&r, "POST /api/capture/resume", &req("")).expect("ok");
    assert_eq!(r.hold(false), None);
    let v = get(answer(&r, "PUT /api/capture", &req("{\"keep_days\": 3}")).expect("ok"));
    assert_eq!(v["settings"]["keep_days"], json!(3));
    assert!(answer(&r, "PUT /api/capture", &req("{\"fps\": 0}")).is_err());
    let v = get(answer(&r, "POST /api/capture/stop", &req("")).expect("ok"));
    assert_eq!(v["settings"]["on"], json!(false));
}
