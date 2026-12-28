//! Send to Fusion in the Services menu, which every Mac app has (ADR-152): a right-click on files in Finder, or on
//! words or a link you selected anywhere. macOS opens Fusion for it when it's closed.
//!
//! The menu's items are in Info.plist (`NSServices`); this does what they say: puts what was picked in Fusion's folder
//! (`fusion_send`), where `fusion serve` takes it in.

use std::cell::OnceCell;
use std::path::PathBuf;

use desktop_core::fusion as P;
use fusion_send::{Outbox, Sent};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol};
use objc2::{define_class, msg_send, ClassType, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAlert, NSApplication, NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypeString, NSPasteboardTypeURL, NSUpdateDynamicServices,
};
use objc2_foundation::{NSString, NSURL};
use tauri::{AppHandle, Manager};

thread_local! {
    /// NSApplication doesn't keep its provider.
    static PROVIDER: OnceCell<(Retained<Services>, AppHandle)> = const { OnceCell::new() };
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses; no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FusionServices"]
    struct Services;

    unsafe impl NSObjectProtocol for Services {}

    impl Services {
        #[unsafe(method(sendToFusion:userData:error:))]
        fn send(&self, board: &NSPasteboard, _data: Option<&NSString>, _error: *mut *mut NSString) {
            take(board, false);
        }

        #[unsafe(method(sendToFusionWithNote:userData:error:))]
        fn send_with_note(&self, board: &NSPasteboard, _data: Option<&NSString>, _error: *mut *mut NSString) {
            take(board, true);
        }
    }
);

/// Offers the services, once the app has started.
pub fn offer(app: &AppHandle) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let _ = Services::class();
    // SAFETY: NSObject's own init.
    let provider: Retained<Services> = unsafe { msg_send![Services::alloc(mtm), init] };
    // SAFETY: an object with the two methods Info.plist names, kept below for as long as the app runs.
    unsafe { NSApplication::sharedApplication(mtm).setServicesProvider(Some(&provider)) };
    PROVIDER.with(|p| p.set((provider, app.clone()))).ok();
    // (so a new Fusion.app's items are there without signing out)
    NSUpdateDynamicServices();
}

/// What was picked: files, else a link, else words.
fn picked(board: &NSPasteboard) -> (Vec<PathBuf>, String, String) {
    // SAFETY: AppKit's own constants.
    let (file, link, words) = unsafe { (NSPasteboardTypeFileURL, NSPasteboardTypeURL, NSPasteboardTypeString) };
    let files: Vec<PathBuf> = board
        .pasteboardItems()
        .iter()
        .flat_map(|items| items.iter())
        .filter_map(|i| i.stringForType(file))
        .filter_map(|u| NSURL::URLWithString(&u)?.path())
        .map(|p| PathBuf::from(p.to_string()))
        .collect();
    let text = |t| board.stringForType(t).map(|s| s.to_string()).unwrap_or_default();
    if files.is_empty() {
        return (files, web(&text(link)).or_else(|| web(&text(words))).unwrap_or_default(), text(words));
    }
    (files, String::new(), String::new())
}

/// A web address, when that's all there is.
fn web(s: &str) -> Option<String> {
    let s = s.trim();
    let is = (s.starts_with("https://") || s.starts_with("http://")) && !s.contains(char::is_whitespace);
    is.then(|| s.to_string())
}

fn take(board: &NSPasteboard, note: bool) {
    let (files, url, mut text) = picked(board);
    if !url.is_empty() {
        text.clear();
    }
    let Some(app) = PROVIDER.with(|p| p.get().map(|(_, a)| a.clone())) else { return };
    // away from the app that asked, which waits while this runs
    std::thread::spawn(move || {
        let sent = Outbox::of(&P::space_home(&P::home())).send(Sent { url, text, hold: note, ..Sent::from("service") }, &files);
        let shown = app.clone();
        let _ = app.run_on_main_thread(move || match sent {
            Ok(id) if note => crate::wrapper::open_link(&shown, &format!("fusion://send?id={id}")),
            Ok(_) => {}
            Err(why) => {
                let Some(mtm) = MainThreadMarker::new() else { return };
                let a = NSAlert::new(mtm);
                a.setMessageText(&NSString::from_str("That wasn't sent to Fusion"));
                a.setInformativeText(&NSString::from_str(&why));
                a.runModal();
            }
        });
    });
}
