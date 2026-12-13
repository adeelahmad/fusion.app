//! `time.time()` and `time.strftime()` of the catalogue code: the system clock, or a fixed one a
//! recording sets (rust/tools/store_probe.py: a start, and one second more at each call).

use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

static FIXED: Mutex<Option<f64>> = Mutex::new(None);

fn real() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// `time.time()`.
pub fn time() -> f64 {
    let mut fixed = FIXED.lock().unwrap_or_else(|e| e.into_inner());
    match fixed.as_mut() {
        Some(now) => {
            *now += 1.0;
            *now
        }
        None => real(),
    }
}

/// `time.strftime(fmt)`, local time (the fixed clock's last time, not moved on).
pub fn strftime(fmt: &str) -> String {
    let now = FIXED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .unwrap_or_else(real);
    pycompat::datetime::local_strftime(fmt, now)
}

/// Fixes the clock at `start` (each `time()` adds a second first); None gives it back to the system.
pub fn fix(start: Option<f64>) {
    *FIXED.lock().unwrap_or_else(|e| e.into_inner()) = start;
}
