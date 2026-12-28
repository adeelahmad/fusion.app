//! Search in Fusion: words selected in any app, or a file there, looked up in the owner's Fusion without leaving that
//! app. Words open the app's own results; a file that Fusion has opens at its page. Nothing is added or kept.

use std::cell::OnceCell;
use std::path::Path;
use std::sync::mpsc;

use fusion_phone::client::Problem;
use fusion_phone::page::Go;
use fusion_phone::sent;
use objc2::rc::{Retained, Weak};
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_foundation::{NSArray, NSExtensionContext, NSObjectProtocol, NSString};
use objc2_ui_kit::{
    NSLayoutConstraint, NSTextAlignment, UIBarButtonItem, UIBarButtonSystemItem, UILabel,
    UINavigationController, UIViewController,
};

use crate::draw::{doing, fill, label};
use crate::page::PageView;
use crate::platform::{background, ns, with_fusion};
use crate::share::{Given, read, things};
use crate::theme;

/// Longer than this isn't something to search for: its beginning is.
const LONGEST: usize = 200;

#[derive(Default)]
pub struct Shown {
    says: OnceCell<Retained<UILabel>>,
    nav: OnceCell<Retained<UINavigationController>>,
}

define_class!(
    // SAFETY: UIViewController may be subclassed; its overridden method calls super; FusionLook has no Drop.
    #[unsafe(super(UIViewController))]
    #[thread_kind = MainThreadOnly]
    #[name = "FusionLook"]
    #[ivars = Shown]
    pub struct FusionLook;

    unsafe impl NSObjectProtocol for FusionLook {}

    impl FusionLook {
        // (iOS makes it with this one)
        #[unsafe(method_id(initWithNibName:bundle:))]
        fn init(
            this: objc2::rc::Allocated<Self>,
            nib: Option<&NSString>,
            bundle: Option<&AnyObject>,
        ) -> Retained<Self> {
            let this = this.set_ivars(Shown::default());
            // SAFETY: UIViewController's own initializer, given what iOS gave
            unsafe { msg_send![super(this), initWithNibName: nib, bundle: bundle] }
        }

        #[unsafe(method(viewDidLoad))]
        fn view_did_load(&self) {
            // SAFETY: the superclass's own method
            let () = unsafe { msg_send![super(self), viewDidLoad] };
            self.build();
            self.look();
        }
    }
);

/// What to show: a screen, or why there's none.
type Found = Result<Go, String>;

fn about(at: &Path) -> Result<Given, String> {
    sent::mine(at).map(Given::Is)
}

/// Blocking.
fn find(given: Result<Given, String>) -> Found {
    match given? {
        Given::Words(t) | Given::Web(t) | Given::Page(t, _) => {
            let one: String = t.split_whitespace().collect::<Vec<_>>().join(" ");
            let words: String = one.chars().take(LONGEST).collect();
            if words.is_empty() {
                return Err("There are no words in it to search for.".into());
            }
            Ok(Go::results(&words))
        }
        Given::Is(m) => match with_fusion(|c, _| sent::known(c, &m)) {
            Ok(Some((id, name))) if id.is_empty() => Err(format!(
                "Fusion has {name}, and is still reading it. Try again in a few minutes."
            )),
            Ok(Some((id, name))) => Ok(Go::Item { id, name }),
            Ok(None) => Err(format!(
                "Fusion doesn't have {} yet. To send it, share it and choose Fusion.",
                m.name
            )),
            Err(Problem::Unpaired) => {
                Err("Open Fusion on this device and pair it with your computer first.".into())
            }
            Err(e) => Err(e.to_string()),
        },
        Given::Kept(_) => Err("There's nothing in it to search for.".into()),
    }
}

impl FusionLook {
    fn build(&self) {
        let mtm = self.mtm();
        let Some(view) = self.view() else { return };
        view.setBackgroundColor(Some(&theme::page()));
        let first = UIViewController::new(mtm);
        let says = label(
            "Looking in Fusion…",
            &theme::font(17.0, theme::REGULAR),
            &theme::quiet(),
            mtm,
        );
        says.setTextAlignment(NSTextAlignment::Center);
        says.setTranslatesAutoresizingMaskIntoConstraints(false);
        if let Some(v) = first.view() {
            v.setBackgroundColor(Some(&theme::page()));
            v.addSubview(&says);
            let room = v.safeAreaLayoutGuide();
            const EDGE: f64 = 24.0;
            NSLayoutConstraint::activateConstraints(
                &NSArray::from_retained_slice(&[
                    says.centerYAnchor()
                        .constraintEqualToAnchor(&room.centerYAnchor()),
                    says.leadingAnchor()
                        .constraintEqualToAnchor_constant(&room.leadingAnchor(), EDGE),
                    says.trailingAnchor()
                        .constraintEqualToAnchor_constant(&room.trailingAnchor(), -EDGE),
                ]),
                mtm,
            );
        }
        first.setTitle(Some(&ns("Fusion")));
        first
            .navigationItem()
            .setLeftBarButtonItem(Some(&self.done()));
        let nav = UINavigationController::initWithRootViewController(
            UINavigationController::alloc(mtm),
            &first,
        );
        nav.navigationBar().setPrefersLargeTitles(true);
        self.addChildViewController(&nav);
        if let Some(inner) = nav.view() {
            fill(&view, &inner, 0.0, 0.0);
        }
        nav.didMoveToParentViewController(Some(self));
        let t = self.ivars();
        let _ = (t.says.set(says), t.nav.set(nav));
    }

    /// Back to the app this lies over.
    fn done(&self) -> Retained<UIBarButtonItem> {
        let mtm = self.mtm();
        let to = Weak::new(self);
        UIBarButtonItem::initWithBarButtonSystemItem_primaryAction(
            UIBarButtonItem::alloc(mtm),
            UIBarButtonSystemItem::Done,
            Some(&doing(mtm, move || {
                if let Some(s) = to.load() {
                    s.close();
                }
            })),
        )
    }

    fn context(&self) -> Option<Retained<NSExtensionContext>> {
        // SAFETY: UIViewController's own property
        unsafe { msg_send![self, extensionContext] }
    }

    fn close(&self) {
        if let Some(c) = self.context() {
            // SAFETY: nothing is given back, so nothing of a wrong type
            unsafe { c.completeRequestReturningItems_completionHandler(None, None) };
        }
    }

    fn look(&self) {
        let (tx, rx) = mpsc::channel();
        // (one is looked for: the first)
        if let Some(p) = self.context().iter().flat_map(|c| things(c)).next() {
            read(&p, tx, about);
        } else {
            drop(tx);
        }
        let to = Weak::new(self);
        background(
            self.mtm(),
            move || {
                let given = rx.recv();
                find(
                    given.unwrap_or_else(|_| {
                        Err("The other app gave nothing to search for.".into())
                    }),
                )
            },
            move |found, mtm| {
                let Some(s) = to.load() else { return };
                let state = s.ivars();
                match found {
                    Err(why) => {
                        if let Some(l) = state.says.get() {
                            l.setText(Some(&ns(&why)));
                        }
                    }
                    Ok(go) => {
                        let Some(nav) = state.nav.get() else { return };
                        let page = PageView::new(go, mtm);
                        page.closes_with(s.done());
                        nav.setViewControllers_animated(
                            &NSArray::from_retained_slice(&[Retained::into_super(page)]),
                            false,
                        );
                    }
                }
            },
        );
    }
}
