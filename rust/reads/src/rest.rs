//! This computer's pause, for everything that works in the background: whether Fusion is paused now, a place for long
//! work to stand still until it's resumed, and what's still going meanwhile (the pause's status).
//!
//! The app's pause (`fusion_server::pause`) sets it, at start too when `paused.json` says so. Work asks:
//! - [`begin`] before a piece of background work: it waits while Fusion is paused, and what it returns counts as
//!   going until it's dropped;
//! - [`Work::hold`] between two items (no transaction open, no model in hand): it stands there while paused;
//! - [`state`] to only look.
//!
//! The computer being busy with something else (ADR-185, `fusion_vitals::busy`) slows the same work down, then holds
//! it, by [`set_ease`]. Only work Fusion started by itself gives way: what [`begin`] returns does; what [`start`]
//! returns (something the person asked for) and jobs don't; what [`steady`] returns (a backup) gets slower but goes on,
//! or a computer that's busy all day would never have one.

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

/// How much Fusion's own background work gives way to the rest of the computer, least first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ease {
    /// Not at all.
    #[default]
    Full,
    /// Half as much at once.
    Half,
    /// One thing at a time, with breaks.
    One,
    /// It waits.
    Still,
    /// It waits, and so does what [`Ease::Still`] lets go on (too hot, the battery or the memory nearly gone).
    Stop,
}

/// Who began a piece of work, which says what it gives way to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// The person: only their own pause holds it.
    Asked,
    /// Fusion.
    Own,
    /// Fusion, and it has to get done.
    Steady,
}

/// The longest break between two pieces of work.
const BREAK: Duration = Duration::from_secs(5);

struct State {
    how: Option<(How, Instant)>,
    ease: Ease,
    asked: Option<Instant>,
    /// Answers being written that a person waits for.
    answers: usize,
    next: u64,
    settle: Option<Instant>,
    /// The work begun: what it is, and whether it's standing still.
    work: BTreeMap<u64, (String, bool)>,
}

static STATE: Mutex<State> = Mutex::new(State {
    how: None,
    ease: Ease::Full,
    asked: None,
    answers: 0,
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

/// How much background work gives way from now on.
pub fn set_ease(ease: Ease) {
    lock().ease = ease;
    CHANGED.notify_all();
}

/// How much background work gives way now.
pub fn ease() -> Ease {
    lock().ease
}

/// Whether background work Fusion started by itself waits now: the person paused it, or the computer is busy.
pub fn held() -> bool {
    lock().holds(Kind::Own)
}

/// The person just gave Fusion something to do (files added): what follows by itself isn't put off for a while.
pub fn asked() {
    lock().asked = Some(Instant::now());
}

/// Somebody waits for an answer Fusion's own model is writing, until this is dropped: it needs the whole processor, so
/// background work stands still between two items meanwhile.
#[derive(Debug)]
pub struct Answering(());

pub fn answering() -> Answering {
    lock().answers += 1;
    Answering(())
}

impl Drop for Answering {
    fn drop(&mut self) {
        let mut st = lock();
        st.answers = st.answers.saturating_sub(1);
        drop(st);
        CHANGED.notify_all();
    }
}

/// Stands still while such an answer is written, `most` at the longest: for work with many small pieces, whoever began
/// it.
pub fn after_answers(most: Duration) {
    let until = Instant::now() + most;
    let mut st = lock();
    while st.answers > 0 {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        st = CHANGED
            .wait_timeout(st, left)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
}

/// Whether they did within `time`.
pub fn asked_within(time: Duration) -> bool {
    lock().asked.is_some_and(|t| t.elapsed() < time)
}

impl State {
    fn holds(&self, kind: Kind) -> bool {
        self.how.is_some()
            || match kind {
                Kind::Asked => false,
                Kind::Own => self.ease >= Ease::Still || self.answers > 0,
                Kind::Steady => self.ease == Ease::Stop,
            }
    }
}

/// Stand still while Fusion is paused or the computer is busy with something else, unless `stop` says to: for small
/// work that isn't a [`Work`]. False: told to stop.
pub fn wait_own(stop: &dyn Fn() -> bool) -> bool {
    wait_as(Kind::Own, stop)
}

/// Stand still while paused, unless `stop` says to (looked at twice a second). False: told to stop.
pub fn wait(stop: &dyn Fn() -> bool) -> bool {
    wait_as(Kind::Asked, stop)
}

fn wait_as(kind: Kind, stop: &dyn Fn() -> bool) -> bool {
    let mut st = lock();
    while st.holds(kind) {
        drop(st);
        if stop() {
            return false;
        }
        st = lock();
        if !st.holds(kind) {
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
    kind: Kind,
    /// When it last went on, for how long a break it takes.
    went: Mutex<Instant>,
}

/// `what` (said on the pause's status: "indexing for search by meaning") begins, once Fusion isn't paused and the
/// computer isn't busy with something else.
pub fn begin(what: &str) -> Work {
    wait_as(Kind::Own, &|| false);
    new(what, Kind::Own)
}

/// `what` begins now, paused or not (something the person asked for).
pub fn start(what: &str) -> Work {
    new(what, Kind::Asked)
}

/// `what` begins now, by itself, and has to get done (a backup): on a busy computer it slows down but goes on.
pub fn steady(what: &str) -> Work {
    new(what, Kind::Steady)
}

fn new(what: &str, kind: Kind) -> Work {
    let mut st = lock();
    st.next += 1;
    let id = st.next;
    st.work.insert(id, (what.to_string(), false));
    Work {
        id,
        kind,
        went: Mutex::new(Instant::now()),
    }
}

/// The break after working for `worked`: as long again when work goes one at a time, half as long before that; work
/// that goes on where the rest waits rests three times as long as it works.
fn rests(kind: Kind, ease: Ease, worked: Duration) -> Duration {
    if kind == Kind::Asked {
        return Duration::ZERO;
    }
    match ease {
        Ease::Full => Duration::ZERO,
        Ease::Half => worked / 2,
        Ease::One => worked,
        Ease::Still | Ease::Stop => worked * 3,
    }
    .min(BREAK)
}

impl Work {
    fn still(&self, on: bool) {
        if let Some(w) = lock().work.get_mut(&self.id) {
            w.1 = on;
        }
    }

    /// Whether this work waits now.
    pub fn held(&self) -> bool {
        lock().holds(self.kind)
    }

    /// Stand still here while Fusion is paused, or the computer is busy and this isn't something the person asked for:
    /// between two items, with nothing half done. Before it comes to that, it takes a break here.
    pub fn hold(&self) {
        self.hold_unless(&|| false);
    }

    /// The same, until `stop` says to. False: told to stop.
    pub fn hold_unless(&self, stop: &dyn Fn() -> bool) -> bool {
        let mut went = self.went.lock().unwrap_or_else(PoisonError::into_inner);
        let go_on = if self.held() {
            self.still(true);
            let go_on = wait_as(self.kind, stop);
            self.still(false);
            go_on
        } else {
            let until = Instant::now() + rests(self.kind, ease(), went.elapsed());
            loop {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() || stop() {
                    break !stop();
                }
                std::thread::sleep(left.min(Duration::from_millis(500)));
            }
        };
        *went = Instant::now();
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

    /// The pause is one for the whole program: one test at a time.
    static ONE: Mutex<()> = Mutex::new(());

    #[test]
    fn a_busy_computer_holds_only_what_fusion_started_by_itself() {
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let (own, asked, backup) = (begin("own"), start("asked"), steady("backup"));
        let stop = &|| true;
        for (ease, waits) in [
            (Ease::Full, [false; 3]),
            (Ease::One, [false; 3]),
            (Ease::Still, [true, false, false]),
            (Ease::Stop, [true, false, true]),
        ] {
            set_ease(ease);
            assert_eq!([&own, &asked, &backup].map(Work::held), waits, "{ease:?}");
        }
        assert!(held());
        assert!(state().is_none(), "the person didn't pause it");
        assert!(!wait_own(stop));
        // so does somebody waiting for an answer, on a computer with nothing else to do
        set_ease(Ease::Full);
        let two = (answering(), answering());
        drop(two.0);
        assert_eq!(
            [&own, &asked, &backup].map(Work::held),
            [true, false, false]
        );
        let t = Instant::now();
        after_answers(Duration::from_millis(50));
        assert!(t.elapsed() >= Duration::from_millis(50));
        drop(two.1);
        after_answers(Duration::from_secs(60));
        assert!(!own.held());
        set_ease(Ease::Still);
        // it carries on by itself once the computer is free
        let t = std::thread::spawn(move || own.hold_unless(&|| false));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!t.is_finished());
        set_ease(Ease::Full);
        assert!(matches!(t.join(), Ok(true)));
        // the person's own pause holds everything
        set(Some(How::Finish));
        assert!(!asked.hold_unless(stop));
        set(None);
    }

    #[test]
    fn slowed_work_takes_breaks_and_what_was_asked_for_does_not() {
        let s = Duration::from_secs;
        assert_eq!(rests(Kind::Own, Ease::Full, s(2)), s(0));
        assert_eq!(rests(Kind::Own, Ease::Half, s(2)), s(1));
        assert_eq!(rests(Kind::Own, Ease::One, s(2)), s(2));
        assert_eq!(rests(Kind::Steady, Ease::Still, s(1)), s(3));
        assert_eq!(rests(Kind::Steady, Ease::Still, s(600)), BREAK);
        assert_eq!(rests(Kind::Asked, Ease::Still, s(2)), s(0));
    }

    #[test]
    fn work_stands_still_while_paused_and_carries_on_where_it_was() {
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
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
