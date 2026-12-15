//! Screen capture on Macs through ScreenCaptureKit (ADR-115), with screencapturekit-rs: the display as one stream with
//! the windows the owner keeps private cut out of the picture (not a pause), the computer's own sound and the
//! microphone, written straight to an MP4 by the system's encoder (SCRecordingOutput, macOS 15 and later). Older
//! Macs, and an owner who picks it, keep ffmpeg's grabber.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use screencapturekit::prelude::*;
use screencapturekit::recording_output::{
    RecordingCallbacks, SCRecordingOutput, SCRecordingOutputCodec, SCRecordingOutputConfiguration,
    SCRecordingOutputFileType,
};

use super::{Settings, Window};

/// Whether this Mac can record through ScreenCaptureKit to a file (macOS 15 and later).
pub fn available() -> bool {
    SCRecordingOutput::is_available()
}

/// Every window the system lists now, with its app and title (asks for Screen Recording permission the first time).
pub fn windows() -> Result<Vec<Window>, String> {
    let content = SCShareableContent::get().map_err(|e| e.to_string())?;
    Ok(content
        .windows()
        .iter()
        .map(|w| Window {
            id: w.window_id(),
            app: w
                .owning_application()
                .map(|a| a.application_name())
                .unwrap_or_default(),
            title: w.title().unwrap_or_default(),
        })
        .collect())
}

/// Where the recording got to, said by the system's callbacks.
#[derive(Default)]
struct Said {
    failed: Option<String>,
    finished: bool,
}

/// One file being recorded.
pub struct Session {
    stream: SCStream,
    recording: SCRecordingOutput,
    display: SCDisplay,
    said: Arc<Mutex<Said>>,
}

fn said(m: &Mutex<Said>) -> std::sync::MutexGuard<'_, Said> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The display these settings name (the main one by default).
fn display(content: &SCShareableContent, s: &Settings) -> Result<SCDisplay, String> {
    let displays = content.displays();
    let i = s.display.map_or(0, |n| n as usize);
    displays
        .get(i)
        .or_else(|| displays.first())
        .cloned()
        .ok_or_else(|| "this Mac lists no screen to record".to_string())
}

/// The display with these windows cut out.
fn filter(
    content: &SCShareableContent,
    display: &SCDisplay,
    hide: &[u32],
) -> Result<SCContentFilter, String> {
    let all = content.windows();
    let hidden: Vec<&SCWindow> = all
        .iter()
        .filter(|w| hide.contains(&w.window_id()))
        .collect();
    SCContentFilter::create()
        .with_display(display)
        .with_excluding_windows(&hidden)
        .build()
        .map_err(|e| e.to_string())
}

/// Even, at least 2 (H.264 wants even sizes).
fn even(x: f64) -> u32 {
    let n = if x.is_finite() && x > 2.0 {
        x as u32
    } else {
        2
    };
    n & !1
}

impl Session {
    /// Starts recording these settings' display into `out` (an .mp4), with the windows `hide` cut out.
    pub fn start(s: &Settings, out: &Path, hide: &[u32]) -> Result<Session, String> {
        let content = SCShareableContent::get().map_err(|e| e.to_string())?;
        let display = display(&content, s)?;
        let filter = filter(&content, &display, hide)?;
        let scale = f64::from(filter.point_pixel_scale()).max(1.0);
        let rect = filter.content_rect();
        let fps_ms = (s.fps * 1000.0).round().clamp(200.0, 30_000.0) as i32;
        let mut config = SCStreamConfiguration::new()
            .with_width(even(rect.size.width * scale))
            .with_height(even(rect.size.height * scale))
            .with_minimum_frame_interval(&CMTime::new(1000, fps_ms))
            .with_shows_cursor(true)
            .with_captures_audio(s.system_audio)
            .with_excludes_current_process_audio(true);
        if s.audio {
            config = config
                .with_captures_microphone(true)
                .map_err(|e| e.to_string())?;
        }
        let rec_config = SCRecordingOutputConfiguration::new()
            .map_err(|e| e.to_string())?
            .with_output_url(out)
            .map_err(|e| e.to_string())?
            .with_video_codec(SCRecordingOutputCodec::H264)
            .with_output_file_type(SCRecordingOutputFileType::MP4);
        let said = Arc::new(Mutex::new(Said::default()));
        let (on_fail, on_finish) = (said.clone(), said.clone());
        let callbacks = RecordingCallbacks::new()
            .on_fail(move |e| self::said(&on_fail).failed = Some(e))
            .on_finish(move || self::said(&on_finish).finished = true);
        let recording =
            SCRecordingOutput::new_with_delegate(&rec_config, callbacks).ok_or_else(|| {
                "this Mac can't record the screen to a file (macOS 15 or later can)".to_string()
            })?;
        let mut stream = SCStream::new(&filter, &config).map_err(|e| e.to_string())?;
        // frames and sound go to the recording; these handlers only take them off the stream's queues
        stream
            .add_output_handler(
                |_: CMSampleBuffer, _: SCStreamOutputType| {},
                SCStreamOutputType::Screen,
            )
            .map_err(|e| e.to_string())?;
        if s.system_audio {
            stream
                .add_output_handler(
                    |_: CMSampleBuffer, _: SCStreamOutputType| {},
                    SCStreamOutputType::Audio,
                )
                .map_err(|e| e.to_string())?;
        }
        stream
            .add_recording_output(&recording)
            .map_err(|e| e.to_string())?;
        stream.start_capture().map_err(|e| e.to_string())?;
        Ok(Session {
            stream,
            recording,
            display,
            said,
        })
    }

    /// Cuts out these windows from now on (the others come back).
    pub fn hide(&mut self, ids: &[u32]) -> Result<(), String> {
        let content = SCShareableContent::get().map_err(|e| e.to_string())?;
        let filter = filter(&content, &self.display, ids)?;
        self.stream
            .update_content_filter(&filter)
            .map_err(|e| e.to_string())
    }

    /// What the system said went wrong, if anything.
    pub fn failed(&self) -> Option<String> {
        said(&self.said).failed.clone()
    }

    /// Stops and waits (up to 10 s) for the file to be finished.
    pub fn finish(self) -> Result<(), String> {
        let stopped = self.stream.stop_capture();
        let _ = self.stream.remove_recording_output(&self.recording);
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(10) {
            let s = said(&self.said);
            if s.finished || s.failed.is_some() {
                break;
            }
            drop(s);
            std::thread::sleep(Duration::from_millis(50));
        }
        if let Some(e) = self.failed() {
            return Err(e);
        }
        stopped.map_err(|e| e.to_string())
    }
}
