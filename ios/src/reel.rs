//! A video written as it's filmed (ADR-157), for the camera ([`crate::film`]) and the screen ([`crate::cast`]): Apple's
//! writer gives it in pieces, each of use without the next, and each goes to the end of the [`Tape`] at once.

use std::fs::File;
use std::sync::{Mutex, MutexGuard, PoisonError};

use block2::RcBlock;
use fusion_phone::tape::{self, Tape};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVAssetSegmentType, AVAssetWriter, AVAssetWriterDelegate, AVAssetWriterInput,
    AVAssetWriterStatus,
};
use objc2_core_media::{CMSampleBuffer, CMTime, CMTimeFlags};
use objc2_foundation::{NSData, NSDictionary, NSNumber, NSObject, NSObjectProtocol, NSString};
use objc2_uniform_type_identifiers::UTType;

use crate::platform::ns;

/// Seconds in a piece: what a crash costs at most.
const PIECE: i64 = 2;

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn seconds(t: CMTime) -> f64 {
    let (value, scale) = (t.value, t.timescale);
    if scale == 0 {
        0.0
    } else {
        value as f64 / f64::from(scale)
    }
}

pub fn moment(value: i64, timescale: i32) -> CMTime {
    CMTime {
        value,
        timescale,
        flags: CMTimeFlags::Valid,
        epoch: 0,
    }
}

pub struct Kept {
    file: Mutex<File>,
    wrong: Mutex<Option<String>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and Pieces has no Drop. What it holds may be used from any
    // thread.
    #[unsafe(super(NSObject))]
    #[name = "FusionPieces"]
    #[ivars = Kept]
    pub struct Pieces;

    unsafe impl NSObjectProtocol for Pieces {}

    unsafe impl AVAssetWriterDelegate for Pieces {
        #[unsafe(method(assetWriter:didOutputSegmentData:segmentType:))]
        fn piece(&self, _writer: &AVAssetWriter, piece: &NSData, _kind: AVAssetSegmentType) {
            let k = self.ivars();
            if let Err(why) = tape::add(&mut lock(&k.file), &piece.to_vec()) {
                lock(&k.wrong).get_or_insert(why);
            }
        }
    }
);

/// How big, and how many bits a second.
#[derive(Clone, Copy, Debug)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub bits: i32,
}

pub struct Reel {
    writer: Retained<AVAssetWriter>,
    video: Retained<AVAssetWriterInput>,
    sound: Retained<AVAssetWriterInput>,
    pieces: Retained<Pieces>,
    began: f64,
}

// SAFETY: Apple's writer and its inputs may be used from any thread, by one at a time: whoever holds the Reel
unsafe impl Send for Reel {}

fn number(n: i32) -> Retained<AnyObject> {
    NSNumber::new_i32(n).into()
}

fn words(s: &str) -> Retained<AnyObject> {
    ns(s).into()
}

type Settings = Retained<NSDictionary<NSString, AnyObject>>;

fn settings(all: &[(&str, Retained<AnyObject>)]) -> Settings {
    let keys: Vec<Retained<NSString>> = all.iter().map(|(k, _)| ns(k)).collect();
    let keys: Vec<&NSString> = keys.iter().map(|k| &**k).collect();
    let values: Vec<Retained<AnyObject>> = all.iter().map(|(_, v)| v.clone()).collect();
    NSDictionary::from_retained_objects(&keys, &values)
}

impl Reel {
    /// Begin at `at`, the first picture's own time.
    pub fn begin(tape: &Tape, p: Picture, at: CMTime) -> Result<Reel, String> {
        let pieces = Pieces::alloc().set_ivars(Kept {
            file: Mutex::new(tape.film()?),
            wrong: Mutex::new(None),
        });
        // SAFETY: NSObject's init
        let pieces: Retained<Pieces> = unsafe { msg_send![super(pieces), init] };
        let kind = UTType::typeWithIdentifier(&ns("public.mpeg-4")).ok_or("no MP4 here")?;
        // (every name below is the constant's own, spelled out: the keyboard links no AVFoundation)
        let more = settings(&[
            ("AverageBitRate", number(p.bits)),
            ("MaxKeyFrameIntervalDuration", number(PIECE as i32)),
            ("AllowFrameReordering", NSNumber::new_bool(false).into()),
        ]);
        let picture = settings(&[
            ("AVVideoCodecKey", words("avc1")),
            // (an odd side can't be encoded)
            ("AVVideoWidthKey", number((p.width & !1) as i32)),
            ("AVVideoHeightKey", number((p.height & !1) as i32)),
            // SAFETY: a dictionary is an object
            ("AVVideoCompressionPropertiesKey", unsafe {
                Retained::cast_unchecked(more)
            }),
        ]);
        let heard = settings(&[
            ("AVFormatIDKey", number(0x6161_6320)),
            ("AVSampleRateKey", number(48_000)),
            ("AVNumberOfChannelsKey", number(1)),
            ("AVEncoderBitRateKey", number(96_000)),
        ]);
        // SAFETY: the settings are AVFoundation's own names with values of their kinds; the pieces' keeper lives as
        // long as the writer, which holds it weakly
        unsafe {
            let writer = AVAssetWriter::initWithContentType(AVAssetWriter::alloc(), &kind);
            writer.setOutputFileTypeProfile(Some(&ns("MPEG4AppleHLS")));
            writer.setPreferredOutputSegmentInterval(moment(PIECE, 1));
            writer.setInitialSegmentStartTime(at);
            writer.setDelegate(Some(ProtocolObject::from_ref(&*pieces)));
            let input = |kind: &str, s: &Settings| {
                let i = AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings(
                    &ns(kind),
                    Some(s),
                );
                i.setExpectsMediaDataInRealTime(true);
                i
            };
            let (video, sound) = (input("vide", &picture), input("soun", &heard));
            if !writer.canAddInput(&video) || !writer.canAddInput(&sound) {
                return Err("This device can't write this video.".into());
            }
            writer.addInput(&video);
            writer.addInput(&sound);
            if !writer.startWriting() {
                return Err(why(&writer));
            }
            writer.startSessionAtSourceTime(at);
            Ok(Reel {
                writer,
                video,
                sound,
                pieces,
                began: seconds(at),
            })
        }
    }

    fn put(&self, to: &AVAssetWriterInput, b: &CMSampleBuffer) -> Result<(), String> {
        if let Some(why) = lock(&self.pieces.ivars().wrong).clone() {
            return Err(why);
        }
        // SAFETY: a buffer that's ready, to an input of its kind; one that comes while the writer is busy is left out,
        // as Apple says for what's filmed live
        unsafe {
            if seconds(b.presentation_time_stamp()) < self.began || !to.isReadyForMoreMediaData() {
                return Ok(());
            }
            if to.appendSampleBuffer(b) {
                Ok(())
            } else {
                Err(why(&self.writer))
            }
        }
    }

    pub fn video(&self, b: &CMSampleBuffer) -> Result<(), String> {
        self.put(&self.video, b)
    }

    pub fn sound(&self, b: &CMSampleBuffer) -> Result<(), String> {
        self.put(&self.sound, b)
    }

    /// End it. `then` runs once the last piece is kept, on any thread.
    pub fn end(self, then: impl Fn() + Send + 'static) {
        // SAFETY: a writer that failed is over already, and must not be asked
        unsafe {
            if self.writer.status() != AVAssetWriterStatus::Writing {
                return then();
            }
            self.video.markAsFinished();
            self.sound.markAsFinished();
            let writer = self.writer.clone();
            // (the block holds what must live until then)
            let done = RcBlock::new(move || {
                let _ = (&self.writer, &self.pieces);
                then();
            });
            writer.finishWritingWithCompletionHandler(&done);
        }
    }
}

fn why(w: &AVAssetWriter) -> String {
    // SAFETY: the writer's own error, if it has one
    unsafe { w.error() }.map_or_else(
        || "This device stopped writing the video.".into(),
        |e| e.localizedDescription().to_string(),
    )
}

/// A picture's size, with its luma for [`fusion_phone::mix::lit`].
pub fn size_of(b: &CMSampleBuffer) -> Option<(usize, usize)> {
    // SAFETY: a buffer valid for the length of this call
    let image = unsafe { b.image_buffer() }?;
    Some((
        objc2_core_video::CVPixelBufferGetWidth(&image),
        objc2_core_video::CVPixelBufferGetHeight(&image),
    ))
}
