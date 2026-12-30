//! A Mac's own cameras, microphones, screens, windows and sound: AVFoundation for the first two, ScreenCaptureKit for
//! the rest, and the system's encoder (AVAssetWriter, H.264 on the media engine) for every picture.
//!
//! Every picture and sound comes with the moment it was taken. Those moments are turned into the host clock's, which is
//! the one clock all tracks go by. Films are written in short fragments, so a crash loses about two seconds.
//!
//! What a Mac blacks out (protected films) comes out black: nothing here tries to get around that.

use std::path::Path;
use std::process::Command;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::*;
use objc2_avf_audio::{
    AVFormatIDKey, AVLinearPCMBitDepthKey, AVLinearPCMIsBigEndianKey, AVLinearPCMIsFloatKey,
    AVLinearPCMIsNonInterleaved, AVNumberOfChannelsKey, AVSampleRateKey,
};
use objc2_core_foundation::{CFRetained, CFString, CGAffineTransform};
use objc2_core_graphics::{
    CGColorSpace, CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess,
};
use objc2_core_image::{CIContext, CIImage};
use objc2_core_media::{
    CMClock, CMSampleBuffer as Sample, CMSyncConvertTime, CMTime as Time,
    CMVideoFormatDescriptionGetDimensions,
};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetHeight, CVPixelBufferGetWidth, kCVPixelBufferPixelFormatTypeKey,
};
use objc2_foundation::{NSActivityOptions, NSDictionary, NSNumber, NSProcessInfo, NSString, NSURL};
use screencapturekit::cm::SCFrameStatus;
use screencapturekit::prelude::{
    CMSampleBuffer as Shot, CMSampleBufferSCExt, CMTime as Every, ErrorHandler, PixelFormat,
    SCContentFilter, SCDisplay, SCShareableContent, SCStream, SCStreamConfiguration,
    SCStreamOutputType, SCWindow,
};

use super::ffmpeg::Ffmpeg;
use super::{Allowed, Backend, Found, Goal, Kind, Meter, Quality, Running, Source, Zero};
use crate::lock;
use crate::recorder::{Hide, Window};
use crate::sound::{self, RATE, Writer};

/// 4:2:0 in the range films use ('420v'): what the encoder takes without turning it into something else first.
const FILM: i32 = 0x3432_3076;
const PREVIEW: Duration = Duration::from_millis(330);
const PREVIEW_WIDTH: f64 = 480.0;
/// A picture that doesn't change is written again this often, so its track is as long as the others.
const STILL: f64 = 1.0;
/// Times are written in this part of a second.
const SCALE: i32 = 48_000;

/// An object of the system's that is used by one thread at a time.
struct Owned<T>(T);

// SAFETY: only wraps AVFoundation, Core Media, Core Image and dispatch objects that Apple lets any thread use, one at a
// time; every use here is behind a Mutex, on one serial queue, or by the one owner of the value.
unsafe impl<T> Send for Owned<T> {}

/// A constant of the system's that this version of macOS has.
fn known<T>(x: Option<&'static T>) -> Result<&'static T, String> {
    x.ok_or_else(|| "This Mac is missing a part of macOS that recording needs.".to_string())
}

/// A constant that every macOS Fusion runs on has.
macro_rules! constant {
    ($x:expr) => {
        // SAFETY: a constant the system's framework sets when it loads, and never changes.
        unsafe { $x }
    };
}

fn host() -> f64 {
    // SAFETY: the host clock always exists; reading it changes nothing.
    unsafe { CMClock::host_time_clock().time().seconds() }
}

fn time(seconds: f64) -> Time {
    // SAFETY: makes a value; no pointers.
    unsafe { Time::with_seconds(seconds, SCALE) }
}

// ---- what is here, and what is allowed

fn allowed(media: Option<&'static AVMediaType>) -> Allowed {
    let Some(media) = media else {
        return Allowed::No;
    };
    // SAFETY: `media` is one of the two kinds this call takes.
    let s = unsafe { AVCaptureDevice::authorizationStatusForMediaType(media) };
    if s == AVAuthorizationStatus::Authorized {
        Allowed::Yes
    } else if s == AVAuthorizationStatus::NotDetermined {
        Allowed::Ask
    } else {
        Allowed::No
    }
}

fn screen_allowed() -> Allowed {
    // (the system only says yes or not; asking again shows its window, or opens its settings)
    if CGPreflightScreenCaptureAccess() {
        Allowed::Yes
    } else {
        Allowed::Ask
    }
}

/// macOS ends an app that touches a camera or a microphone without its Info.plist saying what for. The app it looks at
/// is the one Fusion was started from (Fusion.app, or a terminal), so that one is looked at first.
fn says_why(key: &str) -> bool {
    let mut pid = std::process::id().to_string();
    let mut app = None;
    for _ in 0..12 {
        let Ok(o) = Command::new("/bin/ps")
            .args(["-o", "ppid=,comm=", "-p", &pid])
            .output()
        else {
            break;
        };
        let line = String::from_utf8_lossy(&o.stdout).trim().to_string();
        let Some((parent, program)) = line.split_once(' ') else {
            break;
        };
        if let Some(i) = program.find(".app/Contents/") {
            app = Some(format!("{}.app/Contents/Info.plist", program[..i].trim()));
        }
        if parent == "1" || parent == "0" {
            break;
        }
        pid = parent.to_string();
    }
    let said = app.and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
    said.windows(key.len()).any(|w| w == key.as_bytes())
}

/// Every camera, or every microphone, that's connected.
#[expect(
    deprecated,
    reason = "the call that replaces it takes names macOS 13 doesn't have, and an app that links them doesn't start there"
)]
fn devices(media: &'static AVMediaType) -> Vec<Retained<AVCaptureDevice>> {
    // SAFETY: the media kind is the system's own constant; the call only reads.
    unsafe { AVCaptureDevice::devicesWithMediaType(media) }.to_vec()
}

fn cameras_and_microphones(cameras: bool, microphones: bool) -> Vec<Source> {
    let mut out = Vec::new();
    // SAFETY: the media kinds are the system's own constants; the calls only read.
    unsafe {
        let mut each = |kind: Kind, media: Option<&'static AVMediaType>| {
            let Some(media) = media else { return };
            let usual = AVCaptureDevice::defaultDeviceWithMediaType(media)
                .map(|d| d.uniqueID().to_string());
            for d in devices(media) {
                let id = d.uniqueID().to_string();
                let size = (kind == Kind::Camera)
                    .then(|| d.activeFormat().formatDescription())
                    .map(|f| CMVideoFormatDescriptionGetDimensions(&f))
                    .filter(|s| s.width > 0 && s.height > 0)
                    .map(|s| (s.width.unsigned_abs(), s.height.unsigned_abs()));
                out.push(Source {
                    usual: usual.as_ref() == Some(&id),
                    id: format!("{}:{id}", kind.as_str()),
                    kind,
                    name: d.localizedName().to_string(),
                    app: None,
                    size,
                    input: None,
                });
            }
        };
        if cameras {
            each(Kind::Camera, AVMediaTypeVideo);
        }
        if microphones {
            each(Kind::Microphone, AVMediaTypeAudio);
        }
    }
    out
}

fn window_of(w: &SCWindow) -> Window {
    Window {
        id: w.window_id(),
        app: w
            .owning_application()
            .map(|a| a.application_name())
            .unwrap_or_default(),
        title: w.title().unwrap_or_default(),
    }
}

fn content() -> Result<SCShareableContent, String> {
    SCShareableContent::get().map_err(|e| format!("The screens can't be listed: {e}"))
}

fn screens_and_windows() -> Vec<Source> {
    let Ok(all) = content() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (i, d) in all.displays().iter().enumerate() {
        out.push(Source {
            id: format!("screen:{}", d.display_id()),
            kind: Kind::Screen,
            name: if i == 0 {
                "Main screen".into()
            } else {
                format!("Screen {}", i + 1)
            },
            app: None,
            size: SCContentFilter::create()
                .with_display(d)
                .with_excluding_windows(&[])
                .build()
                .ok()
                .map(|f| pixels(&f)),
            usual: i == 0,
            input: None,
        });
    }
    for w in all.windows() {
        let f = w.frame();
        let is = window_of(&w);
        // (ordinary windows with a name: not menus, panels and the desktop's own)
        if w.window_layer() != 0
            || !w.is_on_screen()
            || is.title.trim().is_empty()
            || is.app.is_empty()
            || f.size.width < 100.0
            || f.size.height < 100.0
        {
            continue;
        }
        out.push(Source {
            id: format!("window:{}", is.id),
            kind: Kind::Window,
            name: is.title,
            app: Some(is.app),
            size: Some((f.size.width as u32, f.size.height as u32)),
            usual: false,
            input: None,
        });
    }
    out
}

/// A filter's size in the screen's own pixels.
fn pixels(f: &SCContentFilter) -> (u32, u32) {
    let scale = f64::from(f.point_pixel_scale()).max(1.0);
    let r = f.content_rect();
    let px = |x: f64| {
        if x.is_finite() && x > 1.0 {
            (x * scale) as u32
        } else {
            2
        }
    };
    (px(r.size.width), px(r.size.height))
}

pub struct Mac {
    /// The owner's own inputs, on Macs as anywhere.
    other: Ffmpeg,
    hide: Hide,
    camera_said: bool,
    microphone_said: bool,
}

impl Mac {
    pub fn new(other: Ffmpeg, hide: Hide) -> Mac {
        Mac {
            other,
            hide,
            camera_said: says_why("NSCameraUsageDescription"),
            microphone_said: says_why("NSMicrophoneUsageDescription"),
        }
    }
}

const FROM_THE_APP: &str = "macOS lets only an app use cameras and microphones. Update Fusion.app, and open Fusion from it.";

impl Backend for Mac {
    fn found(&self) -> Found {
        autoreleasepool(|_| {
            let screen = screen_allowed();
            let mut sources = cameras_and_microphones(self.camera_said, self.microphone_said);
            if screen == Allowed::Yes {
                // (listing them without being allowed to would ask, unasked for)
                sources.extend(screens_and_windows());
                sources.push(Source {
                    id: "sound:computer".into(),
                    kind: Kind::Sound,
                    name: "This Mac's sound".into(),
                    app: None,
                    size: None,
                    usual: true,
                    input: None,
                });
            }
            sources.extend(self.other.own.iter().cloned());
            let of = |said: bool, media| if said { allowed(media) } else { Allowed::No };
            Found {
                sources,
                camera: of(self.camera_said, constant!(AVMediaTypeVideo)),
                microphone: of(self.microphone_said, constant!(AVMediaTypeAudio)),
                screen,
                notes: if self.camera_said && self.microphone_said {
                    Vec::new()
                } else {
                    vec![FROM_THE_APP.into()]
                },
            }
        })
    }

    fn ask(&self, kind: Kind) -> Result<(), String> {
        let (said, media) = match kind {
            Kind::Camera => (self.camera_said, constant!(AVMediaTypeVideo)),
            Kind::Microphone => (self.microphone_said, constant!(AVMediaTypeAudio)),
            Kind::Sound | Kind::Screen | Kind::Window => {
                let _ = CGRequestScreenCaptureAccess();
                return Ok(());
            }
        };
        if !said {
            return Err(FROM_THE_APP.into());
        }
        let done = RcBlock::new(|_: Bool| {});
        // SAFETY: the app says what it uses the device for (`says_why`), and the block does nothing.
        unsafe {
            AVCaptureDevice::requestAccessForMediaType_completionHandler(known(media)?, &done)
        };
        Ok(())
    }

    fn open(&self, s: &Source, goal: Goal, meter: Arc<Meter>) -> Result<Box<dyn Running>, String> {
        if s.input.is_some() {
            return self.other.open(s, goal, meter);
        }
        autoreleasepool(|_| match s.kind {
            Kind::Camera if !self.camera_said => Err(FROM_THE_APP.into()),
            Kind::Microphone if !self.microphone_said => Err(FROM_THE_APP.into()),
            Kind::Camera => device(s, constant!(AVMediaTypeVideo), &goal, meter),
            Kind::Microphone => device(s, constant!(AVMediaTypeAudio), &goal, meter),
            Kind::Sound => computer_sound(&goal, meter),
            Kind::Screen | Kind::Window => shot(s, &goal, meter, self.hide.clone()),
        })
    }

    fn awake(&self) -> Option<Box<dyn std::any::Any + Send>> {
        struct Awake(Owned<Retained<ProtocolObject<dyn NSObjectProtocol>>>);
        impl Drop for Awake {
            fn drop(&mut self) {
                // SAFETY: the token beginActivity gave, ended once.
                unsafe { NSProcessInfo::processInfo().endActivity(&self.0.0) };
            }
        }
        let on = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
            NSActivityOptions::UserInitiated | NSActivityOptions::IdleDisplaySleepDisabled,
            &NSString::from_str("Fusion is recording"),
        );
        Some(Box::new(Awake(Owned(on))))
    }

    fn host(&self) -> f64 {
        host()
    }
}

// ---- pictures into a film

type Settings = Retained<NSDictionary<NSString, AnyObject>>;

fn number(x: i32) -> Retained<AnyObject> {
    Retained::into_super(Retained::into_super(Retained::into_super(
        NSNumber::new_i32(x),
    )))
}

fn settings(pairs: &[(&NSString, Retained<AnyObject>)]) -> Settings {
    let keys: Vec<&NSString> = pairs.iter().map(|p| p.0).collect();
    let values: Vec<Retained<AnyObject>> = pairs.iter().map(|p| p.1.clone()).collect();
    NSDictionary::from_retained_objects(&keys, &values)
}

fn any(s: &NSString) -> Retained<AnyObject> {
    Retained::into_super(Retained::into_super(NSString::from_str(&s.to_string())))
}

struct Writing {
    writer: Retained<AVAssetWriter>,
    input: Retained<AVAssetWriterInput>,
    adaptor: Retained<AVAssetWriterInputPixelBufferAdaptor>,
}

/// A film being written, begun with its first picture (which says its size).
struct Film {
    to: std::path::PathBuf,
    kind: Kind,
    quality: Quality,
    zero: Zero,
    on: Option<Writing>,
    last: Option<(CFRetained<CVPixelBuffer>, f64)>,
}

impl Film {
    fn begin(&self, size: (u32, u32), at: f64) -> Result<Writing, String> {
        let (w, h) = self.quality.size(size);
        let fps = self.quality.fps(self.kind);
        let bits = self.quality.bits(self.kind, size);
        let _ = std::fs::remove_file(&self.to);
        // SAFETY: the keys are the system's constants with values of the types they ask for; the objects are new, and
        // called in the order AVAssetWriter wants.
        unsafe {
            let compression = settings(&[
                (known(AVVideoAverageBitRateKey)?, number(bits as i32)),
                (
                    known(AVVideoExpectedSourceFrameRateKey)?,
                    number(fps as i32),
                ),
                (known(AVVideoMaxKeyFrameIntervalDurationKey)?, number(2)),
                (known(AVVideoAllowFrameReorderingKey)?, number(0)),
            ]);
            let compression: Retained<AnyObject> =
                Retained::into_super(Retained::into_super(compression));
            let video = settings(&[
                (known(AVVideoCodecKey)?, any(known(AVVideoCodecTypeH264)?)),
                (known(AVVideoWidthKey)?, number(w as i32)),
                (known(AVVideoHeightKey)?, number(h as i32)),
                (
                    known(AVVideoScalingModeKey)?,
                    any(known(AVVideoScalingModeResizeAspect)?),
                ),
                (known(AVVideoCompressionPropertiesKey)?, compression),
            ]);
            let url = NSURL::from_file_path(&self.to)
                .ok_or("the recording's folder has a name macOS can't use")?;
            let writer = AVAssetWriter::assetWriterWithURL_fileType_error(
                &url,
                known(AVFileTypeQuickTimeMovie)?,
            )
            .map_err(|e| e.localizedDescription().to_string())?;
            writer.setMovieFragmentInterval(Time::with_seconds(2.0, 600));
            let input = AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings(
                known(AVMediaTypeVideo)?,
                Some(&video),
            );
            input.setExpectsMediaDataInRealTime(true);
            let adaptor = AVAssetWriterInputPixelBufferAdaptor::assetWriterInputPixelBufferAdaptorWithAssetWriterInput_sourcePixelBufferAttributes(&input, None);
            if !writer.canAddInput(&input) {
                return Err("this Mac's encoder doesn't take this picture".into());
            }
            writer.addInput(&input);
            if !writer.startWriting() {
                return Err(failure(&writer));
            }
            writer.startSessionAtSourceTime(time(at));
            Ok(Writing {
                writer,
                input,
                adaptor,
            })
        }
    }

    /// Writes a picture taken at `at` (the host clock's seconds). False: the encoder was too busy to take it.
    fn add(&mut self, picture: &CVPixelBuffer, at: f64) -> Result<bool, String> {
        if self.last.as_ref().is_some_and(|l| at <= l.1) {
            return Ok(true); // (a still written again in the meantime)
        }
        let size = (
            CVPixelBufferGetWidth(picture) as u32,
            CVPixelBufferGetHeight(picture) as u32,
        );
        if self.on.is_none() {
            self.on = Some(self.begin(size, at)?);
        }
        let Some(on) = &self.on else { return Ok(false) };
        // SAFETY: the picture is alive for the call, and the times only go up.
        unsafe {
            if !on.input.isReadyForMoreMediaData() {
                if on.writer.status() == AVAssetWriterStatus::Failed {
                    return Err(failure(&on.writer));
                }
                return Ok(false);
            }
            if !on
                .adaptor
                .appendPixelBuffer_withPresentationTime(picture, time(at))
            {
                return Err(failure(&on.writer));
            }
        }
        // SAFETY: a picture handed to us alive; this keeps it so.
        self.last = Some((unsafe { CFRetained::retain(NonNull::from(picture)) }, at));
        Ok(true)
    }

    /// The last picture once more, when nothing new came for a while.
    fn still(&mut self, now: f64, after: f64) {
        if let Some((p, at)) = self.last.clone()
            && now - at >= after
        {
            let _ = self.add(&p, now);
        }
    }

    fn close(&mut self) {
        self.still(host(), 0.05);
        self.last = None;
        let Some(on) = self.on.take() else { return };
        let (done, wait) = mpsc::channel::<()>();
        let said = RcBlock::new(move || {
            let _ = done.send(());
        });
        // SAFETY: the writer was started, nothing is added to it any more, and the block may be called on any thread.
        unsafe {
            on.input.markAsFinished();
            on.writer.finishWritingWithCompletionHandler(&said);
        }
        let _ = wait.recv_timeout(Duration::from_secs(10));
    }
}

fn failure(w: &AVAssetWriter) -> String {
    // SAFETY: only reads.
    unsafe { w.error() }.map_or_else(
        || "the picture couldn't be written".to_string(),
        |e| e.localizedDescription().to_string(),
    )
}

/// What's done with each picture of one source.
struct Pictures {
    meter: Arc<Meter>,
    film: Option<Film>,
    context: Retained<CIContext>,
    shown: Option<Instant>,
}

impl Pictures {
    fn new(kind: Kind, goal: &Goal, meter: Arc<Meter>) -> Pictures {
        let film = match goal {
            Goal::Look => None,
            Goal::Record {
                stem,
                zero,
                quality,
            } => {
                let to = stem.with_extension("mov");
                meter.file(&to);
                Some(Film {
                    to,
                    kind,
                    quality: *quality,
                    zero: *zero,
                    on: None,
                    last: None,
                })
            }
        };
        // SAFETY: a new context with the system's own settings.
        let context = unsafe { CIContext::context() };
        Pictures {
            meter,
            film,
            context,
            shown: None,
        }
    }

    fn take(&mut self, picture: &CVPixelBuffer, at: f64) {
        if let Some(f) = &mut self.film {
            let first = f.on.is_none();
            match f.add(picture, at) {
                Ok(true) if first => self.meter.wrote(at - f.zero.host + f.zero.base),
                Ok(true) => {}
                Ok(false) => self.meter.missed(),
                Err(e) => self.meter.ended(format!("The picture can't be saved: {e}")),
            }
        }
        if self.shown.is_none_or(|t| t.elapsed() >= PREVIEW) {
            self.shown = Some(Instant::now());
            if let Some(j) = jpeg(&self.context, picture) {
                self.meter.picture(j);
            }
        }
    }
}

fn jpeg(context: &CIContext, picture: &CVPixelBuffer) -> Option<Vec<u8>> {
    let scale = (PREVIEW_WIDTH / CVPixelBufferGetWidth(picture).max(1) as f64).min(1.0);
    let small = CGAffineTransform {
        a: scale,
        b: 0.0,
        c: 0.0,
        d: scale,
        tx: 0.0,
        ty: 0.0,
    };
    // SAFETY: the picture is alive for the call; Core Image copies what it needs into the JPEG.
    unsafe {
        let image = CIImage::imageWithCVPixelBuffer(picture).imageByApplyingTransform(small);
        let colours = CGColorSpace::new_device_rgb()?;
        let data = context.JPEGRepresentationOfImage_colorSpace_options(
            &image,
            &colours,
            &NSDictionary::new(),
        )?;
        Some(data.to_vec())
    }
}

// ---- sound into samples

struct Sounds {
    meter: Arc<Meter>,
    file: Option<(Writer, Zero)>,
}

impl Sounds {
    fn new(channels: u16, goal: &Goal, meter: Arc<Meter>) -> Result<Sounds, String> {
        let file = match goal {
            Goal::Look => None,
            Goal::Record { stem, zero, .. } => {
                let pcm = stem.with_extension("pcm");
                meter.file(&pcm);
                Some((writer(&pcm, channels)?, *zero))
            }
        };
        Ok(Sounds { meter, file })
    }

    fn take(&mut self, samples: &[i16], at: f64) {
        self.meter.heard(sound::level(samples));
        if let Some((w, zero)) = &mut self.file {
            let at = at - zero.host + zero.base;
            match w.push(samples, at) {
                Ok(()) => self.meter.wrote(at),
                Err(e) => self.meter.ended(format!("The sound can't be saved: {e}")),
            }
        }
    }

    fn close(&mut self) {
        if let Some((w, _)) = self.file.take() {
            let _ = w.close();
        }
    }
}

fn writer(pcm: &Path, channels: u16) -> Result<Writer, String> {
    Writer::create(pcm, channels).map_err(|e| format!("{}: {e}", pcm.display()))
}

enum Sink {
    Pictures(Pictures),
    Sounds(Sounds),
}

type Shared = Arc<Mutex<Option<Owned<Sink>>>>;

fn sink(s: Sink) -> Shared {
    Arc::new(Mutex::new(Some(Owned(s))))
}

/// Nothing more is taken; the file is finished.
fn close(s: &Shared) {
    let taken = lock(s).take();
    match taken.map(|o| o.0) {
        Some(Sink::Pictures(mut p)) => {
            if let Some(f) = &mut p.film {
                f.close();
            }
        }
        Some(Sink::Sounds(mut s)) => s.close(),
        None => {}
    }
}

// ---- cameras and microphones

struct Take {
    to: Shared,
    /// Whose clock the moments are by.
    clock: Mutex<Option<Owned<Retained<AVCaptureSession>>>>,
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses, and this has no Drop.
    #[unsafe(super(NSObject))]
    #[ivars = Take]
    struct Taker;

    unsafe impl NSObjectProtocol for Taker {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for Taker {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn picture(&self, _: &AVCaptureOutput, sample: &Sample, _: &AVCaptureConnection) {
            self.took(sample);
        }

        #[unsafe(method(captureOutput:didDropSampleBuffer:fromConnection:))]
        fn dropped(&self, _: &AVCaptureOutput, _: &Sample, _: &AVCaptureConnection) {
            if let Some(Owned(Sink::Pictures(p))) = &*lock(&self.ivars().to) {
                p.meter.missed();
            }
        }
    }

    unsafe impl AVCaptureAudioDataOutputSampleBufferDelegate for Taker {}
);

impl Taker {
    fn new(take: Take) -> Retained<Taker> {
        let this = Taker::alloc().set_ivars(take);
        // SAFETY: NSObject's init takes nothing and gives the object back.
        unsafe { msg_send![super(this), init] }
    }

    /// When this was taken, by the host clock.
    fn when(&self, sample: &Sample) -> f64 {
        // SAFETY: only reads; the session's clock is one CMSync takes.
        unsafe {
            let at = sample.presentation_time_stamp();
            let clock = lock(&self.ivars().clock)
                .as_ref()
                .and_then(|s| s.0.synchronizationClock());
            match clock {
                Some(c) => CMSyncConvertTime(at, &c, &CMClock::host_time_clock()).seconds(),
                None => at.seconds(),
            }
        }
    }

    fn took(&self, sample: &Sample) {
        autoreleasepool(|_| {
            let at = self.when(sample);
            if !at.is_finite() {
                return;
            }
            match &mut *lock(&self.ivars().to) {
                Some(Owned(Sink::Pictures(p))) => {
                    // SAFETY: only reads; the buffer keeps its picture alive.
                    if let Some(picture) = unsafe { sample.image_buffer() } {
                        p.take(&picture, at);
                    }
                }
                Some(Owned(Sink::Sounds(s))) => s.take(&samples(sample), at),
                None => {}
            }
        });
    }
}

/// The 16-bit samples the output was asked for.
fn samples(sample: &Sample) -> Vec<i16> {
    // SAFETY: the bytes are copied into a buffer exactly as long as the block says it is.
    unsafe {
        let Some(data) = sample.data_buffer() else {
            return Vec::new();
        };
        let mut out = vec![0i16; data.data_length() / 2];
        let Some(to) = NonNull::new(out.as_mut_ptr()) else {
            return Vec::new();
        };
        if out.is_empty() || data.copy_data_bytes(0, out.len() * 2, to.cast()) != 0 {
            return Vec::new();
        }
        out
    }
}

struct Device {
    session: Owned<Retained<AVCaptureSession>>,
    queue: DispatchRetained<DispatchQueue>,
    _taker: Owned<Retained<Taker>>,
    to: Shared,
    watch: Watch,
}

impl Running for Device {
    fn stop(self: Box<Self>) {
        self.watch.end();
        // SAFETY: stops a session that was started; it returns once the device is off.
        unsafe { self.session.0.stopRunning() };
        self.queue.exec_sync(|| {}); // (what's on its way comes in first)
        close(&self.to);
    }
}

/// Looks every half second whether a source is still there.
struct Watch {
    over: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Watch {
    fn new(mut look: impl FnMut() + Send + 'static) -> Watch {
        let over = Arc::new(AtomicBool::new(false));
        let done = over.clone();
        let thread = std::thread::Builder::new()
            .name("fusion-recorder-watch".into())
            .spawn(move || {
                while !done.load(Ordering::SeqCst) {
                    autoreleasepool(|_| look());
                    std::thread::park_timeout(Duration::from_millis(500));
                }
            })
            .ok();
        Watch { over, thread }
    }

    fn end(&self) {
        self.over.store(true, Ordering::SeqCst);
        if let Some(t) = &self.thread {
            t.thread().unpark();
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.end();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A camera or a microphone, on.
fn device(
    s: &Source,
    media: Option<&'static AVMediaType>,
    goal: &Goal,
    meter: Arc<Meter>,
) -> Result<Box<dyn Running>, String> {
    let video = s.kind == Kind::Camera;
    match allowed(media) {
        Allowed::Yes => {}
        _ => return Err(format!("macOS doesn't let Fusion use {} yet.", s.name)),
    }
    let id = s.id.split_once(':').map_or(s.id.as_str(), |x| x.1);
    let queue = DispatchQueue::new("fusion.recorder.source", None);
    // SAFETY: new objects, set up in the order AVFoundation wants, before the session starts; the output holds its
    // delegate weakly, and `Device` keeps it alive until after the session has stopped and the queue is empty.
    unsafe {
        let device = AVCaptureDevice::deviceWithUniqueID(&NSString::from_str(id))
            .ok_or_else(|| format!("{} was unplugged, or it's gone.", s.name))?;
        let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&device)
            .map_err(|e| format!("{} can't be used: {}", s.name, e.localizedDescription()))?;
        let session = AVCaptureSession::new();
        let refused = || format!("{} can't be recorded here.", s.name);
        if !session.canAddInput(&input) {
            return Err(refused());
        }
        session.addInput(&input);
        let to = sink(if video {
            Sink::Pictures(Pictures::new(s.kind, goal, meter.clone()))
        } else {
            Sink::Sounds(Sounds::new(1, goal, meter.clone())?)
        });
        let taker = Taker::new(Take {
            to: to.clone(),
            clock: Mutex::new(Some(Owned(session.clone()))),
        });
        let output: Retained<AVCaptureOutput> = if video {
            let best = matches!(
                goal,
                Goal::Record {
                    quality: Quality::Best,
                    ..
                }
            );
            if best && session.canSetSessionPreset(AVCaptureSessionPreset3840x2160) {
                session.setSessionPreset(AVCaptureSessionPreset3840x2160);
            } else if session.canSetSessionPreset(AVCaptureSessionPresetHigh) {
                session.setSessionPreset(AVCaptureSessionPresetHigh);
            }
            let o = AVCaptureVideoDataOutput::new();
            let key: &CFString = kCVPixelBufferPixelFormatTypeKey;
            let key: &NSString = key.as_ref();
            o.setVideoSettings(Some(&settings(&[(key, number(FILM))])));
            o.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*taker)), Some(&queue));
            Retained::into_super(o)
        } else {
            let o = AVCaptureAudioDataOutput::new();
            o.setAudioSettings(Some(&settings(&[
                (known(AVFormatIDKey)?, number(0x6c70_636d)), // 'lpcm'
                (known(AVSampleRateKey)?, number(RATE as i32)),
                (known(AVNumberOfChannelsKey)?, number(1)),
                (known(AVLinearPCMBitDepthKey)?, number(16)),
                (known(AVLinearPCMIsFloatKey)?, number(0)),
                (known(AVLinearPCMIsBigEndianKey)?, number(0)),
                (known(AVLinearPCMIsNonInterleaved)?, number(0)),
            ])));
            o.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*taker)), Some(&queue));
            Retained::into_super(o)
        };
        if !session.canAddOutput(&output) {
            return Err(refused());
        }
        session.addOutput(&output);
        session.startRunning();
        if !session.isRunning() {
            close(&to);
            return Err(if device.isInUseByAnotherApplication() {
                format!(
                    "Another app is using {}. Close it there, then try again.",
                    s.name
                )
            } else {
                format!("{} didn't start.", s.name)
            });
        }
        let (name, looked) = (s.name.clone(), Owned((device, session.clone())));
        let watch = Watch::new(move || {
            let looked = &looked;
            let (device, session) = &looked.0;
            if !device.isConnected() {
                meter.ended(format!("{name} was unplugged, or it's gone."));
            } else if !session.isRunning() {
                meter.ended(format!("{name} stopped by itself."));
            }
        });
        Ok(Box::new(Device {
            session: Owned(session),
            queue,
            _taker: Owned(taker),
            to,
            watch,
        }))
    }
}

// ---- screens, windows, and what the Mac plays

struct Stream {
    stream: Arc<Mutex<SCStream>>,
    to: Shared,
    watch: Option<Watch>,
}

impl Running for Stream {
    fn stop(mut self: Box<Self>) {
        self.watch = None;
        let _ = lock(&self.stream).stop_capture();
        close(&self.to);
    }
}

fn ending(
    meter: &Arc<Meter>,
    name: &str,
) -> ErrorHandler<impl Fn(screencapturekit::prelude::SCError) + Send + Sync + 'static> {
    let (meter, name) = (meter.clone(), name.to_string());
    ErrorHandler::new(move |e| meter.ended(format!("{name} stopped: {e}")))
}

fn may_record() -> Result<(), String> {
    match screen_allowed() {
        Allowed::Yes => Ok(()),
        _ => Err("macOS doesn't let Fusion record the screen yet.".into()),
    }
}

/// What the Mac plays, but for Fusion's own sound.
fn computer_sound(goal: &Goal, meter: Arc<Meter>) -> Result<Box<dyn Running>, String> {
    may_record()?;
    let all = content()?;
    let displays = all.displays();
    let display = displays
        .first()
        .ok_or("This Mac lists no screen, so its sound can't be recorded.")?;
    let filter = screen(&all, display, &[])?;
    // (a stream always has a picture: the smallest and rarest there is, and nobody takes it)
    let config = SCStreamConfiguration::new()
        .with_width(2)
        .with_height(2)
        .with_minimum_frame_interval(&Every::new(1, 1))
        .with_captures_audio(true)
        .with_excludes_current_process_audio(true)
        .with_sample_rate(RATE as i32)
        .with_channel_count(2);
    let to = sink(Sink::Sounds(Sounds::new(2, goal, meter.clone())?));
    let mut stream =
        SCStream::new_with_delegate(&filter, &config, ending(&meter, "This Mac's sound"))
            .map_err(|e| e.to_string())?;
    let sound = to.clone();
    // (taken and thrown away: the system's log fills with complaints otherwise)
    stream
        .add_output_handler(
            |_: Shot, _: SCStreamOutputType| {},
            SCStreamOutputType::Screen,
        )
        .map_err(|e| e.to_string())?;
    stream
        .add_output_handler(
            move |shot: Shot, _: SCStreamOutputType| {
                let Some(at) = shot.presentation_timestamp().as_seconds() else {
                    return;
                };
                let heard = both(&shot);
                if let Some(Owned(Sink::Sounds(s))) = &mut *lock(&sound) {
                    s.take(&heard, at);
                }
            },
            SCStreamOutputType::Audio,
        )
        .map_err(|e| e.to_string())?;
    stream.start_capture().map_err(|e| e.to_string())?;
    Ok(Box::new(Stream {
        stream: Arc::new(Mutex::new(stream)),
        to,
        watch: None,
    }))
}

/// ScreenCaptureKit's sound (32-bit floats, each side in a buffer of its own, or both in one) as 16-bit left and right.
fn both(shot: &Shot) -> Vec<i16> {
    let Ok(list) = shot.audio_buffer_list() else {
        return Vec::new();
    };
    let floats = |i: usize| -> Option<(Vec<f32>, usize)> {
        let b = list.get(i)?;
        let f = b
            .data()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|x| f32::from_le_bytes(*x))
            .collect();
        Some((f, b.number_channels.max(1) as usize))
    };
    let to = |x: f32| (x * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
    let Some((left, ch)) = floats(0) else {
        return Vec::new();
    };
    if ch >= 2 {
        return left
            .chunks_exact(ch)
            .flat_map(|f| [to(f[0]), to(f[1])])
            .collect();
    }
    match floats(1) {
        Some((right, _)) => left
            .iter()
            .zip(&right)
            .flat_map(|(l, r)| [to(*l), to(*r)])
            .collect(),
        None => left.iter().flat_map(|l| [to(*l), to(*l)]).collect(),
    }
}

fn screen(
    all: &SCShareableContent,
    display: &SCDisplay,
    hide: &[u32],
) -> Result<SCContentFilter, String> {
    let windows = all.windows();
    let out: Vec<&SCWindow> = windows
        .iter()
        .filter(|w| hide.contains(&w.window_id()))
        .collect();
    SCContentFilter::create()
        .with_display(display)
        .with_excluding_windows(&out)
        .build()
        .map_err(|e| e.to_string())
}

/// A whole screen (the windows the owner keeps private left out), or one window.
fn shot(
    s: &Source,
    goal: &Goal,
    meter: Arc<Meter>,
    hide: Hide,
) -> Result<Box<dyn Running>, String> {
    may_record()?;
    let quality = match goal {
        Goal::Record { quality, .. } => *quality,
        Goal::Look => Quality::Good,
    };
    let number: u32 =
        s.id.split_once(':')
            .and_then(|x| x.1.parse().ok())
            .ok_or_else(|| format!("{} is gone.", s.name))?;
    let all = content()?;
    let whole = s.kind == Kind::Screen;
    let hidden = move |all: &SCShareableContent| -> Vec<u32> {
        let list: Vec<Window> = all.windows().iter().map(window_of).collect();
        let mut h = hide(&list);
        h.sort_unstable();
        h
    };
    let mut left_out = Vec::new();
    let mut of = None;
    let filter = if whole {
        let display = all
            .displays()
            .into_iter()
            .find(|d| d.display_id() == number)
            .ok_or_else(|| format!("{} was unplugged, or it's off.", s.name))?;
        left_out = hidden(&all);
        let f = screen(&all, &display, &left_out)?;
        of = Some(display);
        f
    } else {
        let windows = all.windows();
        let w = windows
            .iter()
            .find(|w| w.window_id() == number)
            .ok_or_else(|| format!("{} was closed.", s.name))?;
        SCContentFilter::create()
            .with_window(w)
            .build()
            .map_err(|e| e.to_string())?
    };
    let (w, h) = quality.size(pixels(&filter));
    let config = SCStreamConfiguration::new()
        .with_width(w)
        .with_height(h)
        .with_scales_to_fit(true)
        .with_pixel_format(PixelFormat::YCbCr_420v)
        .with_minimum_frame_interval(&Every::new(1, quality.fps(s.kind) as i32))
        .with_queue_depth(6)
        .with_shows_cursor(true);
    let to = sink(Sink::Pictures(Pictures::new(s.kind, goal, meter.clone())));
    let mut stream = SCStream::new_with_delegate(&filter, &config, ending(&meter, &s.name))
        .map_err(|e| e.to_string())?;
    let pictures = to.clone();
    stream
        .add_output_handler(
            move |shot: Shot, _: SCStreamOutputType| {
                if !matches!(
                    shot.frame_status(),
                    Some(SCFrameStatus::Complete | SCFrameStatus::Started)
                ) {
                    return; // (nothing changed on the screen)
                }
                let (Some(at), Some(image)) = (
                    shot.presentation_timestamp().as_seconds(),
                    shot.image_buffer(),
                ) else {
                    return;
                };
                let Some(p) = NonNull::new(image.as_ptr().cast::<CVPixelBuffer>()) else {
                    return;
                };
                autoreleasepool(|_| {
                    if let Some(Owned(Sink::Pictures(to))) = &mut *lock(&pictures) {
                        // SAFETY: ScreenCaptureKit's pictures are pixel buffers, and `image` keeps this one alive.
                        to.take(unsafe { p.as_ref() }, at);
                    }
                });
            },
            SCStreamOutputType::Screen,
        )
        .map_err(|e| e.to_string())?;
    stream.start_capture().map_err(|e| e.to_string())?;
    let stream = Arc::new(Mutex::new(stream));
    let (name, streaming, stills) = (s.name.clone(), stream.clone(), to.clone());
    let watch = Watch::new(move || {
        if let Some(Owned(Sink::Pictures(p))) = &mut *lock(&stills)
            && let Some(f) = &mut p.film
        {
            f.still(host(), STILL);
        }
        let Ok(all) = content() else { return };
        match &of {
            Some(display) => {
                let now = hidden(&all);
                if now != left_out {
                    let done = screen(&all, display, &now).and_then(|f| {
                        lock(&streaming)
                            .update_content_filter(&f)
                            .map_err(|e| e.to_string())
                    });
                    match done {
                        Ok(()) => left_out = now,
                        // a private window can't be left out: nothing is better than showing it
                        Err(e) => meter
                            .ended(format!("{name} stopped, to keep a private window out: {e}")),
                    }
                }
            }
            None => {
                if !all.windows().iter().any(|w| w.window_id() == number) {
                    meter.ended(format!("{name} was closed."));
                }
            }
        }
    });
    Ok(Box::new(Stream {
        stream,
        to,
        watch: Some(watch),
    }))
}

/// Whether Fusion may see the screen. It doesn't ask.
pub fn may_see() -> bool {
    screen_allowed() == Allowed::Yes
}

/// A picture of one part of the screen.
pub struct Still {
    pub rgb: Vec<u8>,
    pub size: (u32, u32),
    /// Where it is, in points from the top left of the main screen: what was asked for, as far as one screen shows it.
    pub at: [f64; 4],
}

/// What a part of the screen shows now (x, y, width, height in points). It never asks for permission: without it, None.
pub fn still(at: [f64; 4]) -> Result<Option<Still>, String> {
    use screencapturekit::cg::CGRect;
    use screencapturekit::screenshot_manager::{CGImageExt, SCScreenshotManager};
    if screen_allowed() != Allowed::Yes {
        return Ok(None);
    }
    let content = SCShareableContent::get().map_err(|e| e.to_string())?;
    let (cx, cy) = (at[0] + at[2] / 2.0, at[1] + at[3] / 2.0);
    let displays = content.displays();
    let on = displays
        .iter()
        .find(|d| {
            let f = d.frame();
            (f.origin.x..f.origin.x + f.size.width).contains(&cx)
                && (f.origin.y..f.origin.y + f.size.height).contains(&cy)
        })
        .ok_or("That part isn't on a screen.")?;
    let f = on.frame();
    let (x0, y0) = (at[0].max(f.origin.x), at[1].max(f.origin.y));
    let (x1, y1) = (
        (at[0] + at[2]).min(f.origin.x + f.size.width),
        (at[1] + at[3]).min(f.origin.y + f.size.height),
    );
    let (w, h) = (x1 - x0, y1 - y0);
    if w < 1.0 || h < 1.0 {
        return Ok(None);
    }
    let filter = SCContentFilter::create()
        .with_display(on)
        .with_excluding_windows(&[])
        .build()
        .map_err(|e| e.to_string())?;
    let scale = f64::from(filter.point_pixel_scale()).max(1.0);
    let config = SCStreamConfiguration::new()
        .with_source_rect(CGRect::new(x0 - f.origin.x, y0 - f.origin.y, w, h))
        .with_width((w * scale) as u32)
        .with_height((h * scale) as u32)
        .with_shows_cursor(false);
    let shot = SCScreenshotManager::capture_image(&filter, &config).map_err(|e| e.to_string())?;
    let size = (
        u32::try_from(shot.width()).unwrap_or(0),
        u32::try_from(shot.height()).unwrap_or(0),
    );
    let rgba = shot.rgba_data().map_err(|e| e.to_string())?;
    let rgb = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    Ok(Some(Still {
        rgb,
        size,
        at: [x0, y0, w, h],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_video::{
        CVPixelBufferCreate, CVPixelBufferGetBaseAddressOfPlane,
        CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeightOfPlane,
        CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    };

    /// A made-up picture: noise that moves, so the encoder has work to do.
    fn made(w: usize, h: usize, n: usize) -> CFRetained<CVPixelBuffer> {
        let mut out: *mut CVPixelBuffer = std::ptr::null_mut();
        // SAFETY: a new picture is made, filled within its planes while it's locked, and handed over.
        unsafe {
            CVPixelBufferCreate(None, w, h, FILM as u32, None, NonNull::from(&mut out));
            let p = CFRetained::from_raw(NonNull::new(out).unwrap());
            CVPixelBufferLockBaseAddress(&p, CVPixelBufferLockFlags(0));
            for plane in 0..2 {
                let (row, rows) = (
                    CVPixelBufferGetBytesPerRowOfPlane(&p, plane),
                    CVPixelBufferGetHeightOfPlane(&p, plane),
                );
                let to = CVPixelBufferGetBaseAddressOfPlane(&p, plane).cast::<u8>();
                let all = std::slice::from_raw_parts_mut(to, row * rows);
                for (i, b) in all.iter_mut().enumerate() {
                    let (x, y) = (i % row, i / row);
                    *b = (((x + n * 7) / 16 * 31) ^ ((y + n * 3) / 16 * 17)) as u8 & 0x7f | 0x20;
                }
            }
            CVPixelBufferUnlockBaseAddress(&p, CVPixelBufferLockFlags(0));
            p
        }
    }

    fn film(to: std::path::PathBuf, kind: Kind, quality: Quality) -> Film {
        let zero = Zero {
            wall: 0.0,
            host: 0.0,
            base: 0.0,
        };
        Film {
            to,
            kind,
            quality,
            zero,
            on: None,
            last: None,
        }
    }

    #[test]
    fn a_film_is_written_and_a_still_one_goes_on() {
        let d = std::env::temp_dir().join(format!("fusion-film-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let mut f = film(d.join("a.mov"), Kind::Camera, Quality::Good);
        let start = host() - 3.0;
        for n in 0..30 {
            while !f.add(&made(640, 480, n), start + n as f64 / 30.0).unwrap() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        f.close(); // (the last picture stands until now: three seconds)
        let long = std::fs::metadata(d.join("a.mov")).unwrap().len();
        assert!(long > 10_000, "{long}");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// What this Mac keeps up with: `cargo test --release -- --ignored --nocapture keeps_up`.
    #[test]
    #[ignore = "a measurement, 10 s for each line"]
    fn keeps_up() {
        let d = std::env::temp_dir().join(format!("fusion-keeps-up-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let hd = |k| (k, 1920, 1080, Quality::Good);
        let uhd = |k| (k, 3840, 2160, Quality::Best);
        for (name, all) in [
            (
                "1 camera, 1 screen",
                vec![hd(Kind::Camera), hd(Kind::Screen)],
            ),
            (
                "2 cameras, 1 screen",
                vec![hd(Kind::Camera), hd(Kind::Camera), hd(Kind::Screen)],
            ),
            (
                "4 cameras, 2 screens",
                [vec![hd(Kind::Camera); 4], vec![hd(Kind::Screen); 2]].concat(),
            ),
            (
                "2 cameras in 4K, 2 screens in 4K",
                [vec![uhd(Kind::Camera); 2], vec![uhd(Kind::Screen); 2]].concat(),
            ),
        ] {
            let began = Instant::now();
            let used = cpu();
            let threads: Vec<_> = all
                .into_iter()
                .enumerate()
                .map(|(i, (kind, w, h, q))| {
                    let to = d.join(format!("{i}.mov"));
                    std::thread::spawn(move || {
                        let mut f = film(to, kind, q);
                        let ready: Vec<_> = (0..8).map(|n| Owned(made(w, h, n))).collect();
                        let fps = q.fps(kind);
                        let (mut missed, start) = (0, host());
                        for n in 0..fps * 10 {
                            let at = start + f64::from(n) / f64::from(fps);
                            std::thread::sleep(Duration::from_secs_f64((at - host()).max(0.0)));
                            if !f.add(&ready[n as usize % 8].0, at).unwrap() {
                                missed += 1;
                            }
                        }
                        f.close();
                        (missed, fps * 10)
                    })
                })
                .collect();
            let got: Vec<(u32, u32)> = threads.into_iter().map(|t| t.join().unwrap()).collect();
            let took = began.elapsed().as_secs_f64();
            let bytes: u64 = std::fs::read_dir(&d)
                .unwrap()
                .map(|e| e.unwrap().metadata().unwrap().len())
                .sum();
            println!(
                "{name}: {} of {} pictures missed, {:.0}% of one core, {:.1} GB an hour",
                got.iter().map(|g| g.0).sum::<u32>(),
                got.iter().map(|g| g.1).sum::<u32>(),
                (cpu() - used) / took * 100.0,
                bytes as f64 / took * 3600.0 / 1e9,
            );
            for e in std::fs::read_dir(&d).unwrap() {
                std::fs::remove_file(e.unwrap().path()).unwrap();
            }
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Seconds of processor time this test has used.
    fn cpu() -> f64 {
        let o = Command::new("/bin/ps")
            .args(["-o", "time=", "-p", &std::process::id().to_string()])
            .output()
            .unwrap();
        let t = String::from_utf8_lossy(&o.stdout).trim().to_string();
        t.split(':')
            .fold(0.0, |a, x| a * 60.0 + x.parse::<f64>().unwrap())
    }
}
