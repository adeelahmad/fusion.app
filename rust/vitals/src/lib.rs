//! System vitals while a batch runs (pytts/vitals.py): CPU, load, RAM, swap, disk, our process tree,
//! GPU and thermals, as the samples the progress views, `--json` and the catalogue's run vitals hold.
//!
//!   NVIDIA         nvidia-smi: utilisation, memory, temperature, power
//!   Apple Silicon  macmon (IOReport + SMC, no sudo) sampled in a background thread, in place of the
//!                  original's actop: P/E-cluster and GPU clocks against their ceilings, utilisation, die
//!                  temperatures, CPU/GPU/ANE/package power, fans, and actop's throttle verdict per domain
//!                  (busy + held below 90% of max clock + hot, for 2 samples in a row). macOS's thermal
//!                  pressure through NSProcessInfo; without macmon, the GPU through ioreg.
//!   Linux          /sys/class/thermal temperatures
//!
//! A hot die alone isn't throttling: Apple Silicon runs near 100 °C under sustained load by design.
//! Throttling is the clock dropping under load, which is what the verdict looks for. (macmon has no
//! DRAM bandwidth reading, so the original's `mem_bw_*` keys aren't there.)

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use pycompat::{Dict, Py};

pub mod busy;
pub mod monitor;

#[cfg(windows)]
pub mod winproc;

/// actop's default: a busy, hot domain held below this % of its max clock...
pub const THROTTLE_FREQ_PCT: f64 = 90.0;
/// ...for this many samples in a row.
pub const THROTTLE_SUSTAIN: u32 = 2;
/// actop's other gates: busy is at least this % utilised; hot is this die temperature (°C) when macOS's
/// thermal pressure says nothing.
pub const THROTTLE_UTIL_GATE: f64 = 80.0;
pub const THROTTLE_TEMP_C: f64 = 90.0;

fn s(v: &str) -> Py {
    Py::Str(v.into())
}

/// `round(x, n)`.
fn round(x: f64, n: usize) -> Py {
    Py::Float(pycompat::round_float(x, n))
}

fn int(v: i128) -> Py {
    Py::Int(v.into())
}

/// `round(x)`: half to even, an int.
#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "Apple Silicon's readings only")
)]
fn round0(x: f64) -> Py {
    int(x.round_ties_even() as i128)
}

/// `actop.analytics.domain_throttling`: busy, held below `THROTTLE_FREQ_PCT`% of its ceiling, and hot
/// (macOS says so, or the die is at `THROTTLE_TEMP_C`). False when the ceiling isn't known.
pub fn throttling(util: f64, freq: f64, max_freq: f64, temp: Option<f64>, thermal: &str) -> bool {
    if max_freq <= 0.0 {
        return false;
    }
    let busy = util >= THROTTLE_UTIL_GATE;
    let slow = freq < max_freq * THROTTLE_FREQ_PCT / 100.0;
    let hot =
        !matches!(thermal, "nominal" | "unknown") || temp.is_some_and(|t| t >= THROTTLE_TEMP_C);
    busy && slow && hot
}

/// A tool's output, or None when it isn't there, fails or takes longer than `timeout`.
pub fn cmd(args: &[&str], timeout: Duration) -> Option<String> {
    let (bin, rest) = args.split_first()?;
    let mut c = std::process::Command::new(bin);
    c.args(rest)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        // its own process group: a Ctrl-C at the terminal is for pytts, not for it
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    let mut child = c.spawn().ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.read_to_end(&mut buf);
        buf
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let buf = reader.join().ok()?;
                return status
                    .success()
                    .then(|| String::from_utf8_lossy(&buf).into_owned());
            }
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Bytes a process really holds, like Activity Monitor's "Memory" column: macOS's phys_footprint
/// (with GPU buffers and compressed pages, which RSS misses), elsewhere its RSS.
pub fn footprint(pid: u32, rss: u64) -> u64 {
    #[cfg(target_os = "macos")]
    if let Some(bytes) = phys_footprint(pid) {
        return bytes;
    }
    let _ = pid;
    rss
}

#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "a process's memory footprint is only in libproc's C API"
)]
fn phys_footprint(pid: u32) -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v0>::zeroed();
    let pid = libc::c_int::try_from(pid).ok()?;
    // SAFETY: `info` is a writable rusage_info_v0, the struct RUSAGE_INFO_V0 asks proc_pid_rusage to
    // fill (it takes it through a `rusage_info_t *`); it is read only when the call says it succeeded.
    let ok = unsafe {
        libc::proc_pid_rusage(
            pid,
            libc::RUSAGE_INFO_V0,
            info.as_mut_ptr().cast::<libc::rusage_info_t>(),
        )
    } == 0;
    // SAFETY: filled by the successful call above (and zeroed before it in any case).
    ok.then(|| unsafe { info.assume_init() }.ri_phys_footprint)
}

/// macOS's thermal pressure (NSProcessInfo.thermalState): nominal / fair / serious / critical.
#[cfg(target_os = "macos")]
pub fn macos_thermal_state() -> Option<&'static str> {
    let state = objc2_foundation::NSProcessInfo::processInfo().thermalState();
    ["nominal", "fair", "serious", "critical"]
        .get(usize::try_from(state.0).ok()?)
        .copied()
}

#[cfg(target_os = "macos")]
mod soc {
    //! Apple Silicon SoC metrics from macmon, sampled in a thread of their own (a sample blocks).
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use pycompat::{Dict, Py};

    use super::{THROTTLE_SUSTAIN, int, round, round0, s, throttling};

    pub struct AppleSilicon {
        pub latest: Arc<Mutex<Dict>>,
        pub error: Arc<Mutex<String>>,
        /// Milliseconds to rest between two samples.
        pub rest: Arc<AtomicU64>,
    }

    impl AppleSilicon {
        pub fn start(interval: Duration) -> Option<AppleSilicon> {
            let latest = Arc::new(Mutex::new(Dict::new()));
            let error = Arc::new(Mutex::new(String::new()));
            let rest = Arc::new(AtomicU64::new(0));
            let (l, e, r) = (latest.clone(), error.clone(), rest.clone());
            let ms = u32::try_from(interval.as_millis()).unwrap_or(2000);
            std::thread::Builder::new()
                .name("pytts-soc".into())
                .spawn(move || {
                    let mut sampler = match macmon::Sampler::new() {
                        Ok(x) => x,
                        Err(err) => {
                            *e.lock().unwrap_or_else(|p| p.into_inner()) = err.to_string();
                            return;
                        }
                    };
                    let soc = sampler.get_soc_info().clone();
                    let mut hits = [0u32; 2];
                    loop {
                        match sampler.get_metrics(ms) {
                            Ok(m) => {
                                let d = convert(&m, &soc, &mut hits);
                                *l.lock().unwrap_or_else(|p| p.into_inner()) = d;
                            }
                            Err(err) => {
                                // keep the last good reading; try again
                                *e.lock().unwrap_or_else(|p| p.into_inner()) = err.to_string();
                                std::thread::sleep(Duration::from_secs(5));
                            }
                        }
                        std::thread::sleep(Duration::from_millis(r.load(Ordering::Relaxed)));
                    }
                })
                .ok()?;
            Some(AppleSilicon {
                latest,
                error,
                rest,
            })
        }

        pub fn latest(&self) -> Dict {
            self.latest
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
        }
    }

    fn convert(m: &macmon::Metrics, soc: &macmon::SocInfo, hits: &mut [u32; 2]) -> Dict {
        let thermal = super::macos_thermal_state().unwrap_or("unknown");
        let tier = |i: Option<usize>| i.and_then(|i| m.cpu_tiers.get(i));
        let top_of = |i: Option<usize>| {
            i.and_then(|i| soc.cpu_tiers.get(i))
                .and_then(|t| t.freqs.last().copied())
                .unwrap_or(0)
        };
        let n = m.cpu_tiers.len();
        let (lo, hi) = ((n > 0).then_some(0), n.checked_sub(1));
        let (p, e) = (tier(hi), tier(lo));
        let p_util = p.map_or(0.0, |t| f64::from(t.active_ratio) * 100.0);
        let e_util = e.map_or(0.0, |t| f64::from(t.active_ratio) * 100.0);
        let g_util = f64::from(m.gpu_active_ratio) * 100.0;
        let (p_mhz, p_max) = (p.map_or(0, |t| t.freq_mhz), top_of(hi));
        let (e_mhz, e_max) = (e.map_or(0, |t| t.freq_mhz), top_of(lo));
        let g_max = soc.gpu_freqs.last().copied().unwrap_or(0);
        let cpu_temp = m.temp.cpu_temp_avg.map(f64::from);
        let gpu_temp = m.temp.gpu_temp_avg.map(f64::from);
        let mut verdict = [false; 2];
        for (i, (util, freq, top, temp)) in [
            (p_util, p_mhz, p_max, cpu_temp),
            (g_util, m.gpu_freq_mhz, g_max, gpu_temp),
        ]
        .into_iter()
        .enumerate()
        {
            let hot_slow_busy = throttling(util, f64::from(freq), f64::from(top), temp, thermal);
            hits[i] = if hot_slow_busy { hits[i] + 1 } else { 0 };
            verdict[i] = hits[i] >= THROTTLE_SUSTAIN;
        }
        let throttle: Vec<&str> = [("CPU", verdict[0]), ("GPU", verdict[1])]
            .into_iter()
            .filter(|(_, v)| *v)
            .map(|(k, _)| k)
            .collect();
        let mut d = Dict::new();
        let mut put = |k: &str, v: Py| d.insert(s(k), v);
        put("gpu", s("Apple GPU"));
        put("soc", s("macmon"));
        put("thermal", s(thermal));
        put("pcpu_pct", round0(p_util));
        put("ecpu_pct", round0(e_util));
        put("gpu_pct", round0(g_util));
        put("pcpu_mhz", int(p_mhz.into()));
        put("pcpu_max_mhz", int(p_max.into()));
        put("ecpu_mhz", int(e_mhz.into()));
        put("ecpu_max_mhz", int(e_max.into()));
        put("gpu_mhz", int(m.gpu_freq_mhz.into()));
        put("gpu_max_mhz", int(g_max.into()));
        put("cpu_w", round(f64::from(m.cpu_power), 1));
        put("gpu_w", round(f64::from(m.gpu_power), 1));
        put("ane_w", round(f64::from(m.ane_power), 1));
        put("pkg_w", round(f64::from(m.chip_power), 1));
        put("cpu_throttle", Py::Bool(verdict[0]));
        put("gpu_throttle", Py::Bool(verdict[1]));
        put("throttle", s(&throttle.join("+")));
        if let Some(t) = cpu_temp.filter(|t| *t != 0.0) {
            put("cpu_temp_c", round(t, 1));
        }
        if let Some(t) = gpu_temp.filter(|t| *t != 0.0) {
            put("gpu_temp_c", round(t, 1));
        }
        if let Some(rpm) = m.fans.iter().map(|f| f.rpm).max() {
            put("fan_rpm", int(rpm.into()));
        }
        d
    }
}

/// The sampler: `sample()` every couple of seconds.
pub struct Vitals {
    tmpdir: PathBuf,
    pub last: Dict,
    sys: Option<sysinfo::System>,
    disks: Option<sysinfo::Disks>,
    #[cfg(target_os = "macos")]
    soc: Option<soc::AppleSilicon>,
}

impl Vitals {
    pub fn new(tmpdir: &Path) -> Vitals {
        let mut sys = sysinfo::System::new().ok();
        if let Some(sys) = sys.as_mut() {
            sys.refresh_cpu_usage(); // prime the counter
        }
        Vitals {
            tmpdir: tmpdir.to_path_buf(),
            last: Dict::new(),
            sys,
            disks: sysinfo::Disks::new_with_refreshed_list().ok(),
            #[cfg(target_os = "macos")]
            soc: if cfg!(target_arch = "aarch64") {
                soc::AppleSilicon::start(Duration::from_secs(2))
            } else {
                None
            },
        }
    }

    /// Leave the machine's own meters alone for this long between two of their samples (Apple Silicon, whose meters
    /// are read in a thread of their own; elsewhere they're read by [`Vitals::sample`] alone).
    #[cfg_attr(
        not(target_os = "macos"),
        expect(unused_variables, reason = "only a Mac has such a thread")
    )]
    pub fn rest(&self, between: Duration) {
        #[cfg(target_os = "macos")]
        if let Some(soc) = self.soc.as_ref() {
            let ms = u64::try_from(between.as_millis()).unwrap_or(0);
            soc.rest.store(ms, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// One reading (blocks for at most a few seconds: nvidia-smi or ioreg).
    pub fn sample(&mut self) -> Dict {
        let mut d = Dict::new();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |t| t.as_secs_f64());
        d.insert(s("t"), round(now, 1));
        if let Some(sys) = self.sys.as_mut() {
            sys.refresh_cpu_usage();
            sys.refresh_memory();
            d.insert(s("cpu_pct"), round(f64::from(sys.global_cpu_usage()), 1));
            let (total, avail) = (sys.total_memory(), sys.available_memory());
            d.insert(
                s("ram_used_gb"),
                round(total.saturating_sub(avail) as f64 / 1e9, 1),
            );
            d.insert(s("ram_total_gb"), round(total as f64 / 1e9, 1));
            d.insert(s("swap_used_gb"), round(sys.used_swap() as f64 / 1e9, 1));
            let sizes = tree(sys);
            if !sizes.is_empty() {
                d.insert(s("procs"), int(sizes.len() as i128));
                d.insert(
                    s("rss_gb"),
                    round(sizes.iter().sum::<u64>() as f64 / 1e9, 2),
                ); // pytts and its children
                d.insert(
                    s("max_proc_gb"),
                    round(sizes.iter().copied().max().unwrap_or(0) as f64 / 1e9, 2),
                );
            }
        }
        #[cfg(unix)]
        if let Ok(load) = sysinfo::System::load_average() {
            d.insert(s("load1"), round(load.one, 2));
        }
        if let Some(free) = self.free_space() {
            d.insert(s("tmp_free_gb"), round(free as f64 / 1e9, 1));
        }
        update(&mut d, gpu());
        update(&mut d, self.thermal());
        #[cfg(target_os = "macos")]
        if let Some(latest) = self.soc.as_ref().map(soc::AppleSilicon::latest) {
            update(&mut d, latest); // better clocks / utilisation / thermal readings than the fallbacks
        }
        self.last = d.clone();
        d
    }

    /// `shutil.disk_usage(tmpdir).free`: what's free on the disk holding the temp dir.
    fn free_space(&mut self) -> Option<u64> {
        let real = std::fs::canonicalize(&self.tmpdir).ok()?;
        // (Windows: canonicalize's `\\?\C:\x` would never start with a disk's `C:\`)
        #[cfg(windows)]
        let real = real
            .to_str()
            .and_then(|t| t.strip_prefix(r"\\?\"))
            .filter(|t| t.as_bytes().get(1) == Some(&b':'))
            .map_or_else(|| real.clone(), PathBuf::from);
        let disks = self.disks.as_mut()?;
        disks.refresh(true);
        disks
            .iter()
            .filter(|d| real.starts_with(d.mount_point()))
            .max_by_key(|d| d.mount_point().as_os_str().len())
            .map(sysinfo::Disk::available_space)
    }

    /// Why the Apple Silicon readings aren't there (macmon's error), if they aren't.
    pub fn soc_error(&self) -> String {
        #[cfg(target_os = "macos")]
        if let Some(soc) = &self.soc {
            return soc.error.lock().unwrap_or_else(|p| p.into_inner()).clone();
        }
        String::new()
    }

    #[cfg(target_os = "macos")]
    fn thermal(&self) -> Dict {
        let mut d = Dict::new();
        {
            if self.soc.as_ref().is_some_and(|x| !x.latest().is_empty()) {
                return d;
            }
            if let Some(state) = macos_thermal_state() {
                d.insert(s("thermal"), s(state)); // Apple Silicon and Intel: macOS's thermal pressure
            }
            if cfg!(not(target_arch = "aarch64")) {
                // Intel Macs also report the CPU speed limit
                let out =
                    cmd(&["pmset", "-g", "therm"], Duration::from_secs(3)).unwrap_or_default();
                if let Some(limit) =
                    after(&out, "CPU_Speed_Limit").and_then(|v| digits(v.trim_start()))
                {
                    d.insert(s("cpu_speed_limit"), int(limit.into()));
                    if limit < 100 {
                        d.insert(s("throttle"), s("CPU"));
                    }
                }
            }
            d
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn thermal(&self) -> Dict {
        let mut d = Dict::new();
        {
            let Ok(zones) = std::fs::read_dir("/sys/class/thermal") else {
                return d;
            };
            let temps: Vec<f64> = zones
                .flatten()
                .filter_map(|z| std::fs::read_to_string(z.path().join("temp")).ok())
                .filter_map(|t| pycompat::int_from_str(pycompat::strip(&t)).ok())
                .map(|t| pycompat::int_to_f64(&t) / 1000.0)
                .collect();
            if let Some(max) = temps.into_iter().reduce(f64::max) {
                d.insert(s("cpu_temp_c"), round(max, 1));
            }
            d
        }
    }
}

/// The footprints of this process and all its descendants.
fn tree(sys: &mut sysinfo::System) -> Vec<u64> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate};
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_memory(),
    );
    let Ok(me) = sysinfo::get_current_pid() else {
        return Vec::new();
    };
    let procs = sys.processes();
    let mut found = vec![me];
    let mut i = 0;
    while i < found.len() {
        let parent = found[i];
        found.extend(
            procs
                .iter()
                .filter(|(_, p)| p.parent() == Some(parent) && p.thread_kind().is_none())
                .map(|(pid, _)| *pid),
        );
        i += 1;
    }
    found
        .iter()
        .filter_map(|pid| procs.get(pid).map(|p| footprint(pid.as_u32(), p.memory())))
        .collect()
}

/// `d.update(other)`.
fn update(d: &mut Dict, other: Dict) {
    for (k, v) in other.iter() {
        d.insert(k.clone(), v.clone());
    }
}

/// The text after `key` and an `=` (`re.search(key + r"\s*=\s*...")`).
#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "macOS's tools only")
)]
fn after<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let rest = &text[text.find(key)? + key.len()..];
    rest.trim_start().strip_prefix('=')
}

#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "macOS's tools only")
)]
fn digits(text: &str) -> Option<u64> {
    let end = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    text[..end].parse().ok()
}

/// The GPU: nvidia-smi, else (macOS) ioreg's accelerator.
fn gpu() -> Dict {
    let mut d = Dict::new();
    let out = cmd(
        &[
            "nvidia-smi",
            "--query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu,power.draw",
            "--format=csv,noheader,nounits",
        ],
        Duration::from_secs(3),
    );
    if let Some(out) = out {
        let rows: Vec<Vec<&str>> = pycompat::splitlines(pycompat::strip(&out))
            .into_iter()
            .filter(|r| !pycompat::strip(r).is_empty())
            .map(|r| r.split(", ").collect())
            .collect();
        if let Some(r) = rows.first() {
            let f = |i: usize| r.get(i).and_then(|v| pycompat::float_from_str(v).ok());
            let opt = |v: Option<f64>| v.map_or(Py::None, Py::Float);
            d.insert(s("gpu"), s(r[0]));
            d.insert(s("gpu_pct"), opt(f(1)));
            d.insert(s("gpu_mem_gb"), round(f(2).unwrap_or(0.0) / 1024.0, 1));
            d.insert(
                s("gpu_mem_total_gb"),
                round(f(3).unwrap_or(0.0) / 1024.0, 1),
            );
            d.insert(s("gpu_temp_c"), opt(f(4)));
            d.insert(s("gpu_watts"), opt(f(5)));
            d.insert(s("gpus"), int(rows.len() as i128));
            return d;
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(out) = cmd(
        &["ioreg", "-r", "-d", "1", "-w", "0", "-c", "IOAccelerator"],
        Duration::from_secs(3),
    ) {
        d.insert(s("gpu"), s("Apple GPU"));
        if let Some(pct) = after(&out, "\"Device Utilization %\"").and_then(digits) {
            d.insert(s("gpu_pct"), Py::Float(pct as f64));
        }
        if let Some(bytes) = after(&out, "\"In use system memory\"").and_then(digits) {
            d.insert(s("gpu_mem_gb"), round(bytes as f64 / 1e9, 1));
        }
        let quoted = |key: &str| {
            let v = after(&out, key)?.trim_start().strip_prefix('"')?;
            let end = v.find('"')?;
            (end > 0).then(|| v[..end].to_string())
        };
        if let Some(name) = quoted("\"model\"").or_else(|| quoted("\"IOGLBundleName\"")) {
            d.insert(s("gpu"), s(&name));
        }
    }
    d
}

/// A sample's value as a number (Python's ints and floats alike).
fn num(v: &Dict, key: &str) -> Option<f64> {
    match v.get_str(key)? {
        Py::Float(x) => Some(*x),
        Py::Int(i) => Some(pycompat::int_to_f64(i)),
        Py::Bool(b) => Some(f64::from(u8::from(*b))),
        _ => None,
    }
}

fn truthy(v: &Dict, key: &str) -> bool {
    v.get_str(key).is_some_and(Py::truthy)
}

/// `str(v[key])`.
fn text(v: &Dict, key: &str) -> String {
    v.get_str(key).map(Py::to_str).unwrap_or_default()
}

/// `f"{x:.0f}"` of a value that may be None (the original would stop; this shows "?").
fn f0(v: &Dict, key: &str) -> String {
    num(v, key).map_or_else(|| "?".to_string(), |x| format!("{x:.0}"))
}

fn ghz(mhz: Option<f64>, top: Option<f64>) -> String {
    let Some(mhz) = mhz.filter(|m| *m != 0.0) else {
        return String::new();
    };
    let top = top
        .filter(|t| *t != 0.0)
        .map_or(String::new(), |t| format!("/{:.2}", t / 1000.0));
    format!(" {:.2}{top} GHz", mhz / 1000.0)
}

/// The one-line form of a sample (the progress views).
pub fn summary_line(v: &Dict) -> String {
    let has = |k: &str| v.get_str(k).is_some();
    let mut parts = Vec::new();
    if has("cpu_pct") {
        let mut cpu = format!("CPU {}%", f0(v, "cpu_pct"));
        if truthy(v, "pcpu_mhz") {
            cpu += &format!(" · P{}", ghz(num(v, "pcpu_mhz"), num(v, "pcpu_max_mhz")));
        }
        if truthy(v, "cpu_temp_c") {
            cpu += &format!(" {}°C", f0(v, "cpu_temp_c"));
        }
        parts.push(cpu);
    }
    if has("load1") {
        parts.push(format!("load {:.1}", num(v, "load1").unwrap_or(0.0)));
    }
    if has("ram_used_gb") {
        parts.push(format!(
            "RAM {}/{} GB",
            text(v, "ram_used_gb"),
            text(v, "ram_total_gb")
        ));
    }
    if truthy(v, "swap_used_gb") {
        parts.push(format!("swap {} GB", text(v, "swap_used_gb")));
    }
    if has("gpu_pct") {
        let mut gpu =
            format!("GPU {}%", f0(v, "gpu_pct")) + &ghz(num(v, "gpu_mhz"), num(v, "gpu_max_mhz"));
        if truthy(v, "gpu_temp_c") {
            gpu += &format!(" {}°C", f0(v, "gpu_temp_c"));
        }
        parts.push(gpu);
    }
    if v.get_str("gpu_mem_gb")
        .is_some_and(|x| !matches!(x, Py::None))
        && has("gpu")
    {
        let total = if truthy(v, "gpu_mem_total_gb") {
            format!("/{}", text(v, "gpu_mem_total_gb"))
        } else {
            String::new()
        };
        parts.push(format!("GPU mem {}{total} GB", text(v, "gpu_mem_gb")));
    }
    if v.get_str("mem_bw_gbps")
        .is_some_and(|x| !matches!(x, Py::None))
    {
        let pct = if has("mem_bw_pct") {
            format!(" ({}%)", text(v, "mem_bw_pct"))
        } else {
            String::new()
        };
        parts.push(format!("DRAM {} GB/s{pct}", f0(v, "mem_bw_gbps")));
    }
    if truthy(v, "pkg_w") {
        parts.push(format!("{} W", f0(v, "pkg_w")));
    }
    if truthy(v, "fan_rpm") {
        parts.push(format!("fan {} rpm", text(v, "fan_rpm")));
    }
    if has("thermal") {
        parts.push(format!("thermal {}", text(v, "thermal")));
    }
    if truthy(v, "throttle") {
        parts.push(format!("THROTTLING {}", text(v, "throttle")));
    }
    if truthy(v, "cpu_temp_c") && !truthy(v, "pcpu_mhz") && !has("cpu_pct") {
        parts.push(format!("CPU {}°C", f0(v, "cpu_temp_c")));
    }
    if has("rss_gb") {
        let procs = v
            .get_str("procs")
            .map_or_else(|| "?".to_string(), Py::to_str);
        parts.push(format!("Fusion {} GB/{procs} procs", text(v, "rss_gb")));
    }
    if has("tmp_free_gb") {
        parts.push(format!("tmp {} GB free", text(v, "tmp_free_gb")));
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dict(items: &[(&str, Py)]) -> Dict {
        let mut d = Dict::new();
        for (k, v) in items {
            d.insert(s(k), v.clone());
        }
        d
    }

    #[test]
    fn the_line_as_the_original_writes_it() {
        let v = dict(&[
            ("t", Py::Float(1.0)),
            ("cpu_pct", Py::Float(12.5)),
            ("ram_used_gb", Py::Float(10.0)),
            ("ram_total_gb", Py::Float(31.9)),
            ("swap_used_gb", Py::Float(0.0)),
            ("procs", int(3)),
            ("rss_gb", Py::Float(1.25)),
            ("load1", Py::Float(2.345)),
            ("tmp_free_gb", Py::Float(100.0)),
            ("gpu", s("NVIDIA RTX 4090")),
            ("gpu_pct", Py::Float(87.0)),
            ("gpu_mem_gb", Py::Float(3.5)),
            ("gpu_mem_total_gb", Py::Float(24.0)),
            ("gpu_temp_c", Py::Float(61.0)),
            ("cpu_temp_c", Py::Float(55.5)),
        ]);
        assert_eq!(
            summary_line(&v),
            "CPU 12% 56°C · load 2.3 · RAM 10.0/31.9 GB · GPU 87% 61°C · GPU mem 3.5/24.0 GB · Fusion 1.25 GB/3 procs · tmp 100.0 GB free"
        );
        let apple = dict(&[
            ("cpu_pct", Py::Float(40.0)),
            ("pcpu_mhz", int(3504)),
            ("pcpu_max_mhz", int(4056)),
            ("gpu_pct", int(97)),
            ("gpu_mhz", int(1398)),
            ("gpu_max_mhz", int(1398)),
            ("pkg_w", Py::Float(31.4)),
            ("fan_rpm", int(2100)),
            ("thermal", s("fair")),
            ("throttle", s("CPU+GPU")),
        ]);
        assert_eq!(
            summary_line(&apple),
            "CPU 40% · P 3.50/4.06 GHz · GPU 97% 1.40/1.40 GHz · 31 W · fan 2100 rpm · thermal fair · THROTTLING CPU+GPU"
        );
    }

    #[test]
    fn throttling_needs_busy_slow_and_hot() {
        assert!(throttling(95.0, 2000.0, 4000.0, Some(70.0), "serious"));
        assert!(throttling(95.0, 2000.0, 4000.0, Some(95.0), "nominal"));
        assert!(!throttling(95.0, 3900.0, 4000.0, Some(99.0), "serious")); // at speed
        assert!(!throttling(50.0, 2000.0, 4000.0, Some(99.0), "serious")); // idle
        assert!(!throttling(95.0, 2000.0, 4000.0, Some(70.0), "nominal")); // cool
        assert!(!throttling(95.0, 2000.0, 0.0, Some(99.0), "critical")); // no ceiling
    }

    #[test]
    fn a_sample_here() {
        let mut v = Vitals::new(&std::env::temp_dir());
        std::thread::sleep(Duration::from_millis(250));
        let d = v.sample();
        for k in [
            "t",
            "cpu_pct",
            "ram_used_gb",
            "ram_total_gb",
            "swap_used_gb",
            "procs",
            "rss_gb",
            "tmp_free_gb",
        ] {
            assert!(d.get_str(k).is_some(), "{k} missing: {}", summary_line(&d));
        }
        assert!(!summary_line(&d).is_empty());
    }
}
