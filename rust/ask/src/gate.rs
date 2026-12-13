//! The model calls' gate (llmgate.py's limits): how many at once (ai_concurrent, 0: no limit) and how
//! many start in a minute (ai_per_minute, 0: no limit). A call that waits says so in its run's events
//! ("ai.waiting"), and stops waiting when its run is stopped.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

pub struct Gate {
    slots: Option<Arc<Semaphore>>,
    concurrent: usize,
    per_minute: usize,
    starts: Mutex<VecDeque<Instant>>,
    waiting: AtomicUsize,
}

/// A place in the gate: held for the length of a call.
pub struct Turn {
    _permit: Option<OwnedSemaphorePermit>,
}

impl Gate {
    pub fn new(concurrent: usize, per_minute: usize) -> Gate {
        Gate {
            slots: (concurrent > 0).then(|| Arc::new(Semaphore::new(concurrent))),
            concurrent,
            per_minute,
            starts: Mutex::new(VecDeque::new()),
            waiting: AtomicUsize::new(0),
        }
    }

    /// Wait for a turn; None when the run was stopped first.
    pub async fn enter(
        &self,
        cancel: &CancellationToken,
        note: &(dyn Fn(Value) + Send + Sync),
    ) -> Option<Turn> {
        let permit = match &self.slots {
            None => None,
            Some(sem) => match sem.clone().try_acquire_owned() {
                Ok(p) => Some(p),
                Err(_) => {
                    let ahead = self.waiting.fetch_add(1, Ordering::SeqCst);
                    note(json!({"type": "ai.waiting", "ahead": ahead, "going": self.concurrent}));
                    let got = tokio::select! {
                        p = sem.clone().acquire_owned() => p.ok(),
                        () = cancel.cancelled() => None,
                    };
                    self.waiting.fetch_sub(1, Ordering::SeqCst);
                    Some(got?)
                }
            },
        };
        if self.per_minute > 0 {
            loop {
                let wait = {
                    let mut starts = self.starts.lock().await;
                    let now = Instant::now();
                    while starts
                        .front()
                        .is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(60))
                    {
                        starts.pop_front();
                    }
                    if starts.len() < self.per_minute {
                        starts.push_back(now);
                        None
                    } else {
                        starts
                            .front()
                            .map(|t| Duration::from_secs(60).saturating_sub(now.duration_since(*t)))
                    }
                };
                let Some(wait) = wait else { break };
                note(json!({"type": "ai.waiting", "rate": true, "per_minute": self.per_minute}));
                if !crate::retry::pause(wait + Duration::from_millis(20), cancel).await {
                    return None;
                }
            }
        }
        Some(Turn { _permit: permit })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn one_at_a_time_and_stopping_while_waiting() {
        let g = Arc::new(Gate::new(1, 0));
        let cancel = CancellationToken::new();
        let quiet = |_: Value| {};
        let first = g.enter(&cancel, &quiet).await;
        assert!(first.is_some());
        let g2 = g.clone();
        let c2 = cancel.clone();
        let waiter = tokio::spawn(async move { g2.enter(&c2, &|_| {}).await.is_some() });
        tokio::time::sleep(Duration::from_millis(20)).await;
        cancel.cancel();
        assert!(!waiter.await.unwrap());
        drop(first);
        let fresh = CancellationToken::new();
        assert!(g.enter(&fresh, &quiet).await.is_some());
    }
}
