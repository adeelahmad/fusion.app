//! Recording the whole screen (ADR-157), in an extension of its own: iOS runs it while other apps are used, once the
//! person has pressed Start in iOS's own sheet. It may use 50 MB, so a picture goes straight to Apple's writer
//! ([`Reel`]) and only sound is worked on here ([`Mix`]).
//!
//! iOS leaves protected video black, and that's how it stays. Its sound does come: while the whole screen is black,
//! the phone's own sound is left out as well, and the recording says where.

use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fusion_phone::mix::{Black, From, Mix, Pcm, RATE, lit};
use fusion_phone::outbox;
use fusion_phone::tape::{self, About, Gap, How, Maker, Tape, Why};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::AnyObject;
use objc2::{AnyThread, DefinedClass, define_class, extern_class, msg_send};
use objc2_core_audio_types::{AudioFormatFlags, AudioStreamBasicDescription};
use objc2_core_foundation::CFRetained;
use objc2_core_media::{
    CMAudioFormatDescriptionCreate, CMAudioFormatDescriptionGetStreamBasicDescription,
    CMAudioSampleBufferCreateReadyWithPacketDescriptions, CMBlockBuffer, CMFormatDescription,
    CMSampleBuffer, kCMBlockBufferAssureMemoryNowFlag,
};
use objc2_core_video::{
    CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeight,
    CVPixelBufferGetPlaneCount, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};
use objc2_foundation::{NSDictionary, NSError, NSObject, NSString};

use crate::platform::{NO_FOLDER, clock, folder, new_id, ns, with_fusion};
use crate::reel::{Picture, Reel, lock, moment, seconds, size_of};
use crate::sound::free;

/// Seconds of recording between two times that what's new is sent, that somebody's here is noted, and that the screen
/// is looked at.
const SEND_EVERY: f64 = 10.0;
const BEAT_EVERY: f64 = 5.0;
const LOOK_EVERY: f64 = 0.2;
/// iOS ends the extension soon after it's told to stop.
const TO_END: Duration = Duration::from_secs(8);

extern_class!(
    /// ReplayKit's own. Only this extension links it.
    #[unsafe(super(NSObject))]
    #[name = "RPBroadcastSampleHandler"]
    pub struct Handler;
);

/// What's recorded now.
struct Casting {
    tape: Tape,
    reel: Option<Reel>,
    began: f64,
    /// The newest moment there is of anything.
    now: f64,
    mix: Mix,
    black: Black,
    /// Since when the phone's own sound is left out.
    hushed: Option<f64>,
    looked: f64,
    beat: f64,
    sent: f64,
    sending: Arc<AtomicBool>,
}

#[derive(Default)]
pub struct Held(Mutex<Option<Casting>>);

define_class!(
    // SAFETY: RPBroadcastSampleHandler is made to be subclassed, and FusionCast has no Drop. What it holds may be used
    // from any thread.
    #[unsafe(super(Handler))]
    #[name = "FusionCast"]
    #[ivars = Held]
    pub struct FusionCast;

    impl FusionCast {
        #[unsafe(method_id(init))]
        fn init(this: Allocated<Self>) -> Retained<Self> {
            let this = this.set_ivars(Held::default());
            // SAFETY: the superclass's plain initializer
            unsafe { msg_send![super(this), init] }
        }

        #[unsafe(method(broadcastStartedWithSetupInfo:))]
        fn started(&self, _info: Option<&NSDictionary<NSString, NSObject>>) {
            match Casting::begin() {
                Ok(c) => *lock(&self.ivars().0) = Some(c),
                Err(why) => self.fail(&why),
            }
        }

        #[unsafe(method(broadcastPaused))]
        fn paused(&self) {}

        #[unsafe(method(broadcastResumed))]
        fn resumed(&self) {}

        #[unsafe(method(broadcastFinished))]
        fn finished(&self) {
            let c = lock(&self.ivars().0).take();
            if let Some(c) = c {
                c.end();
            }
        }

        // 1: the screen, 2: the phone's own sound, 3: the microphone
        #[unsafe(method(processSampleBuffer:withType:))]
        fn came(&self, b: &CMSampleBuffer, kind: isize) {
            let mut held = lock(&self.ivars().0);
            let Some(c) = held.as_mut() else { return };
            if let Err(why) = c.take(b, kind) {
                let c = held.take();
                drop(held);
                if let Some(c) = c {
                    c.end();
                }
                self.fail(&why);
            }
        }
    }
);

impl FusionCast {
    /// Stop, and have iOS say why.
    fn fail(&self, why: &str) {
        let key = ns("NSLocalizedFailureReason");
        let info = NSDictionary::from_retained_objects(&[&*key], &[ns(why)]);
        // SAFETY: the dictionary holds text under a text's name; the method is the superclass's own
        unsafe {
            let e: Retained<NSError> = msg_send![NSError::alloc(), initWithDomain: &*ns("Fusion"),
                code: 1isize, userInfo: &*info];
            let () = msg_send![self, finishBroadcastWithError: &*e];
        }
    }
}

impl Casting {
    fn begin() -> Result<Casting, String> {
        if tape::room_for(free(), How::Screen) < 30 {
            return Err(
                "There's no room left on this device. Make some, then record again.".into(),
            );
        }
        let c = clock();
        let began = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64());
        let tape = Tape::begin(
            &folder().ok_or(NO_FOLDER)?,
            &new_id(),
            &About {
                name: format!("{} {}.mp4", How::Screen.named(), c.stamp(c.now as f64)),
                on: device(),
                how: How::Screen,
                maker: Maker::Screen,
                began,
                ..About::default()
            },
        )?;
        Ok(Casting {
            tape,
            reel: None,
            began: 0.0,
            now: 0.0,
            mix: Mix::new(0.0),
            black: Black::default(),
            hushed: None,
            looked: 0.0,
            beat: 0.0,
            sent: 0.0,
            sending: Arc::default(),
        })
    }

    fn take(&mut self, b: &CMSampleBuffer, kind: isize) -> Result<(), String> {
        // SAFETY: a buffer valid for the length of this call
        let time = unsafe { b.presentation_time_stamp() };
        let at = seconds(time);
        if self.reel.is_none() {
            let (1, Some((width, height))) = (kind, size_of(b)) else {
                return Ok(());
            };
            let p = Picture {
                width,
                height,
                bits: 4_000_000,
            };
            self.reel = Some(Reel::begin(&self.tape, p, time)?);
            (self.began, self.now, self.mix) = (at, at, Mix::new(at));
            (self.beat, self.sent) = (at, at);
        }
        self.now = self.now.max(at);
        let turned = match kind {
            1 => {
                if let Some(r) = &self.reel {
                    r.video(b)?;
                }
                if at - self.looked < LOOK_EVERY {
                    None
                } else {
                    self.looked = at;
                    self.black.look(at, lit_of(b).unwrap_or(1.0))
                }
            }
            2 | 3 => {
                if let Some((sound, rate)) = heard(b) {
                    let from = if kind == 2 {
                        From::Phone
                    } else {
                        From::Microphone
                    };
                    self.mix.put(from, at, &sound, rate);
                }
                self.black.still(self.now)
            }
            _ => None,
        };
        if let Some((black, since)) = turned {
            self.mix.hush(since, black);
            if black {
                self.hushed = Some(since);
            } else {
                self.told(since);
            }
        }
        self.pour(false)?;
        self.housekeeping()
    }

    /// The phone's own sound comes in again: the recording says where it didn't.
    fn told(&mut self, until: f64) {
        if let Some(since) = self.hushed.take() {
            let gap = Gap {
                at: (since - self.began).max(0.0),
                lasted: until - since,
                why: Why::Protected,
            };
            let _ = self.tape.say(|a| a.gaps.push(gap));
        }
    }

    fn pour(&mut self, all: bool) -> Result<(), String> {
        let Some(reel) = &self.reel else {
            return Ok(());
        };
        if let Some((at, sound)) = self.mix.take(self.now, all) {
            let b = buffer(at, &sound).ok_or("This device couldn't mix the sound.")?;
            reel.sound(&b)?;
        }
        Ok(())
    }

    fn housekeeping(&mut self) -> Result<(), String> {
        if self.now - self.beat > BEAT_EVERY {
            self.beat = self.now;
            self.tape.beat()?;
            if tape::room_for(free(), How::Screen) == 0 {
                return Err(
                    "This device is full. Fusion stopped recording, and kept what's recorded."
                        .into(),
                );
            }
        }
        if self.now - self.sent > SEND_EVERY && !self.sending.swap(true, Ordering::SeqCst) {
            self.sent = self.now;
            let (tape, sending) = (self.tape.clone(), self.sending.clone());
            std::thread::spawn(move || {
                // (no connection, no harm: all of it is here)
                let _ = with_fusion(|c, _| outbox::send_live(&tape, c));
                sending.store(false, Ordering::SeqCst);
            });
        }
        Ok(())
    }

    /// Returns once it's kept: iOS ends this program right after.
    fn end(mut self) {
        let _ = self.pour(true);
        self.told(self.now);
        let (done, kept) = mpsc::channel();
        if let Some(r) = self.reel.take() {
            r.end(move || {
                let _ = done.send(());
            });
            let _ = kept.recv_timeout(TO_END);
        }
        if self.tape.size() == 0 {
            self.tape.throw_away();
        } else {
            let _ = self.tape.end();
        }
    }
}

fn device() -> String {
    // SAFETY: the class's own question and the device's own word; they may be asked from any thread
    let model: Retained<NSString> = unsafe {
        let d: Retained<AnyObject> = msg_send![objc2::class!(UIDevice), currentDevice];
        msg_send![&*d, model]
    };
    model.to_string()
}

/// How much of the picture is lit. None: a kind of picture that isn't known.
fn lit_of(b: &CMSampleBuffer) -> Option<f32> {
    // SAFETY: a buffer valid for the length of this call; its memory is read only while it's locked, and no further than
    // its rows go
    unsafe {
        let image = b.image_buffer()?;
        if CVPixelBufferGetPlaneCount(&image) == 0
            || CVPixelBufferLockBaseAddress(&image, CVPixelBufferLockFlags::ReadOnly) != 0
        {
            return None;
        }
        let (at, row) = (
            CVPixelBufferGetBaseAddressOfPlane(&image, 0),
            CVPixelBufferGetBytesPerRowOfPlane(&image, 0),
        );
        let (width, height) = (
            CVPixelBufferGetWidth(&image),
            CVPixelBufferGetHeight(&image),
        );
        let seen = (!at.is_null()).then(|| {
            let luma = std::slice::from_raw_parts(at.cast::<u8>().cast_const(), row * height);
            lit(luma, width, height, row)
        });
        let _ = CVPixelBufferUnlockBaseAddress(&image, CVPixelBufferLockFlags::ReadOnly);
        seen
    }
}

/// A buffer's sound as one channel, and its frames a second.
fn heard(b: &CMSampleBuffer) -> Option<(Vec<f32>, f64)> {
    // SAFETY: a buffer valid for the length of this call; its description lives as long as its format does, and as many
    // bytes are copied as there are
    unsafe {
        let format = b.format_description()?;
        let d = CMAudioFormatDescriptionGetStreamBasicDescription(&format).as_ref()?;
        let block = b.data_buffer()?;
        let mut bytes = vec![0u8; block.data_length()];
        let to = NonNull::new(bytes.as_mut_ptr())?.cast();
        if block.copy_data_bytes(0, bytes.len(), to) != 0 {
            return None;
        }
        let has = |f: AudioFormatFlags| d.mFormatFlags & f != 0;
        // (kAudioFormatFlagIsFloat, IsBigEndian and IsNonInterleaved)
        let pcm = Pcm {
            rate: d.mSampleRate,
            channels: d.mChannelsPerFrame as usize,
            bits: d.mBitsPerChannel,
            float: has(1),
            big_endian: has(2),
            apart: has(32),
        };
        Some((pcm.read(&bytes)?, pcm.rate))
    }
}

/// Mixed sound as Apple's writer takes it.
fn buffer(at: f64, sound: &[f32]) -> Option<CFRetained<CMSampleBuffer>> {
    let mut bytes: Vec<u8> = sound.iter().flat_map(|s| s.to_ne_bytes()).collect();
    let d = AudioStreamBasicDescription {
        mSampleRate: RATE,
        mFormatID: u32::from_be_bytes(*b"lpcm"),
        // (float, packed)
        mFormatFlags: 1 | 8,
        mBytesPerPacket: 4,
        mFramesPerPacket: 1,
        mBytesPerFrame: 4,
        mChannelsPerFrame: 1,
        mBitsPerChannel: 32,
        mReserved: 0,
    };
    // SAFETY: each call gets pointers valid for its length, and what it makes is ours to let go (Create). With no memory
    // given, the block makes its own (AssureMemoryNow), into which the bytes are copied
    unsafe {
        let mut format: *const CMFormatDescription = std::ptr::null();
        CMAudioFormatDescriptionCreate(
            None,
            NonNull::from(&d),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            None,
            NonNull::from(&mut format).cast(),
        );
        let format = CFRetained::from_raw(NonNull::new(format.cast_mut())?);
        let mut block: *mut CMBlockBuffer = std::ptr::null_mut();
        CMBlockBuffer::create_with_memory_block(
            None,
            std::ptr::null_mut(),
            bytes.len(),
            None,
            std::ptr::null(),
            0,
            bytes.len(),
            kCMBlockBufferAssureMemoryNowFlag,
            NonNull::from(&mut block),
        );
        let block = CFRetained::from_raw(NonNull::new(block)?);
        let from = NonNull::new(bytes.as_mut_ptr())?.cast();
        if CMBlockBuffer::replace_data_bytes(from, &block, 0, bytes.len()) != 0 {
            return None;
        }
        let mut made: *mut CMSampleBuffer = std::ptr::null_mut();
        CMAudioSampleBufferCreateReadyWithPacketDescriptions(
            None,
            &block,
            &format,
            sound.len() as isize,
            moment((at * RATE).round() as i64, RATE as i32),
            std::ptr::null(),
            NonNull::from(&mut made),
        );
        Some(CFRetained::from_raw(NonNull::new(made)?))
    }
}

/// The simulator can't record its screen, so this records one made here, at the speed a real one comes: a moving
/// picture, black from a third of the way to two thirds, with a low note as the phone's own sound and a high one as the
/// microphone's. `rust/tools/ios_recordings.py` looks at what's kept.
#[cfg(target_abi = "sim")]
pub fn rehearse(length: f64) -> Result<(), String> {
    use objc2_core_video::CVPixelBuffer;

    const FRAMES: f64 = 30.0;
    let (width, height) = (1170, 2532);
    let picture = |n: u32, black: bool| -> Option<CFRetained<CMSampleBuffer>> {
        // SAFETY: each call gets pointers valid for its length, and what it makes is ours to let go (Create). Only the
        // picture's own rows are written, while it's locked
        unsafe {
            let mut image: *mut CVPixelBuffer = std::ptr::null_mut();
            objc2_core_video::CVPixelBufferCreate(
                None,
                width,
                height,
                u32::from_be_bytes(*b"420v"),
                None,
                NonNull::from(&mut image),
            );
            let image = CFRetained::from_raw(NonNull::new(image)?);
            CVPixelBufferLockBaseAddress(&image, CVPixelBufferLockFlags::empty());
            for plane in 0..2 {
                let row = CVPixelBufferGetBytesPerRowOfPlane(&image, plane);
                let at = CVPixelBufferGetBaseAddressOfPlane(&image, plane).cast::<u8>();
                let rows = height / (plane + 1);
                let all = std::slice::from_raw_parts_mut(at, row * rows);
                for (y, line) in all.chunks_mut(row).enumerate() {
                    line.fill(match (plane, black) {
                        (0, true) => 16,
                        (0, false) => 40 + ((y as u32 + n * 24) / 16 % 180) as u8,
                        _ => 128,
                    });
                }
            }
            CVPixelBufferUnlockBaseAddress(&image, CVPixelBufferLockFlags::empty());
            let mut format: *const CMFormatDescription = std::ptr::null();
            objc2_core_media::CMVideoFormatDescriptionCreateForImageBuffer(
                None,
                &image,
                NonNull::from(&mut format).cast(),
            );
            let format = CFRetained::from_raw(NonNull::new(format.cast_mut())?);
            let mut time = objc2_core_media::CMSampleTimingInfo {
                duration: moment(1, FRAMES as i32),
                presentationTimeStamp: moment(i64::from(n), FRAMES as i32),
                decodeTimeStamp: moment(0, 0),
            };
            time.decodeTimeStamp.flags = objc2_core_media::CMTimeFlags::empty();
            let mut made: *mut CMSampleBuffer = std::ptr::null_mut();
            CMSampleBuffer::create_ready_with_image_buffer(
                None,
                &image,
                &format,
                NonNull::from(&time),
                NonNull::from(&mut made),
            );
            Some(CFRetained::from_raw(NonNull::new(made)?))
        }
    };
    let note = |n: u32, tone: f64| {
        let each = (RATE / FRAMES) as usize;
        let from = n as usize * each;
        let sound: Vec<f32> = (from..from + each)
            .map(|i| ((i as f64 / RATE * tone * std::f64::consts::TAU).sin() * 0.2) as f32)
            .collect();
        buffer(from as f64 / RATE, &sound)
    };
    let mut c = Casting::begin()?;
    let began = std::time::Instant::now();
    for n in 0..(length * FRAMES) as u32 {
        let at = f64::from(n) / FRAMES;
        let black = (length / 3.0..length * 2.0 / 3.0).contains(&at);
        let (seen, phone, voice) = (picture(n, black), note(n, 300.0), note(n, 3000.0));
        c.take(&*seen.ok_or("no picture")?, 1)?;
        c.take(&*phone.ok_or("no sound")?, 2)?;
        c.take(&*voice.ok_or("no sound")?, 3)?;
        let ahead = at - began.elapsed().as_secs_f64();
        if ahead > 0.0 {
            std::thread::sleep(Duration::from_secs_f64(ahead));
        }
    }
    c.end();
    Ok(())
}
