//! Sending goes on after the app is left: the half minute iOS gives it at once, then in the background when iOS finds a
//! good time, most often while the device charges. Each piece Fusion has isn't sent again (`fusion_phone::outbox`).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use block2::RcBlock;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyObject, Bool};
use objc2::{MainThreadMarker, class, msg_send};
use objc2_foundation::{NSBundle, NSDate, NSString};
use objc2_ui_kit::{UIApplication, UIBackgroundTaskIdentifier};

use fusion_phone::roll::Roll;
use fusion_phone::{changes, outbox};

use crate::capture::send_waiting;
use crate::platform::{background, folder, ns};

/// The soonest iOS may look for what's new, in seconds.
const LOOK_AFTER: f64 = 30.0 * 60.0;

/// The background work's name, as in the app's Info.plist (`BGTaskSchedulerPermittedIdentifiers`).
fn name() -> Option<Retained<NSString>> {
    let id = NSBundle::mainBundle().bundleIdentifier()?;
    Some(ns(&format!("{id}.send")))
}

/// Something waits to be sent, or a screen recording goes on, which may be over before the app is opened again.
fn some_will() -> bool {
    folder().is_some_and(|f| {
        changes::waiting(&f) > 0 || !outbox::waiting(&f).is_empty() || Roll::of(&f).on
    })
}

/// The short look at what's new, as in the app's Info.plist.
fn look_name() -> Option<Retained<NSString>> {
    let id = NSBundle::mainBundle().bundleIdentifier()?;
    Some(ns(&format!("{id}.look")))
}

/// Ask for a short time in the background to see what's new ([`crate::outside`]): iOS picks when, from how often the
/// app is used.
fn plan_look() {
    let Some(name) = look_name().filter(|_| folder().is_some_and(|f| f.account().is_some())) else {
        return;
    };
    // SAFETY: as in `plan`
    unsafe {
        let made: Allocated<AnyObject> = msg_send![class!(BGAppRefreshTaskRequest), alloc];
        let ask: Retained<AnyObject> = msg_send![made, initWithIdentifier: &*name];
        let when = NSDate::dateWithTimeIntervalSinceNow(LOOK_AFTER);
        let () = msg_send![&*ask, setEarliestBeginDate: &*when];
        submit(&ask);
    }
}

/// Say what the background work is. iOS takes this only while the app starts.
pub fn register() {
    if let Some(name) = look_name() {
        work(&name, plan_look, || {
            // (iOS gives one time for each ask)
            plan_look();
            crate::outside::look().is_ok()
        });
    }
    if let Some(name) = name() {
        work(&name, plan, || {
            // (a screen recording may have been ended without a word)
            if let Some(f) = folder() {
                fusion_phone::tape::recover(&f);
            }
            // (this queue is the work's own)
            let sent = send_waiting().is_ok() && crate::roll::turn().is_ok();
            // (new photos come every day)
            if !sent || folder().is_some_and(|f| Roll::of(&f).on) {
                plan();
            }
            sent
        });
    }
}

/// `does` in the background under this name; `again` asks for the next time when iOS ends it early.
fn work(name: &NSString, again: fn(), does: fn() -> bool) {
    let work = RcBlock::new(|task: *mut AnyObject| {
        // SAFETY: iOS passes the work it starts, a BGTask, and it lives until it's said to be over
        let Some(task) = (unsafe { Retained::retain(task) }) else {
            return;
        };
        let over = Arc::new(AtomicBool::new(false));
        let end = {
            let task = task.clone();
            move |sent: bool| {
                if !over.swap(true, Ordering::SeqCst) {
                    // SAFETY: BGTask's own method, which may be called from any thread
                    unsafe {
                        let () = msg_send![&*task, setTaskCompletedWithSuccess: Bool::new(sent)];
                    }
                }
            }
        };
        let stop = end.clone();
        // (its time is up: what's left goes the next time)
        let expired = RcBlock::new(move || {
            again();
            stop(false);
        });
        // SAFETY: BGTask's own property, which copies the block
        unsafe {
            let () = msg_send![&*task, setExpirationHandler: &*expired];
        }
        end(does());
    });
    // SAFETY: BackgroundTasks is linked into the app; no queue: iOS runs the block on one of its own in the background,
    // and it holds nothing of the main thread's
    unsafe {
        let all: Retained<AnyObject> = msg_send![class!(BGTaskScheduler), sharedScheduler];
        let _: bool = msg_send![&*all, registerForTaskWithIdentifier: name,
            usingQueue: None::<&AnyObject>, launchHandler: &*work];
    }
}

/// Ask for a time in the background, when something waits to be sent.
fn plan() {
    let Some(name) = name().filter(|_| some_will()) else {
        return;
    };
    // SAFETY: as in `register`; a refusal (the simulator has no background work) leaves it for the next time the app opens
    unsafe {
        let made: Allocated<AnyObject> = msg_send![class!(BGProcessingTaskRequest), alloc];
        let ask: Retained<AnyObject> = msg_send![made, initWithIdentifier: &*name];
        let () = msg_send![&*ask, setRequiresNetworkConnectivity: true];
        submit(&ask);
    }
}

/// # Safety
/// `ask` is a BGTaskRequest.
unsafe fn submit(ask: &AnyObject) {
    // SAFETY: the scheduler's own methods; a refusal is one more time that's left for later
    unsafe {
        let all: Retained<AnyObject> = msg_send![class!(BGTaskScheduler), sharedScheduler];
        let _: bool = msg_send![&*all, submitTaskRequest: ask,
            error: std::ptr::null_mut::<*mut AnyObject>()];
    }
}

/// The app is left: go on sending for as long as iOS lets it, and see what's new for the widgets and the notices.
pub fn leaving(mtm: MainThreadMarker) {
    plan();
    plan_look();
    if folder().is_none_or(|f| f.account().is_none()) {
        return;
    }
    let app = UIApplication::sharedApplication(mtm);
    let id: Rc<Cell<Option<UIBackgroundTaskIdentifier>>> = Rc::default();
    let end = {
        let id = id.clone();
        move || {
            if let Some(i) = id.take() {
                UIApplication::sharedApplication(mtm).endBackgroundTask(i);
            }
        }
    };
    // (iOS calls it on the main thread)
    let stop = RcBlock::new(end.clone());
    id.set(Some(app.beginBackgroundTaskWithName_expirationHandler(
        Some(&ns("Sending to your Fusion")),
        Some(&stop),
    )));
    background(
        mtm,
        || {
            let _ = send_waiting();
            let _ = crate::roll::turn();
            // (what was changed in the app shows in its widgets)
            let _ = crate::outside::look();
        },
        move |(), _| end(),
    );
}

thread_local! {
    // (the main thread's only)
    static HELD: Cell<Option<UIBackgroundTaskIdentifier>> = const { Cell::new(None) };
}

/// Let the app work on for a moment after it's left, until [`let_go`]; iOS ends it by itself after about half a minute.
pub fn hold(name: &str, mtm: MainThreadMarker) {
    let_go();
    // (iOS calls it on the main thread)
    let stop = RcBlock::new(let_go);
    let app = UIApplication::sharedApplication(mtm);
    HELD.set(Some(app.beginBackgroundTaskWithName_expirationHandler(
        Some(&ns(name)),
        Some(&stop),
    )));
}

pub fn let_go() {
    if let Some(mtm) = MainThreadMarker::new()
        && let Some(id) = HELD.take()
    {
        UIApplication::sharedApplication(mtm).endBackgroundTask(id);
    }
}
