//! Whether the disk and the computer can keep up with what's picked, told before it starts.

use std::process::{Command, Stdio};
use std::time::Instant;

use serde_json::{Value, json};

use crate::sound::RATE;
use crate::source::{Kind, Quality, Source};
use crate::take::LEAST_ROOM;

/// A picture's size when the device doesn't say.
const USUAL: (u32, u32) = (1920, 1080);

/// Bytes an hour while recording, for these sources.
pub fn per_hour(sources: &[Source], q: Quality) -> u64 {
    sources
        .iter()
        .map(|s| {
            if s.kind.is_picture() {
                u64::from(q.bits(s.kind, s.size.unwrap_or(USUAL))) / 8 * 3600
            } else {
                let ch = if s.kind == Kind::Sound { 2 } else { 1 };
                u64::from(RATE) * 2 * ch * 3600
            }
        })
        .sum()
}

/// Hours that fit: what's recorded and, for a moment as it's put together, all of it again.
pub fn hours(free: u64, per_hour: u64) -> f64 {
    if per_hour == 0 {
        return f64::INFINITY;
    }
    free.saturating_sub(LEAST_ROOM) as f64 / (2.0 * per_hour as f64)
}

/// How many times faster than it has to be this computer writes these pictures all at once (made ones, with the
/// encoder the recording uses); None: no picture, or it couldn't be tried.
pub fn speed(ffmpeg: &str, encoder: &str, sources: &[Source], q: Quality) -> Option<f64> {
    const SECONDS: f64 = 4.0;
    let all: Vec<_> = sources.iter().filter(|s| s.kind.is_picture()).collect();
    if all.is_empty() {
        return None;
    }
    let began = Instant::now();
    let mut running = Vec::new();
    for s in &all {
        let size = s.size.unwrap_or(USUAL);
        let (w, h) = q.size(size);
        let mut c = Command::new(ffmpeg);
        c.args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i"]);
        c.arg(format!("testsrc2=size={w}x{h}:rate={}", q.fps(s.kind)));
        c.args([
            "-t",
            &SECONDS.to_string(),
            "-pix_fmt",
            "yuv420p",
            "-c:v",
            encoder,
        ]);
        if encoder != "mjpeg" {
            c.args(["-b:v", &q.bits(s.kind, size).to_string()]);
        }
        if encoder == "libx264" {
            c.args(["-preset", "veryfast"]);
        }
        c.args(["-f", "null", "-"]);
        running.push(
            c.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn(),
        );
    }
    let mut ok = true;
    for r in running {
        ok &= r
            .and_then(|mut c| c.wait())
            .map(|s| s.success())
            .unwrap_or(false);
    }
    ok.then(|| SECONDS / began.elapsed().as_secs_f64().max(0.001))
}

/// The answer for the page. `speed` under 1.5 leaves nothing for the rest of the computer.
pub fn answer(free: Option<u64>, per_hour: u64, speed: Option<f64>) -> Value {
    let hours = free.map(|f| hours(f, per_hour));
    let mut say: Vec<String> = Vec::new();
    let mut ok = true;
    if let Some(h) = hours
        && h < 3.0
    {
        ok = h >= 0.25;
        say.push(if ok {
            format!("There's room for about {} minutes.", (h * 60.0) as u64)
        } else {
            "The disk is nearly full. Make room before you record.".into()
        });
    }
    if let Some(x) = speed
        && x < 1.5
    {
        ok = ok && x >= 1.0;
        say.push(if x >= 1.0 {
            "This computer can only just keep up with these. Close other apps, or pick fewer pictures.".into()
        } else {
            "This computer can't keep up with these pictures. Pick fewer, or the smaller size.".into()
        });
    }
    json!({"ok": ok, "say": say, "free": free, "per_hour": per_hour,
        "hours": hours.filter(|h| h.is_finite()), "speed": speed})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_disk_and_a_slow_computer_are_said() {
        let v = answer(Some(LEAST_ROOM + (1 << 20)), 1 << 30, Some(6.0));
        assert_eq!(v["ok"], false);
        let v = answer(Some(500 << 30), 1 << 30, Some(1.2));
        assert_eq!(v["ok"], true);
        assert_eq!(v["say"].as_array().map(Vec::len), Some(1));
        let v = answer(Some(500 << 30), 1 << 30, Some(0.7));
        assert_eq!(v["ok"], false);
        assert_eq!(answer(Some(500 << 30), 0, None)["say"], json!([]));
    }
}
