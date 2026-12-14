//! What a pool should do now: which machines to stop and how many to start. A pure function of the pool's
//! settings, its machines, the runs waiting for one and the time, so every rule is tested without a provider.

use crate::pool::{Machine, Phase, Pool};

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Start one machine.
    Launch,
    /// Stop this machine (provider id), and why, in words.
    Stop { id: String, why: String },
}

fn hours(h: f64) -> String {
    if (h - h.round()).abs() < 1e-9 {
        format!("{h:.0}")
    } else {
        format!("{h:.1}")
    }
}

/// The actions for one pool. `machines` are the pool's; `waiting` the runs waiting for room on one.
pub fn decide(pool: &Pool, machines: &[Machine], waiting: u32, now: f64) -> Vec<Action> {
    let mut out = Vec::new();
    let mut keep: Vec<&Machine> = Vec::new();
    for m in machines.iter().filter(|m| m.phase != Phase::Stopping) {
        if now - m.launched >= pool.max_hours * 3600.0 {
            out.push(Action::Stop {
                id: m.id.clone(),
                why: format!(
                    "it ran for {} hours, the pool's limit",
                    hours(pool.max_hours)
                ),
            });
        } else if m.phase == Phase::Starting && now - m.launched >= pool.boot_minutes * 60.0 {
            out.push(Action::Stop {
                id: m.id.clone(),
                why: format!(
                    "it didn't join within {} minutes of starting",
                    hours(pool.boot_minutes)
                ),
            });
        } else {
            keep.push(m);
        }
    }
    if !pool.enabled {
        for m in keep.iter().filter(|m| m.active == 0) {
            out.push(Action::Stop {
                id: m.id.clone(),
                why: "the pool is turned off".into(),
            });
        }
        return out;
    }
    let slots = pool.slots();
    let capacity = keep.len() as u32 * slots;
    let used: u32 = keep.iter().map(|m| m.active).sum();
    let need = used + waiting;
    let count = keep.len() as u32;
    let room = pool.max.saturating_sub(count);
    let for_work = if need > capacity {
        (need - capacity).div_ceil(slots)
    } else {
        0
    };
    let for_min = pool.min.saturating_sub(count);
    let launches = for_work.max(for_min).min(room);
    for _ in 0..launches {
        out.push(Action::Launch);
    }
    if waiting == 0 && launches == 0 {
        // idle ones go, the longest idle first, down to the minimum
        let mut idle: Vec<&&Machine> = keep
            .iter()
            .filter(|m| {
                m.phase == Phase::Ready
                    && m.active == 0
                    && now - m.last_busy >= pool.idle_minutes * 60.0
            })
            .collect();
        idle.sort_by(|a, b| a.last_busy.total_cmp(&b.last_busy));
        let mut left = count;
        for m in idle {
            if left <= pool.min {
                break;
            }
            out.push(Action::Stop {
                id: m.id.clone(),
                why: format!(
                    "it had nothing to do for {} minutes",
                    hours(pool.idle_minutes)
                ),
            });
            left -= 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool() -> Pool {
        Pool {
            id: "gpu".into(),
            max: 3,
            slots: 2,
            ..Pool::default()
        }
    }

    fn machine(id: &str, phase: Phase, active: u32, launched: f64, last_busy: f64) -> Machine {
        Machine {
            id: id.into(),
            pool: "gpu".into(),
            phase,
            active,
            launched,
            last_busy,
            ..Machine::default()
        }
    }

    fn launches(a: &[Action]) -> usize {
        a.iter().filter(|x| **x == Action::Launch).count()
    }

    fn stops(a: &[Action]) -> Vec<String> {
        a.iter()
            .filter_map(|x| match x {
                Action::Stop { id, .. } => Some(id.clone()),
                Action::Launch => None,
            })
            .collect()
    }

    #[test]
    fn an_idle_pool_with_no_minimum_does_nothing() {
        assert!(decide(&pool(), &[], 0, 1000.0).is_empty());
    }

    #[test]
    fn waiting_work_starts_machines_up_to_the_most() {
        // 3 waiting at 2 a machine: 2 machines
        assert_eq!(launches(&decide(&pool(), &[], 3, 0.0)), 2);
        // 20 waiting: never more than 3
        assert_eq!(launches(&decide(&pool(), &[], 20, 0.0)), 3);
        // one starting already counts: 2 waiting fit on it
        let m = [machine("a", Phase::Starting, 0, 0.0, 0.0)];
        assert_eq!(launches(&decide(&pool(), &m, 2, 10.0)), 0);
        assert_eq!(launches(&decide(&pool(), &m, 3, 10.0)), 1);
    }

    #[test]
    fn a_minimum_is_kept_running() {
        let p = Pool { min: 1, ..pool() };
        assert_eq!(launches(&decide(&p, &[], 0, 0.0)), 1);
        let m = [machine("a", Phase::Ready, 0, 0.0, 0.0)];
        assert!(decide(&p, &m, 0, 100_000.0 / 10.0).is_empty());
    }

    #[test]
    fn idle_machines_stop_after_the_idle_time_but_not_busy_ones() {
        let m = [
            machine("busy", Phase::Ready, 1, 0.0, 0.0),
            machine("idle", Phase::Ready, 0, 0.0, 0.0),
            machine("fresh", Phase::Ready, 0, 0.0, 590.0),
        ];
        assert_eq!(stops(&decide(&pool(), &m, 0, 601.0)), ["idle"]);
        // nothing stops while runs wait
        assert!(stops(&decide(&pool(), &m, 1, 601.0)).is_empty());
    }

    #[test]
    fn the_hour_limit_stops_even_a_busy_machine() {
        let m = [machine("a", Phase::Ready, 2, 0.0, 0.0)];
        let a = decide(&pool(), &m, 0, 8.0 * 3600.0);
        assert_eq!(stops(&a), ["a"]);
        assert!(matches!(&a[0], Action::Stop { why, .. } if why.contains("8 hours")));
    }

    #[test]
    fn a_machine_that_never_joins_is_stopped() {
        let m = [machine("a", Phase::Starting, 0, 0.0, 0.0)];
        assert!(decide(&pool(), &m, 0, 14.0 * 60.0).is_empty());
        let a = decide(&pool(), &m, 1, 15.0 * 60.0);
        assert_eq!(stops(&a), ["a"]);
        // and the waiting run gets a new one
        assert_eq!(launches(&a), 1);
    }

    #[test]
    fn a_pool_turned_off_lets_busy_machines_finish() {
        let p = Pool {
            enabled: false,
            ..pool()
        };
        let m = [
            machine("busy", Phase::Ready, 1, 0.0, 0.0),
            machine("idle", Phase::Ready, 0, 0.0, 0.0),
        ];
        let a = decide(&p, &m, 5, 10.0);
        assert_eq!(stops(&a), ["idle"]);
        assert_eq!(launches(&a), 0);
    }
}
