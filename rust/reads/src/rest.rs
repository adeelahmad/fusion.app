//! This computer's pause, for everything that works in the background: whether Fusion is paused now, a place for long
//! work to stand still until it's resumed, and what's still going meanwhile (the pause's status).
//!
//! The app's pause (`fusion_server::pause`) sets it, at start too when `paused.json` says so. Work asks:
//! - [`begin`] before a piece of background work: it waits while Fusion is paused, and what it returns counts as
//!   going until it's dropped;
//! - [`Work::hold`] between two items (no transaction open, no model in hand): it stands there while paused;
//! - [`state`] to only look.

use std::collections::BTreeMap;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How it's paused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// The step or file going finishes first.
    Finish,
    /// Work stops as soon as it safely can.
    Now,
}

#[derive(Default)]
struct State {
    how: Option<(How, Instant)>,
    next: u64,
    settle: Option<Instant>,
    /// The work begun: what it is, and whether it's standing still.
    work: BTreeMap<u64, (String, bool)>,
}

static STATE: Mutex<State> = Mutex::new(State {
    how: None,
    next: 0,
    settle: None,
    work: BTreeMap::new(),
});
static CHANGED: Condvar = Condvar::new();

/// Says what's going somewhere else (the workflows' steps).
pub type Tell = fn() -> Vec<String>;

static TELL: Mutex<Vec<Tell>> = Mutex::new(Vec::new());

/// Work this module doesn't see, asked for what's going each time the pause's status is.
pub fn also(tell: Tell) {
    TELL.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(tell);
}

fn lock() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Pause (or pause harder); `None` resumes.
pub fn set(how: Option<How>) {
    let mut st = lock();
    let since = st.how.map_or_else(Instant::now, |(_, at)| at);
    st.how = how.map(|h| (h, since));
    drop(st);
    CHANGED.notify_all();
}

/// Paused, and how; `None` when it isn't.
pub fn state() -> Option<How> {
    lock().how.map(|(h, _)| h)
}

/// A workflow's run was paused: the models it leaves idle go within a minute, though Fusion itself isn't paused.
pub fn settle() {
    lock().settle = Some(Instant::now() + Duration::from_secs(60));
}

/// Whether idle models go early now ([`settle`]).
pub fn settling() -> bool {
    lock().settle.is_some_and(|t| Instant::now() < t)
}

/// When the pause began.
pub fn since() -> Option<Instant> {
    lock().how.map(|(_, at)| at)
}

/// Stand still while paused, unless `stop` says to (looked at twice a second). False: told to stop.
pub fn wait(stop: &dyn Fn() -> bool) -> bool {
    let mut st = lock();
    while st.how.is_some() {
        drop(st);
        if stop() {
            return false;
        }
        st = lock();
        if st.how.is_none() {
            break;
        }
        st = CHANGED
            .wait_timeout(st, Duration::from_millis(500))
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
    drop(st);
    !stop()
}

/// Background work going, until it's dropped.
#[derive(Debug)]
pub struct Work {
    id: u64,
}

/// `what` (said on the pause's status: "indexing for search by meaning") begins, once Fusion isn't paused.
pub fn begin(what: &str) -> Work {
    wait(&|| false);
    start(what)
}

/// `what` begins now, paused or not (something the person asked for).
pub fn start(what: &str) -> Work {
    let mut st = lock();
    st.next += 1;
    let id = st.next;
    st.work.insert(id, (what.to_string(), false));
    Work { id }
}

impl Work {
    fn still(&self, on: bool) {
        if let Some(w) = lock().work.get_mut(&self.id) {
            w.1 = on;
        }
    }

    /// Stand still here while Fusion is paused: between two items, with nothing half done.
    pub fn hold(&self) {
        self.hold_unless(&|| false);
    }

    /// The same, until `stop` says to. False: told to stop.
    pub fn hold_unless(&self, stop: &dyn Fn() -> bool) -> bool {
        if state().is_none() {
            return !stop();
        }
        self.still(true);
        let go_on = wait(stop);
        self.still(false);
        go_on
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        lock().work.remove(&self.id);
    }
}

/// The work begun that isn't standing still, the jobs that aren't, and what others say ([`also`]).
pub fn going() -> Vec<String> {
    let mut out: Vec<String> = lock()
        .work
        .values()
        .filter(|(_, still)| !still)
        .map(|(what, _)| what.clone())
        .collect();
    out.extend(crate::jobs::going());
    let tell = TELL.lock().unwrap_or_else(PoisonError::into_inner).clone();
    out.extend(tell.iter().flat_map(|f| f()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn work_stands_still_while_paused_and_carries_on_where_it_was() {
        let done = Arc::new(AtomicUsize::new(0));
        let d = done.clone();
        let t = std::thread::spawn(move || {
            let w = begin("counting");
            for _ in 0..200 {
                w.hold();
                d.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        while done.load(Ordering::SeqCst) < 3 {
            std::thread::sleep(Duration::from_millis(2));
        }
        set(Some(How::Now));
        std::thread::sleep(Duration::from_millis(100));
        let at = done.load(Ordering::SeqCst);
        assert!(at < 200);
        assert!(!going().contains(&"counting".to_string()));
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(done.load(Ordering::SeqCst), at);
        // told to stop while it stands: it doesn't wait for the resume
        assert!(!start("another").hold_unless(&|| true));
        // harder or gentler, it's the same pause
        let began = since();
        set(Some(How::Finish));
        assert_eq!(since(), began);
        set(None);
        assert!(t.join().is_ok());
        assert_eq!(done.load(Ordering::SeqCst), 200);
        assert!(going().is_empty());
    }
}
