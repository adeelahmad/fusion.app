//! When an item is tried again: the jobs' waits (`fusion_reads::jobs::RETRY_WAITS`: 60, 300 and 1800
//! seconds) with ±20% jitter, Retry-After for rate limits, a re-check every 600 s for blocked items (a
//! server that isn't answering, `<server>:down`, re-checked as a whole: [`down_wait`]), and a poisoned
//! item after two crashes.

use serde::{Deserialize, Serialize};

use crate::error::FailureClass;

/// The blocked re-check of a server that isn't answering (`<server>:down`, ADR-029): one of the items
/// blocked on it at a time re-checks it, after `first` (the runner's `down_first_s`), then twice the wait
/// before each time it's still down, at most `most` (`down_max_s`); its other items have no re-check of
/// their own. `previous`: the wait before the re-check that found it still down (None: the first).
pub fn down_wait(previous: Option<f64>, first: f64, most: f64) -> f64 {
    let first = first.max(0.0);
    match previous {
        None => first,
        Some(p) => (p * 2.0).clamp(first, most.max(first)),
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RetryPolicy {
    /// The wait before each try after the first; when they run out the item fails.
    pub waits_s: Vec<u64>,
    /// Each wait moves by up to this share either way, so items that failed together don't come back
    /// together.
    pub jitter: f64,
    /// Crashes (a panic, or the app dying while it ran) before the item fails for good.
    pub max_crashes: u32,
    /// How often a blocked item looks again at what it waits for (not for `<server>:down`: [`down_wait`]).
    pub blocked_recheck_s: u64,
}

impl Default for RetryPolicy {
    fn default() -> RetryPolicy {
        RetryPolicy {
            waits_s: vec![60, 300, 1800],
            jitter: 0.2,
            max_crashes: 2,
            blocked_recheck_s: 600,
        }
    }
}

impl RetryPolicy {
    /// When to try again after `attempt` tries (1 after the first) ended in `class` at `now`, with a
    /// random jitter; None: not by itself (the item fails, is cancelled, or is blocked on a server that
    /// isn't answering, which one of its items at a time re-checks: [`down_wait`]).
    pub fn next(&self, attempt: u32, class: &FailureClass, now: f64) -> Option<f64> {
        self.next_with(attempt, class, now, fastrand::f64() * 2.0 - 1.0)
    }

    /// [`next`](Self::next) with the jitter's draw given: `unit` in -1..=1 moves the wait by
    /// `unit * jitter` of itself.
    pub fn next_with(
        &self,
        attempt: u32,
        class: &FailureClass,
        now: f64,
        unit: f64,
    ) -> Option<f64> {
        let wait = |i: usize| -> Option<f64> {
            let w = *self.waits_s.get(i)? as f64;
            let j = self.jitter.clamp(0.0, 1.0) * unit.clamp(-1.0, 1.0);
            Some(w * (1.0 + j))
        };
        let index = attempt.max(1) as usize - 1;
        match class {
            FailureClass::Transient | FailureClass::Crash => wait(index).map(|w| now + w),
            FailureClass::RateLimited { retry_after_s } => {
                let base = wait(index)?;
                Some(
                    now + if *retry_after_s > 0 {
                        *retry_after_s as f64
                    } else {
                        base
                    },
                )
            }
            // not finished: after its own wait, however many times (an item's attempt isn't counted)
            FailureClass::Pending { retry_after_s } => Some(now + (*retry_after_s).max(1) as f64),
            // a server that isn't answering: re-checked by one of its items at a time, not by each
            FailureClass::Blocked { needs } if crate::runner::is_down(needs) => None,
            FailureClass::Blocked { .. } => Some(now + self.blocked_recheck_s as f64),
            FailureClass::Permanent | FailureClass::Cancelled => None,
        }
    }

    /// Tries in all: the first and one per wait.
    pub fn tries(&self) -> u32 {
        self.waits_s.len() as u32 + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_then_gives_up() {
        let p = RetryPolicy::default();
        let t = FailureClass::Transient;
        assert_eq!(p.next_with(1, &t, 1000.0, 0.0), Some(1060.0));
        assert_eq!(p.next_with(2, &t, 1000.0, 0.0), Some(1300.0));
        assert_eq!(p.next_with(3, &t, 1000.0, 0.0), Some(2800.0));
        assert_eq!(p.next_with(4, &t, 1000.0, 0.0), None);
        assert_eq!(p.next_with(1, &t, 0.0, 1.0), Some(72.0));
        assert_eq!(p.next_with(1, &t, 0.0, -1.0), Some(48.0));
        for _ in 0..200 {
            let at = p.next(1, &t, 0.0).unwrap();
            assert!((48.0..=72.0).contains(&at), "{at}");
        }
        assert_eq!(
            p.next_with(
                1,
                &FailureClass::RateLimited { retry_after_s: 7 },
                10.0,
                1.0
            ),
            Some(17.0)
        );
        assert_eq!(
            p.next_with(
                4,
                &FailureClass::RateLimited { retry_after_s: 7 },
                10.0,
                1.0
            ),
            None
        );
        assert_eq!(
            p.next_with(9, &FailureClass::Blocked { needs: "x".into() }, 10.0, 1.0),
            Some(610.0)
        );
        assert_eq!(p.next_with(1, &FailureClass::Permanent, 10.0, 0.0), None);
        assert_eq!(p.tries(), 4);
    }

    #[test]
    fn a_server_that_isnt_answering_is_re_checked_as_a_whole() {
        let p = RetryPolicy::default();
        let down = FailureClass::Blocked {
            needs: "llm:main:down".into(),
        };
        assert_eq!(
            p.next_with(1, &down, 10.0, 0.0),
            None,
            "no re-check of its own"
        );
        // only the suffix after a server's name: `:down` alone, or a need that says it otherwise, re-checks as before
        for needs in [":down", "llm:main:key", "download"] {
            let other = FailureClass::Blocked {
                needs: needs.into(),
            };
            assert_eq!(p.next_with(1, &other, 10.0, 0.0), Some(610.0), "{needs}");
        }
        let mut wait = None;
        let mut seen = Vec::new();
        for _ in 0..8 {
            let w = down_wait(wait, 15.0, 300.0);
            seen.push(w);
            wait = Some(w);
        }
        assert_eq!(seen, [15.0, 30.0, 60.0, 120.0, 240.0, 300.0, 300.0, 300.0]);
        assert_eq!(down_wait(Some(1.0), 15.0, 300.0), 15.0);
        assert_eq!(
            down_wait(Some(10.0), 15.0, 5.0),
            15.0,
            "a cap under the first wait"
        );
    }
}
