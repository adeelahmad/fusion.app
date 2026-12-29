//! Whether this computer is busy with something other than Fusion, from the monitor's readings (ADR-185): how much
//! Fusion's own background work should give way ([`Level`]), why, and whether the computer is idle ([`idle`]: what
//! overnight training asks).
//!
//! What counts:
//! - **other programs** on the processor. Fusion's own share (and what it started, and a local model server while
//!   Fusion is asking it something) is taken off first, so its own work never makes it stop;
//! - the **load average**, which also sees what waits for the processor, shared out the same way;
//! - **graphics**, only while Fusion itself does next to nothing: no system here says whose work a GPU's percentage is;
//! - **memory** nearly gone, **heat**, and **battery**.
//!
//! It goes down a step at a time (half as much at once, one thing at a time, nothing) and only when a reading stays
//! up; it comes back a step at a time once things have been calm for a while, longer each time it had to turn back.
//! A computer that's busy all day gets a turn now and then ([`TURN`]), so the work still gets done.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use pycompat::{Dict, Py};

use crate::{int, num, round, s};

/// How much background work gives way, least first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Not at all.
    #[default]
    Full,
    /// Half as much at once.
    Half,
    /// One thing at a time.
    One,
    /// Nothing, but for what has to get done (a backup), slowly.
    Still,
    /// Nothing at all: too hot, the battery or the memory nearly gone.
    Stop,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Level::Full => "full",
            Level::Half => "half",
            Level::One => "one",
            Level::Still => "still",
            Level::Stop => "stop",
        }
    }

    fn down(self) -> Level {
        match self {
            Level::Full => Level::Half,
            Level::Half => Level::One,
            _ => Level::Still,
        }
    }

    fn up(self) -> Level {
        match self {
            Level::Full | Level::Half => Level::Full,
            Level::One => Level::Half,
            Level::Still | Level::Stop => Level::One,
        }
    }
}

/// Readings are evened out over about this long (seconds), so a page opening doesn't count.
const SMOOTH: f64 = 15.0;
/// A reading stays up this long before each step down.
const DOWN: f64 = 10.0;
/// It's calm this long before a step back up, the first time.
const CALM: f64 = 60.0;
/// The same, after turning back again and again.
const CALM_MOST: f64 = 900.0;
/// Busy again this soon after a step up: the next calm has to last twice as long.
const SOON: f64 = 300.0;
/// Going back up needs a reading this far under what brought it down (points of 100).
const MARGIN: f64 = 10.0;
/// Held this long without a break (seconds), the work gets a turn...
pub const TURN_AFTER: f64 = 2.0 * 3600.0;
/// ...this long, one thing at a time.
pub const TURN: f64 = 15.0 * 60.0;
/// The battery, in %, at which everything waits.
const LOW_BATTERY: f64 = 20.0;
/// Fusion uses less of one core than this: it isn't what keeps the graphics busy.
const AT_REST: f64 = 0.15;

/// Programs that answer Fusion's questions with a local model: their work is Fusion's while it's asking.
const HELPERS: [&str; 5] = [
    "ollama",
    "llama-server",
    "lm studio",
    "lmstudio",
    "llama.cpp",
];

/// Whether a program's name is a local model server's.
pub fn helper(name: &str) -> bool {
    let n = name.to_lowercase();
    HELPERS.iter().any(|h| n.contains(h))
}

/// One look at the computer, as the monitor has it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    /// When, in seconds.
    pub t: f64,
    /// % of the whole processor in use, and by programs that aren't Fusion's.
    pub cpu: f64,
    pub others: f64,
    /// What Fusion uses, in cores.
    pub fusion_cores: f64,
    /// The load average of the last minute, for each core.
    pub load: Option<f64>,
    /// % the graphics are busy, whoever by.
    pub gpu: Option<f64>,
    /// 0: enough memory, 1: getting short, 2: nearly gone.
    pub memory: u8,
    /// 0: cool enough, 1: hot, 2: too hot.
    pub heat: u8,
    /// What's left of the battery in %, while running on it.
    pub battery: Option<f64>,
    /// How long nobody has touched the keyboard or mouse, where that can be read.
    pub away: Option<f64>,
    /// The busiest program that isn't Fusion's, and its % of the processor.
    pub top: Option<(String, f64)>,
}

impl Look {
    /// From a monitor's reading. `helping`: Fusion is asking a local model server something.
    pub fn of(d: &Dict, helping: bool) -> Look {
        let n = |k: &str| num(d, k);
        let list = |k: &str| match d.get_str(k) {
            Some(Py::List(v)) => v.as_slice(),
            _ => &[],
        };
        let cores = list("cores").len().max(1) as f64;
        let cpu = n("cpu_pct").unwrap_or(0.0);
        let helpers = if helping {
            n("helpers_cpu_pct").unwrap_or(0.0)
        } else {
            0.0
        };
        let fusion = n("fusion_cpu_pct").unwrap_or(0.0) + helpers;
        let text = |d: &Dict, k: &str| d.get_str(k).map(Py::to_str).unwrap_or_default();
        let top = list("top").iter().find_map(|p| match p {
            Py::Dict(p) if !p.get_str("fusion").is_some_and(Py::truthy) => {
                let name = text(p, "name");
                (!(helping && helper(&name))).then(|| (name, num(p, "cpu_pct").unwrap_or(0.0)))
            }
            _ => None,
        });
        let hot = match text(d, "thermal").as_str() {
            "critical" => 2,
            "serious" => 1,
            // macOS says so itself; elsewhere only the sensors do (a broken one says something impossible)
            "" => match n("cpu_temp_c") {
                Some(c) if (100.0..130.0).contains(&c) => 2,
                Some(c) if (95.0..100.0).contains(&c) => 1,
                _ => 0,
            },
            _ => 0,
        };
        Look {
            t: n("t").unwrap_or(0.0),
            cpu,
            others: (cpu - fusion).max(0.0),
            fusion_cores: fusion / 100.0 * cores,
            load: n("load1").map(|l| l / cores),
            gpu: n("gpu_pct"),
            memory: match text(d, "pressure").as_str() {
                "critical" => 2,
                "warn" => 1,
                _ => 0,
            },
            heat: hot,
            battery: n("battery_pct").filter(|_| d.get_str("on_battery").is_some_and(Py::truthy)),
            away: n("away_s"),
            top,
        }
    }
}

/// What makes it give way.
#[derive(Clone, Debug, PartialEq)]
pub enum Why {
    /// Other programs' share of the processor, and the busiest of them.
    Programs(f64, Option<(String, f64)>),
    Load,
    Graphics(f64),
    Memory,
    Heat,
    Battery(f64),
}

impl Why {
    pub fn id(&self) -> &'static str {
        match self {
            Why::Programs(..) => "programs",
            Why::Load => "load",
            Why::Graphics(_) => "graphics",
            Why::Memory => "memory",
            Why::Heat => "heat",
            Why::Battery(_) => "battery",
        }
    }

    /// In a sentence without its full stop.
    pub fn text(&self) -> String {
        match self {
            Why::Programs(_, Some((name, pct))) if *pct >= 15.0 => {
                format!("{name} is using {pct:.0}% of the processor")
            }
            Why::Programs(pct, _) => {
                format!("Other programs are using {pct:.0}% of the processor")
            }
            Why::Load => {
                "Other programs have more to do than the processor can keep up with".into()
            }
            Why::Graphics(pct) => {
                format!("Another program is using the graphics chip ({pct:.0}% busy)")
            }
            Why::Memory => "This computer is short of memory".into(),
            Why::Heat => "This computer is too hot".into(),
            Why::Battery(pct) => format!("This computer is on battery ({pct:.0}% left)"),
        }
    }
}

/// How far to go for a reading that's worse the higher it is.
fn over(v: f64, half: f64, one: f64, still: f64) -> Level {
    if v >= still {
        Level::Still
    } else if v >= one {
        Level::One
    } else if v >= half {
        Level::Half
    } else {
        Level::Full
    }
}

/// How far one look asks background work to go, and why. `margin`: how far under each limit it has to be (coming
/// back up).
fn wanted(l: &Look, margin: f64) -> (Level, Option<Why>) {
    let programs = || Why::Programs(l.others, l.top.clone());
    let mut asks = vec![(over(l.others + margin, 50.0, 65.0, 85.0), programs())];
    // nothing left of the processor, and a good part of it isn't Fusion's: the others would use more if they could
    if l.cpu >= 92.0 && l.fusion_cores > AT_REST {
        asks.push((over(l.others, 15.0, 20.0, 30.0), programs()));
    }
    if let Some(load) = l.load {
        // the others' part of the queue, as their part of the work
        let theirs = load * (l.others / l.cpu.max(1.0)).min(1.0);
        let m = margin / 100.0;
        asks.push((over(theirs * (1.0 + m), 1.25, 2.0, 4.0), Why::Load));
    }
    if let Some(gpu) = l.gpu.filter(|_| l.fusion_cores < AT_REST) {
        asks.push((over(gpu + margin, 60.0, 70.0, 85.0), Why::Graphics(gpu)));
    }
    let two = |n: u8| match n {
        0 => Level::Full,
        1 => Level::One,
        _ => Level::Stop,
    };
    asks.push((two(l.memory), Why::Memory));
    asks.push((two(l.heat), Why::Heat));
    if let Some(left) = l.battery {
        let low = left < LOW_BATTERY + if margin > 0.0 { 2.0 } else { 0.0 };
        asks.push((two(if low { 2 } else { 1 }), Why::Battery(left)));
    }
    let mut most = (Level::Full, None);
    for (level, why) in asks {
        if level > most.0 {
            most = (level, Some(why));
        }
    }
    most
}

/// The judge: looks in, how much to give way out.
#[derive(Debug, Default)]
pub struct Judge {
    even: Option<Look>,
    level: Level,
    why: Option<Why>,
    /// Whether that's over, and it only makes sure it stays so.
    over: bool,
    /// Since when a reading has asked for more than now, or for less.
    more: Option<f64>,
    less: Option<f64>,
    /// How long it has to be calm now, and when it last went up.
    calm: Option<f64>,
    went_up: Option<f64>,
    /// Since when it has been this far, and since when it's held.
    since: f64,
    held: Option<f64>,
    turn: Option<f64>,
    /// Since when nothing else has been going on at all.
    quiet: Option<f64>,
}

impl Judge {
    /// Takes one look.
    pub fn look(&mut self, l: &Look) {
        let t = l.t;
        let last = self.even.as_ref().map(|e| e.t);
        // (after a sleep, or the clock set back: it starts afresh, as far as it was)
        let gap = last.is_none_or(|b| !(0.0..=30.0).contains(&(t - b)));
        if gap {
            (self.more, self.less, self.quiet) = (None, None, None);
            if self.held.is_some() {
                self.held = Some(t);
            }
            self.turn = None;
        }
        let mut now = l.clone();
        if let Some(e) = self.even.as_ref().filter(|_| !gap) {
            let a = 1.0 - (-(t - e.t) / SMOOTH).exp();
            let even = |was: f64, is: f64| was + (is - was) * a;
            now.cpu = even(e.cpu, l.cpu);
            now.others = even(e.others, l.others);
            now.fusion_cores = even(e.fusion_cores, l.fusion_cores);
            now.gpu = l.gpu.map(|g| e.gpu.map_or(g, |was| even(was, g)));
        }
        let quiet = wanted(&now, MARGIN).0 == Level::Full && now.others < 25.0;
        self.quiet = quiet.then(|| self.quiet.unwrap_or(t));
        self.step(&now, t);
        self.even = Some(now);
    }

    fn step(&mut self, now: &Look, t: f64) {
        let (want, why) = wanted(now, 0.0);
        self.over = want == Level::Full;
        if self.turn.is_some_and(|began| t - began >= TURN) {
            self.turn = None;
        }
        if want == Level::Stop {
            self.go(want, why, t);
            return;
        }
        if want > self.level {
            self.less = None;
            if self.turn.is_some() && self.level >= Level::One {
                return; // (its turn: one thing at a time, busy or not)
            }
            let since = *self.more.get_or_insert(t);
            if t - since >= DOWN {
                self.more = Some(t);
                if self.went_up.is_some_and(|u| t - u < SOON) {
                    self.calm = Some((self.calm.unwrap_or(CALM) * 2.0).min(CALM_MOST));
                    self.went_up = None;
                }
                self.go(self.level.down().min(want), why, t);
            }
            return;
        }
        self.more = None;
        if want == self.level && want != Level::Full {
            self.why = why;
        }
        // (what stops everything is over: the rest of the way is taken slowly)
        let (easier, still_why) = wanted(now, MARGIN);
        if easier < self.level {
            let since = *self.less.get_or_insert(t);
            if t - since >= self.calm.unwrap_or(CALM) {
                self.less = Some(t);
                self.went_up = Some(t);
                self.go(
                    self.level.up().max(easier),
                    still_why.or(self.why.clone()),
                    t,
                );
            }
        } else {
            self.less = None;
        }
        if self.level == Level::Full && t - self.since > 2.0 * SOON {
            self.calm = None; // calm for good: the next time is a first time again
        }
        if self.level == Level::Still && self.held.is_some_and(|h| t - h >= TURN_AFTER) {
            self.turn = Some(t);
            let why = self.why.clone();
            self.go(Level::One, why, t);
        }
    }

    fn go(&mut self, to: Level, why: Option<Why>, t: f64) {
        if to != self.level {
            self.since = t;
            self.level = to;
        }
        self.why = why.filter(|_| to != Level::Full);
        self.held = (to >= Level::Still).then(|| self.held.unwrap_or(t));
        if to >= Level::Still {
            self.turn = None;
        }
    }

    pub fn level(&self) -> Level {
        self.level
    }

    pub fn why(&self) -> Option<&Why> {
        self.why.as_ref()
    }

    /// `{level, why, text, since, turn}`: how far it goes, what for, since when, and whether this is the turn the
    /// work gets on a computer that stays busy.
    pub fn view(&self) -> Dict {
        let mut d = Dict::new();
        d.insert(s("level"), s(self.level.name()));
        d.insert(s("why"), self.why.as_ref().map_or(Py::None, |w| s(w.id())));
        d.insert(
            s("text"),
            s(&match &self.why {
                Some(_) if self.over => "This computer was busy a moment ago".into(),
                Some(w) => w.text(),
                None => String::new(),
            }),
        );
        d.insert(s("since"), round(self.since, 0));
        d.insert(s("turn"), Py::Bool(self.turn.is_some()));
        d
    }

    /// Whether nobody and nothing else has needed the computer for `away`; if not, why.
    pub fn idle(&self, away: Duration) -> Result<(), String> {
        let Some(now) = &self.even else {
            return Err("Fusion hasn't looked at how busy this computer is yet".into());
        };
        let long = away.as_secs_f64();
        if let Some(b) = now.battery {
            return Err(Why::Battery(b).text());
        }
        if let (_, Some(why)) = wanted(now, MARGIN) {
            return Err(why.text());
        }
        if let Some(a) = now.away.filter(|a| *a < long) {
            let min = a / 60.0;
            return Err(if min < 1.5 {
                "Someone is using this computer".into()
            } else {
                format!("Someone used this computer {min:.0} minutes ago")
            });
        }
        // where the last key press can't be read, it has to have been quiet as long; else a few minutes do
        let enough = if now.away.is_some() {
            long.min(180.0)
        } else {
            long
        };
        match self.quiet {
            Some(q) if now.t - q >= enough => Ok(()),
            _ => Err("Other programs were busy a moment ago".into()),
        }
    }
}

struct Here {
    judge: Judge,
    helping: bool,
}

static HERE: Mutex<Here> = Mutex::new(Here {
    judge: Judge {
        even: None,
        level: Level::Full,
        why: None,
        over: false,
        more: None,
        less: None,
        calm: None,
        went_up: None,
        since: 0.0,
        held: None,
        turn: None,
        quiet: None,
    },
    helping: false,
});

fn here() -> MutexGuard<'static, Here> {
    HERE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A reading of this computer's (the monitor's sampler gives each one).
pub(crate) fn feed(sample: &Dict) {
    let mut h = here();
    let mut look = Look::of(sample, h.helping);
    if drawing() {
        look.gpu = None;
    }
    h.judge.look(&look);
}

/// Fusion is asking a local model server something, or was a moment ago: the server's work is Fusion's.
pub fn helping(on: bool) {
    here().helping = on;
}

static DRAWS: Mutex<(usize, Option<Instant>)> = Mutex::new((0, None));

fn draws() -> MutexGuard<'static, (usize, Option<Instant>)> {
    DRAWS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether Fusion's own work is on the graphics, or was in the last moments (the readings lag behind).
fn drawing() -> bool {
    let d = draws();
    d.0 > 0 || d.1.is_some_and(|t| t.elapsed() < Duration::from_secs(20))
}

/// While it's kept, the graphics' work is Fusion's: nothing says whose it is, and a training there may leave the
/// processor at rest.
pub struct Graphics(());

pub fn on_graphics() -> Graphics {
    draws().0 += 1;
    Graphics(())
}

impl Drop for Graphics {
    fn drop(&mut self) {
        let mut d = draws();
        d.0 = d.0.saturating_sub(1);
        d.1 = Some(Instant::now());
    }
}

/// How much background work should give way now, and [`Judge::view`]. The monitor has to be running
/// ([`crate::monitor::global`]).
pub fn now() -> (Level, Dict) {
    let h = here();
    (h.judge.level(), h.judge.view())
}

/// Whether nobody has touched this computer for `away` and nothing else needs it: other programs, heat, memory, and
/// not on battery. If not, why, in a sentence without its full stop. Where the last key press can't be read (a Linux
/// computer without a desktop, say), nothing else has to have been going on for as long.
pub fn idle(away: Duration) -> Result<(), String> {
    crate::monitor::global();
    here().judge.idle(away)
}

// ------------------------------------------------------------------------- what the monitor didn't read

/// The battery and how long nobody has been there, looked at less often than the rest (some of it runs a program).
#[derive(Default)]
pub(crate) struct Around {
    looked: Option<std::time::Instant>,
    battery: Option<(bool, f64)>,
    away: Option<f64>,
}

impl Around {
    /// Adds `pressure` (memory: `warn`, `critical`), `on_battery`, `battery_pct` and `away_s` to a reading.
    pub(crate) fn add(&mut self, d: &mut Dict) {
        if self
            .looked
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(20))
        {
            self.looked = Some(std::time::Instant::now());
            self.battery = battery();
            #[cfg(target_os = "linux")]
            {
                self.away = away();
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            self.away = away();
        }
        let p = pressure(d);
        if p > 0 {
            d.insert(s("pressure"), s(if p > 1 { "critical" } else { "warn" }));
        }
        if let Some((on, pct)) = self.battery {
            d.insert(s("on_battery"), Py::Bool(on));
            d.insert(s("battery_pct"), int(pct.round() as i128));
        }
        if let Some(a) = self.away {
            d.insert(s("away_s"), round(a, 0));
        }
    }
}

/// How short memory is, as macOS says itself (`kern.memorystatus_vm_pressure_level`: 1, 2 or 4).
#[cfg(target_os = "macos")]
#[expect(unsafe_code, reason = "a sysctl is only in the C library")]
fn pressure(_: &Dict) -> u8 {
    let mut level: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    // SAFETY: the name ends in a NUL; `level` is a writable int and `size` its size, which is what this sysctl
    // writes; nothing is set (null, 0).
    let ok = unsafe {
        libc::sysctlbyname(
            c"kern.memorystatus_vm_pressure_level".as_ptr(),
            (&raw mut level).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    } == 0;
    match level {
        4 if ok => 2,
        2 if ok => 1,
        _ => 0,
    }
}

/// How short memory is: by what's free, and on Linux by how long programs waited for some.
#[cfg(not(target_os = "macos"))]
fn pressure(d: &Dict) -> u8 {
    let free = num(d, "mem_pct").map_or(100.0, |used| 100.0 - used);
    let waited = std::fs::read_to_string("/proc/pressure/memory")
        .ok()
        .and_then(|t| waited(&t))
        .unwrap_or(0.0);
    short(free, waited)
}

/// `free` % of memory, and the % of the last 10 s in which every program waited for some.
#[cfg(any(not(target_os = "macos"), test))]
fn short(free: f64, waited: f64) -> u8 {
    if free < 4.0 || waited >= 20.0 {
        2
    } else if free < 10.0 || waited >= 5.0 {
        1
    } else {
        0
    }
}

/// The `full avg10=` of `/proc/pressure/memory`.
#[cfg(any(not(target_os = "macos"), test))]
fn waited(text: &str) -> Option<f64> {
    let line = text.lines().find(|l| l.starts_with("full"))?;
    let v = line
        .split_whitespace()
        .find_map(|w| w.strip_prefix("avg10="))?;
    v.parse().ok()
}

/// Whether it runs on its battery, and how full that is. None: no battery.
#[cfg(target_os = "macos")]
fn battery() -> Option<(bool, f64)> {
    battery_said(&crate::cmd(
        &["pmset", "-g", "batt"],
        Duration::from_secs(3),
    )?)
}

/// What `pmset -g batt` says: "Now drawing from 'Battery Power'" and "...; 83%; discharging; ...".
#[cfg(any(target_os = "macos", test))]
fn battery_said(text: &str) -> Option<(bool, f64)> {
    let before = &text[..text.find('%')?];
    let from = before
        .rfind(|c: char| !c.is_ascii_digit())
        .map_or(0, |i| i + 1);
    Some((
        text.contains("'Battery Power'"),
        before[from..].parse().ok()?,
    ))
}

#[cfg(target_os = "linux")]
fn battery() -> Option<(bool, f64)> {
    battery_in(std::path::Path::new("/sys/class/power_supply"))
}

/// The computer's own batteries (a mouse's or a phone's has the scope `Device`).
#[cfg(target_os = "linux")]
fn battery_in(dir: &std::path::Path) -> Option<(bool, f64)> {
    let mut found: Vec<(bool, f64)> = Vec::new();
    for one in std::fs::read_dir(dir).ok()?.flatten() {
        let read = |k: &str| {
            std::fs::read_to_string(one.path().join(k))
                .map(|t| t.trim().to_string())
                .unwrap_or_default()
        };
        if read("type") != "Battery" || read("scope") == "Device" {
            continue;
        }
        if let Ok(pct) = read("capacity").parse::<f64>() {
            found.push((read("status") == "Discharging", pct));
        }
    }
    let on = found.iter().any(|(on, _)| *on);
    let pct = found.iter().map(|(_, p)| *p).sum::<f64>() / found.len() as f64;
    (!found.is_empty()).then_some((on, pct))
}

#[cfg(windows)]
#[expect(unsafe_code, reason = "Windows says this in its C API")]
fn battery() -> Option<(bool, f64)> {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut st = std::mem::MaybeUninit::<SYSTEM_POWER_STATUS>::zeroed();
    // SAFETY: `st` is a writable SYSTEM_POWER_STATUS, which the call fills.
    if unsafe { GetSystemPowerStatus(st.as_mut_ptr()) } == 0 {
        return None;
    }
    // SAFETY: filled by the successful call above (and zeroed before it in any case).
    let st = unsafe { st.assume_init() };
    // (128: no battery; 255: not known)
    (st.BatteryFlag & 128 == 0 && st.BatteryLifePercent <= 100)
        .then(|| (st.ACLineStatus == 0, f64::from(st.BatteryLifePercent)))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn battery() -> Option<(bool, f64)> {
    None
}

/// Seconds since anyone touched the keyboard, mouse or trackpad.
#[cfg(target_os = "macos")]
#[expect(unsafe_code, reason = "macOS says this in Core Graphics' C API")]
fn away() -> Option<f64> {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state: i32, event: u32) -> f64;
    }
    // SAFETY: two integers and no pointers: the session's state (0) and any kind of input (all ones).
    let s = unsafe { CGEventSourceSecondsSinceLastEventType(0, u32::MAX) };
    (s.is_finite() && s >= 0.0).then_some(s)
}

#[cfg(windows)]
#[expect(unsafe_code, reason = "Windows says this in its C API")]
fn away() -> Option<f64> {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut last = LASTINPUTINFO {
        cbSize: u32::try_from(std::mem::size_of::<LASTINPUTINFO>()).ok()?,
        dwTime: 0,
    };
    // SAFETY: `last` is a writable LASTINPUTINFO with its size filled in, as the call asks.
    if unsafe { GetLastInputInfo(&raw mut last) } == 0 {
        return None;
    }
    // SAFETY: takes nothing.
    let now = unsafe { GetTickCount() };
    // (both are milliseconds that start over every 49 days)
    Some(f64::from(now.wrapping_sub(last.dwTime)) / 1000.0)
}

/// What the desktop told systemd: only "nobody has been there since" is worth something, as many desktops never say.
#[cfg(target_os = "linux")]
fn away() -> Option<f64> {
    let out = crate::cmd(
        &[
            "loginctl",
            "show-seat",
            "seat0",
            "--property=IdleHint",
            "--property=IdleSinceHint",
        ],
        Duration::from_secs(2),
    )?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    since_said(&out, now.as_secs_f64())
}

#[cfg(target_os = "linux")]
fn since_said(out: &str, now: f64) -> Option<f64> {
    let of = |k: &str| out.lines().find_map(|l| l.strip_prefix(k));
    if of("IdleHint=")? != "yes" {
        return None;
    }
    let since: f64 = of("IdleSinceHint=")?.parse().ok()?;
    (since > 0.0).then(|| (now - since / 1e6).max(0.0))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn away() -> Option<f64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A computer in seconds: `others` and Fusion's own share of 8 cores.
    fn look(t: f64, others: f64, fusion: f64) -> Look {
        Look {
            t,
            cpu: (others + fusion).min(100.0),
            others,
            fusion_cores: fusion / 100.0 * 8.0,
            load: Some((others + fusion) / 100.0),
            ..Look::default()
        }
    }

    /// Looks every 2 s from `from` for `secs`; when each level began.
    fn run(j: &mut Judge, from: f64, secs: f64, f: impl Fn(f64) -> Look) -> Vec<(f64, Level)> {
        let mut out = Vec::new();
        let mut t = from;
        while t < from + secs {
            let was = j.level();
            j.look(&f(t));
            if j.level() != was {
                out.push((t - from, j.level()));
            }
            t += 2.0;
        }
        out
    }

    #[test]
    fn fusions_own_work_never_makes_it_stop() {
        let mut j = Judge::default();
        assert!(
            run(&mut j, 0.0, 7200.0, |t| Look {
                load: Some(3.0),
                gpu: Some(99.0),
                ..look(t, 5.0, 95.0)
            })
            .is_empty()
        );
    }

    #[test]
    fn a_busy_program_slows_it_in_steps_and_calm_brings_it_back() {
        let mut j = Judge::default();
        let build = |t: f64| Look {
            top: Some(("rustc".into(), 71.0)),
            ..look(t, 97.0, 3.0)
        };
        let down = run(&mut j, 0.0, 120.0, build);
        assert_eq!(
            down.iter().map(|x| x.1).collect::<Vec<_>>(),
            [Level::Half, Level::One, Level::Still]
        );
        assert!(down[0].0 >= DOWN && down[2].0 <= 60.0, "{down:?}");
        assert_eq!(
            j.why().map(Why::text).as_deref(),
            Some("rustc is using 71% of the processor")
        );
        let up = run(&mut j, 120.0, 400.0, |t| look(t, 6.0, 0.0));
        assert_eq!(
            up.iter().map(|x| x.1).collect::<Vec<_>>(),
            [Level::One, Level::Half, Level::Full]
        );
        assert!(up[0].0 >= CALM);
        assert!(j.why().is_none());
    }

    #[test]
    fn a_short_burst_changes_nothing() {
        let mut j = Judge::default();
        run(&mut j, 0.0, 60.0, |t| look(t, 5.0, 40.0));
        assert!(run(&mut j, 60.0, 8.0, |t| look(t, 90.0, 10.0)).is_empty());
        assert!(run(&mut j, 68.0, 120.0, |t| look(t, 5.0, 40.0)).is_empty());
    }

    #[test]
    fn it_makes_room_for_a_program_it_is_holding_back() {
        // both want it all: the other one only gets 40% while Fusion works
        let mut j = Judge::default();
        run(&mut j, 0.0, 90.0, |t| look(t, 40.0, 60.0));
        assert_eq!(j.level(), Level::Still);
    }

    #[test]
    fn it_does_not_flip_on_and_off() {
        // calm whenever Fusion waits, crowded whenever it works
        let mut j = Judge::default();
        let (mut t, mut changes) = (0.0, 0);
        while t < 4.0 * 3600.0 {
            let l = if j.level() >= Level::One {
                look(t, 38.0, 0.0)
            } else {
                look(t, 38.0, 62.0)
            };
            let was = j.level();
            j.look(&l);
            changes += usize::from(j.level() != was);
            t += 2.0;
        }
        assert!(changes <= 60, "{changes} changes in 4 hours");
        assert_eq!(j.calm, Some(CALM_MOST));
    }

    #[test]
    fn a_computer_busy_all_day_still_gives_the_work_a_turn() {
        let mut j = Judge::default();
        let (mut t, mut worked) = (0.0, 0.0);
        while t < 9.0 * 3600.0 {
            j.look(&look(t, 95.0, 5.0));
            if j.level() < Level::Still {
                worked += 2.0;
            }
            t += 2.0;
        }
        assert!((3500.0..4000.0).contains(&worked), "{worked}");
    }

    #[test]
    fn heat_memory_and_a_low_battery_stop_it_at_once() {
        let cases = [
            (
                Look {
                    heat: 2,
                    ..look(4.0, 5.0, 50.0)
                },
                "heat",
            ),
            (
                Look {
                    memory: 2,
                    ..look(4.0, 5.0, 50.0)
                },
                "memory",
            ),
            (
                Look {
                    battery: Some(12.0),
                    ..look(4.0, 5.0, 50.0)
                },
                "battery",
            ),
        ];
        for (l, why) in cases {
            let mut j = Judge::default();
            j.look(&look(2.0, 5.0, 50.0));
            j.look(&l);
            assert_eq!(j.level(), Level::Stop, "{why}");
            assert_eq!(j.why().map(Why::id), Some(why));
        }
        // hot, short of memory, or on battery with plenty left: one thing at a time
        let mut j = Judge::default();
        run(&mut j, 0.0, 300.0, |t| Look {
            battery: Some(80.0),
            ..look(t, 5.0, 20.0)
        });
        assert_eq!(j.level(), Level::One);
        // no turn while it's too hot, however long that is
        let mut j = Judge::default();
        run(&mut j, 0.0, 3.0 * 3600.0, |t| Look {
            heat: 2,
            ..look(t, 5.0, 0.0)
        });
        assert_eq!(j.level(), Level::Stop);
    }

    #[test]
    fn a_game_counts_only_while_fusion_leaves_the_graphics_alone() {
        let mut j = Judge::default();
        run(&mut j, 0.0, 120.0, |t| Look {
            gpu: Some(97.0),
            ..look(t, 20.0, 0.0)
        });
        assert_eq!(j.level(), Level::Still);
        assert_eq!(j.why().map(Why::id), Some("graphics"));
        let mut j = Judge::default();
        run(&mut j, 0.0, 120.0, |t| Look {
            gpu: Some(97.0),
            ..look(t, 20.0, 12.0)
        });
        assert_eq!(j.level(), Level::Full);
    }

    #[test]
    fn after_a_sleep_it_looks_afresh() {
        let mut j = Judge::default();
        run(&mut j, 0.0, 120.0, |t| look(t, 97.0, 3.0));
        assert_eq!(j.level(), Level::Still);
        // eight hours asleep aren't eight hours held, and one calm look isn't calm
        j.look(&look(30_000.0, 2.0, 0.0));
        assert_eq!(j.level(), Level::Still);
        assert!(j.turn.is_none());
    }

    #[test]
    fn idle_means_nobody_there_and_nothing_going() {
        let ten = Duration::from_secs(600);
        let mut j = Judge::default();
        assert!(j.idle(ten).is_err());
        let there = |t: f64, away: Option<f64>| Look {
            away,
            ..look(t, 4.0, 60.0)
        };
        run(&mut j, 0.0, 300.0, |t| there(t, Some(30.0)));
        assert_eq!(j.idle(ten), Err("Someone is using this computer".into()));
        run(&mut j, 300.0, 60.0, |t| there(t, Some(300.0)));
        assert_eq!(
            j.idle(ten),
            Err("Someone used this computer 5 minutes ago".into())
        );
        run(&mut j, 360.0, 10.0, |t| there(t, Some(700.0)));
        assert_eq!(j.idle(ten), Ok(()));
        j.look(&Look {
            battery: Some(90.0),
            ..there(371.0, Some(700.0))
        });
        assert!(j.idle(ten).is_err_and(|e| e.contains("on battery")));
        // the last key press can't be read: quiet for as long
        let mut j = Judge::default();
        run(&mut j, 0.0, 300.0, |t| there(t, None));
        assert!(j.idle(ten).is_err());
        run(&mut j, 300.0, 310.0, |t| there(t, None));
        assert_eq!(j.idle(ten), Ok(()));
    }

    #[test]
    fn a_local_model_server_is_fusions_while_it_asks() {
        let mut p = Dict::new();
        p.insert(s("name"), s("ollama"));
        p.insert(s("cpu_pct"), Py::Float(80.0));
        p.insert(s("fusion"), Py::Bool(false));
        let mut d = Dict::new();
        for (k, v) in [
            ("cpu_pct", 88.0),
            ("fusion_cpu_pct", 3.0),
            ("helpers_cpu_pct", 80.0),
        ] {
            d.insert(s(k), Py::Float(v));
        }
        d.insert(s("top"), Py::List(vec![Py::Dict(p)]));
        assert_eq!(Look::of(&d, true).others, 5.0);
        assert_eq!(Look::of(&d, true).top, None);
        assert_eq!(Look::of(&d, false).others, 85.0);
    }

    #[test]
    fn what_the_system_says_is_read() {
        assert_eq!(
            battery_said(
                "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=1)\t83%; discharging; 5:01 remaining"
            ),
            Some((true, 83.0))
        );
        assert_eq!(battery_said("Now drawing from 'AC Power'\n"), None);
        assert_eq!(
            waited(
                "some avg10=30.00 avg60=0 avg300=0 total=1\nfull avg10=6.50 avg60=0 avg300=0 total=1\n"
            ),
            Some(6.5)
        );
        assert_eq!(
            [short(50.0, 0.0), short(8.0, 0.0), short(50.0, 25.0)],
            [0, 1, 2]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn its_own_work_on_the_graphics_is_not_somebody_elses() {
        let training = on_graphics();
        assert!(drawing());
        drop(training);
        assert!(drawing(), "the readings lag behind");
        draws().1 = None;
        assert!(!drawing());
    }

    #[test]
    fn once_it_is_over_it_says_so() {
        let text = |j: &Judge| j.view().get_str("text").map(Py::to_str).unwrap_or_default();
        let mut j = Judge::default();
        run(&mut j, 0.0, 60.0, |t| look(t, 95.0, 0.0));
        assert!(text(&j).contains("95%"), "{}", text(&j));
        run(&mut j, 60.0, 40.0, |t| look(t, 5.0, 0.0));
        assert_eq!(j.level(), Level::Still);
        assert_eq!(text(&j), "This computer was busy a moment ago");
    }

    #[test]
    fn a_linux_laptop_says_it_runs_on_its_battery() -> std::io::Result<()> {
        let dir = std::env::temp_dir().join(format!("fusion-battery-{}", std::process::id()));
        for (name, files) in [
            (
                "BAT0",
                [
                    ("type", "Battery"),
                    ("capacity", "40"),
                    ("status", "Discharging"),
                ],
            ),
            (
                "mouse",
                [("type", "Battery"), ("capacity", "5"), ("scope", "Device")],
            ),
            ("AC", [("type", "Mains"), ("online", "0"), ("status", "")]),
        ] {
            std::fs::create_dir_all(dir.join(name))?;
            for (f, v) in files {
                std::fs::write(dir.join(name).join(f), format!("{v}\n"))?;
            }
        }
        assert_eq!(battery_in(&dir), Some((true, 40.0)));
        std::fs::remove_dir_all(&dir)?;
        assert_eq!(battery_in(&dir), None);
        assert_eq!(
            since_said("IdleHint=yes\nIdleSinceHint=1000000\n", 61.0),
            Some(60.0)
        );
        assert_eq!(since_said("IdleHint=no\nIdleSinceHint=0\n", 61.0), None);
        Ok(())
    }
}
