//! Where the next piece of a step's work goes when it may run on any of the owner's machines (ADR-169): this one, a
//! node that's free, and, only when the owner named a pool and the queue is long, a machine of that pool. The queue
//! and the counts are this process's; the nodes and pools keep their own rules (one order at a time on a node, a
//! pool's most machines, its idle stop and the budgets).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock};
use std::time::{Duration, Instant};

use tokio::sync::Notify;

use crate::Place;
use crate::native::StepMachine;

/// Work waiting for each machine in use before a pool is asked for one more.
pub const QUEUE_PER_MACHINE: usize = 2;
/// How long a machine that couldn't do its work is left out.
pub const REST: Duration = Duration::from_secs(5 * 60);
/// Nodes come and go: a waiting piece looks again this often even when nothing ended here.
const LOOK: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Inner {
    here: bool,
    /// Machines in use, by place (`node:<id>`, `pool:<id>`).
    used: HashMap<String, usize>,
    resting: HashMap<String, Instant>,
    waiting: usize,
}

impl Inner {
    fn rests(&self, place: &str, now: Instant) -> bool {
        self.resting.get(place).is_some_and(|t| now < *t)
    }

    /// Takes the best place that's free now; None when the piece waits.
    fn take(
        &mut self,
        nodes: &[StepMachine],
        here_free: bool,
        pool: Option<&str>,
        now: Instant,
    ) -> Option<Place> {
        if here_free && !self.here {
            self.here = true;
            return Some(Place::Here);
        }
        let mut free: Vec<&StepMachine> = nodes
            .iter()
            .filter(|m| m.machine.ready && m.machine.place.starts_with("node:"))
            .filter(|m| !self.used.contains_key(&m.machine.place))
            .filter(|m| !self.rests(&m.machine.place, now))
            .collect();
        // the ones with a GPU first, otherwise in the order they're listed
        free.sort_by_key(|m| !m.gpu);
        if let Some(m) = free.first() {
            let place = m.machine.place.clone();
            self.used.insert(place.clone(), 1);
            return Some(Place::parse(&place));
        }
        let place = Place::Pool(pool?.to_string());
        let key = place.text();
        let busy = usize::from(self.here) + self.used.values().sum::<usize>();
        if self.rests(&key, now) || self.waiting <= busy.max(1) * QUEUE_PER_MACHINE {
            return None;
        }
        *self.used.entry(key).or_insert(0) += 1;
        Some(place)
    }

    fn give_back(&mut self, place: &Place) {
        if *place == Place::Here {
            self.here = false;
            return;
        }
        let key = place.text();
        if let Some(n) = self.used.get_mut(&key) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.used.remove(&key);
            }
        }
    }
}

/// The queue of one kind of work over the owner's machines.
#[derive(Default)]
pub struct Spread {
    inner: Mutex<Inner>,
    changed: Notify,
}

/// A place held for one piece of work; dropping it lets the next piece have it.
pub struct Held {
    pub place: Place,
    of: Arc<Spread>,
}

impl Held {
    /// The machine couldn't do it (away, an older Fusion, the budget said no): it's left out for a while, and the
    /// piece goes somewhere else.
    pub fn rest(self) {
        let key = self.place.text();
        self.of.lock().resting.insert(key, Instant::now() + REST);
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.of.lock().give_back(&self.place);
        self.of.changed.notify_waiters();
    }
}

/// Counts a waiting piece for as long as it waits, also when its run is cancelled.
struct Waiting<'a>(&'a Spread);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let mut g = self.0.lock();
        g.waiting = g.waiting.saturating_sub(1);
    }
}

impl Spread {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for a place. `nodes` is asked each time, as machines come and go; `here` says whether this machine may
    /// take work now.
    pub async fn place(
        self: &Arc<Self>,
        pool: Option<&str>,
        nodes: impl Fn() -> Vec<StepMachine>,
        here: impl Fn() -> bool,
    ) -> Held {
        self.lock().waiting += 1;
        let _waiting = Waiting(self);
        loop {
            // listening before looking, so nothing given back in between is missed
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let (list, free) = (nodes(), here());
            if let Some(place) = self.lock().take(&list, free, pool, Instant::now()) {
                return Held {
                    place,
                    of: self.clone(),
                };
            }
            let _ = tokio::time::timeout(LOOK, changed).await;
        }
    }
}

type HereFree = Arc<dyn Fn() -> bool + Send + Sync>;

fn here_cell() -> &'static RwLock<Option<HereFree>> {
    static H: OnceLock<RwLock<Option<HereFree>>> = OnceLock::new();
    H.get_or_init(|| RwLock::new(None))
}

/// Whether this machine may take a piece now (the app says no while it transcribes the library).
pub fn set_here_free(f: Option<HereFree>) {
    if let Ok(mut g) = here_cell().write() {
        *g = f;
    }
}

/// A place for one piece of a step's work, from this process's queue for that step.
pub async fn place(kind: &str, pool: Option<&str>) -> Held {
    static ALL: OnceLock<Mutex<HashMap<String, Arc<Spread>>>> = OnceLock::new();
    let spread = ALL
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(kind.to_string())
        .or_default()
        .clone();
    let nodes = || crate::remote().map_or_else(Vec::new, |r| r.step_machines(kind));
    let here = || {
        let f = here_cell().read().ok().and_then(|g| g.clone());
        f.is_none_or(|f| f())
    };
    spread.place(pool, nodes, here).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Machine;

    fn node(id: &str, ready: bool, gpu: bool) -> StepMachine {
        StepMachine {
            machine: Machine {
                place: format!("node:{id}"),
                name: id.into(),
                ready,
                note: String::new(),
            },
            gpu,
        }
    }

    #[test]
    fn this_machine_then_the_owners_own_with_a_gpu_first() {
        let mut i = Inner::default();
        let now = Instant::now();
        let list = [
            node("old", true, false),
            node("off", false, true),
            node("box", true, true),
        ];
        let mut next = || i.take(&list, true, None, now);
        assert_eq!(next(), Some(Place::Here));
        assert_eq!(next(), Some(Place::Node("box".into())));
        assert_eq!(next(), Some(Place::Node("old".into())));
        assert_eq!(next(), None, "a node that isn't ready is never picked");
        i.give_back(&Place::Node("box".into()));
        assert_eq!(
            i.take(&list, true, None, now),
            Some(Place::Node("box".into()))
        );
    }

    #[test]
    fn a_pool_is_asked_only_as_the_queue_grows() {
        let mut i = Inner::default();
        let now = Instant::now();
        assert_eq!(i.take(&[], true, Some("gpu"), now), Some(Place::Here));
        i.waiting = QUEUE_PER_MACHINE;
        assert_eq!(i.take(&[], true, Some("gpu"), now), None);
        i.waiting += 1;
        assert_eq!(i.take(&[], true, None, now), None, "no pool was named");
        let pool = Some(Place::Pool("gpu".into()));
        assert_eq!(i.take(&[], true, Some("gpu"), now), pool);
        assert_eq!(
            i.take(&[], true, Some("gpu"), now),
            None,
            "a second one needs a longer queue"
        );
        i.waiting = 2 * QUEUE_PER_MACHINE + 1;
        assert_eq!(i.take(&[], true, Some("gpu"), now), pool);
        // the pool said no: work waits here instead
        i.resting.insert("pool:gpu".into(), now + REST);
        i.waiting = 100;
        assert_eq!(i.take(&[], true, Some("gpu"), now), None);
        assert_eq!(i.take(&[], true, Some("gpu"), now + REST), pool);
    }

    #[tokio::test]
    async fn work_moves_on_when_a_machine_goes_away() {
        let s = Arc::new(Spread::default());
        let list = || vec![node("box", true, true)];
        let a = s.place(None, list, || true).await;
        let b = s.place(None, list, || true).await;
        assert_eq!(
            (&a.place, &b.place),
            (&Place::Here, &Place::Node("box".into()))
        );
        b.rest();
        let waits = tokio::spawn({
            let s = s.clone();
            async move { s.place(None, list, || true).await.place.clone() }
        });
        tokio::task::yield_now().await;
        assert_eq!(s.lock().waiting, 1);
        drop(a);
        assert_eq!(waits.await.ok(), Some(Place::Here));
        assert_eq!(s.lock().waiting, 0);
        // a cancelled wait isn't counted any more, and this machine may say it's busy
        let gone =
            tokio::time::timeout(Duration::from_millis(20), s.place(None, Vec::new, || false))
                .await;
        assert!(gone.is_err());
        assert_eq!(s.lock().waiting, 0);
    }
}
