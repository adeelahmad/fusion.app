//! Progress events, coalesced so the app's 500-slot broadcast never lags (§7): `flow.progress` at most
//! once a second per run and only when its counts changed; `flow.item` only for failed, blocked and
//! waiting items, at most 20 a second in all (the rest are counted in the next `flow.progress` as
//! `suppressed`); `flow.run` on every change of a run's state. Times are the engine clock's.

use std::collections::{HashMap, HashSet};

pub(crate) struct Coalescer {
    every_s: f64,
    per_s: u32,
    window_start: f64,
    window_count: u32,
    last_progress: HashMap<String, f64>,
    dirty: HashSet<String>,
    suppressed: HashMap<String, u64>,
}

impl Coalescer {
    pub(crate) fn new(every_s: f64, per_s: u32) -> Coalescer {
        Coalescer {
            every_s,
            per_s,
            window_start: f64::NEG_INFINITY,
            window_count: 0,
            last_progress: HashMap::new(),
            dirty: HashSet::new(),
            suppressed: HashMap::new(),
        }
    }

    /// The run's counts changed.
    pub(crate) fn mark(&mut self, run: &str) {
        if !self.dirty.contains(run) {
            self.dirty.insert(run.to_string());
        }
    }

    /// Whether an item event may go out now; when not, it's counted for the run.
    pub(crate) fn item_allowed(&mut self, now: f64, run: &str) -> bool {
        if now - self.window_start >= 1.0 {
            self.window_start = now;
            self.window_count = 0;
        }
        if self.window_count < self.per_s {
            self.window_count += 1;
            true
        } else {
            *self.suppressed.entry(run.to_string()).or_default() += 1;
            self.mark(run);
            false
        }
    }

    /// Whether the run's progress should go out now.
    pub(crate) fn progress_due(&self, now: f64, run: &str) -> bool {
        self.dirty.contains(run)
            && self
                .last_progress
                .get(run)
                .is_none_or(|t| now - t >= self.every_s)
    }

    /// The run's progress went out: the item events it held back since the last one.
    pub(crate) fn sent_progress(&mut self, now: f64, run: &str) -> u64 {
        self.dirty.remove(run);
        self.last_progress.insert(run.to_string(), now);
        self.suppressed.remove(run).unwrap_or(0)
    }

    /// When a run with changes may next send its progress.
    pub(crate) fn next_due(&self) -> Option<f64> {
        self.dirty
            .iter()
            .map(|r| {
                self.last_progress
                    .get(r)
                    .map_or(f64::NEG_INFINITY, |t| t + self.every_s)
            })
            .min_by(f64::total_cmp)
    }

    pub(crate) fn dirty_runs(&self) -> Vec<String> {
        self.dirty.iter().cloned().collect()
    }

    pub(crate) fn forget(&mut self, run: &str) {
        self.dirty.remove(run);
        self.last_progress.remove(run);
        self.suppressed.remove(run);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn at_most_once_a_second_and_twenty_items() {
        let mut c = Coalescer::new(1.0, 20);
        c.mark("r");
        assert!(c.progress_due(100.0, "r"));
        assert_eq!(c.sent_progress(100.0, "r"), 0);
        c.mark("r");
        assert!(!c.progress_due(100.5, "r"));
        assert_eq!(c.next_due(), Some(101.0));
        assert!(c.progress_due(101.0, "r"));
        let allowed = (0..50).filter(|_| c.item_allowed(101.0, "r")).count();
        assert_eq!(allowed, 20);
        assert_eq!(c.sent_progress(101.0, "r"), 30);
        assert!(c.item_allowed(102.0, "r"));
        assert!(!c.progress_due(102.0, "r"));
    }
}
