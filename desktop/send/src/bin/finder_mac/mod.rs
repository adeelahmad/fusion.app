//! The class Finder talks to, and the thread that finds out which files Fusion has.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use desktop_core::fusion as P;
use fusion_send::{Sent, State};
use fusion_send_mac as F;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyObject, Sel};
use objc2::{define_class, msg_send, sel, ClassType, DefinedClass, MainThreadMarker};
use objc2_app_kit::{NSImage, NSMenu, NSMenuItem};
use objc2_finder_sync::{FIFinderSync, FIFinderSyncController, FIMenuKind};
use objc2_foundation::{NSSet, NSString, NSURL};

/// The marks, by the names Finder is given.
const HAS: &str = "in";
const WAITS: &str = "waiting";

/// How long to leave Fusion alone when it didn't answer (it's closed).
const CLOSED: Duration = Duration::from_secs(15);
/// How long an answer about a file is used again.
const KEEP: Duration = Duration::from_secs(20);
/// The longest a right-click waits for Fusion.
const MENU: Duration = Duration::from_millis(300);

/// Finder was told which folders to ask about, and the marks.
static WATCHING: AtomicBool = AtomicBool::new(false);

struct Ivars {
    ask: Sender<PathBuf>,
}

define_class!(
    // SAFETY: FIFinderSync has no rules for subclasses but calling its init, which `init` does; no Drop.
    #[unsafe(super(FIFinderSync))]
    #[name = "FusionFinderSync"]
    #[ivars = Ivars]
    struct Sync_;

    impl Sync_ {
        #[unsafe(method_id(init))]
        fn init(this: Allocated<Self>) -> Retained<Self> {
            let (ask, asked) = channel();
            std::thread::spawn(move || marks(&asked));
            let this = this.set_ivars(Ivars { ask });
            // SAFETY: the superclass's own init.
            let this: Retained<Self> = unsafe { msg_send![super(this), init] };
            watch();
            this
        }

        /// Finder shows this file: which mark does it get?
        #[unsafe(method(requestBadgeIdentifierForURL:))]
        fn request_badge(&self, url: &NSURL) {
            if let Some(p) = F::path_of(url) {
                let _ = self.ivars().ask.send(p);
            }
        }

        #[unsafe(method_id(menuForMenuKind:))]
        fn menu(&self, kind: FIMenuKind) -> Option<Retained<NSMenu>> {
            menu(kind)
        }

        #[unsafe(method(send:))]
        fn send(&self, _from: Option<&AnyObject>) {
            self.sends(false);
        }

        #[unsafe(method(sendWithNote:))]
        fn send_with_note(&self, _from: Option<&AnyObject>) {
            self.sends(true);
        }

        #[unsafe(method(showIn:))]
        fn show_in(&self, _from: Option<&AnyObject>) {
            for p in picked().into_iter().take(1) {
                std::thread::spawn(move || {
                    if let Some(page) = known(&p) {
                        F::on_main(move |_| {
                            F::open(&page);
                        });
                    }
                });
            }
        }
    }
);

impl Sync_ {
    /// Copies what's picked into Fusion's folder, away from Finder's thread.
    fn sends(&self, note: bool) {
        let files = picked();
        let ask = self.ivars().ask.clone();
        std::thread::spawn(move || {
            let what = Sent { hold: note, ..Sent::from("finder") };
            let sent = F::outbox().send(what, &files);
            for f in files {
                let _ = ask.send(f);
            }
            match sent {
                Ok(id) if note => F::on_main(move |_| {
                    F::open(&format!("send?id={id}"));
                }),
                Ok(_) => {}
                Err(why) => F::on_main(move |mtm| F::say(&why, mtm)),
            }
        });
    }
}

/// The right-click menu for what's picked.
fn menu(kind: FIMenuKind) -> Option<Retained<NSMenu>> {
    let mtm = MainThreadMarker::new()?;
    if kind != FIMenuKind::ContextualMenuForItems {
        return None;
    }
    let picked = picked();
    let first = picked.first()?;
    let menu = NSMenu::new(mtm);
    add(&menu, "Send to Fusion", sel!(send:), mtm);
    add(&menu, "Send to Fusion with a note", sel!(sendWithNote:), mtm);
    if picked.len() == 1 && quickly(first).is_some() {
        add(&menu, "Show in Fusion", sel!(showIn:), mtm);
    }
    Some(menu)
}

fn add(menu: &NSMenu, title: &str, action: Sel, mtm: MainThreadMarker) {
    let item = NSMenuItem::new(mtm);
    item.setTitle(&NSString::from_str(title));
    // SAFETY: a method of this class, which Finder sends it to (a target isn't kept across to Finder).
    unsafe { item.setAction(Some(action)) };
    menu.addItem(&item);
}

/// Finder's side of this extension. Apple's header promises there always is one, but there's none while Finder isn't
/// connected (it quit, or let go of the extension), so that isn't taken as given: the binding's own call would end this
/// program there.
fn controller() -> Option<Retained<FIFinderSyncController>> {
    // SAFETY: a class method that takes nothing and gives an object of the class, or null.
    unsafe { msg_send![FIFinderSyncController::class(), defaultController] }
}

/// The files picked in Finder.
fn picked() -> Vec<PathBuf> {
    // SAFETY: the shared controller, asked while Finder has the menu open or an item was just chosen.
    let urls = controller().and_then(|c| unsafe { c.selectedItemURLs() });
    urls.map(|u| u.iter().filter_map(|u| F::path_of(&u)).collect()).unwrap_or_default()
}

/// Every folder there is, and the two marks. With no Finder to tell, [`marks`] does it again later.
fn watch() {
    let Some(c) = controller() else { return };
    // SAFETY: the shared controller, with a set of file addresses and pictures of this program's own.
    unsafe {
        c.setDirectoryURLs(Some(&NSSet::from_retained_slice(&[F::url_of(Path::new("/"))])));
        for (symbol, says, id) in [("checkmark.circle.fill", "In Fusion", HAS), ("clock.fill", "Waiting to be sent to Fusion", WAITS)] {
            let says = NSString::from_str(says);
            if let Some(i) = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(symbol), Some(&says)) {
                c.setBadgeImage_label_forBadgeIdentifier(&i, Some(&says), &NSString::from_str(id));
            }
        }
    }
    WATCHING.store(true, Ordering::Relaxed);
}

/// Puts a mark (or none) on a file. False: there's no Finder to tell.
fn badge(p: &Path, mark: &str) -> bool {
    let Some(c) = controller() else { return false };
    // SAFETY: the shared controller, with one of the names it was given (or none) and a file it asked about.
    unsafe { c.setBadgeIdentifier_forURL(&NSString::from_str(mark), &F::url_of(p)) };
    true
}

/// The page of a file Fusion has, wherever its own copy is.
fn ask_for(p: &Path) -> Result<Option<String>, String> {
    let api = F::api().ok_or("Fusion hasn't been opened yet")?;
    let v = api.get(&format!("/api/known?path={}", P::query(&p.to_string_lossy())))?;
    Ok(v["files"][0]["known"]["href"].as_str().map(String::from))
}

fn known(p: &Path) -> Option<String> {
    ask_for(p).ok().flatten()
}

/// The same, but never keeping a right-click waiting.
fn quickly(p: &Path) -> Option<String> {
    let (tell, told) = channel();
    let p = p.to_path_buf();
    std::thread::spawn(move || tell.send(ask_for(&p).ok().flatten()));
    told.recv_timeout(MENU).ok().flatten()
}

/// Which files are waiting in Fusion's folder.
fn waiting() -> Vec<PathBuf> {
    let left = |s: &Sent| matches!(s.state, State::Waiting | State::Reading);
    F::outbox().list().into_iter().filter(left).flat_map(|s| s.files).map(|f| f.from).collect()
}

/// Marks files as Finder shows them. One that's waiting is looked at again until it's in, and one that couldn't be
/// marked is tried again.
fn marks(asked: &Receiver<PathBuf>) {
    let mut had: HashMap<PathBuf, (&'static str, Instant)> = HashMap::new();
    let mut closed: Option<Instant> = None;
    let (miss, missed) = channel();
    let mut wait: (Vec<PathBuf>, Option<Instant>) = (Vec::new(), None);
    loop {
        let paths = match asked.recv_timeout(Duration::from_secs(5)) {
            Ok(p) => vec![p],
            Err(RecvTimeoutError::Timeout) => {
                had.retain(|_, (m, at)| *m == WAITS || at.elapsed() < KEEP);
                if !WATCHING.load(Ordering::Relaxed) {
                    F::on_main(|_| watch());
                }
                let again: HashSet<PathBuf> =
                    had.iter().filter(|(_, (m, _))| *m == WAITS).map(|(p, _)| p.clone()).chain(missed.try_iter()).collect();
                again.into_iter().collect()
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        for p in paths {
            if wait.1.is_none_or(|at| at.elapsed() > Duration::from_secs(2)) {
                wait = (waiting(), Some(Instant::now()));
            }
            let mark = if wait.0.contains(&p) {
                WAITS
            } else if let Some((m, _)) = had.get(&p).filter(|(m, at)| *m != WAITS && at.elapsed() < KEEP) {
                m
            } else if closed.is_some_and(|at| at.elapsed() < CLOSED) {
                ""
            } else {
                match ask_for(&p) {
                    Ok(Some(_)) => HAS,
                    Ok(None) => "",
                    Err(_) => {
                        closed = Some(Instant::now());
                        ""
                    }
                }
            };
            had.insert(p.clone(), (mark, Instant::now()));
            let miss = miss.clone();
            F::on_main(move |_| {
                if !badge(&p, mark) {
                    let _ = miss.send(p);
                }
            });
        }
    }
}

pub fn main() -> std::process::ExitCode {
    let _ = Sync_::class();
    F::run()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test isn't an extension Finder started, so there's no controller: nothing may end the program for it.
    #[test]
    fn goes_on_without_finder() {
        assert!(controller().is_none(), "there is a controller here, so this shows nothing");
        watch();
        assert!(!WATCHING.load(Ordering::Relaxed));
        assert!(picked().is_empty());
        assert!(!badge(Path::new("/Users/example/lease.txt"), HAS));
    }
}
