//! pipeline.py's scheduling pieces, for the batch's single-threaded event loop (a tokio current-thread
//! runtime: the batch, like the original's asyncio loop, runs on one thread and hands heavy work to
//! threads of its own): `Gate` (slots handed out most urgent first), limit.py's `Resizable` (a
//! semaphore whose size can change while it's held) and `WorkQueue` (the files to do).

use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;

use tokio::sync::{Notify, oneshot};

/// A waiter: (priority, arrival), lowest first.
struct Waiter {
    prio: i64,
    seq: u64,
    tx: oneshot::Sender<()>,
}

impl PartialEq for Waiter {
    fn eq(&self, o: &Waiter) -> bool {
        (self.prio, self.seq) == (o.prio, o.seq)
    }
}
impl Eq for Waiter {}
impl PartialOrd for Waiter {
    fn partial_cmp(&self, o: &Waiter) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Waiter {
    fn cmp(&self, o: &Waiter) -> std::cmp::Ordering {
        (self.prio, self.seq).cmp(&(o.prio, o.seq))
    }
}

/// `size` slots handed out most urgent first (lowest prio), first come first served within a
/// priority. Keeps the calls that feed the GPU ahead of voiceprints and catalogue backfill.
pub struct Gate {
    free: Cell<i64>,
    waiters: RefCell<BinaryHeap<Reverse<Waiter>>>,
    seq: Cell<u64>,
}

/// A held slot: given back when dropped.
pub struct Slot {
    gate: Rc<Gate>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.gate.release();
    }
}

/// A wait for a slot; a slot granted just as the wait was given up is passed on.
struct Pending {
    rx: Option<oneshot::Receiver<()>>,
    gate: Rc<Gate>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(mut rx) = self.rx.take() {
            rx.close();
            if rx.try_recv().is_ok() {
                self.gate.release(); // granted just as we were cancelled: pass it on
            }
        }
    }
}

impl Gate {
    pub fn new(size: i64) -> Rc<Gate> {
        Rc::new(Gate {
            free: Cell::new(size),
            waiters: RefCell::new(BinaryHeap::new()),
            seq: Cell::new(0),
        })
    }

    pub async fn acquire(self: &Rc<Gate>, prio: i64) -> Slot {
        if self.free.get() > 0 && self.waiters.borrow().is_empty() {
            self.free.set(self.free.get() - 1);
            return Slot { gate: self.clone() };
        }
        let (tx, rx) = oneshot::channel();
        self.seq.set(self.seq.get() + 1);
        self.waiters.borrow_mut().push(Reverse(Waiter {
            prio,
            seq: self.seq.get(),
            tx,
        }));
        let mut pending = Pending {
            rx: Some(rx),
            gate: self.clone(),
        };
        if let Some(rx) = pending.rx.as_mut() {
            let _ = rx.await;
        }
        pending.rx = None;
        Slot { gate: self.clone() }
    }

    fn release(&self) {
        if self.free.get() < 0 {
            // narrowed while busy: this slot goes
            self.free.set(self.free.get() + 1);
            return;
        }
        loop {
            let next = self.waiters.borrow_mut().pop();
            match next {
                Some(Reverse(w)) => {
                    if w.tx.send(()).is_ok() {
                        return;
                    }
                }
                None => break,
            }
        }
        self.free.set(self.free.get() + 1);
    }

    /// Narrow or widen (what's under way finishes; waiters get the new slots).
    pub fn resize(&self, old: i64, new: i64) {
        self.free.set(self.free.get() + new - old);
        while self.free.get() > 0 {
            let next = self.waiters.borrow_mut().pop();
            let Some(Reverse(w)) = next else {
                break;
            };
            if w.tx.send(()).is_ok() {
                self.free.set(self.free.get() - 1);
            }
        }
    }
}

/// limit.py's `Resizable`: a semaphore whose size can change while it's held (narrowing waits for
/// those inside to come out).
pub struct Resizable {
    size: Cell<i64>,
    used: Cell<i64>,
    changed: Notify,
}

pub struct Held {
    sem: Rc<Resizable>,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.sem.used.set(self.sem.used.get() - 1);
        self.sem.changed.notify_waiters();
    }
}

impl Resizable {
    pub fn new(size: i64) -> Rc<Resizable> {
        Rc::new(Resizable {
            size: Cell::new(size.max(1)),
            used: Cell::new(0),
            changed: Notify::new(),
        })
    }

    /// A semaphore that never lets anyone in (`asyncio.Semaphore(0)`: no translation workers).
    pub fn closed() -> Rc<Resizable> {
        Rc::new(Resizable {
            size: Cell::new(0),
            used: Cell::new(0),
            changed: Notify::new(),
        })
    }

    pub async fn acquire(self: &Rc<Resizable>) -> Held {
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.used.get() < self.size.get() {
                self.used.set(self.used.get() + 1);
                return Held { sem: self.clone() };
            }
            notified.await;
        }
    }

    pub fn resize(&self, size: i64) {
        self.size.set(size.max(1));
        self.changed.notify_waiters();
    }

    pub fn size(&self) -> i64 {
        self.size.get()
    }
}

/// An item of work: (priority, order, file). Priority 0: a first pass; 1: a deferred file's
/// second; 2: background work.
pub type Item = (i64, i64, PathBuf);

/// Files to do. GPU work (new files first, then deferred English ones) and background work
/// (cataloguing / voice backfill / translation of files transcribed before). Every lane takes GPU
/// work first; the background lane takes only background work, so it never holds up the GPU feed.
pub struct WorkQueue {
    main: RefCell<BinaryHeap<Reverse<Item>>>,
    bg: RefCell<VecDeque<Item>>,
    changed: Notify,
    pending: Cell<i64>,
    idle: Notify,
}

impl Default for WorkQueue {
    fn default() -> WorkQueue {
        WorkQueue {
            main: RefCell::new(BinaryHeap::new()),
            bg: RefCell::new(VecDeque::new()),
            changed: Notify::new(),
            pending: Cell::new(0),
            idle: Notify::new(),
        }
    }
}

impl WorkQueue {
    pub fn put(&self, item: Item, background: bool) {
        if background {
            self.bg.borrow_mut().push_back(item);
        } else {
            self.main.borrow_mut().push(Reverse(item));
        }
        self.pending.set(self.pending.get() + 1);
        self.changed.notify_waiters();
    }

    pub async fn get(&self, background_only: bool) -> Item {
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !background_only && let Some(Reverse(item)) = self.main.borrow_mut().pop() {
                return item;
            }
            if let Some(item) = self.bg.borrow_mut().pop_front() {
                return item;
            }
            notified.await;
        }
    }

    pub fn done(&self) {
        self.pending.set(self.pending.get() - 1);
        if self.pending.get() <= 0 {
            self.idle.notify_waiters();
        }
    }

    /// An item taken out to wait for something (another copy of it being transcribed): it still
    /// counts, so the queue isn't done without it.
    pub fn keep(&self) {
        self.pending.set(self.pending.get() + 1);
    }

    /// A kept item back in line (counted already).
    pub fn bring_back(&self, item: Item) {
        self.main.borrow_mut().push(Reverse(item));
        self.changed.notify_waiters();
    }

    pub async fn join(&self) {
        loop {
            let notified = self.idle.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.pending.get() <= 0 {
                return;
            }
            notified.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local<F: std::future::Future>(f: F) -> F::Output {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        tokio::task::LocalSet::new().block_on(&rt, f)
    }

    #[test]
    fn the_gate_serves_the_most_urgent_first() {
        local(async {
            let gate = Gate::new(1);
            let order = Rc::new(RefCell::new(Vec::new()));
            let first = gate.acquire(0).await;
            let mut tasks = Vec::new();
            for (name, prio) in [("bg", 2), ("vp", 1), ("gpu", 0), ("gpu2", 0)] {
                let (g, o) = (gate.clone(), order.clone());
                tasks.push(tokio::task::spawn_local(async move {
                    let _slot = g.acquire(prio).await;
                    o.borrow_mut().push(name);
                    tokio::task::yield_now().await;
                }));
            }
            tokio::task::yield_now().await;
            drop(first);
            for t in tasks {
                t.await.expect("task");
            }
            assert_eq!(*order.borrow(), vec!["gpu", "gpu2", "vp", "bg"]);
        });
    }

    #[test]
    fn a_wait_given_up_passes_its_slot_on() {
        local(async {
            let gate = Gate::new(1);
            let held = gate.acquire(0).await;
            let g = gate.clone();
            let waiter = tokio::task::spawn_local(async move { g.acquire(0).await });
            tokio::task::yield_now().await;
            waiter.abort();
            let _ = waiter.await;
            drop(held);
            let again =
                tokio::time::timeout(std::time::Duration::from_secs(1), gate.acquire(0)).await;
            assert!(again.is_ok());
        });
    }

    #[test]
    fn the_queue_puts_first_passes_before_deferred_and_counts_kept_items() {
        local(async {
            let q = WorkQueue::default();
            q.put((1, 0, "deferred".into()), false);
            q.put((0, 5, "b".into()), false);
            q.put((0, 1, "a".into()), false);
            q.put((2, 9, "bg".into()), true);
            assert_eq!(q.get(true).await.2, PathBuf::from("bg"));
            assert_eq!(q.get(false).await.2, PathBuf::from("a"));
            assert_eq!(q.get(false).await.2, PathBuf::from("b"));
            assert_eq!(q.get(false).await.2, PathBuf::from("deferred"));
            for _ in 0..4 {
                q.done();
            }
            q.keep();
            let joined = tokio::time::timeout(std::time::Duration::from_millis(50), q.join()).await;
            assert!(joined.is_err()); // a kept item still counts
            q.done();
            q.join().await;
        });
    }

    #[test]
    fn a_resizable_semaphore_narrows_and_widens() {
        local(async {
            let sem = Resizable::new(2);
            let a = sem.acquire().await;
            let _b = sem.acquire().await;
            sem.resize(1);
            drop(a);
            let third =
                tokio::time::timeout(std::time::Duration::from_millis(50), sem.acquire()).await;
            assert!(third.is_err()); // still one inside, and the size is one
            sem.resize(3);
            let fourth =
                tokio::time::timeout(std::time::Duration::from_millis(50), sem.acquire()).await;
            assert!(fourth.is_ok());
        });
    }
}
