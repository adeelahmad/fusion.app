//! Only in the simulator: what `rust/tools/ios_screens.py` starts the app with, so each screen can be opened and
//! photographed without a hand on it. Not in the app a device gets (`target_abi = "sim"` keeps it out).

use std::env::var;
use std::ffi::{CStr, CString};

use fusion_phone::page::{Act, Go, Who};
use fusion_phone::store::Secrets;
use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2_core_foundation::CGPoint;
use objc2_ui_kit::{
    UIKeyInput, UINavigationController, UIScrollView, UISplitViewController,
    UISplitViewControllerColumn, UITabBarController, UITextField, UIView, UIViewController,
};

use crate::list::{List, Screen};
use crate::page::PageView;
use crate::platform::{Keychain, background, folder};
use crate::screens::Dictionary;

/// Pair with the Fusion named (`FUSION_ACCOUNT`, as the phone keeps it, and `FUSION_TOKEN`).
pub fn prepare() {
    let (Ok(account), Ok(token)) = (var("FUSION_ACCOUNT"), var("FUSION_TOKEN")) else {
        return;
    };
    let done = serde_json::from_str(&account)
        .map_err(|e| e.to_string())
        .and_then(|a| folder().ok_or("no shared folder")?.joined(&a))
        .and_then(|()| Keychain.set_token(Some(&token)));
    if let Err(why) = done {
        eprintln!("fusion: not paired: {why}");
    }
}

/// Which tab a screen is under, and whether it's the tab's own first screen.
fn tab_of(go: &Go) -> (usize, bool) {
    match go {
        Go::Home => (0, true),
        Go::Library { tab, with, .. } => (1, tab == "all" && with.is_empty()),
        Go::Item { .. } => (1, false),
        Go::Capture => (2, true),
        Go::People { which, .. } => (3, *which == Who::Everyone),
        Go::Person { .. } => (3, false),
        Go::More => (4, true),
        Go::Review
        | Go::Games
        | Go::Game { .. }
        | Go::ReviewOf { .. }
        | Go::Place { .. }
        | Go::Ideas
        | Go::Writing
        | Go::Fields { .. }
        | Go::Clips { .. }
        | Go::Alerts
        | Go::Dictionary
        | Go::SetUp
        | Go::Copy => (4, false),
        _ => (0, false),
    }
}

fn shown(tabs: &UITabBarController) -> Option<Retained<UINavigationController>> {
    // SAFETY: the controller shown is a tab's own
    let top = unsafe { tabs.selectedViewController() }?;
    match top.downcast::<UINavigationController>() {
        Ok(n) => Some(n),
        Err(top) => top
            .downcast::<UISplitViewController>()
            .ok()?
            .viewControllerForColumn(UISplitViewControllerColumn::Primary)?
            .downcast()
            .ok(),
    }
}

fn find<T: objc2::DowncastTarget>(v: &UIView, ok: &dyn Fn(&T) -> bool) -> Option<Retained<T>> {
    if let Some(t) = v.downcast_ref::<T>()
        && ok(t)
    {
        return Some(objc2::Message::retain(t));
    }
    v.subviews().iter().find_map(|s| find(&s, ok))
}

/// `work` after this many seconds.
fn after(
    seconds: f32,
    tabs: &UITabBarController,
    work: impl FnOnce(&UITabBarController) + 'static,
) {
    let tabs = objc2::Message::retain(tabs);
    background(
        tabs.mtm(),
        move || std::thread::sleep(std::time::Duration::from_secs_f32(seconds)),
        move |(), _| work(&tabs),
    );
}

/// Record a made-up screen for `FUSION_REHEARSE` seconds, and say so.
fn rehearse() {
    if let Some(length) = var("FUSION_REHEARSE").ok().and_then(|s| s.parse().ok()) {
        std::thread::spawn(move || match crate::cast::rehearse(length) {
            Ok(()) => eprintln!("fusion: rehearsed"),
            Err(why) => eprintln!("fusion: not rehearsed: {why}"),
        });
    }
}

/// Ask each line of `FUSION_QUICK` (a question as JSON) as Siri does, and print the answers.
fn ask() {
    let Ok(questions) = var("FUSION_QUICK") else {
        return;
    };
    std::thread::spawn(move || {
        for q in questions.lines().filter_map(|q| CString::new(q).ok()) {
            // SAFETY: a C string that outlives the call; the answer is read, then given back once
            unsafe {
                let said = crate::quick::fusion_quick(q.as_ptr());
                eprintln!("fusion: {}", CStr::from_ptr(said).to_string_lossy());
                crate::quick::fusion_free(said);
            }
        }
    });
}

/// Open `FUSION_OPEN` (a screen as JSON), then press `FUSION_DO`, type `FUSION_TYPE` and scroll by `FUSION_SCROLL`.
/// `FUSION_LINK` is followed as another app's link, `FUSION_AFTER` seconds after the start (0: the link started the
/// app); `FUSION_SHOW` is what Siri opens ("": record).
pub fn open(tabs: &UITabBarController) {
    rehearse();
    ask();
    if let Ok(link) = var("FUSION_SHOW") {
        crate::app::show((!link.is_empty()).then_some(link));
    }
    if let Ok(link) = var("FUSION_LINK") {
        let wait = var("FUSION_AFTER").ok().and_then(|s| s.parse().ok());
        after(wait.unwrap_or(0.0), tabs, move |_| {
            crate::app::follow(&link);
        });
    }
    if let Some(go) = var("FUSION_OPEN")
        .ok()
        .and_then(|g| serde_json::from_str::<Go>(&g).ok())
    {
        let (tab, first) = tab_of(&go);
        tabs.setSelectedIndex(tab);
        after(0.5, tabs, move |tabs| {
            let page = shown(tabs).and_then(|n| n.topViewController());
            if let Some(p) = page.as_deref().and_then(|p| p.downcast_ref::<PageView>())
                && !first
            {
                p.act(&Act::Open(go));
            }
        });
    }
    after(3.0, tabs, |tabs| {
        let top: Option<Retained<UIViewController>> =
            shown(tabs).and_then(|n| n.topViewController());
        let Some(top) = top else { return };
        if let Some(p) = top.downcast_ref::<PageView>() {
            // (what a tap does, as JSON: `"Record"`, `{"Hear": …}`)
            if let Some(act) = var("FUSION_DO")
                .ok()
                .and_then(|a| serde_json::from_str::<Act>(&a).ok())
            {
                p.act(&act);
            }
        }
        if let Some(l) = top.downcast_ref::<List>()
            && var("FUSION_DO").as_deref() == Ok("add")
        {
            return Dictionary::default().add(l);
        }
        let Some(view) = top.view() else { return };
        if let Ok(words) = var("FUSION_TYPE")
            && let Some(f) = find::<UITextField>(&view, &|_| true)
        {
            f.becomeFirstResponder();
            f.insertText(&crate::platform::ns(&words));
        }
        if let Some(by) = var("FUSION_SCROLL")
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
            && let Some(s) =
                find::<UIScrollView>(&view, &|s| s.contentSize().height > s.bounds().size.height)
        {
            let most =
                s.contentSize().height - s.bounds().size.height + s.adjustedContentInset().bottom;
            // (animated: the title follows a scroll that moves, as a finger's does)
            s.setContentOffset_animated(CGPoint::new(0.0, by.min(most)), true);
        }
    });
}
