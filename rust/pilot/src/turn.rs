//! One thing at a time uses the computer, and one Stop ends whatever it is: an ask, a routine or a workflow.

use std::sync::atomic::{AtomicBool, Ordering};

static TAKEN: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);

/// Holding it means nothing else in Fusion presses or types. It's given back when it's dropped.
#[derive(Debug)]
pub struct Turn(());

/// The turn to use the computer, or None when something else has it.
pub fn turn() -> Option<Turn> {
    TAKEN
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .ok()?;
    STOP.store(false, Ordering::Release);
    #[cfg(target_os = "macos")]
    crate::mac::watch_esc();
    Some(Turn(()))
}

/// Whether something is using the computer now.
pub fn taken() -> bool {
    TAKEN.load(Ordering::Acquire)
}

/// Whether what uses the computer was told to stop.
#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "only a real Mac's desk asks")
)]
pub(crate) fn stopping() -> bool {
    taken() && STOP.load(Ordering::Acquire)
}

/// Stop whatever is using the computer.
pub fn stop() {
    STOP.store(true, Ordering::Release);
}

impl Turn {
    /// Whether the person stopped it: ask before each step, and each letter of a long text.
    pub fn stopped(&self) -> bool {
        STOP.load(Ordering::Acquire)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        TAKEN.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_at_a_time_and_one_stop() {
        let Some(t) = turn() else {
            unreachable!("nothing else in these tests takes it")
        };
        assert!(turn().is_none() && taken() && !t.stopped());
        stop();
        assert!(t.stopped());
        drop(t);
        // the last stop isn't for the next one
        assert!(turn().is_some_and(|t| !t.stopped()));
        assert!(!taken());
    }
}
