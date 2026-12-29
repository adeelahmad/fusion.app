//! What Fusion shows on this device outside its own screens (ADR-187): notices it makes itself (a free Apple account has
//! none from a server), the device's own search, a page to go on with on another device, and the widgets' few lines.
//! What each holds is `fusion_phone::outside`; this only gives it to iOS. Swift has the widgets, the Focus filter and the
//! device's own AI (`app/Outside.swift`): Apple offers those to Swift alone.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use block2::{DynBlock, RcBlock};
use fusion_phone::client::Problem;
use fusion_phone::outside::{self, Due, Entry, Looked, Notice, Outside};
use fusion_phone::page::Go;
use fusion_phone::quick::Quick;
use fusion_phone::{apart, links, now_ms};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, Bool, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker, class, define_class, msg_send};
use objc2_core_spotlight::{CSSearchableIndex, CSSearchableItem, CSSearchableItemAttributeSet};
use objc2_foundation::{
    NSArray, NSBundle, NSDate, NSDateComponents, NSDictionary, NSError, NSObject, NSObjectProtocol,
    NSSet, NSString, NSURL, NSUserActivity,
};
use objc2_ui_kit::{UIApplication, UIApplicationState, UIViewController};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNCalendarNotificationTrigger, UNMutableNotificationContent,
    UNNotification, UNNotificationAction, UNNotificationActionOptions, UNNotificationCategory,
    UNNotificationCategoryOptions, UNNotificationPresentationOptions, UNNotificationRequest,
    UNNotificationResponse, UNNotificationSound, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};

use crate::platform::{background, clock, folder, in_extension, ns, to_main, with_fusion};
use crate::quick;

/// The hour a to-do's notice comes on its day.
const MORNING: isize = 9;
/// Before each to-do's id in its notice's own.
const DUE: &str = "due-";
/// The notices that may be answered from the lock screen.
const DECIDE: &str = "decide";

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and Notices has no Drop.
    #[unsafe(super(NSObject))]
    #[name = "FusionNotices"]
    struct Notices;

    unsafe impl NSObjectProtocol for Notices {}

    unsafe impl UNUserNotificationCenterDelegate for Notices {
        // (with the app open the page says it already; a to-do's morning is shown. iOS asks this too just after the app
        // is left, when it looks for what's new: that notice is shown, or it never would be)
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn shows(
            &self,
            _center: &UNUserNotificationCenter,
            notice: &UNNotification,
            done: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            let due = notice.request().identifier().to_string().starts_with(DUE);
            let open = MainThreadMarker::new().is_some_and(|mtm| {
                UIApplication::sharedApplication(mtm).applicationState()
                    == UIApplicationState::Active
            });
            done.call((if due || !open {
                UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::List
                    | UNNotificationPresentationOptions::Sound
            } else {
                UNNotificationPresentationOptions::empty()
            },));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn answered(
            &self,
            _center: &UNUserNotificationCenter,
            answer: &UNNotificationResponse,
            done: &DynBlock<dyn Fn()>,
        ) {
            let id = answer.notification().request().identifier().to_string();
            let act = answer.actionIdentifier().to_string();
            let yes = match act.as_str() {
                "yes" => Some(true),
                "no" => Some(false),
                _ => None,
            };
            match (yes, id.strip_prefix(DECIDE).and_then(|n| n.parse().ok())) {
                (Some(yes), Some(id)) => {
                    let decide = move || {
                        let said = quick::answer(&Quick::Decide { id, yes });
                        if !said.ok {
                            show(&Notice {
                                title: "This wasn't answered".into(),
                                body: said.say,
                                decide: None,
                            });
                        }
                    };
                    // (iOS lets the app work on in the background until `done` is called, and calls this on the main
                    // thread, which mustn't wait)
                    if let Some(mtm) = MainThreadMarker::new() {
                        let done = done.copy();
                        return background(mtm, decide, move |(), _| done.call(()));
                    }
                    decide();
                }
                _ => {
                    let to = if id.starts_with(DUE) {
                        "todos"
                    } else {
                        "review"
                    };
                    let link = format!("fusion://x-callback-url/open?screen={to}");
                    to_main(move |_| crate::app::show(Some(link)));
                }
            }
            done.call(());
        }
    }
);

fn center() -> Retained<UNUserNotificationCenter> {
    UNUserNotificationCenter::currentNotificationCenter()
}

/// As the app starts: iOS asks who answers its notices before anything else happens. Only the app has any of this.
pub fn start() {
    // SAFETY: NSObject's init, on a freshly allocated object
    let answers: Retained<Notices> = unsafe { msg_send![Notices::alloc(), init] };
    let c = center();
    c.setDelegate(Some(ProtocolObject::from_ref(&*answers)));
    // (the center holds it weakly, and it's needed for as long as the app runs)
    std::mem::forget(answers);
    let act = |id: &str, title: &str, how| {
        UNNotificationAction::actionWithIdentifier_title_options(&ns(id), &ns(title), how)
    };
    let unlocked = UNNotificationActionOptions::AuthenticationRequired;
    c.setNotificationCategories(&NSSet::from_retained_slice(&[
        UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
            &ns(DECIDE),
            &NSArray::from_retained_slice(&[
                act("yes", "Approve", unlocked),
                act(
                    "no",
                    "Reject",
                    unlocked | UNNotificationActionOptions::Destructive,
                ),
            ]),
            &NSArray::new(),
            UNNotificationCategoryOptions::empty(),
        ),
    ]));
    apart::provide(think);
}

/// Ask to show notices, and turn them on when the person lets it. `done`: whether they did.
pub fn ask(mtm: MainThreadMarker, done: impl FnOnce(bool, MainThreadMarker) + 'static) {
    background(
        mtm,
        || {
            let (tx, rx) = mpsc::channel();
            let told = RcBlock::new(move |yes: Bool, _: *mut NSError| {
                let _ = tx.send(yes.as_bool());
            });
            center().requestAuthorizationWithOptions_completionHandler(
                UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
                &told,
            );
            // (until the person answers iOS's question)
            rx.recv().unwrap_or(false)
        },
        done,
    );
}

fn put(id: &str, title: &str, body: &str, kind: &str, day: Option<&NSDateComponents>) {
    let c = UNMutableNotificationContent::new();
    c.setTitle(&ns(title));
    c.setBody(&ns(body));
    c.setCategoryIdentifier(&ns(kind));
    c.setSound(Some(&UNNotificationSound::defaultSound()));
    let when = day.map(|d| {
        UNCalendarNotificationTrigger::triggerWithDateMatchingComponents_repeats(d, false)
    });
    let r = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &ns(id),
        &c,
        when.as_deref().map(|w| &**w),
    );
    // (refused when the person took notices away in Settings: then there are none)
    center().addNotificationRequest_withCompletionHandler(&r, None);
}

fn show(n: &Notice) {
    let (id, kind) = match n.decide {
        Some(id) => (format!("{DECIDE}{id}"), DECIDE),
        None => ("waiting".into(), ""),
    };
    put(&id, &n.title, &n.body, kind, None);
}

/// The to-dos' and birthdays' mornings, in place of those from the last time.
fn mornings(all: &[Due]) {
    let c = center();
    c.removeAllPendingNotificationRequests();
    for d in all {
        let mut parts = d.day.splitn(3, '-').map(str::parse::<isize>);
        let (Some(Ok(year)), Some(Ok(month)), Some(Ok(day))) =
            (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let at = NSDateComponents::new();
        at.setYear(year);
        at.setMonth(month);
        at.setDay(day);
        at.setHour(MORNING);
        // (a day whose morning has passed has no next one: iOS drops it)
        put(&format!("{DUE}{}", d.id), &d.title, &d.text, "", Some(&at));
    }
}

/// Take away everything of Fusion's outside the app: it isn't paired any more.
pub fn clear() {
    let c = center();
    c.removeAllPendingNotificationRequests();
    c.removeAllDeliveredNotifications();
    empty_search();
    widgets();
}

/// Ask Fusion what's new, and show it outside the app: the widgets, and a notice when there's one to give. Blocking.
pub fn look() -> Result<(), Problem> {
    let Some(f) = folder().filter(|_| !in_extension()) else {
        return Ok(());
    };
    let Looked { notice, due } = with_fusion(|c, a| outside::look(&f, c, a, &clock()))?;
    widgets();
    mornings(&due);
    if let Some(n) = notice {
        show(&n);
    }
    Ok(())
}

/// The device's own search. Only while the screen is unlocked: what it holds is locked with it.
fn search() -> Option<Retained<CSSearchableIndex>> {
    // SAFETY: plain class and instance methods, with a protection class by its constant's own value
    unsafe {
        CSSearchableIndex::isIndexingAvailable().then(|| {
            CSSearchableIndex::initWithName_protectionClass(
                CSSearchableIndex::alloc(),
                &ns("fusion"),
                Some(&ns("NSFileProtectionComplete")),
            )
        })
    }
}

fn item(e: &Entry) -> Option<Retained<CSSearchableItem>> {
    // SAFETY: the attribute set's own initializer and properties, each with its own kind of value
    unsafe {
        let kind: Option<Retained<AnyObject>> =
            msg_send![class!(UTType), typeWithIdentifier: &*ns("public.text")];
        let made: Allocated<CSSearchableItemAttributeSet> =
            msg_send![class!(CSSearchableItemAttributeSet), alloc];
        let set: Retained<CSSearchableItemAttributeSet> =
            msg_send![made, initWithContentType: &*kind?];
        let () = msg_send![&*set, setTitle: &*ns(&e.title)];
        let () = msg_send![&*set, setContentDescription: &*ns(&e.text)];
        if let Some(at) = e.at {
            let () = msg_send![&*set, setContentCreationDate: &*NSDate::dateWithTimeIntervalSince1970(at)];
        }
        Some(
            CSSearchableItem::initWithUniqueIdentifier_domainIdentifier_attributeSet(
                CSSearchableItem::alloc(),
                Some(&ns(&e.link)),
                Some(&ns("library")),
                &set,
            ),
        )
    }
}

pub fn empty_search() {
    if let Some(s) = search() {
        // SAFETY: no block to call back
        unsafe { s.deleteAllSearchableItemsWithCompletionHandler(None) };
    }
}

/// Fill the device's search when it's been a while. One at a time. Blocking.
pub fn fill_search() {
    static FILLING: AtomicBool = AtomicBool::new(false);
    let Some(f) = folder().filter(|f| Outside::of(f).wants_filling(now_ms())) else {
        return;
    };
    if FILLING.swap(true, Ordering::SeqCst) {
        return;
    }
    // (nothing is taken away before what takes its place is here; what's kept from earlier is no news)
    let found = with_fusion(|c, a| {
        if !a.library {
            return Ok(Some(Vec::new()));
        }
        let all = outside::entries(c)?;
        Ok(c.old().is_none().then_some(all))
    });
    if let (Ok(Some(all)), Some(s)) = (found, search()) {
        let items: Vec<_> = all.iter().filter_map(item).collect();
        // SAFETY: no blocks to call back; the index does one after the other
        unsafe {
            s.deleteAllSearchableItemsWithCompletionHandler(None);
            s.indexSearchableItems_completionHandler(&NSArray::from_retained_slice(&items), None);
        }
        // (switched off meanwhile: it goes again)
        if !Outside::of(&f).search {
            empty_search();
        }
        let _ = Outside::change(&f, |o| o.filled = now_ms());
    }
    FILLING.store(false, Ordering::SeqCst);
}

/// The activity's name: this app's own, as in its Info.plist (`NSUserActivityTypes`).
fn activity() -> Option<String> {
    Some(format!(
        "{}.page",
        NSBundle::mainBundle().bundleIdentifier()?
    ))
}

/// This screen may be gone on with on the person's other devices: in Fusion on an iPad or iPhone, in the browser on a
/// Mac when Fusion can be reached from the web.
pub fn going_on(on: &UIViewController, go: &Go) {
    let page = outside::web_page(go).filter(|_| !in_extension());
    let (Some(path), Some(kind), Some(account)) =
        (page, activity(), folder().and_then(|f| f.account()))
    else {
        return on.setUserActivity(None);
    };
    let a = NSUserActivity::initWithActivityType(NSUserActivity::alloc(), &ns(&kind));
    let title = match fusion_phone::screens::title(go) {
        "" => "Fusion",
        t => t,
    };
    a.setTitle(Some(&ns(title)));
    let what = ns(&serde_json::to_string(go).unwrap_or_default());
    let info = NSDictionary::from_slices(&[&*ns("go")], &[&*what]);
    // SAFETY: words under a word, which an activity may carry
    unsafe {
        let () = msg_send![&*a, setUserInfo: &*info];
    }
    a.setRequiredUserInfoKeys(Some(&NSSet::from_retained_slice(&[ns("go")])));
    if !account.web.is_empty() {
        a.setWebpageURL(NSURL::URLWithString(&ns(&format!("{}{path}", account.web))).as_deref());
    }
    a.setEligibleForHandoff(true);
    // (Fusion fills the device's search itself, and only while its switch is on)
    a.setEligibleForSearch(false);
    on.setUserActivity(Some(&a));
    a.becomeCurrent();
}

/// The screen that something outside the app goes on with: one of the person's other devices, or the device's search.
pub fn went_on(a: &NSUserActivity) -> Option<Go> {
    let info = a.userInfo()?;
    let word = |k: &str| -> Option<String> {
        // SAFETY: a dictionary's own method; what's under the key may be of any kind
        let v: Option<Retained<AnyObject>> = unsafe { msg_send![&*info, objectForKey: &*ns(k)] };
        Some(v?.downcast::<NSString>().ok()?.to_string())
    };
    if a.activityType().to_string() == "com.apple.corespotlightitem" {
        let link = word("kCSSearchableItemActivityIdentifier")?;
        return match links::parse(&link) {
            Ok(links::Link::Open(go)) => Some(go),
            _ => None,
        };
    }
    serde_json::from_str(&word("go")?).ok()
}

/// What Swift has (`FusionOutside` in app/Outside.swift). None: this is one of the extensions.
fn swift() -> Option<&'static AnyClass> {
    AnyClass::get(c"FusionOutside")
}

/// The widgets' lines changed.
fn widgets() {
    if let Some(c) = swift() {
        // SAFETY: the class's own method, which takes nothing and may be called from any thread
        unsafe {
            let () = msg_send![c, reload];
        }
    }
}

/// Whether this device has an AI of its own that's ready.
pub fn has_mind() -> bool {
    swift().is_some_and(|c| {
        // SAFETY: the class's own method, which takes nothing
        let has: Bool = unsafe { msg_send![c, hasMind] };
        has.as_bool()
    })
}

/// Ask the device's own AI. Blocking: never on the main thread.
fn think(told: &str) -> Option<String> {
    if !Outside::of(&folder()?).mind {
        return None;
    }
    let c = swift()?;
    let (tx, rx) = mpsc::channel();
    let done = RcBlock::new(move |said: *mut NSString| {
        // SAFETY: Swift passes a string or null, alive for the length of this call
        let _ = tx.send(unsafe { said.as_ref() }.map(ToString::to_string));
    });
    // SAFETY: the class's own method; it calls the block once, from any thread, and the block holds only a sender
    unsafe {
        let () = msg_send![c, think: &*ns(told), done: &*done];
    }
    // (Siri waits about 30 seconds)
    rx.recv_timeout(Duration::from_secs(20)).ok()?
}

/// A Focus wants Fusion quiet, or doesn't any more (`QuietInFocus` in app/Outside.swift). From any thread.
#[unsafe(no_mangle)]
pub extern "C" fn fusion_quiet(on: bool) {
    if let Some(f) = folder() {
        let _ = Outside::change(&f, |o| o.quiet = on);
    }
}

/// Ask Fusion what's new, soon.
pub fn look_soon() {
    std::thread::spawn(|| {
        let _ = look();
    });
}

/// Siri, a widget, a notice or the Watch did this: the widgets and the notices are to show it too.
pub fn changed(q: &Quick) {
    if let (Quick::Tick { id, yes: true }, Some(f)) = (q, folder()) {
        // (at once, also when it waits for the computer)
        let _ = outside::ticked(&f, *id);
        widgets();
    }
    if matches!(
        q,
        Quick::Todo { .. } | Quick::Tick { .. } | Quick::Decide { .. }
    ) {
        look_soon();
    }
}
