//! The editor of one entry: its text, its shortcut and a note.

use std::cell::OnceCell;

use fusion_dictionary::{Entry, Kind};
use fusion_phone::keyboard::kind_of;
use fusion_phone::now_ms;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_core_foundation::CGFloat;
use objc2_foundation::{NSArray, NSObjectProtocol};
use objc2_ui_kit::{
    NSLayoutConstraint, NSObjectUIAccessibility, UIBarButtonItem, UIBarButtonSystemItem,
    UIContentSizeCategoryAdjusting, UIFont, UIFontTextStyleBody, UIFontTextStyleFootnote, UILabel,
    UILayoutConstraintAxis, UIStackView, UITextAutocapitalizationType, UITextAutocorrectionType,
    UITextBorderStyle, UITextField, UITextView, UIView, UIViewController,
};
use serde_json::{Map, json};

use crate::draw::{TOUCH, boxed, fill, hint_in};
use crate::list::ask;
use crate::page::{line_up, margins};
use crate::platform::{NO_FOLDER, folder, new_id, ns, set_text_trait};
use crate::theme;

struct Fields {
    text: Retained<UITextView>,
    shortcut: Retained<UITextField>,
    note: Retained<UITextField>,
}

pub struct State {
    /// The entry there was; None: a new one.
    entry: Option<Entry>,
    /// What a new one starts with.
    text: String,
    fields: OnceCell<Fields>,
}

define_class!(
    // SAFETY: UIViewController may be subclassed; its overridden methods call super; Form has no Drop.
    #[unsafe(super(UIViewController))]
    #[thread_kind = MainThreadOnly]
    #[name = "FusionForm"]
    #[ivars = State]
    pub struct Form;

    unsafe impl NSObjectProtocol for Form {}

    impl Form {
        #[unsafe(method(viewWillLayoutSubviews))]
        fn will_lay_out(&self) {
            // SAFETY: the superclass's own method
            let () = unsafe { msg_send![super(self), viewWillLayoutSubviews] };
            let side = line_up(self);
            if let Some(v) = self.view() {
                margins(&v, side);
            }
        }

        #[unsafe(method(viewDidLoad))]
        fn view_did_load(&self) {
            // SAFETY: the superclass's own method
            let () = unsafe { msg_send![super(self), viewDidLoad] };
            self.build();
        }

        #[unsafe(method(savePressed:))]
        fn save_pressed(&self, _sender: Option<&AnyObject>) {
            match self.save() {
                Ok(()) => {
                    if let Some(n) = self.navigationController() {
                        n.popViewControllerAnimated(true);
                    }
                }
                Err(why) => ask(self, "This wasn't saved", &why, Vec::new()),
            }
        }
    }
);

fn label(text: &str, mtm: MainThreadMarker) -> Retained<UILabel> {
    let l = UILabel::new(mtm);
    l.setText(Some(&ns(text)));
    l.setNumberOfLines(0);
    l.setAdjustsFontForContentSizeCategory(true);
    // SAFETY: a constant of UIKit's, and a font and a color, which a label may have
    unsafe {
        l.setFont(Some(&UIFont::preferredFontForTextStyle(
            UIFontTextStyleFootnote,
        )));
        l.setTextColor(Some(&theme::quiet()));
    }
    l
}

/// A box around what's typed in, tall enough for a finger.
pub fn framed(inside: &UIView, across: CGFloat, down: CGFloat) -> Retained<UIView> {
    let v = UIView::new(inside.mtm());
    let inner = boxed(&theme::edge(), 1.0, 12.0, &v);
    fill(&inner, inside, across, down);
    v.heightAnchor()
        .constraintGreaterThanOrEqualToConstant(TOUCH)
        .setActive(true);
    v
}

pub fn field(value: &str, hint: &str, name: &str, mtm: MainThreadMarker) -> Retained<UITextField> {
    let f = UITextField::new(mtm);
    f.setText(Some(&ns(value)));
    hint_in(&f, hint);
    f.setBorderStyle(UITextBorderStyle::None);
    f.setAdjustsFontForContentSizeCategory(true);
    // SAFETY: a constant of UIKit's
    f.setFont(Some(&UIFont::preferredFontForTextStyle(unsafe {
        UIFontTextStyleBody
    })));
    f.setAccessibilityLabel(Some(&ns(name)), mtm);
    f
}

impl Form {
    pub fn new(entry: Option<Entry>, text: &str, mtm: MainThreadMarker) -> Retained<Form> {
        let title = if entry.is_some() { "Edit" } else { "New entry" };
        let this = Form::alloc(mtm).set_ivars(State {
            entry,
            text: text.into(),
            fields: OnceCell::new(),
        });
        // SAFETY: UIViewController's plain initializer
        let this: Retained<Form> = unsafe { msg_send![super(this), init] };
        this.setTitle(Some(&ns(title)));
        this
    }

    fn build(&self) {
        let mtm = self.mtm();
        let Some(view) = self.view() else { return };
        view.setBackgroundColor(Some(&theme::page()));
        let state = self.ivars();
        let e = state.entry.clone().unwrap_or_else(|| Entry {
            text: state.text.clone(),
            ..Entry::default()
        });
        let text = UITextView::new(mtm);
        text.setText(Some(&ns(&e.text)));
        text.setAdjustsFontForContentSizeCategory(true);
        // SAFETY: a constant of UIKit's
        text.setFont(Some(&UIFont::preferredFontForTextStyle(unsafe {
            UIFontTextStyleBody
        })));
        text.setBackgroundColor(Some(&theme::surface()));
        text.setAccessibilityLabel(Some(&ns("Word or text")), mtm);
        let shortcut = field(&e.shortcut, ";addr", "Shortcut", mtm);
        for (name, to) in [
            (
                sel!(setAutocapitalizationType:),
                UITextAutocapitalizationType::None.0,
            ),
            (sel!(setAutocorrectionType:), UITextAutocorrectionType::No.0),
        ] {
            set_text_trait(&shortcut, name, to);
        }
        let note = field(&e.note, "Optional", "Note", mtm);
        let stack = UIStackView::new(mtm);
        stack.setAxis(UILayoutConstraintAxis::Vertical);
        stack.setSpacing(8.0);
        stack.setTranslatesAutoresizingMaskIntoConstraints(false);
        let add = |v: &UIView| stack.addArrangedSubview(v);
        add(&label("Word or text", mtm));
        add(&framed(&text, 8.0, 4.0));
        add(&label(
            "Shortcut. Type it with the Fusion keyboard, then a space, and the text takes its place.",
            mtm,
        ));
        add(&framed(&shortcut, 13.0, 2.0));
        add(&label("Note. The keyboard finds the entry by it too.", mtm));
        add(&framed(&note, 13.0, 2.0));
        view.addSubview(&stack);
        let room = view.safeAreaLayoutGuide();
        let margins = view.layoutMarginsGuide();
        const GAP: CGFloat = 16.0;
        const TALL: CGFloat = 180.0;
        NSLayoutConstraint::activateConstraints(
            &NSArray::from_retained_slice(&[
                stack
                    .topAnchor()
                    .constraintEqualToAnchor_constant(&room.topAnchor(), GAP),
                stack
                    .leadingAnchor()
                    .constraintEqualToAnchor(&margins.leadingAnchor()),
                stack
                    .trailingAnchor()
                    .constraintEqualToAnchor(&margins.trailingAnchor()),
                text.heightAnchor().constraintEqualToConstant(TALL),
            ]),
            mtm,
        );
        // SAFETY: Form has savePressed:, which takes the sender
        let save = unsafe {
            UIBarButtonItem::initWithBarButtonSystemItem_target_action(
                UIBarButtonItem::alloc(mtm),
                UIBarButtonSystemItem::Save,
                Some(self),
                Some(sel!(savePressed:)),
            )
        };
        self.navigationItem().setRightBarButtonItem(Some(&save));
        let _ = state.fields.set(Fields {
            text,
            shortcut,
            note,
        });
    }

    fn save(&self) -> Result<(), String> {
        let state = self.ivars();
        let f = state.fields.get().ok_or("the form isn't open")?;
        let of = |f: &UITextField| f.text().map(|t| t.to_string()).unwrap_or_default();
        let text = f.text.text().to_string();
        let (shortcut, note) = (of(&f.shortcut), of(&f.note));
        let kind = kind_of(text.trim());
        folder().ok_or(NO_FOLDER)?.dictionary(|s| {
            match &state.entry {
                Some(e) => {
                    let mut change = Map::new();
                    change.insert("text".into(), json!(text));
                    change.insert("shortcut".into(), json!(shortcut));
                    change.insert("note".into(), json!(note));
                    // a word that grew into a text is kept with its lines
                    if e.kind == Kind::Word && kind == Kind::Snippet {
                        change.insert("kind".into(), json!(kind));
                    }
                    s.edit(&e.id, &change, now_ms()).map(|_| ())
                }
                None => s
                    .add(Entry {
                        shortcut,
                        note,
                        ..Entry::new(&new_id(), kind, &text, now_ms())
                    })
                    .map(|_| ()),
            }
            .map_err(|e| e.to_string())
        })
    }
}
