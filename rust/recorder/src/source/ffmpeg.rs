//! Sources through ffmpeg: Linux's and Windows' cameras, microphones and screens, and an owner's own inputs anywhere
//! (`recorder.json`'s `sources`, which the tests use too). One ffmpeg for each source, so one that fails is alone.
//!
//! Every packet is stamped with the computer's clock as it comes, and the file's times are the recording's seconds.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::{Allowed, Backend, Found, Goal, Kind, Meter, Quality, Running, Source};
use crate::sound::{self, RATE, Writer};

pub struct Ffmpeg {
    exe: String,
    encoder: OnceLock<&'static str>,
    /// The owner's own inputs.
    pub own: Vec<Source>,
}

/// ffmpeg's encoders for a picture, best first: the graphics chip's, then the processor's.
fn encoders() -> &'static [&'static str] {
    if cfg!(target_os = "macos") {
        &["h264_videotoolbox", "libx264", "mjpeg"]
    } else if cfg!(windows) {
        &["libx264", "h264_mf", "libopenh264", "mjpeg"]
    } else {
        &["libx264", "libopenh264", "mjpeg"]
    }
}

fn run(program: &str, args: &[&str]) -> Option<(String, String)> {
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    Some((
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

impl Ffmpeg {
    pub fn new(exe: &str, own: Vec<Source>) -> Ffmpeg {
        Ffmpeg {
            exe: exe.to_string(),
            encoder: OnceLock::new(),
            own,
        }
    }

    pub fn encoder(&self) -> &'static str {
        self.encoder.get_or_init(|| {
            let said = run(&self.exe, &["-hide_banner", "-encoders"])
                .map(|x| x.0)
                .unwrap_or_default();
            let has = |e: &str| said.split_whitespace().any(|w| w == e);
            encoders()
                .iter()
                .copied()
                .find(|e| has(e))
                .unwrap_or("mjpeg")
        })
    }

    fn input(&self, s: &Source, fps: u32) -> Result<Vec<String>, String> {
        let v = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        if let Some(own) = &s.input {
            let (format, input) = own
                .split_once(':')
                .ok_or_else(|| format!("{}: its input isn't <format>:<input>", s.name))?;
            return Ok(v(&["-f", format, "-i", input]));
        }
        let id = s.id.split_once(':').map_or(s.id.as_str(), |x| x.1);
        let rate = fps.to_string();
        Ok(match (std::env::consts::OS, s.kind) {
            ("linux", Kind::Camera) => v(&["-f", "v4l2", "-framerate", "30", "-i", id]),
            ("linux", Kind::Microphone | Kind::Sound) => v(&["-f", "pulse", "-i", id]),
            ("linux", Kind::Screen) => {
                // <width>x<height>+<x>+<y>
                let (size, at) = id.split_once('+').ok_or("no such screen")?;
                let display = std::env::var("DISPLAY").unwrap_or_else(|_| ":0".into());
                v(&[
                    "-f",
                    "x11grab",
                    "-framerate",
                    &rate,
                    "-video_size",
                    size,
                    "-i",
                    &format!("{display}+{}", at.replace('+', ",")),
                ])
            }
            ("windows", Kind::Camera) => v(&["-f", "dshow", "-i", &format!("video={id}")]),
            ("windows", Kind::Microphone) => v(&["-f", "dshow", "-i", &format!("audio={id}")]),
            ("windows", Kind::Screen) => {
                v(&["-f", "gdigrab", "-framerate", &rate, "-i", "desktop"])
            }
            ("windows", Kind::Window) => v(&[
                "-f",
                "gdigrab",
                "-framerate",
                &rate,
                "-i",
                &format!("title={id}"),
            ]),
            _ => return Err(format!("{} can't be recorded on this system yet", s.name)),
        })
    }

    /// ffmpeg's command line for a source.
    fn args(&self, s: &Source, goal: &Goal) -> Result<Vec<String>, String> {
        let quality = match goal {
            Goal::Record { quality, .. } => *quality,
            Goal::Look => Quality::Good,
        };
        let fps = quality.fps(s.kind);
        let shift = match goal {
            Goal::Record { zero, .. } => zero.base - zero.wall,
            Goal::Look => -crate::wall(),
        };
        let v = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        let mut a = v(&[
            "-hide_banner",
            "-nostats",
            "-loglevel",
            "error",
            "-y",
            "-fflags",
            "nobuffer",
            "-copyts",
            "-itsoffset",
            &format!("{shift:.6}"),
            "-use_wallclock_as_timestamps",
            "1",
        ]);
        a.extend(self.input(s, fps)?);
        if !s.kind.is_picture() {
            // (samples added or left out where the device's clock and the computer's differ)
            let first = match goal {
                Goal::Record { zero, .. } => zero.base,
                Goal::Look => 0.0,
            };
            let first = (first * f64::from(RATE)).round() as i64;
            a.extend(v(&[
                "-map",
                "0:a:0",
                "-af",
                &format!("aresample={RATE}:async=1000:first_pts={first}"),
                "-ac",
                &channels(s.kind).to_string(),
                "-f",
                "s16le",
                "-flush_packets",
                "1",
                "pipe:1",
            ]));
            return Ok(a);
        }
        if let Goal::Record { stem, .. } = goal {
            let most = quality.size((1_000_000, 1_000_000)).0;
            let bits = quality.bits(s.kind, s.size.unwrap_or((1920, 1080)));
            let enc = self.encoder();
            let pix = if enc == "mjpeg" {
                "yuvj420p"
            } else {
                "yuv420p"
            };
            a.extend(v(&[
                "-map",
                "0:v:0",
                "-vf",
                &format!(
                    "fps={fps},scale=w='min({most},iw)':h='min({most},ih)':force_original_aspect_ratio=decrease:\
                     force_divisible_by=2,format={pix}"
                ),
                "-fps_mode",
                "vfr",
                "-c:v",
                enc,
            ]));
            if enc == "mjpeg" {
                a.extend(v(&["-q:v", "5"]));
            } else {
                a.extend(v(&[
                    "-b:v",
                    &bits.to_string(),
                    "-g",
                    &(fps * 2).to_string(),
                ]));
            }
            if enc == "libx264" {
                a.extend(v(&["-preset", "veryfast"]));
            }
            a.extend(v(&[
                "-an",
                "-cluster_time_limit",
                "1000",
                "-flush_packets",
                "1",
                &picture_file(stem).to_string_lossy(),
            ]));
        }
        a.extend(v(&[
            "-map",
            "0:v:0",
            "-an",
            "-vf",
            "fps=3,scale=480:-2,format=yuvj420p",
            "-c:v",
            "mjpeg",
            "-q:v",
            "6",
            "-f",
            "mjpeg",
            "-flush_packets",
            "1",
            "pipe:1",
        ]));
        Ok(a)
    }
}

fn channels(kind: Kind) -> u16 {
    if kind == Kind::Sound { 2 } else { 1 }
}

fn picture_file(stem: &Path) -> PathBuf {
    stem.with_extension("mkv")
}

/// What ffmpeg's last word means, said so the owner knows what to do.
fn explain(name: &str, said: &str) -> String {
    let l = said.to_lowercase();
    if l.contains("no such device") || l.contains("i/o error") || l.contains("no such file") {
        return format!("{name} was unplugged, or it's gone.");
    }
    if l.contains("busy") {
        return format!("Another app is using {name}. Close it there, then try again.");
    }
    if l.contains("permission denied") || l.contains("not permitted") {
        return format!("The system doesn't let Fusion use {name}.");
    }
    let last = said.lines().rev().find(|l| !l.trim().is_empty());
    match last {
        Some(l) => format!("{name} stopped: {}", l.trim()),
        None => format!("{name} stopped by itself."),
    }
}

struct Process {
    child: Child,
    reader: Option<JoinHandle<()>>,
    stopping: Arc<AtomicBool>,
}

impl Running for Process {
    fn stop(mut self: Box<Self>) {
        self.end();
    }
}

impl Process {
    fn end(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        if let Some(mut i) = self.child.stdin.take() {
            let _ = i.write_all(b"q");
            let _ = i.flush();
        }
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(5) {
            if matches!(self.child.try_wait(), Ok(Some(_)) | Err(_)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(r) = self.reader.take() {
            let _ = r.join();
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if self.reader.is_some() {
            self.end();
        }
    }
}

/// JPEGs one after the other, each handed on whole.
fn pictures(from: &mut dyn Read, each: &mut dyn FnMut(Vec<u8>)) {
    let mut held: Vec<u8> = Vec::new();
    let mut looked = 0;
    let mut buf = vec![0u8; 64 * 1024];
    while let Ok(n) = from.read(&mut buf) {
        if n == 0 {
            return;
        }
        held.extend_from_slice(&buf[..n]);
        while let Some(i) = held[looked..].windows(2).position(|w| w == [0xFF, 0xD9]) {
            let end = looked + i + 2;
            let rest = held.split_off(end);
            each(std::mem::replace(&mut held, rest));
            looked = 0;
        }
        looked = held.len().saturating_sub(1);
        if held.len() > 16 << 20 {
            held.clear(); // (not pictures)
            looked = 0;
        }
    }
}

impl Backend for Ffmpeg {
    fn found(&self) -> Found {
        let (mut sources, notes) = match std::env::consts::OS {
            "linux" => linux(&self.exe),
            "windows" => windows(&self.exe),
            _ => (Vec::new(), Vec::new()),
        };
        sources.extend(self.own.iter().cloned());
        Found {
            sources,
            camera: Allowed::Yes,
            microphone: Allowed::Yes,
            screen: Allowed::Yes,
            notes,
        }
    }

    fn open(&self, s: &Source, goal: Goal, meter: Arc<Meter>) -> Result<Box<dyn Running>, String> {
        let args = self.args(s, &goal)?;
        let mut writer = None;
        if let Goal::Record { stem, zero, .. } = &goal {
            if s.kind.is_picture() {
                meter.file(&picture_file(stem));
            } else {
                let pcm = stem.with_extension("pcm");
                writer = Some((
                    Writer::create(&pcm, channels(s.kind))
                        .map_err(|e| format!("{}: {e}", pcm.display()))?,
                    zero.base,
                ));
                meter.file(&pcm);
            }
        }
        let mut child = Command::new(&self.exe)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("ffmpeg can't be started: {e}"))?;
        let (Some(mut out), Some(mut err)) = (child.stdout.take(), child.stderr.take()) else {
            return Err("ffmpeg's output can't be read".into());
        };
        let stopping = Arc::new(AtomicBool::new(false));
        let (name, picture, over, ch) = (
            s.name.clone(),
            s.kind.is_picture(),
            stopping.clone(),
            channels(s.kind),
        );
        let reader = std::thread::Builder::new()
            .name("fusion-recorder-source".into())
            .spawn(move || {
                let said = std::thread::spawn(move || {
                    let mut t = Vec::new();
                    let _ = err.read_to_end(&mut t);
                    String::from_utf8_lossy(&t).into_owned()
                });
                let mut failed = None;
                if picture {
                    pictures(&mut out, &mut |p| meter.picture(p));
                } else {
                    failed = listen(&mut out, ch, writer, &meter);
                }
                let said = said.join().unwrap_or_default();
                if let Some(f) = failed {
                    meter.ended(f);
                } else if !over.load(Ordering::SeqCst) {
                    meter.ended(explain(&name, &said));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Box::new(Process {
            child,
            reader: Some(reader),
            stopping,
        }))
    }
}

/// Sound from the pipe to its file. ffmpeg has put it on the computer's clock already, from the recording's second
/// `base` on, so its place is told by counting.
fn listen(
    out: &mut dyn Read,
    ch: u16,
    mut writer: Option<(Writer, f64)>,
    meter: &Meter,
) -> Option<String> {
    let mut buf = vec![0u8; 9600 * usize::from(ch)];
    let mut held = Vec::new();
    let mut frames = 0u64;
    let whole = 2 * usize::from(ch);
    let mut failed = None;
    while let Ok(n) = out.read(&mut buf) {
        if n == 0 {
            break;
        }
        held.extend_from_slice(&buf[..n]);
        let take = held.len() / whole * whole;
        let samples: Vec<i16> = held[..take]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        held.drain(..take);
        meter.heard(sound::level(&samples));
        if let Some((w, base)) = &mut writer {
            let at = *base + frames as f64 / f64::from(RATE);
            if let Err(e) = w.push(&samples, at) {
                failed = Some(format!("The sound couldn't be saved: {e}"));
                break;
            }
            meter.wrote(at);
        }
        frames += (take / whole) as u64;
    }
    if let Some((w, _)) = writer
        && let Err(e) = w.close()
    {
        failed.get_or_insert(format!("The sound couldn't be saved: {e}"));
    }
    failed
}

fn source(kind: Kind, id: &str, name: &str) -> Source {
    Source {
        id: format!("{}:{id}", kind.as_str()),
        kind,
        name: name.to_string(),
        app: None,
        size: None,
        usual: false,
        input: None,
    }
}

fn linux(ffmpeg: &str) -> (Vec<Source>, Vec<String>) {
    let mut out = Vec::new();
    let mut notes = Vec::new();
    let mut cams: Vec<PathBuf> = std::fs::read_dir("/sys/class/video4linux")
        .map(|d| d.filter_map(Result::ok).map(|e| e.path()).collect())
        .unwrap_or_default();
    cams.sort();
    for c in cams {
        // (a camera has more than one node: its first one is the picture)
        let read = |f: &str| {
            std::fs::read_to_string(c.join(f))
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        if read("index") != "0" {
            continue;
        }
        if let Some(n) = c.file_name() {
            out.push(source(
                Kind::Camera,
                &format!("/dev/{}", n.to_string_lossy()),
                &read("name"),
            ));
        }
    }
    if let Some((said, _)) = run(ffmpeg, &["-hide_banner", "-sources", "pulse"]) {
        out.extend(pulse(&said));
    }
    if std::env::var_os("DISPLAY").is_some_and(|d| !d.is_empty()) {
        if let Some((said, _)) = run("xrandr", &["--query"]) {
            out.extend(xrandr(&said));
        }
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            notes.push(
                "On Wayland only windows that use X11 show in a screen's recording. Sign in with an X11 session to \
                 record everything."
                    .into(),
            );
        }
    } else {
        notes.push("Screens can't be recorded here: there's no X11 display.".into());
    }
    notes.push("A single window can't be recorded on Linux yet. Record its screen.".into());
    (out, notes)
}

/// `ffmpeg -sources pulse`: `* name [description] (audio)`, the star at the usual one.
fn pulse(said: &str) -> Vec<Source> {
    said.lines()
        .filter_map(|l| {
            let usual = l.trim_start().starts_with('*');
            let l = l.trim_start().trim_start_matches('*').trim();
            let (id, rest) = l.split_once(" [")?;
            let name = rest.rsplit_once(']').map_or(rest, |x| x.0);
            let kind = if id.ends_with(".monitor") {
                Kind::Sound
            } else {
                Kind::Microphone
            };
            let mut s = source(kind, id, name.trim_start_matches("Monitor of "));
            s.usual = usual;
            Some(s)
        })
        .collect()
}

/// `xrandr --query`: `eDP-1 connected primary 1920x1080+0+0 (normal …`.
fn xrandr(said: &str) -> Vec<Source> {
    said.lines()
        .filter_map(|l| {
            let (name, rest) = l.split_once(" connected ")?;
            let usual = rest.starts_with("primary ");
            let place = rest
                .trim_start_matches("primary ")
                .split_whitespace()
                .next()?;
            let (size, _) = place.split_once('+')?;
            let (w, h) = size.split_once('x')?;
            let mut s = source(Kind::Screen, place, &format!("Screen {name}"));
            s.size = Some((w.parse().ok()?, h.parse().ok()?));
            s.usual = usual;
            Some(s)
        })
        .collect()
}

fn windows(ffmpeg: &str) -> (Vec<Source>, Vec<String>) {
    let args = [
        "-hide_banner",
        "-list_devices",
        "true",
        "-f",
        "dshow",
        "-i",
        "dummy",
    ];
    let mut out = run(ffmpeg, &args).map(|x| dshow(&x.1)).unwrap_or_default();
    let mut screen = source(Kind::Screen, "desktop", "All screens");
    screen.usual = true;
    out.push(screen);
    (
        out,
        vec![
            "The computer's own sound can't be recorded on Windows yet, unless it lists a \"Stereo Mix\" microphone."
                .into(),
        ],
    )
}

/// dshow's list: `"Integrated Camera" (video)`, `"Microphone (Realtek)" (audio)`.
fn dshow(said: &str) -> Vec<Source> {
    said.lines()
        .filter_map(|l| {
            let l = l.split_once("] ").map_or(l, |x| x.1).trim();
            let (name, kind) = l.strip_prefix('"')?.rsplit_once("\" (")?;
            let kind = match kind.trim_end_matches(')') {
                "video" => Kind::Camera,
                "audio" => Kind::Microphone,
                _ => return None,
            };
            Some(source(kind, name, name))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_are_read_from_what_the_system_says() {
        let p = pulse(
            "Auto-detected sources for pulse:\n* alsa_input.usb-Rode_NT-USB [RODE NT-USB Analog] (audio)\n  \
             alsa_output.pci.analog-stereo.monitor [Monitor of Built-in Audio] (audio)\n",
        );
        assert_eq!(p.len(), 2);
        assert_eq!(
            (p[0].kind, p[0].usual, p[0].name.as_str()),
            (Kind::Microphone, true, "RODE NT-USB Analog")
        );
        assert_eq!(
            (p[1].kind, p[1].name.as_str()),
            (Kind::Sound, "Built-in Audio")
        );
        let x = xrandr(
            "Screen 0: minimum 320 x 200\neDP-1 connected primary 1920x1080+0+0 (normal left) 344mm\n\
             HDMI-1 connected 2560x1440+1920+0 (normal) 600mm\nDP-2 disconnected (normal)\n",
        );
        assert_eq!(x.len(), 2);
        assert_eq!(
            (x[1].size, x[1].usual, x[0].usual),
            (Some((2560, 1440)), false, true)
        );
        let d = dshow(
            "[dshow @ 000] \"Integrated Camera\" (video)\n[dshow @ 000]   Alternative name \"@device\"\n\
             [dshow @ 000] \"Microphone (Realtek(R) Audio)\" (audio)\n",
        );
        assert_eq!(d.len(), 2);
        assert_eq!(d[1].name, "Microphone (Realtek(R) Audio)");
    }

    #[test]
    fn pictures_come_out_whole() {
        let mut got = Vec::new();
        let bytes = [
            0xFF, 0xD8, 1, 2, 0xFF, 0xD9, 0xFF, 0xD8, 3, 0xFF, 0xD9, 0xFF,
        ];
        pictures(&mut &bytes[..], &mut |p| got.push(p));
        assert_eq!(
            got,
            vec![
                vec![0xFF, 0xD8, 1, 2, 0xFF, 0xD9],
                vec![0xFF, 0xD8, 3, 0xFF, 0xD9]
            ]
        );
    }
}
