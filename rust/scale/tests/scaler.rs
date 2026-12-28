//! The keeper against the pretend provider: starts on demand, joins, holds runs, stops when idle, respects the
//! budget, cleans up after a restart.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fusion_sandbox::Pools;
use fusion_scale::cloud::BoxFut;
use fusion_scale::scaler::Clock;
use fusion_scale::{Fake, Grant, Grants, Joiner, Phase, Pool, Scaler, Spend, Ticket};

fn home(name: &str) -> PathBuf {
    let base = std::env::var_os("TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(format!("fusion-scale-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    base
}

#[derive(Default)]
struct FakeJoin {
    ready: Mutex<HashSet<String>>,
    /// Join as soon as asked.
    eager: bool,
    forgotten: Mutex<Vec<String>>,
    prepared: Mutex<u32>,
}

impl Joiner for FakeJoin {
    fn prepare<'a>(&'a self, pool: &'a Pool, name: &'a str) -> BoxFut<'a, Result<Ticket, String>> {
        Box::pin(async move {
            let mut n = self.prepared.lock().unwrap();
            *n += 1;
            Ok(Ticket {
                node: format!("NODE-{name}"),
                user_data: format!("#!/bin/sh\n# {} {name}\n", pool.id),
            })
        })
    }
    fn seen<'a>(&'a self, _node: &'a str, _address: &'a str) -> BoxFut<'a, ()> {
        Box::pin(async {})
    }
    fn ready<'a>(&'a self, node: &'a str) -> BoxFut<'a, bool> {
        Box::pin(async move { self.eager || self.ready.lock().unwrap().contains(node) })
    }
    fn forget<'a>(&'a self, node: &'a str) -> BoxFut<'a, ()> {
        Box::pin(async move { self.forgotten.lock().unwrap().push(node.into()) })
    }
}

struct Time(Arc<Mutex<f64>>);

impl Time {
    fn new() -> (Time, Clock) {
        let t = Arc::new(Mutex::new(1_000_000.0));
        let c = t.clone();
        (Time(t), Arc::new(move || *c.lock().unwrap()))
    }
    fn add(&self, s: f64) {
        *self.0.lock().unwrap() += s;
    }
}

fn gpu() -> Pool {
    Pool {
        id: "gpu".into(),
        name: "GPU".into(),
        max: 2,
        slots: 1,
        grant: Grant::Standing,
        ..Pool::default()
    }
}

#[tokio::test]
async fn nothing_is_rented_until_work_waits() {
    let h = home("idle");
    fusion_scale::pool::save_pools(&h, &[gpu()]).unwrap();
    let fake = Fake::new(1.0);
    let (_t, clock) = Time::new();
    let s = Scaler::new(&h, fake.clone(), Arc::new(FakeJoin::default()), None, clock);
    s.tick().await;
    s.tick().await;
    assert_eq!(fake.state().launched.len(), 0);
    assert_eq!(s.machines()[0].place, "pool:gpu");
}

#[tokio::test]
async fn a_run_starts_a_machine_waits_for_it_to_join_and_gives_it_back() {
    let h = home("run");
    fusion_scale::pool::save_pools(&h, &[gpu()]).unwrap();
    let fake = Fake::new(2.5);
    let join = Arc::new(FakeJoin::default());
    let (t, clock) = Time::new();
    let spent = Arc::new(Mutex::new(Vec::<(String, f64)>::new()));
    let rec = spent.clone();
    let spend = Spend {
        check: Arc::new(|_, usd| {
            if usd <= 100.0 {
                Ok(())
            } else {
                Err("over".into())
            }
        }),
        record: Arc::new(move |_, what, usd| rec.lock().unwrap().push((what.into(), usd))),
        meter: None,
    };
    let s = Scaler::new(&h, fake.clone(), join.clone(), Some(spend), clock);
    let keeper = tokio::spawn(s.clone().run());

    let s2 = s.clone();
    let run = tokio::spawn(async move { s2.acquire_machine("gpu", "a test run", None).await });
    // the keeper starts one machine for the waiting run
    for _ in 0..50 {
        if fake.state().launched.len() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(fake.state().launched.len(), 1);
    assert!(fake.state().launched[0].1.contains("fusion-gpu-1"));
    assert!(!run.is_finished(), "it waits until the machine joined");
    // it joins
    join.ready
        .lock()
        .unwrap()
        .insert("NODE-fusion-gpu-1".into());
    s.tick().await;
    let lease = tokio::time::timeout(Duration::from_secs(10), run)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(lease.node, "NODE-fusion-gpu-1");
    let st = s.status();
    assert_eq!(st["pools"][0]["machines"][0]["runs"], 1);

    // busy: not stopped however long
    t.add(3600.0);
    s.tick().await;
    assert_eq!(fake.running(), 1);
    // given back, then idle for 10 minutes: stopped, its cost written, its key forgotten
    drop(lease);
    t.add(9.0 * 60.0);
    s.tick().await;
    assert_eq!(fake.running(), 1);
    t.add(61.0);
    s.tick().await;
    assert_eq!(fake.running(), 0);
    let spent = spent.lock().unwrap().clone();
    assert_eq!(spent.len(), 1);
    assert!((spent[0].1 - 2.5 * (3600.0 + 9.0 * 60.0 + 61.0) / 3600.0).abs() < 0.01);
    assert_eq!(*join.forgotten.lock().unwrap(), ["NODE-fusion-gpu-1"]);
    keeper.abort();
}

#[tokio::test]
async fn a_start_that_would_break_the_budget_is_refused_and_the_run_hears_why() {
    let h = home("budget");
    fusion_scale::pool::save_pools(&h, &[gpu()]).unwrap();
    let fake = Fake::new(50.0);
    let spend = Spend {
        check: Arc::new(|_, usd| {
            if usd <= 100.0 {
                Ok(())
            } else {
                Err("this month's AI budget has $100 left".into())
            }
        }),
        record: Arc::new(|_, _, _| {}),
        meter: None,
    };
    let (_t, clock) = Time::new();
    let s = Scaler::new(
        &h,
        fake.clone(),
        Arc::new(FakeJoin::default()),
        Some(spend),
        clock,
    );
    let keeper = tokio::spawn(s.clone().run());
    let err = tokio::time::timeout(Duration::from_secs(10), s.acquire_machine("gpu", "x", None))
        .await
        .unwrap()
        .err()
        .unwrap();
    assert!(err.contains("$400.00"), "{err}");
    assert!(err.contains("AI budget"), "{err}");
    assert_eq!(fake.state().launched.len(), 0);
    keeper.abort();
}

#[tokio::test]
async fn after_a_restart_known_machines_are_kept_and_unknown_ones_stopped() {
    let h = home("restart");
    let pool = Pool { min: 1, ..gpu() };
    fusion_scale::pool::save_pools(&h, &[pool]).unwrap();
    let fake = Fake::new(1.0);
    let (t, clock) = Time::new();
    let join = Arc::new(FakeJoin {
        eager: true,
        ..FakeJoin::default()
    });
    {
        let s = Scaler::new(&h, fake.clone(), join.clone(), None, clock.clone());
        s.tick().await;
        s.tick().await;
        assert_eq!(fake.running(), 1);
        assert_eq!(s.status()["pools"][0]["machines"][0]["phase"], "ready");
    }
    // a machine started by hand with the pool's tag, unknown to Fusion
    let stray = fake.with(|st| {
        st.count += 1;
        let id = format!("i-stray{}", st.count);
        st.machines.insert(
            id.clone(),
            fusion_scale::Seen {
                id: id.clone(),
                name: "x".into(),
                state: "running".into(),
                address: String::new(),
            },
        );
        st.pool_of.insert(id.clone(), "gpu".into());
        id
    });
    t.add(30.0);
    let s = Scaler::new(&h, fake.clone(), join, None, clock);
    s.tick().await;
    assert_eq!(fake.running(), 1);
    assert_eq!(fake.state().terminated, [stray.unwrap()]);
    assert_eq!(
        s.status()["pools"][0]["machines"].as_array().unwrap().len(),
        1
    );
}

#[tokio::test]
async fn a_pool_removed_from_the_settings_stops_its_machines() {
    let h = home("removed");
    fusion_scale::pool::save_pools(&h, &[Pool { min: 1, ..gpu() }]).unwrap();
    let fake = Fake::new(1.0);
    let (_t, clock) = Time::new();
    let join = Arc::new(FakeJoin {
        eager: true,
        ..FakeJoin::default()
    });
    let s = Scaler::new(&h, fake.clone(), join, None, clock);
    s.tick().await;
    s.tick().await;
    assert_eq!(fake.running(), 1);
    fusion_scale::pool::save_pools(&h, &[]).unwrap();
    s.tick().await;
    assert_eq!(fake.running(), 0);
    let st = fusion_scale::pool::load_state(&h);
    assert!(st.machines.is_empty());
    assert!(st.log.iter().any(|e| e.what.contains("turned off")));
    assert!(!st.machines.iter().any(|m| m.phase == Phase::Stopping));
}

#[test]
fn pools_with_problems_are_not_saved() {
    let h = home("problems");
    let bad = Pool {
        id: "a b".into(),
        min: 3,
        max: 1,
        ..Pool::default()
    };
    let e = fusion_scale::pool::save_pools(&h, &[bad]).unwrap_err();
    assert!(e.contains("letters, digits"), "{e}");
    assert!(e.contains("can't be more than"), "{e}");
    assert!(fusion_scale::pool::load_pools(&h).unwrap().is_empty());
}

/// Approvals as the owner gives them: `answers[id]` once answered.
#[derive(Default)]
struct Owner {
    asked: Mutex<Vec<(String, String, f64)>>,
    answers: Mutex<std::collections::HashMap<String, bool>>,
}

impl Owner {
    fn grants(self: &Arc<Owner>) -> Grants {
        let a = self.clone();
        let b = self.clone();
        Grants {
            ask: Arc::new(move |p: &Pool, what: &str, usd: f64| {
                let mut asked = a.asked.lock().unwrap();
                asked.push((p.id.clone(), what.into(), usd));
                Ok(format!("{}", asked.len()))
            }),
            answer: Arc::new(move |id: &str| b.answers.lock().unwrap().get(id).copied()),
        }
    }
    fn answer(&self, id: &str, yes: bool) {
        self.answers.lock().unwrap().insert(id.into(), yes);
    }
}

async fn until(what: impl Fn() -> bool) {
    for _ in 0..100 {
        if what() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_pool_that_asks_starts_a_machine_only_once_the_owner_approves() {
    let h = home("ask");
    let pool = Pool {
        grant: Grant::Ask,
        spot: true,
        ..gpu()
    };
    fusion_scale::pool::save_pools(&h, &[pool]).unwrap();
    let fake = Fake::new(0.5);
    let join = Arc::new(FakeJoin {
        eager: true,
        ..FakeJoin::default()
    });
    let (_t, clock) = Time::new();
    let s = Scaler::new(&h, fake.clone(), join, None, clock);
    let owner = Arc::new(Owner::default());
    s.set_grants(Some(owner.grants()));
    let s2 = s.clone();
    let run = tokio::spawn(async move { s2.acquire_machine("gpu", "a run", None).await });
    until(|| !owner.asked.lock().unwrap().is_empty()).await;
    s.tick().await;
    s.tick().await;
    // asked once, nothing started while it waits, and the run still waits
    let asked = owner.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert!(
        asked[0].1.contains("spot machine for the pool GPU"),
        "{}",
        asked[0].1
    );
    assert!((asked[0].2 - 0.5 * 8.0).abs() < 1e-9);
    assert_eq!(fake.state().launched.len(), 0);
    assert!(!run.is_finished());
    assert!(s.status()["pools"][0]["asked"]["id"] == "1");
    // approved: one machine starts, a spot one, and the run gets it
    owner.answer("1", true);
    s.tick().await;
    s.tick().await;
    let lease = tokio::time::timeout(Duration::from_secs(10), run)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(fake.state().launched.len(), 1);
    assert_eq!(s.status()["pools"][0]["machines"][0]["spot"], true);
    assert!(s.status()["pools"][0]["asked"].is_null());
    drop(lease);
}

#[tokio::test]
async fn a_declined_start_fails_the_waiting_run_with_why() {
    let h = home("declined");
    fusion_scale::pool::save_pools(
        &h,
        &[Pool {
            grant: Grant::Ask,
            ..gpu()
        }],
    )
    .unwrap();
    let fake = Fake::new(0.5);
    let (_t, clock) = Time::new();
    let s = Scaler::new(&h, fake.clone(), Arc::new(FakeJoin::default()), None, clock);
    let owner = Arc::new(Owner::default());
    s.set_grants(Some(owner.grants()));
    let keeper = tokio::spawn(s.clone().run());
    let s2 = s.clone();
    let run = tokio::spawn(async move { s2.acquire_machine("gpu", "a run", None).await });
    until(|| !owner.asked.lock().unwrap().is_empty()).await;
    owner.answer("1", false);
    let err = tokio::time::timeout(Duration::from_secs(10), run)
        .await
        .unwrap()
        .unwrap()
        .err()
        .unwrap();
    assert!(err.contains("you declined"), "{err}");
    assert_eq!(fake.state().launched.len(), 0);
    keeper.abort();
}

#[tokio::test]
async fn a_pool_that_asks_with_nobody_to_ask_starts_nothing() {
    let h = home("nobody");
    fusion_scale::pool::save_pools(
        &h,
        &[Pool {
            grant: Grant::Ask,
            ..gpu()
        }],
    )
    .unwrap();
    let fake = Fake::new(0.5);
    let (_t, clock) = Time::new();
    let s = Scaler::new(&h, fake.clone(), Arc::new(FakeJoin::default()), None, clock);
    let keeper = tokio::spawn(s.clone().run());
    let err = tokio::time::timeout(Duration::from_secs(10), s.acquire_machine("gpu", "x", None))
        .await
        .unwrap()
        .err()
        .unwrap();
    assert!(err.contains("asks you before each start"), "{err}");
    assert_eq!(fake.state().launched.len(), 0);
    keeper.abort();
}

#[tokio::test]
async fn a_standing_grant_that_ended_starts_nothing() {
    let h = home("ended");
    let (_t, clock) = Time::new();
    fusion_scale::pool::save_pools(
        &h,
        &[Pool {
            grant_until: clock() - 1.0,
            ..gpu()
        }],
    )
    .unwrap();
    let fake = Fake::new(0.5);
    let s = Scaler::new(&h, fake.clone(), Arc::new(FakeJoin::default()), None, clock);
    let keeper = tokio::spawn(s.clone().run());
    let err = tokio::time::timeout(Duration::from_secs(10), s.acquire_machine("gpu", "x", None))
        .await
        .unwrap()
        .err()
        .unwrap();
    assert!(
        err.contains("standing grant for this pool has ended"),
        "{err}"
    );
    keeper.abort();
}

#[tokio::test]
async fn a_spot_machine_taken_back_is_recorded_replaced_and_its_runs_hear_it() {
    let h = home("spot");
    fusion_scale::pool::save_pools(
        &h,
        &[Pool {
            min: 1,
            spot: true,
            ..gpu()
        }],
    )
    .unwrap();
    let fake = Fake::new(1.0);
    let join = Arc::new(FakeJoin {
        eager: true,
        ..FakeJoin::default()
    });
    let spent = Arc::new(Mutex::new(Vec::<(String, f64)>::new()));
    let rec = spent.clone();
    let spend = Spend {
        check: Arc::new(|_, _| Ok(())),
        record: Arc::new(move |_, what, usd| rec.lock().unwrap().push((what.into(), usd))),
        meter: None,
    };
    let (t, clock) = Time::new();
    let s = Scaler::new(&h, fake.clone(), join, Some(spend), clock);
    s.tick().await;
    s.tick().await;
    let lease = s.acquire_machine("gpu", "a run", None).await.unwrap();
    assert_eq!(lease.node, "NODE-fusion-gpu-1");
    t.add(1800.0);
    fake.interrupt("i-fake0001");
    // the run on it failed: the pools say its machine was taken back (they look at the provider first)
    assert!(s.lost("NODE-fusion-gpu-1").await);
    assert!(!s.lost("NODE-nobody").await);
    drop(lease);
    let spent = spent.lock().unwrap().clone();
    assert_eq!(spent.len(), 1);
    assert!((spent[0].1 - 0.5).abs() < 0.01);
    let st = fusion_scale::pool::load_state(&h);
    assert_eq!(st.interrupted, 1);
    assert!(
        st.log
            .iter()
            .any(|e| e.what.contains("took the spot machine back"))
    );
    // min 1: a new one starts in its place
    s.tick().await;
    assert_eq!(fake.state().launched.len(), 2);
}

#[tokio::test]
async fn a_meter_writes_the_cost_and_can_stop_a_machine() {
    let h = home("meter");
    fusion_scale::pool::save_pools(
        &h,
        &[Pool {
            id: "cpu".into(),
            min: 1,
            max: 1,
            ..gpu()
        }],
    )
    .unwrap();
    let fake = Fake::new(1.0);
    let join = Arc::new(FakeJoin {
        eager: true,
        ..FakeJoin::default()
    });
    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let (l1, l2, l3) = (log.clone(), log.clone(), log.clone());
    let cap = Arc::new(Mutex::new(None::<String>));
    let c = cap.clone();
    let spend = Spend {
        check: Arc::new(|_, _| Ok(())),
        record: Arc::new(|_, _, _| panic!("a metered machine isn't recorded at the end")),
        meter: Some(fusion_scale::Meters {
            start: Arc::new(move |p, m| {
                l1.lock()
                    .unwrap()
                    .push(format!("start {} {} {}", p.id, m.name, m.usd_per_hour));
                7
            }),
            tick: Arc::new(move |id| {
                l2.lock().unwrap().push(format!("tick {id}"));
                c.lock().unwrap().clone()
            }),
            stop: Arc::new(move |id| {
                l3.lock().unwrap().push(format!("stop {id}"));
                0.42
            }),
        }),
    };
    let (_t, clock) = Time::new();
    let s = Scaler::new(&h, fake.clone(), join, Some(spend), clock);
    s.tick().await;
    assert_eq!(fake.state().launched.len(), 1);
    assert_eq!(fusion_scale::pool::load_state(&h).machines[0].meter, 7);
    s.tick().await;
    *cap.lock().unwrap() = Some("the grant's cap of $1.00 is reached".into());
    s.tick().await;
    let st = fusion_scale::pool::load_state(&h);
    // the first is gone; min 1 starts another (which asks the budgets again first)
    assert!(
        st.machines.iter().all(|m| m.id != "i-fake0001"),
        "{:?}",
        st.machines
    );
    assert!(
        st.log
            .iter()
            .any(|e| e.what.contains("grant's cap") && e.what.contains("stopping")),
        "{:?}",
        st.log
    );
    assert!(st.log.iter().any(|e| e.what.contains("about $0.42")));
    let log = log.lock().unwrap().clone();
    assert_eq!(log[0], "start cpu fusion-cpu-1 1");
    assert!(log.contains(&"tick 7".to_string()));
    assert!(log.contains(&"stop 7".to_string()), "{log:?}");
}

#[tokio::test]
async fn the_owners_own_machines_are_used_before_anything_is_rented() {
    let h = home("own");
    fusion_scale::pool::save_pools(&h, &[gpu()]).unwrap();
    let fake = Fake::new(1.0);
    let join = Arc::new(FakeJoin {
        eager: true,
        ..FakeJoin::default()
    });
    let (_t, clock) = Time::new();
    let s = Scaler::new(&h, fake.clone(), join, None, clock);
    s.set_own_machines(Arc::new(|_| vec!["MY-MAC".to_string()]));
    let keeper = tokio::spawn(s.clone().run());

    // the first run goes to the owner's own machine: nothing rented
    let first = s.acquire_machine("gpu", "run one", None).await.unwrap();
    assert_eq!(first.node, "MY-MAC");
    s.tick().await;
    assert_eq!(fake.state().launched.len(), 0);
    assert!(
        s.status()
            .to_string()
            .contains("runs on your own machine MY-MAC"),
        "the pool's log says where it went"
    );

    // the own machine is full (one run at once): the next run rents a machine
    let second = tokio::time::timeout(
        Duration::from_secs(10),
        s.acquire_machine("gpu", "run two", None),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(second.node, "NODE-fusion-gpu-1");
    assert_eq!(fake.state().launched.len(), 1);

    // given back: the own machine takes the next run again
    drop(first);
    let third = s.acquire_machine("gpu", "run three", None).await.unwrap();
    assert_eq!(third.node, "MY-MAC");
    drop((second, third));
    keeper.abort();
}

#[tokio::test]
async fn a_pool_told_not_to_use_own_machines_rents_straight_away() {
    let h = home("own-off");
    let pool = Pool {
        own_first: false,
        ..gpu()
    };
    fusion_scale::pool::save_pools(&h, &[pool]).unwrap();
    let fake = Fake::new(1.0);
    let join = Arc::new(FakeJoin {
        eager: true,
        ..FakeJoin::default()
    });
    let (_t, clock) = Time::new();
    let s = Scaler::new(&h, fake.clone(), join, None, clock);
    s.set_own_machines(Arc::new(|_| vec!["MY-MAC".to_string()]));
    let keeper = tokio::spawn(s.clone().run());
    let lease = tokio::time::timeout(
        Duration::from_secs(10),
        s.acquire_machine("gpu", "a run", None),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(lease.node, "NODE-fusion-gpu-1");
    drop(lease);
    keeper.abort();
}

#[tokio::test]
async fn a_step_tries_an_own_gpu_machine_before_renting() {
    let h = home("own-step");
    fusion_scale::pool::save_pools(&h, &[gpu()]).unwrap();
    let fake = Fake::new(1.0);
    let join = Arc::new(FakeJoin {
        eager: true,
        ..FakeJoin::default()
    });
    let (_t, clock) = Time::new();
    let s = Scaler::new(&h, fake.clone(), join, None, clock);
    // one own machine runs sandboxes, another has whisper on its GPU
    s.set_own_machines(Arc::new(|step| {
        vec![
            match step {
                None => "MY-MAC",
                Some("asr.whisper") => "MY-GPU-BOX",
                Some(_) => return Vec::new(),
            }
            .to_string(),
        ]
    }));
    let keeper = tokio::spawn(s.clone().run());
    let first = s
        .acquire_step("gpu", "whisper one", "asr.whisper")
        .await
        .unwrap();
    assert_eq!(first.node, "MY-GPU-BOX");
    s.tick().await;
    assert!(fake.state().launched.is_empty(), "nothing rented");
    // it's busy: the next one rents
    let second = tokio::time::timeout(
        Duration::from_secs(10),
        s.acquire_step("gpu", "whisper two", "asr.whisper"),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(second.node, "NODE-fusion-gpu-1");
    drop((first, second));
    keeper.abort();
}

/// Work goes to the machines a full pool has, ahead of its turn, so they've enough to do while this computer is
/// away; and once it's back, they're held until their work is fetched (ADR-156).
#[tokio::test]
async fn a_full_pool_gets_work_ahead_and_a_restart_holds_its_machines_again() {
    let h = home("ahead");
    let pool = Pool { max: 1, ..gpu() };
    fusion_scale::pool::save_pools(&h, &[pool]).unwrap();
    let fake = Fake::new(1.0);
    let join = Arc::new(FakeJoin {
        eager: true,
        ..FakeJoin::default()
    });
    let (t, clock) = Time::new();
    let s = Scaler::new(&h, fake.clone(), join.clone(), None, clock.clone());
    let keeper = tokio::spawn(s.clone().run());
    let mut all = Vec::new();
    for n in 0..5 {
        let what = format!("whisper {n}");
        let l = tokio::time::timeout(
            Duration::from_secs(10),
            s.acquire_step("gpu", &what, "asr.whisper"),
        );
        all.push(l.await.unwrap().unwrap());
    }
    assert!(all.iter().all(|l| l.node == "NODE-fusion-gpu-1"));
    assert_eq!(fake.state().launched.len(), 1);
    // a sandbox still waits for room
    let sandbox = tokio::time::timeout(
        Duration::from_millis(300),
        s.acquire_machine("gpu", "a sandbox", None),
    );
    assert!(sandbox.await.is_err());
    keeper.abort();
    drop(s);

    // this computer was away for an hour
    t.add(3600.0);
    let s = Scaler::new(&h, fake.clone(), join, None, clock);
    let held = s.hold("NODE-fusion-gpu-1");
    assert!(held.is_some() && s.hold("ANOTHER").is_none());
    s.tick().await;
    t.add(1800.0);
    s.tick().await;
    assert_eq!(fake.running(), 1, "its work isn't fetched yet");
    drop(held);
    t.add(601.0);
    s.tick().await;
    assert_eq!(fake.running(), 0);
}
