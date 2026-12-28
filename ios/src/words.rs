//! A sheet to write more than a few words in: a line to correct, a note.

use std::cell::OnceCell;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_foundation::{NSArray, NSObjectProtocol};
use objc2_ui_kit::{
    NSLayoutConstraint, NSObjectUIAccessibility, UIBarButtonItem, UIBarButtonSystemItem,
    UIContentSizeCategoryAdjusting, UINavigationController, UITextView, UIView, UIViewController,
};

use crate::draw::{boxed, fill};
use crate::platform::ns;
use crate::theme;

pub struct State {
    text: String,
    hint: String,
    then: Box<dyn Fn(String)>,
    field: OnceCell<Retained<UITextView>>,
}

define_class!(
    // SAFETY: UIViewController may be subclassed; its overridden methods call super; Words has no Drop.
    #[unsafe(super(UIViewController))]
    #[thread_kind = MainThreadOnly]
    #[name = "FusionWords"]
    #[ivars = State]
    pub struct Words;

    unsafe impl NSObjectProtocol for Words {}

    impl Words {
        #[unsafe(method(viewDidLoad))]
        fn view_did_load(&self) {
            // SAFETY: the superclass's own method
            let () = unsafe { msg_send![super(self), viewDidLoad] };
            self.build();
        }

        #[unsafe(method(viewDidAppear:))]
        fn view_did_appear(&self, animated: bool) {
            // SAFETY: the superclass's own method, with its argument
            let () = unsafe { msg_send![super(self), viewDidAppear: animated] };
            if let Some(f) = self.ivars().field.get() {
                f.becomeFirstResponder();
            }
        }

        #[unsafe(method(savePressed:))]
        fn save_pressed(&self, _sender: Option<&AnyObject>) {
            let state = self.ivars();
            let text = state
                .field
                .get()
                .map(|f| f.text().to_string())
                .unwrap_or_default();
            self.dismissViewControllerAnimated_completion(true, None);
            // (nothing written, or nothing changed: nothing to save)
            if !text.trim().is_empty() && text.trim() != state.text.trim() {
                (state.then)(text.trim().to_string());
            }
        }

        #[unsafe(method(cancelPressed:))]
        fn cancel_pressed(&self, _sender: Option<&AnyObject>) {
            self.dismissViewControllerAnimated_completion(true, None);
        }
    }
);

impl Words {
    fn build(&self) {
        let mtm = self.mtm();
        let Some(view) = self.view() else { return };
        view.setBackgroundColor(Some(&theme::page()));
        let state = self.ivars();
        let f = UITextView::new(mtm);
        f.setText(Some(&ns(&state.text)));
        f.setFont(Some(&theme::font(17.0, theme::REGULAR)));
        f.setTextColor(Some(&theme::ink()));
        f.setAdjustsFontForContentSizeCategory(true);
        f.setBackgroundColor(Some(&theme::surface()));
        f.setAccessibilityLabel(Some(&ns(&state.hint)), mtm);
        let around = UIView::new(mtm);
        let inner = boxed(&theme::edge(), 1.0, 12.0, &around);
        fill(&inner, &f, 8.0, 4.0);
        around.setTranslatesAutoresizingMaskIntoConstraints(false);
        view.addSubview(&around);
        let room = view.safeAreaLayoutGuide();
        const GAP: f64 = 16.0;
        NSLayoutConstraint::activateConstraints(
            &NSArray::from_retained_slice(&[
                around
                    .topAnchor()
                    .constraintEqualToAnchor_constant(&room.topAnchor(), GAP),
                around
                    .leadingAnchor()
                    .constraintEqualToAnchor_constant(&room.leadingAnchor(), GAP),
                around
                    .trailingAnchor()
                    .constraintEqualToAnchor_constant(&room.trailingAnchor(), -GAP),
                // (above the keyboard, so the last line is in sight as it's written)
                around.bottomAnchor().constraintEqualToAnchor_constant(
                    &view.keyboardLayoutGuide().topAnchor(),
                    -GAP,
                ),
            ]),
            mtm,
        );
        let item = |kind, what| {
            // SAFETY: Words has both methods, which take the sender
            unsafe {
                UIBarButtonItem::initWithBarButtonSystemItem_target_action(
                    UIBarButtonItem::alloc(mtm),
                    kind,
                    Some(self),
                    Some(what),
                )
            }
        };
        let nav = self.navigationItem();
        nav.setRightBarButtonItem(Some(&item(UIBarButtonSystemItem::Save, sel!(savePressed:))));
        nav.setLeftBarButtonItem(Some(&item(
            UIBarButtonSystemItem::Cancel,
            sel!(cancelPressed:),
        )));
        let _ = state.field.set(f);
    }
}

/// Ask for words, starting with `text`.
pub fn write(
    on: &UIViewController,
    title: &str,
    hint: &str,
    text: &str,
    then: impl Fn(String) + 'static,
) {
    let mtm: MainThreadMarker = on.mtm();
    let this = Words::alloc(mtm).set_ivars(State {
        text: text.into(),
        hint: hint.into(),
        then: Box::new(then),
        field: OnceCell::new(),
    });
    // SAFETY: UIViewController's plain initializer
    let this: Retained<Words> = unsafe { msg_send![super(this), init] };
    this.setTitle(Some(&ns(title)));
    let nav = UINavigationController::initWithRootViewController(
        UINavigationController::alloc(mtm),
        &this,
    );
    // (a slip of the finger doesn't lose what was written)
    nav.setModalInPresentation(true);
    on.presentViewController_animated_completion(&nav, true, None);
}
