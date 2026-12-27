//! The app: its five tabs (Home, Library, Capture, People, More), and the pairing link iOS opens it with.

use std::cell::RefCell;

use fusion_phone::page::{Go, Who};
use objc2::rc::{Allocated, Retained, Weak};
use objc2::{ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_foundation::{NSArray, NSObjectProtocol, NSSet, NSString};
use objc2_ui_kit::{
    NSTextAlignment, UIApplication, UIApplicationDelegate, UIDevice, UIImage,
    UINavigationController, UIOpenURLContext, UIResponder, UIScene, UISceneConnectionOptions,
    UISceneDelegate, UISceneSession, UISplitViewController, UISplitViewControllerColumn,
    UISplitViewControllerDisplayMode, UISplitViewControllerStyle, UITabBarController, UITabBarItem,
    UIUserInterfaceIdiom, UIViewController, UIWindow, UIWindowScene, UIWindowSceneDelegate,
};

use crate::capture::send_waiting;
use crate::draw::{fill, label};
use crate::list::List;
use crate::page::PageView;
use crate::platform::{background, ns, sync};
use crate::screens::{SetUp, pair_with};
use crate::theme;

define_class!(
    // SAFETY: UIResponder may be subclassed, and FusionApp has no Drop.
    #[unsafe(super(UIResponder))]
    #[thread_kind = MainThreadOnly]
    #[name = "FusionApp"]
    struct FusionApp;

    unsafe impl NSObjectProtocol for FusionApp {}
    unsafe impl UIApplicationDelegate for FusionApp {}
);

#[derive(Default)]
struct Shown {
    window: RefCell<Option<Retained<UIWindow>>>,
}

define_class!(
    // SAFETY: UIResponder may be subclassed, and FusionScene has no Drop.
    #[unsafe(super(UIResponder))]
    #[thread_kind = MainThreadOnly]
    #[name = "FusionScene"]
    #[ivars = Shown]
    struct FusionScene;

    impl FusionScene {
        #[unsafe(method_id(init))]
        fn init(this: Allocated<Self>) -> Retained<Self> {
            let this = this.set_ivars(Shown::default());
            // SAFETY: UIResponder's plain initializer
            unsafe { msg_send![super(this), init] }
        }
    }

    unsafe impl NSObjectProtocol for FusionScene {}

    unsafe impl UISceneDelegate for FusionScene {
        #[unsafe(method(scene:willConnectToSession:options:))]
        fn connect(&self, scene: &UIScene, _session: &UISceneSession, options: &UISceneConnectionOptions) {
            if let Some(s) = scene.downcast_ref::<UIWindowScene>() {
                self.open(s);
                self.links(&options.URLContexts());
            }
        }

        #[unsafe(method(scene:openURLContexts:))]
        fn opened(&self, _scene: &UIScene, links: &NSSet<UIOpenURLContext>) {
            self.links(links);
        }

        #[unsafe(method(sceneDidBecomeActive:))]
        fn active(&self, _scene: &UIScene) {
            // the keyboard's own words may be new too: in step each time the app is opened
            // and what was added here while the computer was away goes now
            let to = Weak::new(self);
            background(
                self.mtm(),
                || {
                    let _ = sync();
                    let _ = send_waiting();
                },
                move |(), _| {
                    if let Some(s) = to.load() {
                        s.again();
                    }
                },
            );
        }
    }

    unsafe impl UIWindowSceneDelegate for FusionScene {
        #[unsafe(method_id(window))]
        fn window(&self) -> Option<Retained<UIWindow>> {
            self.ivars().window.borrow().clone()
        }

        #[unsafe(method(setWindow:))]
        fn set_window(&self, w: Option<&UIWindow>) {
            self.ivars().window.replace(w.map(objc2::Message::retain));
        }
    }
);

/// The tab More, which holds pairing and setting up.
const MORE: usize = 4;

impl FusionScene {
    fn open(&self, scene: &UIWindowScene) {
        let mtm = self.mtm();
        let window = UIWindow::initWithWindowScene(UIWindow::alloc(mtm), scene);
        // SAFETY: any view may have a tint
        unsafe { window.setTintColor(Some(&theme::accent())) };
        let tabs = UITabBarController::new(mtm);
        tabs.setViewControllers(Some(&NSArray::from_retained_slice(&[
            tab(
                "Home",
                "house",
                stack_of(&PageView::new(Go::Home, mtm), mtm),
            ),
            tab(
                "Library",
                "square.stack",
                beside(Go::library("all"), "Pick something to see it here.", mtm),
            ),
            tab(
                "Capture",
                "plus.circle",
                stack_of(&PageView::new(Go::Capture, mtm), mtm),
            ),
            tab(
                "People",
                "person.2",
                beside(
                    Go::people(Who::Everyone, ""),
                    "Pick someone to see them here.",
                    mtm,
                ),
            ),
            tab(
                "More",
                "ellipsis.circle",
                stack_of(&PageView::new(Go::More, mtm), mtm),
            ),
        ])));
        window.setRootViewController(Some(&tabs));
        window.makeKeyAndVisible();
        self.ivars().window.replace(Some(window));
        let folder = crate::platform::folder();
        if let Some(f) = &folder {
            fusion_phone::outbox::tidy(f);
        }
        if folder.is_none_or(|f| f.account().is_none()) {
            self.set_up();
        }
    }

    fn tabs(&self) -> Option<Retained<UITabBarController>> {
        let root = self
            .ivars()
            .window
            .borrow()
            .as_ref()?
            .rootViewController()?;
        root.downcast::<UITabBarController>().ok()
    }

    /// Show Set up, under More.
    fn set_up(&self) -> Option<Retained<List>> {
        let tabs = self.tabs()?;
        tabs.setSelectedIndex(MORE);
        // SAFETY: the controller shown is a tab's own
        let nav = unsafe { tabs.selectedViewController() }?
            .downcast::<UINavigationController>()
            .ok()?;
        nav.popToRootViewControllerAnimated(false);
        let list = List::new(Box::new(SetUp), self.mtm());
        nav.pushViewController_animated(&list, false);
        Some(list)
    }

    /// What's on the screen now: shown again once the dictionary, the switches or the files sent have changed.
    fn again(&self) {
        let top = self
            .tabs()
            // SAFETY: the controller shown is a tab's own
            .and_then(|t| unsafe { t.selectedViewController() });
        let Some(nav) = top.and_then(|t| t.downcast::<UINavigationController>().ok()) else {
            return;
        };
        let Some(shown) = nav.topViewController() else {
            return;
        };
        if let Some(l) = shown.downcast_ref::<List>() {
            l.reload();
        } else if let Some(p) = shown.downcast_ref::<PageView>() {
            p.came_back();
        }
    }

    fn links(&self, links: &NSSet<UIOpenURLContext>) {
        if let Some(l) = links.iter().find_map(|c| c.URL().absoluteString())
            && let Some(set_up) = self.set_up()
        {
            pair_with(&l.to_string(), &set_up);
        }
    }
}

pub fn stack_of(first: &UIViewController, mtm: MainThreadMarker) -> Retained<UIViewController> {
    let n = UINavigationController::initWithRootViewController(
        UINavigationController::alloc(mtm),
        first,
    );
    n.navigationBar().setPrefersLargeTitles(true);
    n.into_super()
}

/// On an iPad a list with the details beside it; on an iPhone, or where an iPad has little room, the list alone.
fn beside(go: Go, empty: &str, mtm: MainThreadMarker) -> Retained<UIViewController> {
    if UIDevice::currentDevice(mtm).userInterfaceIdiom() != UIUserInterfaceIdiom::Pad {
        return stack_of(&PageView::new(go, mtm), mtm);
    }
    let split = UISplitViewController::initWithStyle(
        UISplitViewController::alloc(mtm),
        UISplitViewControllerStyle::DoubleColumn,
    );
    split.setPreferredDisplayMode(UISplitViewControllerDisplayMode::OneBesideSecondary);
    let nothing = UIViewController::new(mtm);
    if let Some(v) = nothing.view() {
        v.setBackgroundColor(Some(&theme::page()));
        let l = label(
            empty,
            &theme::font(17.0, theme::REGULAR),
            &theme::quiet(),
            mtm,
        );
        l.setTextAlignment(NSTextAlignment::Center);
        fill(&v, &l, 24.0, 24.0);
    }
    for (v, column) in [
        (
            stack_of(&PageView::list(go.clone(), mtm), mtm),
            UISplitViewControllerColumn::Primary,
        ),
        (
            stack_of(&nothing, mtm),
            UISplitViewControllerColumn::Secondary,
        ),
        // (its own list: what's picked in it opens after it)
        (
            stack_of(&PageView::new(go, mtm), mtm),
            UISplitViewControllerColumn::Compact,
        ),
    ] {
        split.setViewController_forColumn(Some(&v), column);
    }
    split.into_super()
}

fn tab(title: &str, icon: &str, c: Retained<UIViewController>) -> Retained<UIViewController> {
    let image = UIImage::systemImageNamed(&ns(icon));
    let item = UITabBarItem::initWithTitle_image_tag(
        UITabBarItem::alloc(c.mtm()),
        Some(&ns(title)),
        image.as_deref(),
        0,
    );
    // SAFETY: a controller may have an item
    unsafe { c.setTabBarItem(Some(&item)) };
    c
}

pub fn run(mtm: MainThreadMarker) {
    // Info.plist names this one: it has to be known before iOS looks
    let _ = FusionScene::class();
    UIApplication::main(None, Some(&NSString::from_class(FusionApp::class())), mtm);
}
