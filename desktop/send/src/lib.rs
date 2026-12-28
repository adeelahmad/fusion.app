//! Fusion in the Mac's Share menu and in Finder (ADR-152): what the two extensions inside Fusion.app have in common.
//!
//! macOS runs an extension on its own, in a sandbox, whether or not Fusion is open. So neither of them talks to Fusion
//! to send something: they put it in Fusion's folder (`fusion_send`), and Fusion takes it in when it's open. Finder's
//! also asks Fusion, while it's open, which files it has.
//!
//! A sandbox says its own folder is the home folder, so Fusion's home is looked for in the account's real one
//! ([`home`]). One that `FUSION_HOME` puts elsewhere can't be reached from here (the right-click services can).
#![cfg(target_os = "macos")]

use std::ffi::{c_char, c_int, CStr, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use desktop_core::fusion as P;
use fusion_send::Outbox;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, Message};
use objc2_app_kit::{NSAlert, NSWorkspace};
use objc2_foundation::{NSString, NSURL};

/// The account's home folder, by the system's list of accounts: `HOME` is the sandbox's own folder here.
fn account() -> Option<PathBuf> {
    // SAFETY: getpwuid returns null or a record that's valid until the next call; its folder is copied at once, and
    // nothing else in these programs asks for one.
    unsafe {
        let p = libc::getpwuid(libc::getuid());
        if p.is_null() || (*p).pw_dir.is_null() {
            return None;
        }
        Some(PathBuf::from(OsStr::from_bytes(CStr::from_ptr((*p).pw_dir).to_bytes())))
    }
}

/// Fusion's home, by its own rule, in the account's real home folder.
pub fn home() -> PathBuf {
    P::home_for(|_| None, &account().unwrap_or_default())
}

/// Where what's sent goes: the one of the namespace in use.
pub fn outbox() -> Outbox {
    Outbox::of(&P::space_home(&home()))
}

/// Fusion on this Mac, when it has been opened at least once.
pub fn api() -> Option<P::Api> {
    // (never made here: a token that isn't there means Fusion hasn't been opened yet)
    let token = std::fs::read_to_string(home().join("web.token")).ok()?;
    Some(P::Api::new(&format!("http://127.0.0.1:{}", P::API_PORT), token.trim()))
}

/// Opens a page in Fusion (`send?id=…`), opening Fusion if it's closed.
pub fn open(page: &str) -> bool {
    let Some(url) = NSURL::URLWithString(&NSString::from_str(&format!("fusion://{}", page.trim_start_matches('/')))) else {
        return false;
    };
    NSWorkspace::sharedWorkspace().openURL(&url)
}

/// The file at `url`, if that's what it is.
pub fn path_of(url: &NSURL) -> Option<PathBuf> {
    if !url.isFileURL() {
        return None;
    }
    url.path().map(|p| PathBuf::from(p.to_string()))
}

/// `path` as a file's address.
pub fn url_of(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

/// Says why something wasn't sent.
pub fn say(why: &str, mtm: MainThreadMarker) {
    let a = NSAlert::new(mtm);
    a.setMessageText(&NSString::from_str("That wasn't sent to Fusion"));
    a.setInformativeText(&NSString::from_str(why));
    a.runModal();
}

/// Something to hand to the main thread that only the main thread uses.
pub struct ToMain<T: Message>(Retained<T>);

// SAFETY: it's made on the main thread and only `on_main` gives it back, on the main thread.
unsafe impl<T: Message> Send for ToMain<T> {}
// SAFETY: as above: nothing is done with it anywhere else.
unsafe impl<T: Message> Sync for ToMain<T> {}

impl<T: Message> ToMain<T> {
    pub fn new(t: Retained<T>, _: MainThreadMarker) -> ToMain<T> {
        ToMain(t)
    }

    pub fn get(&self, _: MainThreadMarker) -> &T {
        &self.0
    }
}

/// Runs `f` on the main thread, soon.
pub fn on_main(f: impl FnOnce(MainThreadMarker) + Send + 'static) {
    dispatch2::DispatchQueue::main().exec_async(move || {
        if let Some(mtm) = MainThreadMarker::new() {
            f(mtm);
        }
    });
}

/// An extension's whole program: macOS makes its class and calls it. The class has to be known before this.
pub fn run() -> std::process::ExitCode {
    extern "C" {
        fn NSExtensionMain(argc: c_int, argv: *const *const c_char) -> c_int;
    }
    let name = c"fusion".as_ptr();
    // SAFETY: Foundation's own entry point for extensions, given a program name that lasts as long as the program.
    let code = unsafe { NSExtensionMain(1, [name, std::ptr::null()].as_ptr()) };
    std::process::ExitCode::from(u8::try_from(code).unwrap_or(1))
}
