//! A whole recording with made sources: two pictures and three sounds at once, a pause, one that stops by itself, and
//! one cut off part way. Skipped without ffmpeg.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fusion_recorder::recorder::{Hooks, Recorder, Set};
use fusion_recorder::source::{Kind, Quality, Source};
use fusion_recorder::take::{Journal, Want};
use fusion_recorder::tracks;
use serde_json::{Value, json};

fn ffmpeg() -> Option<String> {
    let exe = std::env::var("FUSION_TEST_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
    let ok = Command::new(&exe).arg("-version").output();
    ok.is_ok_and(|o| o.status.success()).then_some(exe)
}

/// A flash and a beep each second of the computer's own clock, so tracks can be held against each other.
fn made() -> Vec<Source> {
    let flash = "drawbox=c=white:t=fill:enable='lt(mod(time(0),1),0.1)',realtime";
    let beep = |hz: u32| {
        format!(
            "lavfi:aevalsrc='if(lt(mod(time(0),1),0.1),0.5*sin(2*PI*{hz}*t),0)':s=48000:n=256,arealtime"
        )
    };
    let s = |id: &str, kind, name: &str, input: String| Source {
        id: id.into(),
        kind,
        name: name.into(),
        app: None,
        size: Some((640, 360)),
        usual: false,
        input: Some(input),
    };
    vec![
        s(
            "own:cam",
            Kind::Camera,
            "Made camera",
            format!("lavfi:color=black:s=640x360:r=30,{flash}"),
        ),
        s(
            "own:screen",
            Kind::Screen,
            "Made screen",
            format!("lavfi:color=black:s=1280x720:r=15,{flash}"),
        ),
        s("own:ana", Kind::Microphone, "Ana's microphone", beep(800)),
        s("own:ben", Kind::Microphone, "Ben's microphone", beep(1200)),
        s(
            "own:gone",
            Kind::Sound,
            "Unplugged",
            "lavfi:sine=440:d=2:r=48000,arealtime".into(),
        ),
    ]
}

struct Place {
    home: PathBuf,
    rec: Arc<Recorder>,
    kept: Arc<Mutex<Vec<(PathBuf, Journal)>>>,
}

fn place(name: &str, exe: &str) -> Place {
    let home = std::env::temp_dir().join(format!("fusion-rec-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join("recorder.json"),
        serde_json::to_vec(&json!({"sources": made()})).unwrap(),
    )
    .unwrap();
    let kept: Arc<Mutex<Vec<(PathBuf, Journal)>>> = Arc::default();
    let (k, h, exe) = (kept.clone(), home.clone(), exe.to_string());
    let rec = Recorder::new(
        &home,
        Hooks {
            ffmpeg: Arc::new(move || Ok(exe.clone())),
            keep: Arc::new(move |m, j| {
                let to = h.join(format!("done.{}", m.ext));
                std::fs::rename(&m.file, &to).map_err(|e| e.to_string())?;
                k.lock().unwrap().push((to.clone(), j.clone()));
                Ok(to)
            }),
            changed: Arc::new(|| {}),
            room: Arc::new(|_| Some(500 << 30)),
            hide: Arc::new(|_| Vec::new()),
        },
    );
    Place { home, rec, kept }
}

fn until(what: &str, secs: u64, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(secs), "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn state(r: &Recorder) -> String {
    r.status()["state"].as_str().unwrap_or("").to_string()
}

fn pick(ids: &[&str]) -> Set {
    Set {
        name: "Test: a/b".into(),
        sources: made()
            .into_iter()
            .filter(|s| ids.contains(&s.id.as_str()))
            .collect(),
        main: Some("own:cam".into()),
        quality: Quality::Good,
    }
}

/// When a track's flashes or beeps start, in the file's seconds.
fn starts(exe: &str, file: &Path, index: usize, picture: bool) -> Vec<f64> {
    let filter = if picture {
        "scale=16:16,format=gray"
    } else {
        "anull"
    };
    let mut c = Command::new(exe);
    c.args(["-v", "error", "-i"])
        .arg(file)
        .args(["-map", &format!("0:{index}")]);
    if picture {
        c.args([
            "-vf",
            filter,
            "-r",
            "100",
            "-fps_mode",
            "cfr",
            "-f",
            "rawvideo",
            "-",
        ]);
    } else {
        c.args(["-ac", "1", "-ar", "8000", "-f", "s16le", "-"]);
    }
    let out = c.output().unwrap().stdout;
    let on: Vec<bool> = if picture {
        out.chunks(256).map(|f| f[100] > 128).collect()
    } else {
        out.chunks(160)
            .map(|b| {
                b.as_chunks::<2>()
                    .0
                    .iter()
                    .any(|s| i16::from_le_bytes(*s).unsigned_abs() > 3000)
            })
            .collect()
    };
    (1..on.len())
        .filter(|i| on[*i] && !on[i - 1])
        .map(|i| i as f64 / 100.0)
        .collect()
}

fn middle(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// How far `b`'s marks are from `a`'s nearest ones.
fn apart(a: &[f64], b: &[f64]) -> f64 {
    assert!(a.len() >= 3 && b.len() >= 3, "{a:?} {b:?}");
    middle(
        b.iter()
            .map(|t| {
                let n = a
                    .iter()
                    .min_by(|x, y| (*x - t).abs().total_cmp(&(*y - t).abs()));
                (n.unwrap() - t).abs()
            })
            .collect(),
    )
}

#[test]
fn five_at_once_with_a_pause_and_one_unplugged() {
    let Some(exe) = ffmpeg() else { return };
    let p = place("all", &exe);
    let all = pick(&["own:cam", "own:screen", "own:ana", "own:ben", "own:gone"]);

    // seen and heard before it starts
    p.rec.look(&all.sources).unwrap();
    until("a preview", 10, || {
        p.rec.picture("own:cam").is_some() && p.rec.picture("own:screen").is_some()
    });
    until("a level", 10, || {
        p.rec.status()["looks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["id"] == "own:ana" && l["level"].as_f64().unwrap_or(0.0) > 0.3)
    });

    p.rec.start(&all, "", vec!["Ana".into()]).unwrap();
    assert!(p.rec.start(&all, "", vec![]).is_err(), "one at a time");
    until("recording", 15, || state(&p.rec) == "recording");
    std::thread::sleep(Duration::from_secs(5));
    let s = p.rec.status();
    assert!(
        s["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["lost"].is_null())
            .count()
            >= 4,
        "{s}"
    );

    p.rec.want(Want::Pause);
    until("paused", 10, || state(&p.rec) == "paused");
    let held = p.rec.status()["seconds"].as_f64().unwrap();
    std::thread::sleep(Duration::from_millis(1700));
    assert_eq!(p.rec.status()["seconds"].as_f64().unwrap(), held);
    p.rec.want(Want::Go);
    until("on again", 10, || state(&p.rec) == "recording");
    std::thread::sleep(Duration::from_secs(4));
    p.rec.want(Want::Stop);
    until("saved", 40, || !p.kept.lock().unwrap().is_empty());

    let (file, j) = p.kept.lock().unwrap()[0].clone();
    assert_eq!(j.agreed, ["Ana"]);
    assert!(
        j.gaps.iter().any(|g| g.why == "paused" && g.lasted > 1.5),
        "{:?}",
        j.gaps
    );
    // it ended by itself after two seconds, was found again, and only its own track has holes
    let holes: Vec<_> = j.gaps.iter().filter(|g| g.why == "interrupted").collect();
    assert!(!holes.is_empty(), "{:?}", j.gaps);
    assert!(
        holes
            .iter()
            .all(|g| g.source.as_deref() == Some("own:gone")),
        "{holes:?}"
    );
    let t = tracks::of(&exe, &file);
    let names: Vec<&str> = t.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Made camera",
            "Everything",
            "Made screen",
            "Ana's microphone",
            "Ben's microphone",
            "Unplugged"
        ]
    );
    let (_, long, _) = fusion_recorder::finish::times(&exe, &file);
    assert!(
        (long.unwrap() - j.seconds).abs() < 0.3,
        "{long:?} {}",
        j.seconds
    );

    // every track against the first microphone: together, before the pause and after it
    let of = |n: &str| {
        let t = t.iter().find(|t| t.name == n).unwrap();
        starts(&exe, &file, t.index, t.picture)
    };
    let ana = of("Ana's microphone");
    for n in ["Ben's microphone", "Made camera", "Made screen"] {
        let far = apart(&ana, &of(n));
        println!("{n}: {far:.3} s from Ana's microphone");
        // (a flash is seen a picture late or early: at 15 a second, two of them and the microphone's 0.05)
        assert!(far <= 0.2, "{n}: {far}");
    }

    // a track of its own
    let one = tracks::alone(&exe, &file, &t[2], &p.home.join("tracks")).unwrap();
    assert!(fusion_recorder::finish::times(&exe, &one).2);
    assert!(
        std::fs::read_dir(p.rec.folder()).unwrap().next().is_none(),
        "nothing left"
    );
    std::fs::remove_dir_all(&p.home).unwrap();
}

#[test]
fn what_a_crash_leaves_is_saved_at_the_next_start() {
    let Some(exe) = ffmpeg() else { return };
    let p = place("crash", &exe);
    p.rec
        .start(&pick(&["own:cam", "own:ana"]), "", vec![])
        .unwrap();
    until("recording", 15, || state(&p.rec) == "recording");
    std::thread::sleep(Duration::from_secs(5));
    // the disk as it is at this moment, in another Fusion's home
    let q = place("after", &exe);
    let from = std::fs::read_dir(p.rec.folder())
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    let to = q.rec.folder().join(from.file_name());
    std::fs::create_dir_all(&to).unwrap();
    let at = p.rec.status()["seconds"].as_f64().unwrap();
    for f in std::fs::read_dir(from.path()).unwrap() {
        let f = f.unwrap();
        std::fs::copy(f.path(), to.join(f.file_name())).unwrap();
    }
    p.rec.want(Want::Drop);
    until("dropped", 10, || state(&p.rec) == "off");
    until("folder gone", 10, || {
        std::fs::read_dir(p.rec.folder()).unwrap().next().is_none()
    });
    assert!(p.kept.lock().unwrap().is_empty());

    q.rec.recover();
    until("saved", 30, || !q.kept.lock().unwrap().is_empty());
    let (file, j) = q.kept.lock().unwrap()[0].clone();
    assert!(!j.stopped);
    let (_, long, opens) = fusion_recorder::finish::times(&exe, &file);
    println!("stopped at {at:.2} s, saved {long:?}");
    assert!(opens && long.unwrap() > at - 2.0, "{long:?} of {at}");
    let said: Value = q.rec.status()["said"].clone();
    assert_eq!(said["cut"], true, "{said}");
    for h in [p.home, q.home] {
        std::fs::remove_dir_all(h).unwrap();
    }
}

#[test]
fn sets_are_kept_and_a_missing_device_is_said() {
    let Some(exe) = ffmpeg() else { return };
    let p = place("sets", &exe);
    p.rec.save_set(pick(&["own:cam", "own:ana"])).unwrap();
    let mut gone = pick(&["own:ben"]);
    gone.name = "Old".into();
    gone.sources[0].id = "microphone:x".into();
    gone.sources[0].name = "Sold".into();
    p.rec.save_set(gone.clone()).unwrap();
    let c = p.rec.choices().unwrap();
    let sets = c["sets"].as_array().unwrap();
    assert_eq!(sets[0]["sources"].as_array().unwrap().len(), 2);
    assert_eq!(sets[1]["missing"][0], "Sold");
    assert!(sets.iter().any(|s| s["name"] == "Interview"), "{c}");
    assert_eq!(
        p.rec.start(&gone, "", vec![]).unwrap_err(),
        "Sold isn't connected."
    );
    let v = p
        .rec
        .check(&pick(&["own:cam", "own:ana"]).sources, Quality::Good)
        .unwrap();
    println!("{v}");
    assert!(v["speed"].as_f64().unwrap() > 1.0);
    p.rec.delete_set("Old").unwrap();
    assert_eq!(p.rec.choices().unwrap()["sets"][0]["name"], "Test: a/b");
    std::fs::remove_dir_all(p.home).unwrap();
}
