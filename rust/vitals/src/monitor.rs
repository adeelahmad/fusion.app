//! Live monitoring: this machine's processor, memory and graphics every couple of seconds (every ten while nobody
//! looks and Fusion does nothing), the last ten minutes kept in memory, and limits that raise an alert when one stays
//! over for a while.
//!
//! One sampler per process ([`global`]), started on first use: the web app's Monitor page and header meter, and
//! the node link's `vitals` question (so the machine asking sees this one's charts), read the same history.
//!
//! The readings are [`Vitals::sample`]'s (NVIDIA through nvidia-smi; Apple Silicon's GPU through macmon's
//! IOReport, its memory through the accelerator's "In use system memory"), plus each core, the busiest
//! programs, Fusion's own share, and every NVIDIA card when there are several. Apple's GPU shares the
//! machine's memory, so its total is the machine's.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use pycompat::{Dict, Py};

use crate::{Vitals, cmd, int, num, round, s};

/// A reading this often.
pub const EVERY: Duration = Duration::from_secs(2);
/// A reading this often while nobody looks and Fusion does nothing: what a reading costs (every process listed, `ioreg` run, the Mac's own
/// meters read) is most of what Fusion uses at rest.
pub const RESTING: Duration = Duration::from_secs(10);
/// Fusion's share of the machine (%) from which it's at work: then what follows how busy the machine is needs every
/// reading, looked at or not.
const AT_WORK: f64 = 3.0;
/// Someone who asked for the readings counts as looking for this long.
const LOOKING: Duration = Duration::from_secs(30);
/// How many readings are kept: ten minutes.
pub const KEEP: usize = 300;
/// The programs listed with each reading, busiest first.
pub const TOP: usize = 6;
/// The alerts kept.
pub const ALERTS: usize = 50;

/// When an alert is raised. A limit of 0 is off.
#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    pub on: bool,
    /// Processor, % of all cores.
    pub cpu: f64,
    /// Memory in use, % of the machine's.
    pub memory: f64,
    /// Graphics, % busy.
    pub gpu: f64,
    /// Graphics memory in use, % of the card's (Apple: of the machine's, which it shares).
    pub gpu_memory: f64,
    /// How long a reading has to stay over its limit.
    pub seconds: f64,
}

impl Default for Limits {
    /// Memory and graphics memory at 90% for a minute; the processor and graphics are busy on purpose while
    /// work runs, so their limits start off.
    fn default() -> Limits {
        Limits {
            on: true,
            cpu: 0.0,
            memory: 90.0,
            gpu: 0.0,
            gpu_memory: 90.0,
            seconds: 60.0,
        }
    }
}

/// What each limit watches: its key, its name in an alert, the reading.
const WATCHED: [(&str, &str); 4] = [
    ("cpu", "Processor"),
    ("memory", "Memory"),
    ("gpu", "Graphics"),
    ("gpu_memory", "Graphics memory"),
];

impl Limits {
    fn of(&self, key: &str) -> f64 {
        match key {
            "cpu" => self.cpu,
            "memory" => self.memory,
            "gpu" => self.gpu,
            "gpu_memory" => self.gpu_memory,
            _ => 0.0,
        }
    }

    pub fn to_dict(&self) -> Dict {
        let mut d = Dict::new();
        d.insert(s("on"), Py::Bool(self.on));
        for (k, _) in WATCHED {
            d.insert(s(k), Py::Float(self.of(k)));
        }
        d.insert(s("seconds"), Py::Float(self.seconds));
        d
    }

    /// The limits a dict sets (the rest as they are); None when a value is out of range.
    pub fn with(&self, d: &Dict) -> Option<Limits> {
        let mut out = self.clone();
        if let Some(Py::Bool(b)) = d.get_str("on") {
            out.on = *b;
        }
        for (k, _) in WATCHED {
            if let Some(v) = num(d, k) {
                if !(0.0..=100.0).contains(&v) {
                    return None;
                }
                match k {
                    "cpu" => out.cpu = v,
                    "memory" => out.memory = v,
                    "gpu" => out.gpu = v,
                    _ => out.gpu_memory = v,
                }
            }
        }
        if let Some(v) = num(d, "seconds") {
            if !(0.0..=3600.0).contains(&v) {
                return None;
            }
            out.seconds = v;
        }
        Some(out)
    }
}

/// The reading a limit compares, in %.
pub fn reading(sample: &Dict, key: &str) -> Option<f64> {
    match key {
        "cpu" => num(sample, "cpu_pct"),
        "memory" => num(sample, "mem_pct"),
        "gpu" => num(sample, "gpu_pct"),
        "gpu_memory" => num(sample, "gpu_mem_pct"),
        _ => None,
    }
}

/// "1 minute", "90 seconds", "2 minutes".
fn spoken(seconds: f64) -> String {
    let n = seconds.round() as i64;
    match n {
        1 => "1 second".into(),
        n if n % 60 == 0 && n >= 60 => match n / 60 {
            1 => "1 minute".into(),
            m => format!("{m} minutes"),
        },
        n => format!("{n} seconds"),
    }
}

/// Which limits are over, since when, and the alerts raised.
#[derive(Default)]
pub struct Watch {
    since: [Option<f64>; 4],
    raised: [Option<usize>; 4],
    next: usize,
    pub alerts: VecDeque<Dict>,
}

impl Watch {
    /// Look at one reading taken at `t` (seconds). The alerts this raises are returned (and kept); one that was up
    /// gets its `ended` time once its reading falls 5 points under the limit.
    pub fn check(&mut self, limits: &Limits, sample: &Dict, t: f64) -> Vec<Dict> {
        let mut new = Vec::new();
        for (i, (key, name)) in WATCHED.iter().enumerate() {
            let limit = limits.of(key);
            let value = reading(sample, key);
            let over = limits.on && limit > 0.0 && value.is_some_and(|v| v >= limit);
            let under = !limits.on || limit <= 0.0 || value.is_none_or(|v| v < limit - 5.0);
            if over {
                let since = *self.since[i].get_or_insert(t);
                if self.raised[i].is_none() && t - since >= limits.seconds {
                    let v = value.unwrap_or(0.0);
                    let mut a = Dict::new();
                    a.insert(s("id"), int(self.next as i128));
                    a.insert(s("t"), round(t, 1));
                    a.insert(s("metric"), s(key));
                    a.insert(s("value"), round(v, 0));
                    a.insert(s("limit"), round(limit, 0));
                    a.insert(
                        s("text"),
                        s(&format!(
                            "{name} has been at {v:.0}% for {} (the limit is {limit:.0}%).",
                            spoken((t - since).max(limits.seconds))
                        )),
                    );
                    a.insert(s("ended"), Py::None);
                    self.raised[i] = Some(self.next);
                    self.next += 1;
                    self.alerts.push_back(a.clone());
                    while self.alerts.len() > ALERTS {
                        self.alerts.pop_front();
                    }
                    new.push(a);
                }
            } else if under {
                self.since[i] = None;
                if let Some(id) = self.raised[i].take() {
                    for a in self.alerts.iter_mut() {
                        if a.get_str("id").and_then(num_of) == Some(id as f64) {
                            a.insert(s("ended"), round(t, 1));
                        }
                    }
                }
            }
        }
        new
    }

    /// The alerts still up.
    pub fn active(&self) -> usize {
        self.raised.iter().filter(|r| r.is_some()).count()
    }
}

fn num_of(v: &Py) -> Option<f64> {
    match v {
        Py::Float(x) => Some(*x),
        Py::Int(i) => Some(pycompat::int_to_f64(i)),
        _ => None,
    }
}

/// Called with each reading, or each new alert.
pub type Listener = Box<dyn Fn(&Dict) + Send + Sync>;

/// Says whether someone has the readings open now.
pub type Looked = Box<dyn Fn() -> bool + Send + Sync>;

#[derive(Default)]
struct State {
    looked: Option<Instant>,
    looking: Option<Looked>,
    history: VecDeque<Dict>,
    limits: Limits,
    watch: Watch,
    on_sample: Vec<Listener>,
    on_alert: Vec<Listener>,
}

/// The sampler and what it has kept.
pub struct Monitor {
    state: Mutex<State>,
}

static GLOBAL: OnceLock<Arc<Monitor>> = OnceLock::new();

/// This process's monitor, sampling from the first call on.
pub fn global() -> &'static Arc<Monitor> {
    GLOBAL.get_or_init(|| {
        let m = Arc::new(Monitor {
            state: Mutex::new(State::default()),
        });
        let weak = Arc::downgrade(&m);
        let started = std::thread::Builder::new()
            .name("fusion-monitor".into())
            .spawn(move || {
                let mut vitals = Vitals::new(&std::env::temp_dir());
                let mut around = crate::busy::Around::default();
                let mut sys = sysinfo::System::new().ok();
                if let Some(sys) = sys.as_mut() {
                    sys.refresh_cpu_usage();
                }
                std::thread::sleep(Duration::from_millis(300)); // a first CPU reading needs a gap
                loop {
                    let began = Instant::now();
                    let mut sample = take(&mut vitals, sys.as_mut());
                    around.add(&mut sample);
                    crate::busy::feed(&sample);
                    let Some(m) = weak.upgrade() else { return };
                    m.add(sample);
                    let mut wanted = m.wanted() || held_back();
                    drop(m);
                    vitals.rest(if wanted {
                        Duration::ZERO
                    } else {
                        RESTING - EVERY
                    });
                    std::thread::sleep(EVERY.saturating_sub(began.elapsed()));
                    // (whoever opens Fusion meanwhile waits two seconds at most)
                    while !wanted && began.elapsed() + EVERY <= RESTING {
                        let Some(m) = weak.upgrade() else { return };
                        wanted = m.wanted() || held_back();
                        drop(m);
                        if !wanted {
                            std::thread::sleep(EVERY);
                        }
                    }
                }
            });
        if let Err(e) = started {
            eprintln!("monitor: the sampler didn't start: {e}");
        }
        m
    })
}

/// Whether work waits or goes slower because the computer is busy: when it can go on is seen in the readings.
fn held_back() -> bool {
    crate::busy::now().0 != crate::busy::Level::Full
}

impl Monitor {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Keep a reading, check the limits, tell the listeners.
    pub fn add(&self, sample: Dict) {
        let t = num(&sample, "t").unwrap_or(0.0);
        let mut st = self.lock();
        st.history.push_back(sample.clone());
        let old = t - EVERY.as_secs_f64() * KEEP as f64;
        while st.history.len() > KEEP
            || (st.history.front()).is_some_and(|d| num(d, "t").is_some_and(|x| x < old))
        {
            st.history.pop_front();
        }
        let limits = st.limits.clone();
        let new = st.watch.check(&limits, &sample, t);
        let mut with = sample;
        with.insert(s("alerts_up"), int(st.watch.active() as i128));
        for f in &st.on_sample {
            f(&with);
        }
        for a in &new {
            for f in &st.on_alert {
                f(a);
            }
        }
    }

    /// Who else to ask whether someone looks (the app: is a window open on Fusion).
    pub fn looking(&self, f: Looked) {
        self.lock().looking = Some(f);
    }

    /// Whether a reading is wanted every [`EVERY`]: someone looks, or Fusion is at work. Else every [`RESTING`] does.
    pub fn wanted(&self) -> bool {
        let st = self.lock();
        let at_work = (st.history.back())
            .and_then(|d| num(d, "fusion_cpu_pct"))
            .is_some_and(|v| v >= AT_WORK);
        at_work
            || st.looked.is_some_and(|at| at.elapsed() < LOOKING)
            || st.looking.as_ref().is_some_and(|f| f())
    }

    pub fn latest(&self) -> Option<Dict> {
        self.lock().history.back().cloned()
    }

    /// The readings after `since` (seconds since 1970; 0 for all), each without `top` and `cores` unless `full`.
    pub fn history(&self, since: f64, full: bool) -> Vec<Dict> {
        let mut st = self.lock();
        st.looked = Some(Instant::now());
        st.history
            .iter()
            .filter(|d| num(d, "t").unwrap_or(0.0) > since)
            .map(|d| if full { d.clone() } else { slim(d) })
            .collect()
    }

    pub fn alerts(&self) -> Vec<Dict> {
        self.lock().watch.alerts.iter().rev().cloned().collect()
    }

    pub fn limits(&self) -> Limits {
        self.lock().limits.clone()
    }

    pub fn set_limits(&self, limits: Limits) {
        self.lock().limits = limits;
    }

    pub fn on_sample(&self, f: Listener) {
        self.lock().on_sample.push(f);
    }

    pub fn on_alert(&self, f: Listener) {
        self.lock().on_alert.push(f);
    }

    /// Everything a page needs at once: the history, the alerts, the limits.
    pub fn view(&self, since: f64) -> Dict {
        let mut d = Dict::new();
        d.insert(s("every"), Py::Float(EVERY.as_secs_f64()));
        d.insert(s("keep"), int(KEEP as i128));
        d.insert(s("latest"), self.latest().map_or(Py::None, Py::Dict));
        d.insert(
            s("history"),
            Py::List(
                self.history(since, false)
                    .into_iter()
                    .map(Py::Dict)
                    .collect(),
            ),
        );
        d.insert(
            s("alerts"),
            Py::List(self.alerts().into_iter().map(Py::Dict).collect()),
        );
        d.insert(s("limits"), Py::Dict(self.limits().to_dict()));
        d
    }
}

/// A reading without its lists (for history: the charts need the numbers only).
pub fn slim(d: &Dict) -> Dict {
    Dict(
        d.0.iter()
            .filter(|(k, _)| !matches!(k, Py::Str(k) if k == "top" || k == "cores" || k == "gpus"))
            .cloned()
            .collect(),
    )
}

/// One reading: [`Vitals::sample`] plus the shares, each core, the busiest programs and every NVIDIA card.
pub fn take(vitals: &mut Vitals, sys: Option<&mut sysinfo::System>) -> Dict {
    let mut d = vitals.sample();
    if let (Some(used), Some(total)) = (num(&d, "ram_used_gb"), num(&d, "ram_total_gb"))
        && total > 0.0
    {
        d.insert(s("mem_pct"), round(used / total * 100.0, 1));
    }
    let apple = matches!(d.get_str("soc"), Some(Py::Str(x)) if x == "macmon")
        || matches!(d.get_str("gpu"), Some(Py::Str(x)) if x.contains("Apple"));
    let nvidia = !apple && d.get_str("gpus").is_some();
    d.insert(
        s("gpu_kind"),
        s(if apple {
            "apple"
        } else if nvidia {
            "nvidia"
        } else if d.get_str("gpu").is_some() {
            "other"
        } else {
            ""
        }),
    );
    if apple {
        // unified memory: what Metal (and PyTorch's MPS) uses comes out of the machine's
        d.insert(s("gpu_shared"), Py::Bool(true));
        if let Some(total) = num(&d, "ram_total_gb") {
            d.insert(s("gpu_mem_total_gb"), round(total, 1));
        }
        if let Some(w) = num(&d, "gpu_w") {
            d.insert(s("gpu_watts"), round(w, 1));
        }
    }
    if let (Some(used), Some(total)) = (num(&d, "gpu_mem_gb"), num(&d, "gpu_mem_total_gb"))
        && total > 0.0
    {
        d.insert(s("gpu_mem_pct"), round(used / total * 100.0, 1));
    }
    if nvidia && num(&d, "gpus").unwrap_or(0.0) > 1.0 {
        d.insert(
            s("gpus"),
            Py::List(nvidia_cards().into_iter().map(Py::Dict).collect()),
        );
    } else {
        d.0.retain(|(k, _)| !matches!(k, Py::Str(k) if k == "gpus"));
    }
    if let Some(sys) = sys {
        programs(sys, &mut d);
    }
    d
}

/// Each core's share, the swap's size, the busiest programs and Fusion's own processor share.
fn programs(sys: &mut sysinfo::System, d: &mut Dict) {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate};
    sys.refresh_cpu_usage();
    sys.refresh_memory();
    d.insert(
        s("cores"),
        Py::List(
            sys.cpus()
                .iter()
                .map(|c| round(f64::from(c.usage()), 0))
                .collect(),
        ),
    );
    d.insert(s("swap_total_gb"), round(sys.total_swap() as f64 / 1e9, 1));
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_cpu().with_memory(),
    );
    let n = sys.cpus().len().max(1) as f64;
    let procs = sys.processes();
    // Fusion and everything it started
    let mut ours = Vec::new();
    if let Ok(me) = sysinfo::get_current_pid() {
        ours.push(me);
        let mut i = 0;
        while i < ours.len() {
            let parent = ours[i];
            ours.extend(
                procs
                    .iter()
                    .filter(|(_, p)| p.parent() == Some(parent) && p.thread_kind().is_none())
                    .map(|(pid, _)| *pid),
            );
            i += 1;
        }
    }
    let fusion: f64 = ours
        .iter()
        .filter_map(|p| procs.get(p))
        .map(|p| f64::from(p.cpu_usage()))
        .sum();
    d.insert(s("fusion_cpu_pct"), round(fusion / n, 1));
    let helpers: f64 = procs
        .iter()
        .filter(|(pid, p)| {
            p.thread_kind().is_none()
                && !ours.contains(pid)
                && crate::busy::helper(&p.name().to_string_lossy())
        })
        .map(|(_, p)| f64::from(p.cpu_usage()))
        .sum();
    d.insert(s("helpers_cpu_pct"), round(helpers / n, 1));
    let mut busy: Vec<_> = procs
        .iter()
        .filter(|(_, p)| p.thread_kind().is_none())
        .collect();
    busy.sort_by(|a, b| {
        b.1.cpu_usage()
            .total_cmp(&a.1.cpu_usage())
            .then(b.1.memory().cmp(&a.1.memory()))
    });
    let top: Vec<Py> = busy
        .into_iter()
        .take(TOP)
        .map(|(pid, p)| {
            let mut r = Dict::new();
            r.insert(s("pid"), int(i128::from(pid.as_u32())));
            r.insert(s("name"), s(&p.name().to_string_lossy()));
            // % of the whole machine, as the processor chart shows it
            r.insert(s("cpu_pct"), round(f64::from(p.cpu_usage()) / n, 1));
            r.insert(s("mem_gb"), round(p.memory() as f64 / 1e9, 2));
            r.insert(s("fusion"), Py::Bool(ours.contains(pid)));
            Py::Dict(r)
        })
        .collect();
    d.insert(s("top"), Py::List(top));
}

/// This machine's name, as the Monitor page heads its charts.
pub fn machine_name() -> String {
    sysinfo::System::host_name().unwrap_or_else(|_| "This machine".into())
}

/// Every NVIDIA card: name, busy %, memory, temperature, power.
pub fn nvidia_cards() -> Vec<Dict> {
    let Some(out) = cmd(
        &[
            "nvidia-smi",
            "--query-gpu=index,name,utilization.gpu,memory.used,memory.total,temperature.gpu,power.draw",
            "--format=csv,noheader,nounits",
        ],
        Duration::from_secs(3),
    ) else {
        return Vec::new();
    };
    parse_cards(&out)
}

/// nvidia-smi's CSV rows as cards.
pub fn parse_cards(out: &str) -> Vec<Dict> {
    out.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| {
            let f: Vec<&str> = line.split(',').map(str::trim).collect();
            let n = |i: usize| f.get(i).and_then(|v| v.parse::<f64>().ok());
            let mut d = Dict::new();
            d.insert(s("index"), int(n(0).unwrap_or(0.0) as i128));
            d.insert(s("name"), s(f.get(1).copied().unwrap_or("")));
            let opt = |v: Option<f64>, k: &str, d: &mut Dict| {
                if let Some(v) = v {
                    d.insert(s(k), round(v, 1));
                }
            };
            opt(n(2), "pct", &mut d);
            opt(n(3).map(|m| m / 1024.0), "mem_gb", &mut d);
            opt(n(4).map(|m| m / 1024.0), "mem_total_gb", &mut d);
            opt(n(5), "temp_c", &mut d);
            opt(n(6), "watts", &mut d);
            d
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading_of(cpu: f64, mem: f64) -> Dict {
        let mut d = Dict::new();
        d.insert(s("cpu_pct"), Py::Float(cpu));
        d.insert(s("mem_pct"), Py::Float(mem));
        d
    }

    #[test]
    fn an_alert_needs_the_reading_to_stay_over_for_the_whole_time() {
        let limits = Limits {
            cpu: 80.0,
            seconds: 10.0,
            ..Limits::default()
        };
        let mut w = Watch::default();
        assert!(w.check(&limits, &reading_of(95.0, 10.0), 0.0).is_empty());
        assert!(w.check(&limits, &reading_of(95.0, 10.0), 8.0).is_empty());
        // dipped under: the clock starts again
        assert!(w.check(&limits, &reading_of(50.0, 10.0), 9.0).is_empty());
        assert!(w.check(&limits, &reading_of(95.0, 10.0), 10.0).is_empty());
        let raised = w.check(&limits, &reading_of(96.0, 10.0), 20.0);
        assert_eq!(raised.len(), 1);
        let text = raised[0]
            .get_str("text")
            .map(Py::to_str)
            .unwrap_or_default();
        assert_eq!(
            text,
            "Processor has been at 96% for 10 seconds (the limit is 80%)."
        );
        // raised once while it stays over
        assert!(w.check(&limits, &reading_of(97.0, 10.0), 30.0).is_empty());
        assert_eq!(w.active(), 1);
        // 78 is under 80 but not 5 under: still up
        w.check(&limits, &reading_of(78.0, 10.0), 32.0);
        assert_eq!(w.active(), 1);
        w.check(&limits, &reading_of(40.0, 10.0), 40.0);
        assert_eq!(w.active(), 0);
        assert!(matches!(w.alerts[0].get_str("ended"), Some(Py::Float(x)) if *x == 40.0));
    }

    #[test]
    fn limits_of_zero_or_switched_off_never_alert() {
        let mut w = Watch::default();
        let off = Limits {
            on: false,
            ..Limits::default()
        };
        assert!(w.check(&off, &reading_of(100.0, 100.0), 0.0).is_empty());
        assert!(w.check(&off, &reading_of(100.0, 100.0), 999.0).is_empty());
        // the default: processor off, memory at 90% for a minute
        let d = Limits::default();
        assert!(w.check(&d, &reading_of(100.0, 95.0), 1000.0).is_empty());
        let raised = w.check(&d, &reading_of(100.0, 95.0), 1060.0);
        assert_eq!(raised.len(), 1);
        assert!(matches!(raised[0].get_str("metric"), Some(Py::Str(m)) if m == "memory"));
        assert!(
            raised[0]
                .get_str("text")
                .is_some_and(|t| t.to_str().ends_with("for 1 minute (the limit is 90%)."))
        );
    }

    #[test]
    fn limits_are_checked_when_set() {
        let mut d = Dict::new();
        d.insert(s("cpu"), Py::Float(85.0));
        d.insert(s("on"), Py::Bool(false));
        let l = Limits::default().with(&d);
        assert_eq!(
            l.as_ref().map(|l| (l.cpu, l.on, l.memory)),
            Some((85.0, false, 90.0))
        );
        d.insert(s("memory"), Py::Float(140.0));
        assert!(Limits::default().with(&d).is_none());
    }

    #[test]
    fn every_nvidia_card_is_read() {
        let cards = parse_cards(
            "0, NVIDIA A100-SXM4-80GB, 97, 40960, 81920, 66, 312.50\n1, NVIDIA A100-SXM4-80GB, 3, 512, 81920, 34, [N/A]\n",
        );
        assert_eq!(cards.len(), 2);
        assert_eq!(num(&cards[0], "pct"), Some(97.0));
        assert_eq!(num(&cards[0], "mem_gb"), Some(40.0));
        assert_eq!(num(&cards[0], "watts"), Some(312.5));
        assert_eq!(num(&cards[1], "watts"), None);
        assert_eq!(num(&cards[1], "index"), Some(1.0));
    }

    #[test]
    fn a_live_reading_here_has_the_shares_cores_and_programs() {
        let mut v = Vitals::new(&std::env::temp_dir());
        let mut sys = sysinfo::System::new().ok();
        std::thread::sleep(Duration::from_millis(250));
        let d = take(&mut v, sys.as_mut());
        for k in [
            "t",
            "cpu_pct",
            "mem_pct",
            "cores",
            "top",
            "fusion_cpu_pct",
            "gpu_kind",
        ] {
            assert!(d.get_str(k).is_some(), "{k} missing");
        }
        assert!(slim(&d).get_str("top").is_none());
        let m = Monitor {
            state: Mutex::new(State::default()),
        };
        for i in 0..(KEEP + 5) {
            let mut x = reading_of(1.0, 1.0);
            x.insert(s("t"), Py::Float(i as f64));
            m.add(x);
        }
        assert_eq!(m.history(0.0, false).len(), KEEP);
        assert_eq!(m.history((KEEP as f64) + 2.0, false).len(), 2);
        // read less often, it's still the last ten minutes
        let mut x = reading_of(1.0, 1.0);
        x.insert(s("t"), Py::Float(800.0));
        m.add(x);
        assert_eq!(m.history(0.0, false).len(), 106); // 200 to 304, and 800
    }

    #[test]
    fn it_reads_less_often_while_nobody_looks_and_nothing_runs() {
        let m = Monitor {
            state: Mutex::new(State::default()),
        };
        assert!(!m.wanted());
        // a window open on Fusion
        let open = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let o = open.clone();
        m.looking(Box::new(move || {
            o.load(std::sync::atomic::Ordering::Relaxed)
        }));
        assert!(m.wanted());
        open.store(false, std::sync::atomic::Ordering::Relaxed);
        assert!(!m.wanted());
        // Fusion at work, and done
        for (share, wanted) in [(40.0, true), (0.5, false)] {
            let mut x = reading_of(50.0, 1.0);
            x.insert(s("t"), Py::Float(1.0));
            x.insert(s("fusion_cpu_pct"), Py::Float(share));
            m.add(x);
            assert_eq!(m.wanted(), wanted);
        }
        // the page, or another machine, asked just now
        m.history(0.0, false);
        assert!(m.wanted());
    }
}
