//! The app: its five tabs (Home, Library, Capture, People, More), and the pairing link iOS opens it with.

use std::cell::RefCell;
use std::ptr::NonNull;

use block2::{DynBlock, RcBlock};
use fusion_phone::changes::refused;
use fusion_phone::links::{self, Add, Back, Link};
use fusion_phone::now_ms;
use fusion_phone::page::{Act, Go, Who};
use fusion_phone::quick::{PAIR_FIRST, Quick};
use objc2::rc::{Allocated, Retained, Weak};
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2::{ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_foundation::{
    NSArray, NSDictionary, NSObjectProtocol, NSSet, NSString, NSTimer, NSUserActivity,
};
use objc2_ui_kit::{
    NSLayoutConstraint, NSTextAlignment, UIAlertActionStyle, UIAlertController, UIApplication,
    UIApplicationDelegate, UIApplicationShortcutItem, UIApplicationState, UICommand, UIDevice,
    UIImage, UIMenuBuilder, UINavigationController, UIOpenURLContext, UIResponder, UIScene,
    UISceneConnectionOptions, UISceneDelegate, UISceneSession, UISplitViewController,
    UISplitViewControllerColumn, UISplitViewControllerDisplayMode,
    UISplitViewControllerSplitBehavior, UISplitViewControllerStyle, UITabBarController,
    UITabBarItem, UIUserInterfaceIdiom, UIViewController, UIWindow, UIWindowScene,
    UIWindowSceneDelegate,
};

use crate::capture::{send_waiting, some_wait};
use crate::draw::label;
use crate::list::{List, ask, ask_or};
use crate::page::PageView;
use crate::platform::{background, folder, kept, ns, open_web, sync};
use crate::quick;
use crate::screens::{SetUp, pair_with};
use crate::shortcuts::Does;
use crate::theme;

define_class!(
    // SAFETY: UIResponder may be subclassed, and FusionApp has no Drop.
    #[unsafe(super(UIResponder))]
    #[thread_kind = MainThreadOnly]
    #[name = "FusionApp"]
    struct FusionApp;

    impl FusionApp {
        #[unsafe(method(buildMenuWithBuilder:))]
        fn menus(&self, builder: &ProtocolObject<dyn UIMenuBuilder>) {
            // SAFETY: the superclass's own method, with its argument
            let () = unsafe { msg_send![super(self), buildMenuWithBuilder: builder] };
            crate::shortcuts::add(builder, self.mtm());
        }

        #[unsafe(method(fusionShortcut:))]
        fn shortcut(&self, pressed: &UICommand) {
            if let Some(does) = crate::shortcuts::named(&crate::shortcuts::name_of(pressed))
                && let Some(s) = SHOWN.with_borrow(Weak::load)
            {
                s.shortcut(does);
            }
        }
    }

    unsafe impl NSObjectProtocol for FusionApp {}
    unsafe impl UIApplicationDelegate for FusionApp {
        // (also when Siri, a shortcut or the Watch starts the app with nothing on the screen)
        #[unsafe(method(application:didFinishLaunchingWithOptions:))]
        fn started(
            &self,
            _app: &UIApplication,
            _why: Option<&NSDictionary<NSString, AnyObject>>,
        ) -> bool {
            crate::platform::renew_token();
            crate::watch::listen(self.mtm());
            crate::outside::start();
            crate::later::register();
            // (one the app was closed in the middle of)
            crate::sound::live(fusion_phone::tape::How::Sound, None);
            true
        }
    }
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
                self.keep_trying();
                SHOWN.set(Weak::new(self));
                // SAFETY: the method's own name and kind of answer. (Apple's header says there's always a set, so objc2
                // stops the app without one; iOS gives none when no link opened the app.)
                let links: Option<Retained<NSSet<UIOpenURLContext>>> =
                    unsafe { msg_send![options, URLContexts] };
                if let Some(l) = links {
                    self.links(&l);
                }
                // SAFETY: as above, for what goes on from another device or the device's search, and the icon's menu
                let (going, picked): (Option<Retained<NSSet<NSUserActivity>>>, _) = unsafe {
                    (msg_send![options, userActivities], options.shortcutItem())
                };
                if let Some(a) = going.and_then(|g| g.anyObject()) {
                    self.goes_on(&a);
                }
                if let Some(p) = picked {
                    self.show(Some(word_of(&p)));
                }
                if let Some(link) = NEXT.take() {
                    self.show(link);
                }
            }
        }

        #[unsafe(method(scene:openURLContexts:))]
        fn opened(&self, _scene: &UIScene, links: &NSSet<UIOpenURLContext>) {
            self.links(links);
        }

        // (Handoff, and something tapped in the device's own search)
        #[unsafe(method(scene:continueUserActivity:))]
        fn continues(&self, _scene: &UIScene, activity: &NSUserActivity) {
            self.goes_on(activity);
        }

        #[unsafe(method(sceneDidEnterBackground:))]
        fn left(&self, _scene: &UIScene) {
            // (iOS lets no app film from the background)
            crate::film::leaving();
            crate::later::leaving(self.mtm());
        }

        #[unsafe(method(sceneDidBecomeActive:))]
        fn active(&self, _scene: &UIScene) {
            // the keyboard's own words may be new too: in step each time the app is opened
            // and what was added here while the computer was away goes now
            // (and the microphone may be free again after a call)
            crate::sound::try_again();
            self.dictate();
            self.in_step(true);
        }
    }

    unsafe impl UIWindowSceneDelegate for FusionScene {
        // (the menu the app's icon has when it's held: `UIApplicationShortcutItems` in Info.plist)
        #[unsafe(method(windowScene:performActionForShortcutItem:completionHandler:))]
        fn picked(
            &self,
            _scene: &UIWindowScene,
            item: &UIApplicationShortcutItem,
            done: &DynBlock<dyn Fn(Bool)>,
        ) {
            self.show(Some(word_of(item)));
            done.call((Bool::YES,));
        }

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

/// How often, in seconds, a computer that's away is tried again while the app is open.
const TRY_AGAIN: f64 = 20.0;

impl FusionScene {
    /// The keyboard's words, the changes made here and what was added go to Fusion, and what's new there is shown.
    /// `always`: also when the computer hasn't been away and nothing waits.
    fn in_step(&self, always: bool) {
        let to = Weak::new(self);
        background(
            self.mtm(),
            move || {
                if always && let Some(f) = folder() {
                    // a screen recording that iOS ended without a word
                    fusion_phone::tape::recover(&f);
                }
                let waits = || folder().is_some_and(|f| some_wait(&f));
                let away = || kept().is_some_and(|k| k.is_away());
                if !always && !away() && !waits() {
                    return (false, Vec::new());
                }
                let _ = sync();
                if away() {
                    // (the first time, what's kept is shown)
                    return (always, Vec::new());
                }
                let _ = send_waiting();
                let _ = crate::outside::look();
                std::thread::spawn(crate::outside::fill_search);
                std::thread::spawn(crate::roll::turn);
                (true, folder().map(|f| refused(&f)).unwrap_or_default())
            },
            move |(new, refused), _| {
                let Some(s) = to.load() else { return };
                if new {
                    s.again();
                }
                if let Some(p) = s.page().filter(|_| !refused.is_empty()) {
                    ask(
                        &p,
                        "Not everything could be changed",
                        &refused.join("\n"),
                        Vec::new(),
                    );
                }
            },
        );
    }

    /// While the app is open, a computer that's away is tried again now and then.
    fn keep_trying(&self) {
        let to = Weak::new(self);
        let block = RcBlock::new(move |timer: NonNull<NSTimer>| match to.load() {
            Some(s) => s.in_step(false),
            // SAFETY: the run loop passes the timer that fired, alive for the length of this call
            None => unsafe { timer.as_ref() }.invalidate(),
        });
        // SAFETY: the block runs on this thread's run loop, the main one (which stands still while the app is left)
        unsafe {
            NSTimer::scheduledTimerWithTimeInterval_repeats_block(TRY_AGAIN, true, &block);
        }
    }

    fn open(&self, scene: &UIWindowScene) {
        let mtm = self.mtm();
        #[cfg(target_abi = "sim")]
        crate::sim::prepare();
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
            fusion_phone::tape::recover(f);
        }
        if folder.is_none_or(|f| f.account().is_none()) {
            self.set_up();
        }
        #[cfg(target_abi = "sim")]
        crate::sim::open(&tabs);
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
        let Some(top) = top else { return };
        // (an iPad's list and what's open beside it are each a stack of their own)
        let navs = match top.downcast_ref::<UISplitViewController>() {
            Some(split) => split.viewControllers().to_vec(),
            None => vec![top],
        };
        for nav in navs {
            let Some(shown) = nav
                .downcast_ref::<UINavigationController>()
                .and_then(|n| n.topViewController())
            else {
                continue;
            };
            if let Some(l) = shown.downcast_ref::<List>() {
                l.reload();
            } else if let Some(p) = shown.downcast_ref::<PageView>() {
                p.came_back();
            }
        }
    }

    fn links(&self, links: &NSSet<UIOpenURLContext>) {
        if let Some(l) = links.iter().find_map(|c| c.URL().absoluteString()) {
            self.follow(&l.to_string());
        }
    }

    /// Something outside the app is gone on with here.
    fn goes_on(&self, a: &NSUserActivity) {
        if let Some(go) = crate::outside::went_on(a) {
            self.go(go);
        }
    }

    /// Siri's, a widget's or a shortcut's own: a link or a word for what to show, or None to record.
    fn show(&self, link: Option<String>) {
        match link {
            Some(l) => match l.as_str() {
                "find" => self.shortcut(Does::Find),
                "talk" => self.shortcut(Does::Talk),
                "todos" => self.go(Go::Todos { done: false }),
                "review" => self.go(Go::Review),
                "record" => self.show(None),
                l => {
                    if let Ok(Link::Open(go)) = links::parse(l) {
                        self.go(go);
                    }
                }
            },
            None => {
                self.go(Go::Capture);
                if let Some(p) = self.page() {
                    crate::sound::record(&p);
                }
            }
        }
    }

    fn shortcut(&self, does: Does) {
        match does {
            Does::Show(go) => self.go(go),
            Does::Record => self.show(None),
            Does::Talk => {
                if let Some(p) = self.page() {
                    p.act(&Act::Talk);
                }
            }
            Does::Find => {
                self.go(Go::Home);
                if let Some(p) = self.page() {
                    p.type_here();
                }
            }
        }
    }

    /// A link from outside: any app or web page may have opened it.
    fn follow(&self, l: &str) {
        let link = match links::parse(l) {
            Ok(link) => link,
            Err(why) => return self.say("This link can't be opened", &why),
        };
        match link {
            Link::Pair(_) => {
                if let Some(set_up) = self.set_up() {
                    pair_with(l, &set_up);
                }
            }
            // (it does something only while the keyboard's wish is there; `active` does the same)
            Link::Dictate => {
                if UIApplication::sharedApplication(self.mtm()).applicationState()
                    == UIApplicationState::Active
                {
                    self.dictate();
                }
            }
            Link::Open(go) => self.go(go),
            _ if folder().is_none_or(|f| f.account().is_none()) => {
                let _ = self.set_up();
                self.say("Pair this device first", PAIR_FIRST);
            }
            Link::Add { what, back } => self.add(what, back),
            Link::Answer { what, back } => self.answer(what, back),
        }
    }

    /// The keyboard just asked for an ear, in another app: listen, or tell it why not.
    fn dictate(&self) {
        let Some(f) = folder() else { return };
        let Some(id) = f.wants_to_dictate(now_ms()) else {
            return;
        };
        if crate::sound::recording() || crate::film::filming() {
            let why = "A recording is going on in Fusion. Stop it first, then try again.";
            return f.cannot_listen(id, why, now_ms());
        }
        crate::talk::leave();
        match self.front() {
            Some(on) => crate::talk::dictate(&on, f, id),
            None => {
                let why = "Fusion is asking you something. Answer it in the app, then try again.";
                f.cannot_listen(id, why, now_ms());
            }
        }
    }

    /// The screen a message goes over. None: a question is being asked already.
    fn front(&self) -> Option<Retained<UIViewController>> {
        let mut c = self
            .ivars()
            .window
            .borrow()
            .as_ref()?
            .rootViewController()?;
        while let Some(over) = c.presentedViewController() {
            c = over;
        }
        // (a page that opens link after link gets one question at a time, not a pile of them)
        c.downcast_ref::<UIAlertController>().is_none().then_some(c)
    }

    fn say(&self, title: &str, words: &str) {
        if let Some(on) = self.front() {
            ask(&on, title, words, Vec::new());
        }
    }

    fn page(&self) -> Option<Retained<PageView>> {
        // SAFETY: the controller shown is a tab's own
        let nav = unsafe { self.tabs()?.selectedViewController() }?
            .downcast::<UINavigationController>()
            .ok()?;
        nav.topViewController()?.downcast::<PageView>().ok()
    }

    /// Show a screen: its own tab's when it has one, else after Home.
    fn go(&self, go: Go) {
        let Some(tabs) = self.tabs() else { return };
        if let Some(on) = self.front()
            && on.presentingViewController().is_some()
        {
            // a recording or a film is open: it isn't taken away
            return;
        }
        let tab = match &go {
            Go::Library { .. } => 1,
            Go::Capture => 2,
            Go::People { .. } => 3,
            Go::More => MORE,
            _ => 0,
        };
        tabs.setSelectedIndex(tab);
        // SAFETY: the controller shown is a tab's own
        if let Some(nav) = unsafe { tabs.selectedViewController() }
            .and_then(|c| c.downcast::<UINavigationController>().ok())
        {
            nav.popToRootViewControllerAnimated(false);
        }
        if tab == 0
            && go != Go::Home
            && let Some(p) = self.page()
        {
            p.act(&Act::Open(go));
        }
    }

    /// Shows what a link wants added, and adds it once the owner says so.
    fn add(&self, what: Add, back: Option<Back>) {
        let Some(on) = self.front() else { return };
        let mut words: String = what.shown().chars().take(600).collect();
        if words.len() < what.shown().len() {
            words.push('…');
        }
        if let Some(b) = &back {
            words = format!("{words}\n\n{} asks for this.", b.who());
        }
        let (to, no) = (Weak::new(self), back.clone());
        let mtm = self.mtm();
        ask_or(
            &on,
            what.asks(),
            &words,
            vec![(
                "Add",
                UIAlertActionStyle::Default,
                Box::new(move || {
                    let (what, back, to) = (what.clone(), back.clone(), to.clone());
                    background(
                        mtm,
                        move || match what.quick() {
                            Ok(q) => quick::answer(&q),
                            Err(address) => quick::add_page(&address),
                        },
                        move |said, mtm| match back.and_then(|b| b.told(&said)) {
                            Some(at) => open_web(&at, mtm),
                            None => {
                                if let Some(s) = to.load() {
                                    s.say(
                                        if said.ok {
                                            "Added"
                                        } else {
                                            "This wasn't added"
                                        },
                                        &said.say,
                                    );
                                    s.again();
                                }
                            }
                        },
                    );
                }),
            )],
            "Don’t add",
            Box::new(move || go_back(no.as_ref(), mtm)),
        );
    }

    /// An answer for another app: once the owner says so, or at once for an app they allowed for good.
    fn answer(&self, what: Quick, back: Back) {
        let (mtm, Some(folder)) = (self.mtm(), folder()) else {
            return;
        };
        if links::allowed(&folder).contains(&back.scheme) {
            return tell_app(what, back, mtm);
        }
        let Some(on) = self.front() else { return };
        let words = match &what {
            Quick::Ask { words } | Quick::Search { words, .. } => words.as_str(),
            _ => return,
        };
        let shown: String = words.chars().take(300).collect();
        let (once, always, no) = (
            (what.clone(), back.clone()),
            (what, back.clone()),
            back.clone(),
        );
        ask_or(
            &on,
            "Send an answer to another app?",
            &format!(
                "{} asks your Fusion: “{shown}”\n\nThe answer can hold what people said and what's in your files.",
                back.who()
            ),
            vec![
                (
                    "Allow once",
                    UIAlertActionStyle::Default,
                    Box::new(move || tell_app(once.0.clone(), once.1.clone(), mtm)),
                ),
                (
                    "Always allow this app",
                    UIAlertActionStyle::Default,
                    Box::new(move || {
                        // (not kept: it's asked about again next time)
                        let _ = links::allow(&folder, &always.1.scheme, true);
                        tell_app(always.0.clone(), always.1.clone(), mtm);
                    }),
                ),
            ],
            "Don’t allow",
            Box::new(move || go_back(Some(&no), mtm)),
        );
    }
}

/// What the icon's menu item is for, as [`FusionScene::show`] knows it.
fn word_of(item: &UIApplicationShortcutItem) -> String {
    item.r#type().to_string()
}

thread_local! {
    /// The app's one scene, on the main thread.
    static SHOWN: RefCell<Weak<FusionScene>> = RefCell::new(Weak::default());
    /// What to show once there is one.
    static NEXT: RefCell<Option<Option<String>>> = const { RefCell::new(None) };
}

/// Show one of Fusion's own links, or None to record: now, or as soon as the app is on the screen. On the main thread.
pub fn show(link: Option<String>) {
    match SHOWN.with_borrow(Weak::load) {
        Some(s) => s.show(link),
        None => NEXT.set(Some(link)),
    }
}

/// Follow a link as if another app had opened it, past iOS's own question. On the main thread.
#[cfg(target_abi = "sim")]
pub fn follow(link: &str) {
    if let Some(s) = SHOWN.with_borrow(Weak::load) {
        s.follow(link);
    }
}

/// Ask Fusion, then open the app that wanted to know with the answer.
fn tell_app(what: Quick, back: Back, mtm: MainThreadMarker) {
    fn busy(on: bool) {
        if let Some(p) = SHOWN.with_borrow(Weak::load).and_then(|s| s.page()) {
            p.busy(on);
        }
    }
    busy(true);
    background(
        mtm,
        move || back.told(&quick::answer(&what)),
        |at, mtm| {
            busy(false);
            if let Some(at) = at {
                open_web(&at, mtm);
            }
        },
    );
}

/// The owner said no: tell the app that asked, when it wanted to know.
fn go_back(back: Option<&Back>, mtm: MainThreadMarker) {
    if let Some(at) = back.and_then(Back::cancelled) {
        open_web(&at, mtm);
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
    // (upright too: the list never lies over what was opened from it)
    split.setPreferredSplitBehavior(UISplitViewControllerSplitBehavior::Tile);
    split.setMinimumPrimaryColumnWidth(320.0);
    split.setMaximumPrimaryColumnWidth(380.0);
    split.setPreferredPrimaryColumnWidth(360.0);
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
        l.setTranslatesAutoresizingMaskIntoConstraints(false);
        v.addSubview(&l);
        // (the list lies over this view's edge: the middle is that of the room beside it)
        let room = v.safeAreaLayoutGuide();
        NSLayoutConstraint::activateConstraints(
            &NSArray::from_retained_slice(&[
                l.centerYAnchor()
                    .constraintEqualToAnchor(&room.centerYAnchor()),
                l.leadingAnchor()
                    .constraintEqualToAnchor_constant(&room.leadingAnchor(), 24.0),
                l.trailingAnchor()
                    .constraintEqualToAnchor_constant(&room.trailingAnchor(), -24.0),
            ]),
            mtm,
        );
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
