//! A question answered with a few words, on a sheet with its field at the top. Not UIKit's alert: iOS 26 leaves an
//! alert under a tall keyboard that isn't Apple's, and Fusion's own is one.

use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Weak;
use objc2::{MainThreadOnly, sel};
use objc2_foundation::NSArray;
use objc2_ui_kit::{
    NSLayoutConstraint, UIBarButtonItem, UIControlEvents, UIKeyboardType, UINavigationController,
    UIReturnKeyType, UITextAutocapitalizationType, UIViewController,
};

use crate::draw::doing;
use crate::form::{field, framed};
use crate::platform::{ns, set_text_trait};
use crate::theme;

/// Ask for a few words; `then` gets them, unless there are none.
pub fn question(
    on: &UIViewController,
    title: &str,
    hint: &str,
    text: &str,
    go: &str,
    address: bool,
    then: impl Fn(String) + 'static,
) {
    let mtm = on.mtm();
    let sheet = UIViewController::new(mtm);
    let Some(view) = sheet.view() else { return };
    view.setBackgroundColor(Some(&theme::page()));
    sheet.setTitle(Some(&ns(title)));
    let f = field(text, hint, title, mtm);
    if address {
        set_text_trait(&f, sel!(setKeyboardType:), UIKeyboardType::URL.0);
        let as_typed = UITextAutocapitalizationType::None.0;
        set_text_trait(&f, sel!(setAutocapitalizationType:), as_typed);
    }
    set_text_trait(&f, sel!(setReturnKeyType:), UIReturnKeyType::Done.0);

    let (from, text) = (Weak::new(&*sheet), Weak::new(&*f));
    let answer = Rc::new(move || {
        let words = text.load().and_then(|f| f.text());
        let words = words.map(|t| t.to_string()).unwrap_or_default();
        if words.trim().is_empty() {
            return;
        }
        if let Some(s) = from.load() {
            s.dismissViewControllerAnimated_completion(true, None);
        }
        then(words.trim().to_string());
    });
    let from = Weak::new(&*sheet);
    let cancel = doing(mtm, move || {
        if let Some(s) = from.load() {
            s.dismissViewControllerAnimated_completion(true, None);
        }
    });
    cancel.setTitle(&ns("Cancel"));
    let by_key = answer.clone();
    f.addAction_forControlEvents(
        &doing(mtm, move || by_key()),
        UIControlEvents::EditingDidEndOnExit,
    );
    let by_button = doing(mtm, move || answer());
    by_button.setTitle(&ns(go));
    let nav = sheet.navigationItem();
    nav.setLeftBarButtonItem(Some(&UIBarButtonItem::initWithPrimaryAction(
        UIBarButtonItem::alloc(mtm),
        Some(&cancel),
    )));
    nav.setRightBarButtonItem(Some(&UIBarButtonItem::initWithPrimaryAction(
        UIBarButtonItem::alloc(mtm),
        Some(&by_button),
    )));

    let edged = framed(&f, 13.0, 2.0);
    edged.setTranslatesAutoresizingMaskIntoConstraints(false);
    view.addSubview(&edged);
    let room = view.safeAreaLayoutGuide();
    const GAP: f64 = 16.0;
    NSLayoutConstraint::activateConstraints(
        &NSArray::from_retained_slice(&[
            edged
                .topAnchor()
                .constraintEqualToAnchor_constant(&room.topAnchor(), GAP),
            edged
                .leadingAnchor()
                .constraintEqualToAnchor_constant(&room.leadingAnchor(), GAP),
            edged
                .trailingAnchor()
                .constraintEqualToAnchor_constant(&room.trailingAnchor(), -GAP),
        ]),
        mtm,
    );
    let shown = Weak::new(&*f);
    let ready = RcBlock::new(move || {
        if let Some(f) = shown.load() {
            f.becomeFirstResponder();
        }
    });
    let all = UINavigationController::initWithRootViewController(
        UINavigationController::alloc(mtm),
        &sheet,
    );
    on.presentViewController_animated_completion(&all, true, Some(&ready));
}
