//! Before the whole screen is recorded: what it takes in, who must agree, and iOS's own button that starts it. Only
//! the person can press that one. What records is [`crate::cast`].

use objc2::rc::{Retained, Weak};
use objc2::runtime::AnyClass;
use objc2::{MainThreadOnly, msg_send};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::NSBundle;
use objc2_ui_kit::{
    UIButton, UIControl, UIControlEvents, UIStackViewAlignment, UIView, UIViewController,
};

use crate::draw::{button, label, stack};
use crate::list::ask;
use crate::page::PageView;
use crate::platform::ns;
use crate::sound::{centre, keep_out_of_backups, quiet, show_them};
use crate::theme;

use fusion_phone::tape::CONSENT;

const HOW: &str = "Everything on your screen is recorded, with its sound, until you press the red mark at the top of the screen. Messages that come in are on it too.";
const FILMS: &str = "Protected video, such as films, comes out black, and its sound is left out.";
const WHERE: &str =
    "Turn on Microphone in the next sheet to have your own voice on it. It can't hear phone calls.";

pub fn open(page: &PageView) {
    let mtm = page.mtm();
    let Some(picker) = AnyClass::get(c"RPSystemBroadcastPickerView") else {
        return ask(
            page,
            "This device can't record its screen",
            "iOS doesn't offer it here.",
            Vec::new(),
        );
    };
    keep_out_of_backups();
    let frame = CGRect::new(CGPoint::ZERO, CGSize::new(60.0, 60.0));
    // SAFETY: ReplayKit is linked into the app: the class's own initializer and properties, on the main thread
    let picker: Retained<UIView> = unsafe {
        let p: objc2::rc::Allocated<UIView> = msg_send![picker, alloc];
        let p: Retained<UIView> = msg_send![p, initWithFrame: frame];
        if let Some(id) = NSBundle::mainBundle().bundleIdentifier() {
            let () = msg_send![&*p, setPreferredExtension: &*ns(&format!("{id}.screen"))];
        }
        let () = msg_send![&*p, setShowsMicrophoneButton: true];
        p
    };
    let sheet = UIViewController::new(mtm);
    let Some(view) = sheet.view() else { return };
    view.setBackgroundColor(Some(&theme::page()));
    let s = stack(true, 16.0, mtm);
    s.setAlignment(UIStackViewAlignment::Center);
    s.addArrangedSubview(&label(
        "Record your screen",
        &theme::font(28.0, theme::HEAVY),
        &theme::ink(),
        mtm,
    ));
    for words in [HOW, FILMS, WHERE, CONSENT] {
        s.addArrangedSubview(&quiet(words, 16.0, mtm));
    }
    let to = Weak::new(&*sheet);
    s.addArrangedSubview(&button(
        "Show everyone",
        Some(&theme::chip()),
        &theme::ink(),
        mtm,
        move || {
            if let Some(s) = to.load() {
                show_them(&s);
            }
        },
    ));
    // (iOS's button is a small round one: ours presses it, and its sheet asks before anything starts)
    picker.setHidden(true);
    view.addSubview(&picker);
    let to = Weak::new(&*picker);
    s.addArrangedSubview(&button(
        "Choose Start Broadcast next",
        Some(&theme::main()),
        &theme::white(),
        mtm,
        move || {
            let inner = to.load().and_then(|p| {
                p.subviews()
                    .iter()
                    .find_map(|v| v.downcast::<UIButton>().ok())
            });
            if let Some(b) = inner {
                let b: &UIControl = &b;
                b.sendActionsForControlEvents(UIControlEvents::TouchUpInside);
            }
        },
    ));
    let to = Weak::new(&*sheet);
    s.addArrangedSubview(&button("Close", None, &theme::quiet(), mtm, move || {
        if let Some(s) = to.load() {
            s.dismissViewControllerAnimated_completion(true, None);
        }
    }));
    centre(&view, &s, mtm);
    page.presentViewController_animated_completion(&sheet, true, None);
}
