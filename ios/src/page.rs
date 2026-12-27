//! A screen of the app: it asks `rust/phone` what's on it, draws that, and does what a tap asks for.

use std::cell::{Cell, OnceCell, RefCell};

use fusion_phone::client::Problem;
use fusion_phone::outbox;
use fusion_phone::page::{Act, Block, Field, Go, Page, Tell};
use fusion_phone::screens::{self, Here};
use objc2::rc::{Retained, Weak};
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_core_foundation::CGPoint;
use objc2_foundation::{NSArray, NSObjectProtocol, NSURL};
use objc2_ui_kit::{
    NSLayoutConstraint, UIActivityIndicatorView, UIActivityIndicatorViewStyle, UIAlertAction,
    UIAlertActionStyle, UIAlertController, UIAlertControllerStyle, UIBarButtonItem,
    UIControlEvents, UIDocumentInteractionController, UIImage, UILabel,
    UINavigationItemLargeTitleDisplayMode, UIRefreshControl, UIScrollView,
    UIScrollViewKeyboardDismissMode, UISplitViewControllerColumn, UIStackView, UITextField,
    UITextFieldDelegate, UIView, UIViewController,
};

use crate::capture::{self, Picked};
use crate::draw::{self, doing};
use crate::list::{List, ask};
use crate::platform::{NO_FOLDER, background, clock, folder, ns, open_web, with_fusion};
use crate::screens::{Archive, Dictionary, SetUp};
use crate::{media, theme};

pub struct State {
    go: RefCell<Go>,
    /// It's the list beside the details, on an iPad.
    lists: bool,
    content: OnceCell<(Retained<UIScrollView>, Retained<UIStackView>)>,
    pull: OnceCell<Retained<UIRefreshControl>>,
    /// Counts what's asked for, so a late answer to an earlier screen isn't shown.
    turn: Cell<u64>,
    /// Counts what's typed.
    typing: Cell<u64>,
    /// Something was shown, so a new answer takes its place without an empty screen between.
    shown: Cell<bool>,
    under: RefCell<Weak<UIStackView>>,
    field: RefCell<Weak<UITextField>>,
    /// What the pickers of photos and files answer to.
    pub picked: OnceCell<Retained<Picked>>,
    preview: RefCell<Option<Retained<UIDocumentInteractionController>>>,
}

define_class!(
    // SAFETY: UIViewController may be subclassed; its overridden methods call super; PageView has no Drop.
    #[unsafe(super(UIViewController))]
    #[thread_kind = MainThreadOnly]
    #[name = "FusionPage"]
    #[ivars = State]
    pub struct PageView;

    unsafe impl NSObjectProtocol for PageView {}
    unsafe impl UITextFieldDelegate for PageView {}

    impl PageView {
        #[unsafe(method(viewDidLoad))]
        fn view_did_load(&self) {
            // SAFETY: the superclass's own method
            let () = unsafe { msg_send![super(self), viewDidLoad] };
            self.build();
        }

        #[unsafe(method(viewWillAppear:))]
        fn view_will_appear(&self, animated: bool) {
            // SAFETY: the superclass's own method, with its argument
            let () = unsafe { msg_send![super(self), viewWillAppear: animated] };
            self.bar();
            // what changes by itself, or while another screen was over this one, is asked for again
            let again = matches!(
                &*self.ivars().go.borrow(),
                Go::Home | Go::Capture | Go::Review | Go::More
            );
            if again || !self.ivars().shown.get() {
                self.reload();
            }
        }
    }
);

impl PageView {
    pub fn new(go: Go, mtm: MainThreadMarker) -> Retained<PageView> {
        Self::make(go, false, mtm)
    }

    /// The list at the left on an iPad: what's picked opens beside it.
    pub fn list(go: Go, mtm: MainThreadMarker) -> Retained<PageView> {
        Self::make(go, true, mtm)
    }

    fn make(go: Go, lists: bool, mtm: MainThreadMarker) -> Retained<PageView> {
        let title = screens::title(&go).to_string();
        let this = PageView::alloc(mtm).set_ivars(State {
            go: RefCell::new(go),
            lists,
            content: OnceCell::new(),
            pull: OnceCell::new(),
            turn: Cell::new(0),
            typing: Cell::new(0),
            shown: Cell::new(false),
            under: RefCell::default(),
            field: RefCell::default(),
            picked: OnceCell::new(),
            preview: RefCell::new(None),
        });
        // SAFETY: UIViewController's plain initializer
        let this: Retained<PageView> = unsafe { msg_send![super(this), init] };
        this.setTitle(Some(&ns(&title)));
        this
    }

    fn build(&self) {
        let mtm = self.mtm();
        let Some(view) = self.view() else { return };
        view.setBackgroundColor(Some(&theme::page()));
        let scroll = UIScrollView::new(mtm);
        scroll.setAlwaysBounceVertical(true);
        scroll.setKeyboardDismissMode(UIScrollViewKeyboardDismissMode::Interactive);
        let pull = UIRefreshControl::new(mtm);
        let to = Weak::new(self);
        pull.addAction_forControlEvents(
            &doing(mtm, move || {
                if let Some(p) = to.load() {
                    p.reload();
                }
            }),
            UIControlEvents::ValueChanged,
        );
        scroll.setRefreshControl(Some(&pull));
        draw::fill(&view, &scroll, 0.0, 0.0);
        let s = draw::stack(true, 8.0, mtm);
        scroll.addSubview(&s);
        let (content, frame) = (scroll.contentLayoutGuide(), scroll.frameLayoutGuide());
        const EDGE: f64 = 16.0;
        /// Lines longer than this are hard to read, on an iPad or a phone on its side.
        const WIDEST: f64 = 760.0;
        let wide = s
            .widthAnchor()
            .constraintEqualToAnchor_constant(&frame.widthAnchor(), -2.0 * EDGE);
        wide.setPriority(750.0);
        NSLayoutConstraint::activateConstraints(
            &NSArray::from_retained_slice(&[
                s.topAnchor()
                    .constraintEqualToAnchor_constant(&content.topAnchor(), 8.0),
                s.bottomAnchor()
                    .constraintEqualToAnchor_constant(&content.bottomAnchor(), -24.0),
                s.centerXAnchor()
                    .constraintEqualToAnchor(&frame.centerXAnchor()),
                s.widthAnchor().constraintLessThanOrEqualToConstant(WIDEST),
                s.widthAnchor()
                    .constraintLessThanOrEqualToAnchor_constant(&frame.widthAnchor(), -2.0 * EDGE),
                wide,
            ]),
            mtm,
        );
        let _ = self.ivars().content.set((scroll, s));
        let _ = self.ivars().pull.set(pull);
    }

    /// The bar's own buttons: the assistant and the alerts at the right, the space's name at the left of a tab.
    fn bar(&self) {
        let mtm = self.mtm();
        let nav = self.navigationItem();
        let large = !screens::title(&self.ivars().go.borrow()).is_empty()
            && !matches!(&*self.ivars().go.borrow(), Go::Item { .. });
        nav.setLargeTitleDisplayMode(if large {
            UINavigationItemLargeTitleDisplayMode::Always
        } else {
            UINavigationItemLargeTitleDisplayMode::Never
        });
        let to_do = |icon: &str, name: &str, act: Act| {
            let to = Weak::new(self);
            let a = doing(mtm, move || {
                if let Some(p) = to.load() {
                    p.act(&act);
                }
            });
            a.setTitle(&ns(name));
            a.setImage(UIImage::systemImageNamed(&ns(icon)).as_deref());
            UIBarButtonItem::initWithPrimaryAction(UIBarButtonItem::alloc(mtm), Some(&a))
        };
        let account = folder().and_then(|f| f.account());
        let right = match (&account, &*self.ivars().go.borrow()) {
            (None, _) => Vec::new(),
            (Some(_), Go::Alerts) => {
                vec![to_do("bubble.left", "Assistant", Act::Web("/ask".into()))]
            }
            (Some(_), _) => vec![
                to_do("bell", "Alerts", Act::Open(Go::Alerts)),
                to_do("bubble.left", "Assistant", Act::Web("/ask".into())),
            ],
        };
        nav.setRightBarButtonItems(Some(&NSArray::from_retained_slice(&right)));
        let first = self
            .navigationController()
            .is_some_and(|n| n.viewControllers().count() == 1)
            // (what's beside a list has the list's own)
            && !matches!(
                &*self.ivars().go.borrow(),
                Go::Item { .. } | Go::Person { .. }
            );
        let space = account.and_then(|a| a.space).filter(|_| first);
        nav.setLeftBarButtonItem(
            space
                .map(|s| {
                    let l: Retained<UILabel> = draw::label(
                        &s.name,
                        &theme::font(15.0, theme::SEMIBOLD),
                        &theme::quiet(),
                        mtm,
                    );
                    UIBarButtonItem::initWithCustomView(UIBarButtonItem::alloc(mtm), &l)
                })
                .as_deref(),
        );
    }

    pub fn field_is(&self, f: &UITextField) {
        self.ivars().field.replace(Weak::new(f));
    }

    pub fn suggestions_go_in(&self, s: &UIStackView) {
        self.ivars().under.replace(Weak::new(s));
    }

    fn here<T>(f: impl FnOnce(&Here<'_>) -> T) -> T {
        let folder = folder();
        let account = folder.as_ref().and_then(|f| f.account());
        let waiting = folder.as_ref().map(outbox::waiting).unwrap_or_default();
        f(&Here {
            account: account.as_ref(),
            clock: clock(),
            waiting: &waiting,
        })
    }

    /// The app was opened again: only what changes by itself is asked for again.
    pub fn came_back(&self) {
        let changes = matches!(
            &*self.ivars().go.borrow(),
            Go::Home | Go::Capture | Go::Review | Go::More | Go::Alerts
        );
        // (not while something is being typed)
        let typing = self
            .ivars()
            .field
            .borrow()
            .load()
            .is_some_and(|f| f.isFirstResponder());
        if (changes || !self.ivars().shown.get()) && !typing {
            self.bar();
            self.reload();
        }
    }

    /// Ask again, and show what comes.
    pub fn reload(&self) {
        let state = self.ivars();
        let Some((_, content)) = state.content.get() else {
            return;
        };
        let turn = state.turn.get() + 1;
        state.turn.set(turn);
        let go = state.go.borrow().clone();
        if !go.asks() {
            let page = Self::here(|h| screens::at_once(&go, h));
            return self.show(&page);
        }
        if !state.shown.get() {
            let start = Self::here(|h| screens::at_once(&go, h));
            empty(content);
            self.add(&start.blocks, content);
            content.addArrangedSubview(&spinner(self.mtm()));
        }
        let to = Weak::new(self);
        background(
            self.mtm(),
            move || load(&go),
            move |r, _| {
                let Some(p) = to.load() else { return };
                if p.ivars().turn.get() != turn {
                    return;
                }
                match r {
                    Ok(page) => p.show(&page),
                    Err(why) => p.trouble(&why),
                }
            },
        );
    }

    fn show(&self, page: &Page) {
        let state = self.ivars();
        if let Some((_, content)) = state.content.get() {
            empty(content);
            self.add(&page.blocks, content);
            state.shown.set(true);
        }
        if let Some(p) = state.pull.get() {
            p.endRefreshing();
        }
    }

    /// Why there's nothing to show, with what helps.
    fn trouble(&self, why: &Problem) {
        let state = self.ivars();
        if let Some(p) = state.pull.get() {
            p.endRefreshing();
        }
        let Some((_, content)) = state.content.get() else {
            return;
        };
        let go = state.go.borrow().clone();
        // what needs no answer (recording, adding files) stays
        let start = Self::here(|h| screens::at_once(&go, h));
        empty(content);
        self.add(&start.blocks, content);
        self.add(&[Block::Note(why.to_string())], content);
        if matches!(why, Problem::Unpaired) {
            let pair = Block::Link {
                label: "Pair this device".into(),
                act: Act::Open(Go::SetUp),
            };
            self.add(&[pair], content);
        } else {
            let to = Weak::new(self);
            content.addArrangedSubview(&draw::button(
                "Try again",
                Some(&theme::chip()),
                &theme::ink(),
                self.mtm(),
                move || {
                    if let Some(p) = to.load() {
                        p.reload();
                    }
                },
            ));
        }
        state.shown.set(false);
    }

    fn add(&self, blocks: &[Block], to: &UIStackView) {
        for b in blocks {
            match b {
                Block::Later { go, meanwhile } => {
                    let slot = draw::stack(true, 8.0, self.mtm());
                    if !meanwhile.is_empty() {
                        self.add(&[Block::Note(meanwhile.clone())], &slot);
                    }
                    to.addArrangedSubview(&slot);
                    // (what's asked for beside the screen itself is left out when it doesn't come)
                    self.ask_for(go.clone(), &slot, false);
                }
                Block::More(go) => {
                    let slot = draw::stack(true, 8.0, self.mtm());
                    let (p, s, go) = (Weak::new(self), Weak::new(&*slot), go.clone());
                    slot.addArrangedSubview(&draw::button(
                        "Show more",
                        Some(&theme::chip()),
                        &theme::ink(),
                        self.mtm(),
                        move || {
                            if let (Some(p), Some(s)) = (p.load(), s.load()) {
                                empty(&s);
                                s.addArrangedSubview(&spinner(p.mtm()));
                                p.ask_for(go.clone(), &s, true);
                            }
                        },
                    ));
                    to.addArrangedSubview(&slot);
                }
                b => {
                    if let Some(v) = draw::view(b, self) {
                        to.addArrangedSubview(&v);
                    }
                }
            }
        }
    }

    /// Fill a place in the screen with what `go` is.
    fn ask_for(&self, go: Go, slot: &UIStackView, say: bool) {
        let (to, slot, again) = (Weak::new(self), Weak::new(slot), go.clone());
        background(
            self.mtm(),
            move || load(&go),
            move |r, _| {
                let (Some(p), Some(s)) = (to.load(), slot.load()) else {
                    return;
                };
                empty(&s);
                match r {
                    Ok(page) => p.add(&page.blocks, &s),
                    Err(why) if say => {
                        p.add(&[Block::Note(why.to_string()), Block::More(again)], &s);
                    }
                    Err(_) => {}
                }
            },
        );
    }

    /// Something was typed in a box; `done`: the keyboard's Search was pressed, or the arrow.
    pub fn typed(&self, of: Field, words: &str, done: bool) {
        let state = self.ivars();
        let turn = state.typing.get() + 1;
        state.typing.set(turn);
        if done {
            if let Some(f) = state.field.borrow().load() {
                f.resignFirstResponder();
            }
            if let Some(s) = state.under.borrow().load() {
                empty(&s);
            }
            let now = state.go.borrow().clone();
            return match (of, now) {
                (Field::People, Go::People { which, .. }) => {
                    self.swap(Go::people(which, words));
                }
                _ if words.is_empty() => {}
                (_, Go::Results { tab, .. }) => self.swap(Go::Results {
                    words: words.into(),
                    tab,
                    page: 1,
                }),
                _ => self.open(Go::results(words)),
            };
        }
        let Some(under) = state.under.borrow().load() else {
            return;
        };
        if words.is_empty() || folder().and_then(|f| f.account()).is_none() {
            return empty(&under);
        }
        // once the typing rests
        let (to, under, go) = (
            Weak::new(self),
            Weak::new(&*under),
            Go::Suggest {
                words: words.into(),
            },
        );
        let wait = objc2_foundation::NSTimeInterval::from(0.25f32);
        let block = block2::RcBlock::new(move |_: std::ptr::NonNull<objc2_foundation::NSTimer>| {
            let (Some(p), Some(s)) = (to.load(), under.load()) else {
                return;
            };
            if p.ivars().typing.get() == turn {
                p.suggest(go.clone(), &s, turn);
            }
        });
        // SAFETY: the block runs on this thread's run loop, the main one
        unsafe {
            objc2_foundation::NSTimer::scheduledTimerWithTimeInterval_repeats_block(
                wait, false, &block,
            )
        };
    }

    fn suggest(&self, go: Go, under: &UIStackView, turn: u64) {
        let (to, under) = (Weak::new(self), Weak::new(under));
        background(
            self.mtm(),
            move || load(&go),
            move |r, _| {
                if let (Some(p), Some(s), Ok(page)) = (to.load(), under.load(), r)
                    && p.ivars().typing.get() == turn
                {
                    empty(&s);
                    p.add(&page.blocks, &s);
                }
            },
        );
    }

    /// Show another screen in place of this one.
    fn swap(&self, go: Go) {
        let state = self.ivars();
        self.setTitle(Some(&ns(screens::title(&go))));
        state.go.replace(go);
        if let Some((scroll, _)) = state.content.get() {
            let top = CGPoint::new(0.0, -scroll.adjustedContentInset().top);
            scroll.setContentOffset_animated(top, false);
        }
        self.busy(true);
        self.reload();
    }

    fn open(&self, go: Go) {
        let mtm = self.mtm();
        let next: Retained<UIViewController> = match go {
            Go::Dictionary => List::new(Box::new(Dictionary::default()), mtm)
                .into_super()
                .into_super(),
            Go::SetUp => List::new(Box::new(SetUp), mtm).into_super().into_super(),
            Go::Copy => List::new(Box::new(Archive::default()), mtm)
                .into_super()
                .into_super(),
            go => {
                let next = PageView::new(go.clone(), mtm).into_super();
                if self.ivars().lists
                    && matches!(go, Go::Item { .. } | Go::Person { .. })
                    && let Some(split) = self.splitViewController()
                {
                    let nav = crate::app::stack_of(&next, mtm);
                    split.setViewController_forColumn(
                        Some(&nav),
                        UISplitViewControllerColumn::Secondary,
                    );
                    return;
                }
                next
            }
        };
        if let Some(n) = self.navigationController() {
            n.pushViewController_animated(&next, true);
        }
    }

    /// A turning wheel at the top while something is on its way.
    pub fn busy(&self, on: bool) {
        let Some((_, content)) = self.ivars().content.get() else {
            return;
        };
        for v in content.arrangedSubviews() {
            if let Some(s) = v.downcast_ref::<UIActivityIndicatorView>() {
                s.removeFromSuperview();
            }
        }
        if on {
            content.insertArrangedSubview_atIndex(&spinner(self.mtm()), 0);
        }
    }

    pub fn act(&self, act: &Act) {
        match act {
            Act::Open(go) => self.open(go.clone()),
            Act::Swap(go) => self.swap(go.clone()),
            Act::Play { id, at, .. } => media::play(self, id, *at),
            Act::File { id, name } => media::open(self, id, name),
            Act::Web(path) => {
                let at = folder()
                    .and_then(|f| f.account())
                    .map(|a| a.web)
                    .unwrap_or_default();
                if at.is_empty() {
                    ask(
                        self,
                        "This opens in the browser",
                        "It needs your Fusion to be reachable from the web, behind a sign-in. On your computer, turn on the whole app in Settings › MCP and remote access. Then sync this device.",
                        Vec::new(),
                    );
                } else {
                    open_web(&format!("{at}{path}"), self.mtm());
                }
            }
            Act::Tell(t) => self.tell(t.clone()),
            Act::AskName { group } => {
                let (group, to) = (*group, Weak::new(self));
                question(self, "Who is this?", "Name", "Save", false, move |name| {
                    if let Some(p) = to.load() {
                        p.tell(Tell::Name { group, name });
                    }
                });
            }
            Act::AskAgain => {
                let to = Weak::new(self);
                question(
                    self,
                    "Ask something else",
                    "Your question",
                    "Ask",
                    false,
                    move |words| {
                        if let Some(p) = to.load() {
                            p.open(Go::results(&words));
                        }
                    },
                );
            }
            Act::Forget(id) => {
                let (id, to) = (id.clone(), Weak::new(self));
                ask(
                    self,
                    "Remove it from this device?",
                    "It hasn't been sent to your Fusion yet, so it would be gone.",
                    vec![(
                        "Remove",
                        UIAlertActionStyle::Destructive,
                        Box::new(move || {
                            let Some(p) = to.load() else { return };
                            let done = folder()
                                .ok_or(NO_FOLDER.to_string())
                                .and_then(|f| outbox::forget(&f, &id));
                            p.reload();
                            if let Err(why) = done {
                                ask(&p, "This wasn't removed", &why, Vec::new());
                            }
                        }),
                    )],
                );
            }
            Act::Record => capture::record(self),
            Act::Photos => capture::photos(self),
            Act::Files => capture::files(self),
            Act::Link => capture::link(self),
        }
    }

    fn tell(&self, t: Tell) {
        let to = Weak::new(self);
        self.busy(true);
        background(
            self.mtm(),
            move || with_fusion(|c, _| screens::tell(c, &t)),
            move |r, _| {
                let Some(p) = to.load() else { return };
                p.busy(false);
                match r {
                    Ok(()) => p.reload(),
                    Err(why) => ask(&p, "This wasn't saved", &why.to_string(), Vec::new()),
                }
            },
        );
    }

    /// Show a file on this device. False: nothing here shows its kind.
    pub fn preview(&self, path: &str) -> bool {
        let c = UIDocumentInteractionController::interactionControllerWithURL(
            &NSURL::fileURLWithPath(&ns(path)),
            self.mtm(),
        );
        c.setDelegate(Some(ProtocolObject::from_ref(&**self.answers())));
        let shown = c.presentPreviewAnimated(true);
        self.ivars().preview.replace(Some(c));
        shown
    }

    pub fn answers(&self) -> &Retained<Picked> {
        self.ivars().picked.get_or_init(|| Picked::new(self))
    }
}

fn load(go: &Go) -> Result<Page, Problem> {
    let waiting = folder()
        .ok_or_else(|| Problem::Said(NO_FOLDER.into()))
        .map(|f| outbox::waiting(&f))?;
    with_fusion(|c, a| {
        let here = Here {
            account: Some(a),
            clock: clock(),
            waiting: &waiting,
        };
        screens::load(go, c, &here)
    })
}

fn empty(s: &UIStackView) {
    for v in s.arrangedSubviews() {
        v.removeFromSuperview();
    }
}

fn spinner(mtm: MainThreadMarker) -> Retained<UIView> {
    let s = UIActivityIndicatorView::initWithActivityIndicatorStyle(
        UIActivityIndicatorView::alloc(mtm),
        UIActivityIndicatorViewStyle::Medium,
    );
    s.startAnimating();
    Retained::into_super(s)
}

/// Ask for a few words.
pub fn question(
    on: &UIViewController,
    title: &str,
    hint: &str,
    go: &str,
    address: bool,
    then: impl Fn(String) + 'static,
) {
    let mtm = on.mtm();
    let a = UIAlertController::alertControllerWithTitle_message_preferredStyle(
        Some(&ns(title)),
        None,
        UIAlertControllerStyle::Alert,
        mtm,
    );
    let hint = ns(hint);
    let set = block2::RcBlock::new(move |f: std::ptr::NonNull<UITextField>| {
        // SAFETY: UIKit passes the field it made, for the length of this call
        let f = unsafe { f.as_ref() };
        f.setPlaceholder(Some(&hint));
        if address {
            use objc2_ui_kit::{UIKeyboardType, UITextInputTraits};
            f.setKeyboardType(UIKeyboardType::URL);
        }
    });
    a.addTextFieldWithConfigurationHandler(Some(&set));
    // (the question holds the button, so the button holds only a weak way back)
    let from = Weak::new(&*a);
    let done = block2::RcBlock::new(move |_: std::ptr::NonNull<UIAlertAction>| {
        let text = from
            .load()
            .and_then(|a| a.textFields())
            .and_then(|f| f.firstObject())
            .and_then(|f| f.text())
            .map(|t| t.to_string())
            .unwrap_or_default();
        if !text.trim().is_empty() {
            then(text.trim().to_string());
        }
    });
    a.addAction(&UIAlertAction::actionWithTitle_style_handler(
        Some(&ns("Cancel")),
        UIAlertActionStyle::Cancel,
        None,
        mtm,
    ));
    a.addAction(&UIAlertAction::actionWithTitle_style_handler(
        Some(&ns(go)),
        UIAlertActionStyle::Default,
        Some(&done),
        mtm,
    ));
    on.presentViewController_animated_completion(&a, true, None);
}
