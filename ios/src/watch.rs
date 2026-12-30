//! The Apple Watch app's other half (ADR-149): the Watch has no pairing of its own, it asks the iPhone. A question comes
//! as the JSON of [`fusion_phone::quick::Quick`], and starts this app in the background if it isn't open; a recording or
//! a note made out of reach comes as a file, when iOS next brings the two together.
//!
//! The Watch is the owner's own, paired by iOS and unlocked on the wrist. What this device may do in Fusion is all it
//! may do.

use std::path::PathBuf;
use std::ptr::NonNull;

use block2::{DynBlock, RcBlock};
use fusion_phone::outbox;
use fusion_phone::quick::{Quick, Said};
use fusion_phone::tape::{self, About};
use objc2::rc::Retained;
use objc2::runtime::{Bool, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker, define_class, msg_send};
use objc2_core_foundation::CGSize;
use objc2_foundation::{
    NSData, NSDataBase64DecodingOptions, NSDataBase64EncodingOptions, NSError, NSNumber, NSObject,
    NSObjectProtocol, NSProcessInfo,
};
use objc2_ui_kit::UIImage;
use objc2_watch_connectivity::{
    WCSession, WCSessionActivationState, WCSessionDelegate, WCSessionFile,
};

use crate::platform::{folder, new_id, ns};
use crate::quick;

/// A reply's block, on its way to the thread that has the answer.
struct Reply(RcBlock<dyn Fn(NonNull<NSData>)>);
// SAFETY: WatchConnectivity's reply blocks may be called from any thread, once
unsafe impl Send for Reply {}

impl Reply {
    fn say(self, said: &Said) {
        let data = NSData::with_bytes(&serde_json::to_vec(said).unwrap_or_default());
        self.0.call((NonNull::from(&*data),));
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and WatchLink has no Drop.
    #[unsafe(super(NSObject))]
    #[name = "FusionWatchLink"]
    struct WatchLink;

    unsafe impl NSObjectProtocol for WatchLink {}

    unsafe impl WCSessionDelegate for WatchLink {
        #[unsafe(method(session:activationDidCompleteWithState:error:))]
        fn ready(&self, _s: &WCSession, _state: WCSessionActivationState, _e: Option<&NSError>) {}

        #[unsafe(method(sessionDidBecomeInactive:))]
        fn inactive(&self, _s: &WCSession) {}

        #[unsafe(method(sessionDidDeactivate:))]
        fn another_watch(&self, s: &WCSession) {
            // SAFETY: the delegate is still set
            unsafe { s.activateSession() };
        }

        #[unsafe(method(session:didReceiveMessageData:replyHandler:))]
        fn asked(&self, _s: &WCSession, data: &NSData, reply: &DynBlock<dyn Fn(NonNull<NSData>)>) {
            let (q, reply) = (
                serde_json::from_slice::<Quick>(&data.to_vec()),
                Reply(reply.copy()),
            );
            // (this queue brings the next message too: the answer is found on a thread of its own)
            std::thread::spawn(move || {
                reply.say(&match q {
                    Ok(q) => smaller(quick::answer(&q)).for_watch(),
                    Err(_) => {
                        Said::no("Update Fusion on your iPhone: it doesn't know this question.")
                    }
                });
            });
        }

        #[unsafe(method(session:didReceiveFile:))]
        fn came(&self, _s: &WCSession, file: &WCSessionFile) {
            // the file is gone once this returns: into the outbox first, sent after
            // SAFETY: the file WatchConnectivity just handed over
            let url = unsafe { file.fileURL() };
            let (Some(at), Some(folder)) =
                (url.path().map(|p| PathBuf::from(p.to_string())), folder())
            else {
                return;
            };
            let name = at
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let kept = if name.ends_with(".aac") {
                let about = About {
                    // SAFETY: as above; what the Watch says of a recording is a number under this name
                    // (watch/Phone.swift)
                    began: unsafe { file.metadata() }
                        .and_then(|m| m.objectForKey(&ns("began")))
                        .and_then(|n| n.downcast::<NSNumber>().ok())
                        .map_or(0.0, |n| n.doubleValue()),
                    name,
                    on: "Apple Watch".into(),
                    ..About::default()
                };
                tape::take(&folder, &new_id(), &about, &at)
            } else {
                outbox::copy(&folder, &new_id(), &name, &at)
            };
            if kept.is_ok() {
                send_soon();
            }
        }
    }
);

/// Pictures as small as a Watch shows them, so the answer fits one message.
fn smaller(mut said: Said) -> Said {
    const SIDE: f64 = 220.0;
    for t in said.things.iter_mut().filter(|t| !t.picture.is_empty()) {
        let small = NSData::initWithBase64EncodedString_options(
            NSData::alloc(),
            &ns(&t.picture),
            NSDataBase64DecodingOptions(0),
        )
        .and_then(|d| UIImage::imageWithData(&d))
        .and_then(|i| {
            // SAFETY: a picture never changes, so any thread may read its size
            let CGSize {
                width: w,
                height: h,
            } = unsafe { i.size() };
            let k = (SIDE / w.max(h).max(1.0)).min(1.0);
            i.imageByPreparingThumbnailOfSize(CGSize::new(w * k, h * k))
        })
        .and_then(|i| i.jpeg_representation(0.7));
        t.picture = small
            .map(|d| {
                d.base64EncodedStringWithOptions(NSDataBase64EncodingOptions(0))
                    .to_string()
            })
            .unwrap_or_default();
    }
    said
}

/// Send what waits, with iOS asked for the time it takes when the app isn't open.
fn send_soon() {
    let work = RcBlock::new(|over: Bool| {
        // (called again when the time is up: what's unsent goes the next time the app opens)
        if !over.as_bool() {
            let _ = crate::capture::send_waiting();
        }
    });
    // SAFETY: the block holds nothing, so any thread may run it
    unsafe {
        NSProcessInfo::processInfo().performExpiringActivityWithReason_usingBlock(
            &ns("Sending a recording from your Apple Watch"),
            &work,
        );
    }
}

/// Listen for the Watch. As the app starts, which may be because the Watch asked.
pub fn listen(_mtm: MainThreadMarker) {
    // (an iPad has no Watch)
    // SAFETY: a question about this device
    if !unsafe { WCSession::isSupported() } {
        return;
    }
    // SAFETY: NSObject's init, on a freshly allocated object
    let link: Retained<WatchLink> = unsafe { msg_send![WatchLink::alloc(), init] };
    // SAFETY: the session keeps its delegate weakly; this one is never let go
    unsafe {
        let s = WCSession::defaultSession();
        s.setDelegate(Some(ProtocolObject::from_ref(&*link)));
        s.activateSession();
    }
    std::mem::forget(link);
}
