//! Progress (pytts/ui.py): one shared `State` the pipeline updates, and three ways to show it.
//!
//!   live   a live view (TTY): overall bar in hours of audio, x-realtime, ETA, one row per busy lane
//!          (stage + whisper's own percentage), translation queue, system vitals
//!   plain  per-file lines + a status line every 30 s (no TTY: nohup, logs)
//!   json   JSON lines on stdout: file / progress / vitals / log / summary events (--json)

use pycompat::{Dict, Py};
use std::collections::VecDeque;
use std::io::{IsTerminal, Write};
use std::sync::{Arc, Mutex, MutexGuard};

/// Seconds since the epoch (`time.time()`).
pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn s(v: &str) -> Py {
    Py::Str(v.into())
}

fn int(v: i64) -> Py {
    Py::Int(v.into())
}

/// `round(x)`: half to even, an int.
fn round0(x: f64) -> i64 {
    x.round_ties_even() as i64
}

/// `ui.dur`: "1h05m" or "4m09s"; "?" when not known.
pub fn dur(seconds: Option<f64>) -> String {
    let Some(x) = seconds.filter(|x| !x.is_nan() && *x != f64::INFINITY) else {
        return "?".into();
    };
    let total = x.max(0.0) as i64;
    let (h, rem) = (total / 3600, total % 3600);
    let (m, s) = (rem / 60, rem % 60);
    if h > 0 {
        format!("{h}h{m:02}m")
    } else {
        format!("{m}m{s:02}s")
    }
}

#[derive(Debug, Clone)]
pub struct Lane {
    pub file: String,
    pub stage: String,
    pub frac: Option<f64>,
    pub audio_s: f64,
    pub since: f64,
}

/// Everything the progress views show. Audio-seconds are the unit of work, so a 2 h file counts
/// 240x a 30 s voice note and the ETA means something.
#[derive(Debug)]
pub struct State {
    pub started: f64,
    pub total_files: usize,
    /// ok, skipped, no speech, english, deferred, voices, failed (and any other kind, after them).
    pub counts: Vec<(String, i64)>,
    /// Of those, done as another file before: its transcript reused.
    pub reused: i64,
    pub finished: i64,
    /// Media seconds of the files that need work (grows as durations arrive).
    pub audio_total: f64,
    /// Files whose duration is in audio_total.
    pub audio_known: usize,
    pub audio_done: f64,
    /// By lane, in the order they were first used.
    pub lanes: Vec<(i64, Lane)>,
    pub translate_running: i64,
    pub translate_waiting: i64,
    pub vitals: Dict,
    pub history: VecDeque<(f64, f64)>,
    pub stopping: String,
}

pub const KINDS: [&str; 7] = [
    "ok",
    "skipped",
    "no speech",
    "english",
    "deferred",
    "voices",
    "failed",
];

impl State {
    pub fn new(total_files: usize) -> State {
        State {
            started: now(),
            total_files,
            counts: KINDS.iter().map(|k| (k.to_string(), 0)).collect(),
            reused: 0,
            finished: 0,
            audio_total: 0.0,
            audio_known: 0,
            audio_done: 0.0,
            lanes: Vec::new(),
            translate_running: 0,
            translate_waiting: 0,
            vitals: Dict::new(),
            history: VecDeque::new(),
            stopping: String::new(),
        }
    }

    pub fn count(&self, kind: &str) -> i64 {
        self.counts
            .iter()
            .find(|(k, _)| k == kind)
            .map_or(0, |(_, n)| *n)
    }

    pub fn add(&mut self, kind: &str, n: i64) {
        match self.counts.iter_mut().find(|(k, _)| k == kind) {
            Some((_, c)) => *c += n,
            None => self.counts.push((kind.to_string(), n)),
        }
    }

    /// `state.lane(...)`: a lane's file, stage and progress. A new file starts the lane afresh.
    pub fn lane(
        &mut self,
        key: i64,
        file: &str,
        stage: &str,
        frac: Option<f64>,
        audio_s: Option<f64>,
    ) {
        let fresh = || Lane {
            file: file.to_string(),
            stage: String::new(),
            frac: None,
            audio_s: 0.0,
            since: now(),
        };
        let i = match self.lanes.iter().position(|(k, _)| *k == key) {
            Some(i) => {
                if !file.is_empty() && self.lanes[i].1.file != file {
                    self.lanes[i].1 = fresh();
                }
                i
            }
            None => {
                self.lanes.push((key, fresh()));
                self.lanes.len() - 1
            }
        };
        let cur = &mut self.lanes[i].1;
        if !stage.is_empty() {
            cur.stage = stage.to_string();
        }
        cur.frac = frac;
        if let Some(a) = audio_s {
            cur.audio_s = a;
        }
    }

    pub fn clear(&mut self, key: i64) {
        self.lanes.retain(|(k, _)| *k != key);
    }

    pub fn done_effective(&self) -> f64 {
        let partial: f64 = self
            .lanes
            .iter()
            .filter(|(_, l)| l.stage.starts_with("whisper"))
            .map(|(_, l)| l.frac.unwrap_or(0.0) * l.audio_s)
            .sum();
        self.audio_done + partial
    }

    /// Media seconds per wall second over the last ~5 minutes (x realtime).
    pub fn rate(&mut self) -> Option<f64> {
        let (t, done) = (now(), self.done_effective());
        if self.history.len() == 600 {
            self.history.pop_front();
        }
        self.history.push_back((t, done));
        while self.history.len() > 2 && self.history.front().is_some_and(|(t0, _)| t - t0 > 300.0) {
            self.history.pop_front();
        }
        let (t0, d0) = self.history[0];
        if t - t0 < 5.0 || done <= d0 {
            let elapsed = t - self.started;
            return (elapsed > 5.0 && done > 0.0).then(|| done / elapsed);
        }
        Some((done - d0) / (t - t0))
    }

    pub fn snapshot(&mut self) -> Dict {
        let r = self.rate().filter(|r| *r != 0.0);
        let left = (self.audio_total - self.done_effective()).max(0.0);
        let mut counts = Dict::new();
        for (k, n) in &self.counts {
            counts.insert(s(k), int(*n));
        }
        let lanes = self
            .lanes
            .iter()
            .map(|(_, l)| {
                let mut d = Dict::new();
                d.insert(s("file"), s(&l.file));
                d.insert(s("stage"), s(&l.stage));
                d.insert(
                    s("pct"),
                    l.frac.map_or(Py::None, |f| int(round0(f * 100.0))),
                );
                Py::Dict(d)
            })
            .collect();
        let mut d = Dict::new();
        let mut put = |k: &str, v: Py| d.insert(s(k), v);
        put("files_done", int(self.finished));
        put("files_total", int(self.total_files as i64));
        put("counts", Py::Dict(counts));
        put("reused", int(self.reused));
        put(
            "audio_done_h",
            Py::Float(pycompat::round_float(self.done_effective() / 3600.0, 3)),
        );
        put(
            "audio_total_h",
            Py::Float(pycompat::round_float(self.audio_total / 3600.0, 3)),
        );
        put(
            "x_realtime",
            r.map_or(Py::None, |r| Py::Float(pycompat::round_float(r, 2))),
        );
        put("eta_s", r.map_or(Py::None, |r| int(round0(left / r))));
        put("elapsed_s", int(round0(now() - self.started)));
        put("lanes", Py::List(lanes));
        put("translating", int(self.translate_running));
        put("translation_queue", int(self.translate_waiting));
        d
    }
}

/// How the progress is shown.
enum Kind {
    Plain { last: f64 },
    Json { last: f64 },
    Live(live::Live),
}

/// The reporter (`ui.Reporter` and its three kinds), shared by the batch's tasks.
pub struct Reporter {
    pub state: Arc<Mutex<State>>,
    quiet: bool,
    kind: Mutex<Kind>,
}

fn get(v: &Dict, key: &str) -> Py {
    v.get_str(key).cloned().unwrap_or(Py::None)
}

fn number(v: &Py) -> f64 {
    match v {
        Py::Float(x) => *x,
        Py::Int(i) => pycompat::int_to_f64(i),
        Py::Bool(b) => f64::from(u8::from(*b)),
        _ => 0.0,
    }
}

impl Reporter {
    /// `make_reporter`: JSON lines with `json_mode`, the live view on a terminal, else plain lines.
    pub fn new(state: Arc<Mutex<State>>, json_mode: bool, quiet: bool) -> Arc<Reporter> {
        let kind = if json_mode {
            Kind::Json { last: 0.0 }
        } else if std::io::stderr().is_terminal() {
            Kind::Live(live::Live::new(state.clone()))
        } else {
            // the first status line after 30 s, not an empty one at the start
            Kind::Plain { last: now() }
        };
        Arc::new(Reporter {
            state,
            quiet,
            kind: Mutex::new(kind),
        })
    }

    fn kind(&self) -> MutexGuard<'_, Kind> {
        self.kind.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn is_json(&self) -> bool {
        matches!(*self.kind(), Kind::Json { .. })
    }

    pub fn start(&self) {
        if let Kind::Live(l) = &mut *self.kind() {
            l.start();
        }
    }

    pub fn stop(&self) {
        if let Kind::Live(l) = &mut *self.kind() {
            l.stop();
        }
    }

    pub fn tick(&self) {
        enum Due {
            Plain,
            Json,
            No,
        }
        // (the kind's lock is never held while the state's is taken: callers may hold the state's)
        let due = match &mut *self.kind() {
            Kind::Plain { last } if now() - *last >= 30.0 => {
                *last = now();
                Due::Plain
            }
            Kind::Json { last } if now() - *last >= 10.0 => {
                *last = now();
                Due::Json
            }
            _ => Due::No,
        };
        match due {
            Due::Plain => {
                let (snap, vitals) = {
                    let mut st = self.state();
                    (st.snapshot(), st.vitals.clone())
                };
                let n = |k: &str| number(&get(&snap, k));
                let opt = |k: &str| match get(&snap, k) {
                    Py::None => None,
                    v => Some(number(&v)),
                };
                self.line(&format!(
                    "[{}] {}/{} files · {:.2}/{:.2} h · {:.1}x · ETA {} · {}",
                    dur(Some(n("elapsed_s"))),
                    get(&snap, "files_done").to_str(),
                    get(&snap, "files_total").to_str(),
                    n("audio_done_h"),
                    n("audio_total_h"),
                    opt("x_realtime").unwrap_or(0.0),
                    dur(opt("eta_s")),
                    fusion_vitals::summary_line(&vitals)
                ));
            }
            Due::Json => {
                let data = {
                    let mut st = self.state();
                    let mut d = st.snapshot();
                    d.insert(s("vitals"), Py::Dict(st.vitals.clone()));
                    d
                };
                self.emit("progress", data);
            }
            Due::No => {}
        }
    }

    pub fn vitals(&self, sample: Dict) {
        self.state().vitals = sample;
    }

    /// A finished file's record.
    pub fn file(&self, rec: &Dict) {
        if self.is_json() {
            return self.emit("file", rec.clone());
        }
        let kind = get(rec, "kind").to_str();
        let quiet_skip = kind == "skipped" && !get(rec, "audio_seconds").truthy();
        if quiet_skip || (self.quiet && kind != "failed") {
            return; // plain skips are noise; a skipped file whose voices were just indexed is shown
        }
        let status: String = get(rec, "status").to_str().chars().take(72).collect();
        let pad = 72usize.saturating_sub(status.chars().count());
        self.line(&format!(
            "{status}{} {:7.1}s  {}",
            " ".repeat(pad),
            number(&get(rec, "seconds")),
            get(rec, "file").to_str()
        ));
    }

    /// A line on stderr (above the live view, when there is one).
    pub fn line(&self, msg: &str) {
        if let Kind::Live(l) = &*self.kind() {
            return l.println(msg);
        }
        let mut err = std::io::stderr().lock();
        let _ = writeln!(err, "{msg}");
        let _ = err.flush();
    }

    pub fn log(&self, msg: &str) {
        if self.is_json() {
            let mut d = Dict::new();
            d.insert(s("message"), s(msg));
            return self.emit("log", d);
        }
        self.line(msg);
    }

    pub fn summary(&self, data: Dict) {
        if self.is_json() {
            self.emit("summary", data);
        }
    }

    /// One JSON line on stdout: `{"event": event, **data}`.
    pub fn emit(&self, event: &str, data: Dict) {
        let mut d = Dict::new();
        d.insert(s("event"), s(event));
        for (k, v) in data.iter() {
            d.insert(k.clone(), v.clone());
        }
        if let Ok(text) = pycompat::json_dumps(&Py::Dict(d), false) {
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{text}");
            let _ = out.flush();
        }
    }
}

mod live {
    //! The live view (rich's Live in the original): redrawn 4 times a second under the lines printed
    //! above it, and gone when the run ends.
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use console::{Term, style};
    use indicatif::{ProgressBar, ProgressDrawTarget, ProgressStyle};

    use super::{State, dur, now};

    pub struct Live {
        state: Arc<Mutex<State>>,
        bar: ProgressBar,
        stop: Arc<std::sync::atomic::AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl Live {
        pub fn new(state: Arc<Mutex<State>>) -> Live {
            let bar = ProgressBar::with_draw_target(None, ProgressDrawTarget::stderr_with_hz(4));
            bar.set_style(
                ProgressStyle::with_template("{msg}")
                    .unwrap_or_else(|_| ProgressStyle::default_spinner()),
            );
            Live {
                state,
                bar,
                stop: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                thread: None,
            }
        }

        pub fn start(&mut self) {
            let (state, bar, stop) = (self.state.clone(), self.bar.clone(), self.stop.clone());
            self.thread = std::thread::Builder::new()
                .name("pytts-live".into())
                .spawn(move || {
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                        let view = {
                            let mut st = state.lock().unwrap_or_else(|p| p.into_inner());
                            render(&mut st)
                        };
                        bar.set_message(view);
                        std::thread::sleep(Duration::from_millis(250));
                    }
                })
                .ok();
        }

        pub fn stop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
            self.bar.finish_and_clear();
        }

        pub fn println(&self, msg: &str) {
            if self.thread.is_some() {
                self.bar.println(msg);
            } else {
                eprintln!("{msg}");
            }
        }
    }

    /// Text cut to `width` columns with an ellipsis, padded to it.
    fn fit(text: &str, width: usize) -> String {
        console::pad_str(
            &console::truncate_str(text, width, "…"),
            width,
            console::Alignment::Left,
            None,
        )
        .into_owned()
    }

    fn right(text: &str, width: usize) -> String {
        console::pad_str(text, width, console::Alignment::Right, None).into_owned()
    }

    fn render(st: &mut State) -> String {
        let width = usize::from(Term::stderr().size().1).max(40);
        let snap = st.snapshot();
        let num = |k: &str| match snap.get_str(k) {
            Some(pycompat::Py::Float(x)) => Some(*x),
            Some(pycompat::Py::Int(i)) => Some(pycompat::int_to_f64(i)),
            _ => None,
        };
        let x = num("x_realtime");
        let mut head = format!(
            "{}{}/{} files · {}/{:.2} h audio{} · {} · ETA {} · {} elapsed",
            style("pytts ").bold(),
            st.finished,
            st.total_files,
            style(format!("{:.2}", num("audio_done_h").unwrap_or(0.0))).bold(),
            num("audio_total_h").unwrap_or(0.0),
            style(if st.audio_known >= st.total_files {
                ""
            } else {
                "+"
            })
            .dim(),
            style(x.map_or("measuring".to_string(), |x| format!("{x:.1}x"))).cyan(),
            style(dur(num("eta_s"))).bold().cyan(),
            dur(num("elapsed_s")),
        );
        head = console::truncate_str(&head, width, "…").into_owned();
        let c = |k: &str| st.count(k);
        let mut counts = format!("{} {}", style("ok").green(), c("ok"));
        if st.reused > 0 {
            counts += &style(format!(" ({} reused)", st.reused)).dim().to_string();
        }
        counts += &format!(
            "  {} {}  {} {}  {} {}  {} {}",
            style("skipped").dim(),
            c("skipped"),
            style("no speech").yellow(),
            c("no speech"),
            style("english").magenta(),
            c("english"),
            style("deferred").magenta(),
            c("deferred"),
        );
        if c("voices") > 0 {
            counts += &format!("  {} {}", style("voices only").blue(), c("voices"));
        }
        counts += &format!("  {} {}", style("failed").red(), c("failed"));
        let invalid = c(fusion_catalogue::invalid::KIND);
        if invalid > 0 {
            counts += &format!("  {} {}", style("invalid source").dim(), invalid);
        }
        let frac = if st.audio_total > 0.0 {
            (st.done_effective() / st.audio_total).min(1.0)
        } else {
            0.0
        };
        let filled = ((frac * width as f64) as usize).min(width);
        let bar = format!(
            "{}{}",
            style("━".repeat(filled)).magenta(),
            style("━".repeat(width - filled)).black().bright()
        );
        let mut rows = vec![head, counts, bar];
        let mut lanes = st.lanes.clone();
        lanes.sort_by_key(|(k, _)| *k);
        // stage 12 · file (the rest) · progress 22 · audio 7 · time 7, a space between
        let file_w = width.saturating_sub(12 + 22 + 7 + 7 + 4).max(8);
        for (_, l) in &lanes {
            let prog = match l.frac {
                Some(f) => {
                    let n = ((f * 14.0).round_ties_even() as usize).min(14);
                    format!(
                        "{}{} {:3.0}%",
                        style("█".repeat(n)).green(),
                        style("░".repeat(14 - n)).dim(),
                        f * 100.0
                    )
                }
                None => String::new(),
            };
            let stage: String = l.stage.chars().take(12).collect();
            let audio = if l.audio_s != 0.0 {
                dur(Some(l.audio_s))
            } else {
                String::new()
            };
            rows.push(format!(
                "{} {} {} {} {}",
                style(fit(&stage, 12)).cyan(),
                fit(&l.file, file_w),
                fit(&prog, 22),
                style(right(&audio, 7)).dim(),
                style(right(&dur(Some(now() - l.since)), 7)).dim(),
            ));
        }
        if st.translate_running > 0 || st.translate_waiting > 0 {
            rows.push(
                style(format!(
                    "translate    {} running · {} waiting",
                    st.translate_running, st.translate_waiting
                ))
                .dim()
                .to_string(),
            );
        }
        if !st.vitals.is_empty() {
            let v = &st.vitals;
            let thermal = v
                .get_str("thermal")
                .map(pycompat::Py::to_str)
                .unwrap_or_default();
            let hot = v.get_str("throttle").is_some_and(pycompat::Py::truthy)
                || matches!(thermal.as_str(), "serious" | "critical");
            let line = fusion_vitals::summary_line(v);
            let line = console::truncate_str(&line, width, "…").into_owned();
            rows.push(if hot {
                style(line).bold().red().to_string()
            } else if thermal == "fair" {
                style(line).yellow().to_string()
            } else {
                style(line).dim().to_string()
            });
        }
        if !st.stopping.is_empty() {
            rows.push(style(st.stopping.clone()).bold().yellow().to_string());
        }
        rows.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_as_the_original_writes_them() {
        assert_eq!(dur(None), "?");
        assert_eq!(dur(Some(f64::NAN)), "?");
        assert_eq!(dur(Some(f64::INFINITY)), "?");
        assert_eq!(dur(Some(f64::NEG_INFINITY)), "0m00s");
        assert_eq!(dur(Some(59.9)), "0m59s");
        assert_eq!(dur(Some(3725.0)), "1h02m");
        assert_eq!(dur(Some(-5.0)), "0m00s");
    }

    #[test]
    fn lanes_keep_their_place_and_restart_on_a_new_file() {
        let mut st = State::new(3);
        st.lane(2, "a.wav", "decode", None, Some(10.0));
        st.lane(1, "b.wav", "whisper", Some(0.5), Some(100.0));
        st.lane(2, "c.wav", "prepare", None, None);
        assert_eq!(
            st.lanes.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
            vec![2, 1]
        );
        assert_eq!(st.lanes[0].1.audio_s, 0.0); // a new file: a fresh lane
        assert_eq!(st.done_effective(), 50.0);
        st.audio_total = 7200.0;
        let snap = st.snapshot();
        let text = pycompat::json_dumps(&Py::Dict(snap), false).unwrap();
        assert!(text.starts_with(
            r#"{"files_done": 0, "files_total": 3, "counts": {"ok": 0, "skipped": 0, "no speech": 0, "english": 0, "deferred": 0, "voices": 0, "failed": 0}, "reused": 0, "audio_done_h": 0.014, "audio_total_h": 2.0, "x_realtime": null, "eta_s": null, "elapsed_s": 0, "lanes": [{"file": "c.wav", "stage": "prepare", "pct": null}, {"file": "b.wav", "stage": "whisper", "pct": 50}]"#
        ), "{text}");
    }
}
