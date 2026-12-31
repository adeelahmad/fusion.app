use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::*;

/// A budget whose process tree holds what `held` says.
fn budget(limit_mb: u64, held: Arc<AtomicU64>) -> &'static Budget {
    let b: &'static Budget = Box::leak(Box::new(Budget::new(Box::new(move || {
        held.load(Ordering::SeqCst)
    }))));
    b.configure(Config {
        limit: limit_mb * MIB,
        idle: Duration::from_secs(600),
    });
    b
}

#[test]
fn no_limit_admits_everything_and_unloads_nothing() {
    let b = budget(0, Arc::new(AtomicU64::new(0)));
    let big = b.admit("a big model", 1 << 40, Duration::ZERO);
    assert!(big.is_ok());
    let unloaded = Arc::new(AtomicBool::new(false));
    let u = unloaded.clone();
    let _kept = b.admit("whisper", 100 * MIB, Duration::ZERO).map(|l| {
        l.keep(move || {
            u.store(true, Ordering::SeqCst);
            true
        })
    });
    assert!(b.free().is_none());
    assert!(!unloaded.load(Ordering::SeqCst));
}

#[test]
fn work_over_the_whole_limit_is_refused_at_once_with_what_to_do() {
    let b = budget(1024, Arc::new(AtomicU64::new(0)));
    let Err(e) = b.admit(
        "Training the speech model",
        8 * GIB,
        Duration::from_secs(60),
    ) else {
        panic!("admitted more than the limit");
    };
    assert!(e.too_big);
    let text = e.to_string();
    assert!(
        text.contains("more than Fusion's memory limit of 1.0 GB"),
        "{text}"
    );
    assert!(text.contains("RunPod"), "{text}");
    assert!(text.contains("Settings › AI"), "{text}");
}

#[test]
fn leases_add_up_and_come_back_when_dropped() {
    let b = budget(1000, Arc::new(AtomicU64::new(0)));
    let a = b.admit("a", 600 * MIB, Duration::ZERO).ok();
    assert!(a.is_some());
    let Err(e) = b.admit("b", 600 * MIB, Duration::ZERO) else {
        panic!("over the limit");
    };
    assert!(!e.too_big);
    assert_eq!(e.free(), 400 * MIB);
    assert!(e.to_string().contains("400 MB free"), "{e}");
    assert_eq!(b.status()["refused"][0]["name"], "b");
    drop(a);
    assert!(b.admit("b", 600 * MIB, Duration::ZERO).is_ok());
}

#[test]
fn memory_nobody_registered_counts_too() {
    let held = Arc::new(AtomicU64::new(900 * MIB));
    let b = budget(1000, held.clone());
    assert!(b.admit("a model", 200 * MIB, Duration::ZERO).is_err());
    held.store(100 * MIB, Ordering::SeqCst);
    std::thread::sleep(MEASURE_EVERY + Duration::from_millis(50));
    assert!(b.admit("a model", 200 * MIB, Duration::ZERO).is_ok());
}

/// A model cache like whisper's: the budget's `Resident` lives with the model.
struct Cache {
    models: Mutex<Vec<(String, Resident)>>,
    busy: Mutex<Vec<String>>,
}

fn load(b: &'static Budget, cache: &'static Cache, name: &str, mb: u64) -> Result<(), NoRoom> {
    let lease = b.admit(name, mb * MIB, Duration::ZERO)?;
    let n = name.to_string();
    let r = lease.keep(move || {
        if cache.busy.lock().unwrap().contains(&n) {
            return false;
        }
        let Ok(mut m) = cache.models.try_lock() else {
            return false;
        };
        m.retain(|(x, _)| *x != n);
        true
    });
    cache.models.lock().unwrap().push((name.to_string(), r));
    Ok(())
}

#[test]
fn idle_models_make_room_least_recently_used_first_and_busy_ones_stay() {
    let b = budget(1000, Arc::new(AtomicU64::new(0)));
    let cache: &'static Cache = Box::leak(Box::new(Cache {
        models: Mutex::new(Vec::new()),
        busy: Mutex::new(Vec::new()),
    }));
    load(b, cache, "small.en", 300).unwrap();
    std::thread::sleep(Duration::from_millis(5));
    load(b, cache, "embedder", 300).unwrap();
    std::thread::sleep(Duration::from_millis(5));
    load(b, cache, "sensevoice", 300).unwrap();
    // small.en was used again since: the embedder is the least recently used
    for (n, r) in cache.models.lock().unwrap().iter() {
        if n == "small.en" {
            r.touch();
        }
    }
    cache.busy.lock().unwrap().push("sensevoice".into());
    load(b, cache, "large-v3", 400).unwrap();
    let names: Vec<String> = cache
        .models
        .lock()
        .unwrap()
        .iter()
        .map(|(n, _)| n.clone())
        .collect();
    assert_eq!(names, ["small.en", "sensevoice", "large-v3"]);
    // with large-v3 busy too, unloading small.en isn't room enough for another 400: refused, and the
    // busy ones stay
    cache.busy.lock().unwrap().push("large-v3".into());
    assert!(load(b, cache, "another", 400).is_err());
    let names: Vec<String> = cache
        .models
        .lock()
        .unwrap()
        .iter()
        .map(|(n, _)| n.clone())
        .collect();
    assert_eq!(names, ["sensevoice", "large-v3"]);
    let s = b.status();
    assert_eq!(s["models"].as_array().map(Vec::len), Some(2));
    assert_eq!(s["used_mb"], 700);
}

#[test]
fn waiting_work_starts_when_other_work_gives_its_room_back() {
    let b = budget(1000, Arc::new(AtomicU64::new(0)));
    let first = b.admit("first", 800 * MIB, Duration::ZERO).unwrap();
    let t = std::thread::spawn(move || {
        b.admit("second", 800 * MIB, Duration::from_secs(10))
            .map(|l| l.bytes())
    });
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(b.status()["waiting"][0]["name"], "second");
    drop(first);
    assert_eq!(t.join().unwrap(), Ok(800 * MIB));
    assert_eq!(b.status()["waiting"].as_array().map(Vec::len), Some(0));
}

#[test]
fn a_run_started_while_everything_is_in_use_still_gets_enough() {
    let held = Arc::new(AtomicU64::new(0));
    let b = budget(9000, held.clone());
    assert_eq!(b.share(4000 * MIB), Some(9000 * MIB));
    // a model at work and one nobody uses: the second goes, and what's then free is what the run gets
    let busy = b.admit("writing", 5000 * MIB, Duration::ZERO).ok();
    let idle = Arc::new(Mutex::new(None));
    let i = idle.clone();
    let lease = b.admit("pictures", 3000 * MIB, Duration::ZERO).ok();
    *idle.lock().unwrap() = lease.map(|l| l.keep(move || i.lock().unwrap().take().is_some()));
    assert_eq!(b.share(4000 * MIB), Some(4000 * MIB));
    assert!(idle.lock().unwrap().is_none());
    // everything at work: enough for its models all the same, never more than two thirds of a small limit
    held.store(8000 * MIB, Ordering::SeqCst);
    std::thread::sleep(MEASURE_EVERY);
    assert_eq!(b.share(4000 * MIB), Some(4000 * MIB));
    assert_eq!(b.share(8000 * MIB), Some(6000 * MIB));
    assert_eq!(budget(0, held).share(4000 * MIB), None);
    drop(busy);
}

#[test]
fn unload_idle_lets_unused_models_go() {
    let b = budget(1000, Arc::new(AtomicU64::new(0)));
    let cache: &'static Cache = Box::leak(Box::new(Cache {
        models: Mutex::new(Vec::new()),
        busy: Mutex::new(Vec::new()),
    }));
    load(b, cache, "a", 100).unwrap();
    assert!(b.unload_idle(Some(Duration::from_secs(60))).is_empty());
    assert_eq!(b.unload_idle(None), ["a"]);
    assert!(cache.models.lock().unwrap().is_empty());
    assert_eq!(b.status()["used_mb"], 0);
}

#[test]
fn sizes_read_plainly() {
    assert_eq!(size(512 * MIB), "512 MB");
    assert_eq!(size(3 * GIB / 2), "1.5 GB");
}

#[cfg(target_os = "linux")]
#[test]
fn a_program_started_gets_the_os_limit() {
    let mut child = std::process::Command::new("sleep")
        .arg("5")
        .spawn()
        .unwrap();
    assert_eq!(limit_pid(child.id(), 256 * MIB), Ok(true));
    let limits = std::fs::read_to_string(format!("/proc/{}/limits", child.id())).unwrap();
    let line = limits
        .lines()
        .find(|l| l.starts_with("Max data size"))
        .unwrap_or_default()
        .to_string();
    let _ = child.kill();
    let _ = child.wait();
    assert!(line.contains(&(256 * MIB).to_string()), "{line}");
}

#[test]
fn the_process_tree_is_measured() {
    assert!(process_tree() > 0);
    assert!(total_memory() > 0);
}

#[test]
fn a_pause_unloads_what_nobody_uses() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    static LEFT: AtomicUsize = AtomicUsize::new(1);
    also("an uncounted model", |unused| {
        unused.is_zero() && LEFT.swap(0, SeqCst) > 0
    });
    assert!(!let_go(Duration::from_secs(3600)).contains(&"an uncounted model".to_string()));
    assert!(let_go(Duration::ZERO).contains(&"an uncounted model".to_string()));
    assert!(!let_go(Duration::ZERO).contains(&"an uncounted model".to_string()));
    give_back();
    assert!(footprint() > 0);
}
