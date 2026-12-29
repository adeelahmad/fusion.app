//! A screen of the app: it asks `rust/phone` what's on it, draws that, and does what a tap asks for.

use std::cell::{Cell, OnceCell, RefCell};
use std::time::{Duration, Instant};

use fusion_phone::changes::{self, Told};
use fusion_phone::client::Problem;
use fusion_phone::kept::notice;
use fusion_phone::page::{Act, Block, Field, Go, Page, Tell};
use fusion_phone::screens::{self, Here};
use fusion_phone::{narrow, outbox};
use objc2::rc::{Retained, Weak};
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_core_foundation::CGPoint;
use objc2_foundation::{NSArray, NSObjectProtocol, NSURL};
use objc2_ui_kit::{
    NSDirectionalEdgeInsets, NSDirectionalRectEdge, NSLayoutConstraint,
    UIAccessibilityAnnouncementNotification, UIAccessibilityPostNotification,
    UIActivityIndicatorView, UIActivityIndicatorViewStyle, UIAlertActionStyle,
    UIAlertControllerStyle, UIBarButtonItem, UIButton, UIControlEvents,
    UIDocumentInteractionController, UIImage, UILabel, UINavigationItemLargeTitleDisplayMode,
    UIRefreshControl, UIScrollView, UIScrollViewKeyboardDismissMode, UISplitViewControllerColumn,
    UIStackView, UITextField, UITextFieldDelegate, UIView, UIViewController,
};

use crate::capture::{self, Picked};
use crate::draw::{self, doing};
use crate::list::{List, Pick, ask, choose};
use crate::platform::{
    NO_FOLDER, background, clock, folder, in_extension, kept, ns, offline, open_inside, with_fusion,
};
use crate::question::question;
use crate::screens::{Archive, Dictionary, SetUp, copy_text};
use crate::{media, outside, pick, player, theme, words};

/// Between a screen's edge and what's on it.
const EDGE: f64 = 16.0;
/// Lines longer than this are hard to read, on an iPad or a phone on its side.
const WIDEST: f64 = 760.0;

/// The large title of `on` starts where the lines under it do, on a wide screen too. How far in that is.
pub fn line_up(on: &UIViewController) -> f64 {
    let (Some(view), Some(nav)) = (on.view(), on.navigationController()) else {
        return EDGE;
    };
    // (an iPad's list lies over the side of what's open beside it: only the rest is room)
    let taken = view.safeAreaInsets();
    let room = view.bounds().size.width - taken.left - taken.right;
    let side = ((room - WIDEST) / 2.0).max(EDGE);
    margins(&nav.navigationBar(), side);
    side
}

/// `v` keeps what's in it this far from its sides.
pub fn margins(v: &UIView, side: f64) {
    let now = v.directionalLayoutMargins();
    if (now.leading - side).abs() > 0.5 {
        v.setDirectionalLayoutMargins(NSDirectionalEdgeInsets {
            leading: side,
            trailing: side,
            ..now
        });
    }
}

pub struct State {
    go: RefCell<Go>,
    /// It's the list beside the details, on an iPad.
    lists: bool,
    content: OnceCell<(Retained<UIScrollView>, Retained<UIStackView>)>,
    pull: OnceCell<Retained<UIRefreshControl>>,
    /// The way out, where this lies over another app.
    out: OnceCell<Retained<UIBarButtonItem>>,
    /// Counts what's asked for, so a late answer to an earlier screen isn't shown.
    turn: Cell<u64>,
    /// Counts what's typed.
    typing: Cell<u64>,
    /// Something was shown, so a new answer takes its place without an empty screen between.
    shown: Cell<bool>,
    under: RefCell<Weak<UIStackView>>,
    /// The height there was for it all, last time.
    tall: Cell<f64>,
    field: RefCell<Weak<UITextField>>,
    /// The search box is to be typed in as soon as it's on the screen.
    type_soon: Cell<bool>,
    /// What the pickers of photos and files answer to.
    pub picked: OnceCell<Retained<Picked>>,
    preview: RefCell<Option<Retained<UIDocumentInteractionController>>>,
    /// The lines of a recording that are shown, by the moment they're said.
    lines: RefCell<Vec<(f64, Weak<UIView>)>>,
    /// The files that are shown, by their references.
    files: RefCell<Vec<(String, Weak<UIView>)>>,
    /// Those chosen, while several are being chosen.
    chosen: RefCell<Option<Vec<String>>>,
    /// The one being heard.
    heard: RefCell<Weak<UIView>>,
    /// The button for the lines after them.
    next: RefCell<Weak<UIButton>>,
    /// How many lines to show at once, and where: a change to one of them comes back to the same place.
    again: Cell<Option<(usize, CGPoint)>>,
    /// The player's bar at the foot.
    bar: RefCell<Weak<UIView>>,
    /// The new name on its way to Fusion, for the title.
    name: RefCell<Option<String>>,
    /// What was said last of what was done, while it's there.
    saying: RefCell<Weak<UIView>>,
    /// The line that says the computer isn't connected, while it's there.
    away: RefCell<Weak<UIView>>,
    /// When a finger last moved the text: it's left alone for a while.
    moved: Cell<Option<Instant>>,
}

/// The next lines come once what's heard is this near the last of them.
const NEAR: usize = 5;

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
        #[unsafe(method(viewWillLayoutSubviews))]
        fn will_lay_out(&self) {
            // SAFETY: the superclass's own method
            let () = unsafe { msg_send![super(self), viewWillLayoutSubviews] };
            line_up(self);
        }

        #[unsafe(method(viewDidLayoutSubviews))]
        fn laid_out(&self) {
            // SAFETY: the superclass's own method
            let () = unsafe { msg_send![super(self), viewDidLayoutSubviews] };
            self.show_field();
        }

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
            player::attach(self);
            // what changes by itself, or while another screen was over this one, is asked for again
            let again = self.ivars().go.borrow().changes();
            if again || !self.ivars().shown.get() {
                self.reload();
            }
        }

        #[unsafe(method(viewDidAppear:))]
        fn view_did_appear(&self, animated: bool) {
            // SAFETY: the superclass's own method, with its argument
            let () = unsafe { msg_send![super(self), viewDidAppear: animated] };
            outside::going_on(self, &self.ivars().go.borrow());
            if self.ivars().type_soon.get() {
                self.type_here();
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
            out: OnceCell::new(),
            turn: Cell::new(0),
            typing: Cell::new(0),
            shown: Cell::new(false),
            under: RefCell::default(),
            tall: Cell::new(0.0),
            field: RefCell::default(),
            type_soon: Cell::new(false),
            picked: OnceCell::new(),
            preview: RefCell::new(None),
            lines: RefCell::default(),
            files: RefCell::default(),
            chosen: RefCell::default(),
            heard: RefCell::default(),
            next: RefCell::default(),
            again: Cell::new(None),
            bar: RefCell::default(),
            name: RefCell::default(),
            away: RefCell::default(),
            saying: RefCell::default(),
            moved: Cell::new(None),
        });
        // SAFETY: UIViewController's plain initializer
        let this: Retained<PageView> = unsafe { msg_send![super(this), init] };
        this.setTitle(Some(&ns(&title)));
        this
    }

    /// The room there is changed (a keyboard came or went): what's being typed in stays in sight.
    fn show_field(&self) {
        let state = self.ivars();
        let Some((scroll, _)) = state.content.get() else {
            return;
        };
        let tall = scroll.bounds().size.height;
        if (state.tall.replace(tall) - tall).abs() < 0.5 {
            return;
        }
        if let Some(f) = state.field.borrow().load().filter(|f| f.isFirstResponder()) {
            const ROOM: f64 = 24.0;
            let at = f.convertRect_toView(f.bounds(), Some(scroll));
            let low = at.origin.y + at.size.height + ROOM - tall;
            if low > scroll.contentOffset().y {
                scroll.setContentOffset_animated(CGPoint::new(0.0, low), true);
            }
        }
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
                    if let Some(k) = kept() {
                        k.ask_again();
                    }
                    p.reload();
                }
            }),
            UIControlEvents::ValueChanged,
        );
        scroll.setRefreshControl(Some(&pull));
        scroll.setTranslatesAutoresizingMaskIntoConstraints(false);
        view.addSubview(&scroll);
        // (it ends where a keyboard starts, so what's typed in is never under one)
        let keys = view.keyboardLayoutGuide();
        keys.setUsesBottomSafeArea(false);
        NSLayoutConstraint::activateConstraints(
            &NSArray::from_retained_slice(&[
                scroll
                    .topAnchor()
                    .constraintEqualToAnchor(&view.topAnchor()),
                scroll
                    .leadingAnchor()
                    .constraintEqualToAnchor(&view.leadingAnchor()),
                scroll
                    .trailingAnchor()
                    .constraintEqualToAnchor(&view.trailingAnchor()),
                scroll
                    .bottomAnchor()
                    .constraintEqualToAnchor(&keys.topAnchor()),
            ]),
            mtm,
        );
        // (the title shrinks into the bar as this scrolls)
        self.setContentScrollView_forEdge(Some(&scroll), NSDirectionalRectEdge::All);
        let s = draw::stack(true, 8.0, mtm);
        scroll.addSubview(&s);
        // (across, the room beside an iPad's list, which lies over this view's side)
        let (content, room) = (scroll.contentLayoutGuide(), view.safeAreaLayoutGuide());
        let wide = s
            .widthAnchor()
            .constraintEqualToAnchor_constant(&room.widthAnchor(), -2.0 * EDGE);
        wide.setPriority(750.0);
        NSLayoutConstraint::activateConstraints(
            &NSArray::from_retained_slice(&[
                s.topAnchor()
                    .constraintEqualToAnchor_constant(&content.topAnchor(), 8.0),
                s.bottomAnchor()
                    .constraintEqualToAnchor_constant(&content.bottomAnchor(), -24.0),
                s.centerXAnchor()
                    .constraintEqualToAnchor(&room.centerXAnchor()),
                s.widthAnchor().constraintLessThanOrEqualToConstant(WIDEST),
                s.widthAnchor()
                    .constraintLessThanOrEqualToAnchor_constant(&room.widthAnchor(), -2.0 * EDGE),
                wide,
            ]),
            mtm,
        );
        let _ = self.ivars().content.set((scroll, s));
        let _ = self.ivars().pull.set(pull);
    }

    /// The bar's own buttons: talking with Fusion and the alerts at the right, the space's name at the left of a tab.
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
        let chosen = self.ivars().chosen.borrow().as_ref().map(Vec::len);
        let right = match (&account, &*self.ivars().go.borrow()) {
            (None, _) => Vec::new(),
            // (while files are being chosen: what to do with them, and a way out)
            _ if chosen.is_some() => {
                let to = Weak::new(self);
                let with = doing(mtm, move || {
                    let Some(p) = to.load() else { return };
                    let ids = p.ivars().chosen.borrow().clone().unwrap_or_default();
                    p.act(&narrow::several(&ids));
                });
                with.setTitle(&ns(&match chosen {
                    Some(0) | None => "Tap files".into(),
                    Some(1) => "With 1 file".into(),
                    Some(n) => format!("With {n} files"),
                }));
                let with = UIBarButtonItem::initWithPrimaryAction(
                    UIBarButtonItem::alloc(mtm),
                    Some(&with),
                );
                with.setEnabled(chosen.is_some_and(|n| n > 0));
                vec![to_do("xmark", "Stop choosing", Act::Choose), with]
            }
            // (over another app iOS lets nothing listen, so talking isn't offered there)
            (Some(_), Go::Alerts) if in_extension() => Vec::new(),
            (Some(_), _) if in_extension() => {
                vec![to_do("bell", "Alerts", Act::Open(Go::Alerts))]
            }
            (Some(_), Go::Alerts) => {
                vec![to_do("mic", "Talk with Fusion", Act::Talk)]
            }
            (Some(_), _) => vec![
                to_do("bell", "Alerts", Act::Open(Go::Alerts)),
                to_do("mic", "Talk with Fusion", Act::Talk),
            ],
        };
        nav.setRightBarButtonItems(Some(&NSArray::from_retained_slice(&right)));
        if let Some(out) = self.ivars().out.get() {
            return nav.setLeftBarButtonItem(Some(out));
        }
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

    /// This lies over another app: `out` goes back to it.
    pub fn closes_with(&self, out: Retained<UIBarButtonItem>) {
        let _ = self.ivars().out.set(out);
    }

    /// Type in this screen's own box.
    pub fn type_here(&self) {
        let field = self.ivars().field.borrow().load();
        let typing = field.is_some_and(|f| f.becomeFirstResponder());
        // (as the app starts, the box isn't on the screen yet)
        self.ivars().type_soon.set(!typing);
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
            offline: &offline().map(|o| o.all()).unwrap_or_default(),
        })
    }

    /// The app was opened again: only what changes by itself is asked for again.
    pub fn came_back(&self) {
        let changes = self.ivars().go.borrow().changes();
        // (not while something is being typed)
        let typing = self
            .ivars()
            .field
            .borrow()
            .load()
            .is_some_and(|f| f.isFirstResponder());
        let old = self.ivars().away.borrow().load().is_some();
        if (changes || old || !self.ivars().shown.get()) && !typing {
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
        self.waiting(page);
        if let Some((scroll, content)) = state.content.get() {
            let had = state.lines.take().len();
            state.files.take();
            state
                .again
                .set((had > 0).then(|| (had, scroll.contentOffset())));
            // (what's being typed is kept: the box is drawn again too)
            let typed = state
                .field
                .borrow()
                .load()
                .filter(|f| f.isFirstResponder())
                .map(|f| f.text());
            empty(content);
            self.add(&page.blocks, content);
            if let Some(words) = typed {
                if let Some(f) = state.field.borrow().load() {
                    f.setText(words.as_deref());
                }
                self.type_here();
            } else if state.type_soon.get() {
                self.type_here();
            }
            if let Some(line) = &page.away {
                self.away(line);
            }
            state.shown.set(true);
        }
        if let Some(p) = state.pull.get() {
            p.endRefreshing();
        }
    }

    /// On top of the screen: that the computer isn't connected, and from when what's shown is.
    fn away(&self, line: &str) {
        let state = self.ivars();
        let Some((_, content)) = state.content.get() else {
            return;
        };
        // (a screen's parts come one after another: the first to say so is enough)
        if state
            .away
            .borrow()
            .load()
            .is_some_and(|v| v.superview().is_some())
        {
            return;
        }
        let mtm = self.mtm();
        let slot = draw::stack(true, 8.0, mtm);
        self.add(&[Block::Note(line.into())], &slot);
        content.insertArrangedSubview_atIndex(&slot, 0);
        state.away.replace(Weak::new(&**slot));
        aloud(line);
    }

    /// How many things wait stands on the tab that leads to them.
    fn waiting(&self, page: &Page) {
        let (Some(n), Some(tabs)) = (page.waiting, self.tabBarController()) else {
            return;
        };
        let more = tabs.tabBar().items().and_then(|i| i.lastObject());
        if let Some(item) = more {
            let label = match n {
                0 => None,
                n if n > 99 => Some(ns("99+")),
                n => Some(ns(&n.to_string())),
            };
            item.setBadgeValue(label.as_deref());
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
                // (as many lines as there were, after one of them changed)
                Block::More(Go::Lines { id, name, from, .. })
                    if self.ivars().again.get().is_some_and(|(had, _)| had > *from) =>
                {
                    let slot = draw::stack(true, 8.0, self.mtm());
                    slot.addArrangedSubview(&spinner(self.mtm()));
                    to.addArrangedSubview(&slot);
                    let go = Go::Lines {
                        id: id.clone(),
                        name: name.clone(),
                        from: *from,
                        upto: self.ivars().again.get().map_or(0, |(had, _)| had),
                    };
                    self.ask_for(go, &slot, true);
                }
                Block::More(go) => {
                    let lines = matches!(go, Go::Lines { .. });
                    let slot = draw::stack(true, 8.0, self.mtm());
                    let (p, s, go) = (Weak::new(self), Weak::new(&*slot), go.clone());
                    let more = draw::button(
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
                    );
                    slot.addArrangedSubview(&more);
                    if lines {
                        self.ivars().next.replace(Weak::new(&*more));
                    }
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
        let lines = matches!(go, Go::Lines { .. });
        let (to, slot, again) = (Weak::new(self), Weak::new(slot), go.clone());
        background(
            self.mtm(),
            move || load(&go),
            move |r, _| {
                let (Some(p), Some(s)) = (to.load(), slot.load()) else {
                    return;
                };
                empty(&s);
                let line = match &r {
                    Ok(page) => page.away.clone(),
                    Err(Problem::Unreachable) => away_line(None),
                    Err(_) => None,
                };
                match r {
                    Ok(page) => {
                        // (what comes now goes on after what's there)
                        let back = if lines { p.ivars().again.take() } else { None };
                        p.waiting(&page);
                        p.add(&page.blocks, &s);
                        if let (Some((_, at)), Some((scroll, _))) = (back, p.ivars().content.get())
                        {
                            scroll.layoutIfNeeded();
                            scroll.setContentOffset_animated(at, false);
                        }
                    }
                    Err(why) if say => {
                        p.add(&[Block::Note(why.to_string()), Block::More(again)], &s);
                    }
                    Err(_) => {}
                }
                if let Some(line) = line {
                    p.away(&line);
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
                (Field::Lines, Go::Item { id, name }) if !words.is_empty() => {
                    self.open(Go::Find {
                        id,
                        name,
                        words: words.into(),
                    });
                }
                (Field::Lines, Go::Find { id, name, .. }) if !words.is_empty() => {
                    self.swap(Go::Find {
                        id,
                        name,
                        words: words.into(),
                    });
                }
                (Field::Topics, Go::Topics { of, .. }) => self.swap(Go::topics(&of, words)),
                (Field::Clips, _) => self.swap(Go::clips(words)),
                (Field::Lines, _) => {}
                _ if words.is_empty() => {}
                (_, Go::Results { tab, with, .. }) => self.swap(Go::Results {
                    words: words.into(),
                    tab,
                    page: 1,
                    with,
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
        self.choose(false);
        self.setTitle(Some(&ns(screens::title(&go))));
        outside::going_on(self, &go);
        state.go.replace(go);
        state.lines.take();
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

    /// Start choosing files, or stop.
    fn choose(&self, on: bool) {
        let state = self.ivars();
        let before = state.chosen.replace(on.then(Vec::new));
        if before.is_none() && !on {
            return;
        }
        for id in before.unwrap_or_default() {
            self.mark(&id, false);
        }
        self.bar();
        if on {
            self.say("Tap the files, then what to do with them at the top");
        }
    }

    /// While files are being chosen, a tap on one puts it in or takes it out. False: it does what it always does.
    fn chooses(&self, act: &Act) -> bool {
        let (Act::Open(Go::Item { id, .. }) | Act::Play { id, .. }) = act else {
            return false;
        };
        let on = {
            let mut chosen = self.ivars().chosen.borrow_mut();
            let Some(all) = chosen.as_mut() else {
                return false;
            };
            let had = all.len();
            all.retain(|x| x != id);
            let on = all.len() == had;
            if on {
                all.push(id.clone());
            }
            on
        };
        self.mark(id, on);
        self.bar();
        aloud(if on { "Chosen" } else { "Taken out" });
        true
    }

    fn mark(&self, id: &str, on: bool) {
        for (i, v) in &*self.ivars().files.borrow() {
            if let Some(v) = v.load().filter(|_| i == id) {
                draw::mark(&v, on);
            }
        }
    }

    /// One of the files the screen lists.
    pub fn file(&self, id: &str, v: &UIView) {
        self.ivars()
            .files
            .borrow_mut()
            .push((id.into(), Weak::new(v)));
        // (it's shown again while it's among those chosen)
        let on = self
            .ivars()
            .chosen
            .borrow()
            .as_ref()
            .is_some_and(|c| c.iter().any(|x| x == id));
        if on {
            draw::mark(v, true);
        }
    }

    pub fn act(&self, act: &Act) {
        if self.chooses(act) {
            return;
        }
        match act {
            Act::Choose => {
                let on = self.ivars().chosen.borrow().is_none();
                self.choose(on);
            }
            Act::Narrow {
                title,
                among,
                go,
                into,
            } => {
                let (to, go, into) = (Weak::new(self), go.clone(), into.clone());
                pick::pick(self, title, among, false, move |what, _| {
                    if let (Some(p), Some(what)) = (to.load(), what.as_str()) {
                        p.swap(go.narrowed(&[(into.as_str(), Some(what))]));
                    }
                });
            }
            Act::Open(go) => self.open(go.clone()),
            Act::Swap(go) => self.swap(go.clone()),
            Act::Play { id, name, at } => player::play(self, id, name, *at, true),
            Act::Hear { id, name, at } => player::play(self, id, name, *at, false),
            Act::Copy(text) => self.copy(text),
            Act::CopyFrom(call) => media::copy_from(self, call),
            Act::Send { call, name } => media::send(self, call, name),
            Act::Keep { call, name } => media::keep_file(self, call, name),
            Act::Kept(call) => media::kept_file(self, call),
            Act::LetGo(call) => {
                let done = offline().map_or(Ok(()), |o| o.let_go(call));
                self.reload();
                match done {
                    Ok(()) => aloud("Removed from this device"),
                    Err(why) => ask(self, "This wasn't removed", &why, Vec::new()),
                }
            }
            Act::Menu { title, choices } => {
                let choices = choices
                    .iter()
                    .map(|b| -> Pick {
                        let (to, act) = (Weak::new(self), b.act.clone());
                        let what = move || {
                            if let Some(p) = to.load() {
                                p.act(&act);
                            }
                        };
                        (b.label.clone(), UIAlertActionStyle::Default, Box::new(what))
                    })
                    .collect();
                let sheet = UIAlertControllerStyle::ActionSheet;
                choose(
                    self,
                    (title, ""),
                    choices,
                    ("Cancel", Box::new(|| {})),
                    sheet,
                );
            }
            Act::Write {
                title,
                hint,
                text,
                long,
                tell,
                into,
            } => {
                let (to, tell, into) = (Weak::new(self), tell.clone(), into.clone());
                let then = move |said: String| {
                    if let Some(p) = to.load() {
                        // (what the page is found by, too, once Fusion has it)
                        if tell.renames(&into) {
                            p.ivars().name.replace(Some(said.clone()));
                        }
                        p.tell(tell.with(&into, said));
                    }
                };
                if *long {
                    words::write(self, title, hint, text, then);
                } else {
                    question(self, title, hint, text, "Save", false, then);
                }
            }
            Act::Sure {
                title,
                detail,
                button,
                tell,
            } => {
                let (to, tell) = (Weak::new(self), tell.clone());
                let what: Box<dyn Fn()> = Box::new(move || {
                    if let Some(p) = to.load() {
                        p.tell(tell.clone());
                    }
                });
                choose(
                    self,
                    (title, detail),
                    vec![(button.clone(), UIAlertActionStyle::Destructive, what)],
                    ("Cancel", Box::new(|| {})),
                    UIAlertControllerStyle::Alert,
                );
            }
            Act::File { id, name } => media::open(self, id, name),
            Act::Web(path) => {
                let at = folder()
                    .and_then(|f| f.account())
                    .map(|a| a.web)
                    .unwrap_or_default();
                if at.is_empty() {
                    ask(
                        self,
                        "This is one of your computer's pages",
                        "It opens here once your Fusion can be reached from the web, behind a sign-in. On your computer, turn on Open Fusion to the internet in Settings › Sign-in and remote access. Then sync this device.",
                        Vec::new(),
                    );
                } else {
                    open_inside(self, &format!("{at}{path}"));
                }
            }
            Act::Tell(t) => self.tell(t.clone()),
            Act::Do { tell, said, undo } => self.tell_then(tell.clone(), said, undo.clone()),
            Act::Pick {
                title,
                among,
                new,
                make,
                tell,
                into,
            } => {
                let (to, tell, into) = (Weak::new(self), tell.clone(), into.clone());
                let make = make.clone();
                pick::pick(self, title, among, *new, move |what, new| {
                    if let Some(p) = to.load() {
                        p.tell(tell.picked(&into, what, new, make.as_ref()));
                    }
                });
            }
            Act::HearVoice { name } => player::play_voice(self, name),
            Act::AskAgain => {
                let to = Weak::new(self);
                question(
                    self,
                    "Ask something else",
                    "Your question",
                    "",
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
            Act::Record => crate::sound::record(self),
            Act::Film => crate::film::open(self),
            Act::Screen => crate::screen::open(self),
            Act::Talk => crate::talk::open(self),
            Act::Camera => crate::camera::open(self),
            Act::Scan => crate::camera::scan(self),
            Act::Photos => capture::photos(self),
            Act::Files => capture::files(self),
            Act::Link => capture::link(self),
        }
    }

    /// What this screen shows.
    pub fn go(&self) -> Go {
        self.ivars().go.borrow().clone()
    }

    /// The screen shows this already.
    pub fn shows(&self, go: &Go) -> bool {
        *self.ivars().go.borrow() == *go
    }

    fn renamed(&self, to: &str) {
        if let Go::Item { name, .. }
        | Go::Person { name }
        | Go::InHome { name, .. }
        | Go::Collection { name, .. }
        | Go::Thing { name, .. } = &mut *self.ivars().go.borrow_mut()
        {
            *name = to.into();
            self.setTitle(Some(&ns(to)));
        }
    }

    pub fn copy(&self, text: &str) {
        copy_text(text);
        self.say("Copied");
    }

    /// Say something small that needs no answer: it goes by itself.
    pub fn say(&self, what: &str) {
        self.say_with(what, None);
    }

    fn say_with(&self, what: &str, undo: Option<Tell>) {
        let mtm = self.mtm();
        let Some(view) = self.view() else { return };
        let l = draw::label(
            what,
            &theme::font(15.0, theme::SEMIBOLD),
            &theme::page(),
            mtm,
        );
        let v = UIView::new(mtm);
        v.setBackgroundColor(Some(&theme::ink()));
        v.layer().setCornerRadius(20.0);
        v.setUserInteractionEnabled(undo.is_some());
        v.setTranslatesAutoresizingMaskIntoConstraints(false);
        // (one at a time: a second answer's words take the place of the first's)
        if let Some(before) = self.ivars().saying.replace(Weak::new(&*v)).load() {
            before.removeFromSuperview();
        }
        let line = draw::stack(false, 14.0, mtm);
        line.addArrangedSubview(&l);
        let long = match (&undo, what.len()) {
            (Some(_), _) => 6,
            (None, 21..) => 4,
            _ => 2,
        };
        if let Some(undo) = undo {
            let b = draw::label(
                "Undo",
                &theme::font(15.0, theme::HEAVY),
                &theme::page(),
                mtm,
            );
            draw::give(&b, 1000.0);
            // (its answer, "Undone", takes this one's place)
            let back = Act::Do {
                tell: undo,
                said: "Undone".into(),
                undo: None,
            };
            let tap = draw::tappable(&b, 8.0, 6.0, "Undo", &back, self);
            line.addArrangedSubview(&tap);
        }
        draw::fill(&v, &line, 18.0, 10.0);
        view.addSubview(&v);
        let room = view.safeAreaLayoutGuide();
        NSLayoutConstraint::activateConstraints(
            &NSArray::from_retained_slice(&[
                v.centerXAnchor()
                    .constraintEqualToAnchor(&room.centerXAnchor()),
                v.topAnchor()
                    .constraintEqualToAnchor_constant(&room.topAnchor(), 12.0),
                v.widthAnchor()
                    .constraintLessThanOrEqualToAnchor_constant(&room.widthAnchor(), -2.0 * EDGE),
            ]),
            mtm,
        );
        aloud(what);
        let gone = Weak::new(&*v);
        background(
            mtm,
            move || std::thread::sleep(Duration::from_secs(long)),
            move |(), _| {
                if let Some(v) = gone.load() {
                    v.removeFromSuperview();
                }
            },
        );
    }

    /// A line of the recording this shows, said from `at` on.
    pub fn said(&self, at: f64, v: &UIView) {
        v.layer().setCornerRadius(10.0);
        self.ivars().lines.borrow_mut().push((at, Weak::new(v)));
    }

    /// `id` is heard, and is at `at`: its line is marked and kept in sight.
    pub fn follow(&self, id: &str, at: f64) {
        let state = self.ivars();
        let this = matches!(&*state.go.borrow(), Go::Item { id: i, .. } | Go::Find { id: i, .. } if i == id);
        let Some((scroll, _)) = state.content.get().filter(|_| this) else {
            return;
        };
        if scroll.isDragging() || scroll.isDecelerating() {
            state.moved.set(Some(Instant::now()));
        }
        let (now, near) = {
            let lines = state.lines.borrow();
            let i = lines.partition_point(|(t, _)| *t <= at + 0.05);
            let v = i
                .checked_sub(1)
                .and_then(|i| lines.get(i))
                .and_then(|(_, v)| v.load());
            (v, i + NEAR > lines.len())
        };
        let before = state.heard.borrow().load();
        if now.as_deref().map(std::ptr::from_ref) == before.as_deref().map(std::ptr::from_ref) {
            return;
        }
        state
            .heard
            .replace(now.as_deref().map(Weak::new).unwrap_or_default());
        if let Some(b) = before {
            b.setBackgroundColor(None);
        }
        if near && let Some(b) = state.next.take().load() {
            b.sendActionsForControlEvents(UIControlEvents::TouchUpInside);
        }
        let Some(v) = now else { return };
        v.setBackgroundColor(Some(&theme::source()));
        // (whoever is reading elsewhere isn't pulled away)
        const LEFT_ALONE: Duration = Duration::from_secs(4);
        if state.moved.get().is_some_and(|m| m.elapsed() < LEFT_ALONE) {
            return;
        }
        let r = v.convertRect_toView(v.bounds(), Some(scroll));
        let inset = scroll.adjustedContentInset();
        let top = scroll.contentOffset().y + inset.top;
        let tall = scroll.bounds().size.height - inset.top - inset.bottom;
        if r.origin.y >= top && r.origin.y + r.size.height <= top + tall {
            return;
        }
        let most = (scroll.contentSize().height + inset.bottom - scroll.bounds().size.height)
            .max(-inset.top);
        let to = (r.origin.y - inset.top - tall / 3.0).clamp(-inset.top, most);
        scroll.setContentOffset_animated(CGPoint::new(0.0, to), true);
    }

    /// The player's bar stands at the foot, over what scrolls; None: it's gone.
    pub fn bar_room(&self, bar: Option<&UIView>) {
        let state = self.ivars();
        let (Some(view), Some((scroll, _))) = (self.view(), state.content.get()) else {
            return;
        };
        let was = state.bar.borrow().load();
        if let (Some(a), Some(b)) = (bar, &was)
            && std::ptr::eq(a, &**b)
            && a.superview().is_some_and(|s| std::ptr::eq(&*s, &*view))
        {
            return;
        }
        let mut room = 0.0;
        if let Some(bar) = bar {
            bar.removeFromSuperview();
            bar.setTranslatesAutoresizingMaskIntoConstraints(false);
            view.addSubview(bar);
            NSLayoutConstraint::activateConstraints(
                &NSArray::from_retained_slice(&[
                    bar.leadingAnchor()
                        .constraintEqualToAnchor(&view.leadingAnchor()),
                    bar.trailingAnchor()
                        .constraintEqualToAnchor(&view.trailingAnchor()),
                    bar.bottomAnchor()
                        .constraintEqualToAnchor(&view.safeAreaLayoutGuide().bottomAnchor()),
                ]),
                self.mtm(),
            );
            view.layoutIfNeeded();
            room = bar.bounds().size.height;
        }
        state.bar.replace(bar.map(Weak::new).unwrap_or_default());
        let mut inset = scroll.contentInset();
        inset.bottom = room;
        scroll.setContentInset(inset);
    }

    fn tell(&self, t: Tell) {
        self.tell_then(t, "", None);
    }

    /// Tell Fusion, and once it has it, say so ("": nothing) with a way back.
    fn tell_then(&self, t: Tell, said: &str, undo: Option<Tell>) {
        let (to, said, leaves) = (Weak::new(self), said.to_string(), t.leaves());
        let name = self.ivars().name.take();
        self.busy(true);
        background(
            self.mtm(),
            move || {
                let folder = folder().ok_or_else(|| Problem::Said(NO_FOLDER.into()))?;
                with_fusion(|c, _| changes::tell(&folder, c, &t))
            },
            move |r, _| {
                let Some(p) = to.load() else { return };
                p.busy(false);
                match r {
                    Ok(told) => {
                        p.choose(false);
                        if told == Told::Waits {
                            p.say_with(WAITS, None);
                        } else if !said.is_empty() {
                            p.say_with(&said, undo);
                        }
                        if let Some(name) = name {
                            p.renamed(&name);
                        }
                        // (what it showed is gone: back to where it was opened)
                        let back = p
                            .navigationController()
                            .filter(|n| leaves && n.viewControllers().len() > 1);
                        match back {
                            Some(n) => {
                                n.popViewControllerAnimated(true);
                            }
                            None => p.reload(),
                        }
                    }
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

/// VoiceOver says it.
pub fn aloud(what: &str) {
    // SAFETY: a constant of UIKit's, and words to read out
    unsafe {
        UIAccessibilityPostNotification(UIAccessibilityAnnouncementNotification, Some(&ns(what)));
    }
}

/// What to say on top while the computer is away; `old`: from when what's shown is.
fn away_line(old: Option<i64>) -> Option<String> {
    let folder = folder()?;
    let away = kept().is_some_and(|k| k.is_away());
    let waiting = outbox::waiting(&folder).len() + changes::waiting(&folder);
    notice(away, old, waiting, &clock())
}

const WAITS: &str = "Kept on this device until your computer is connected";

fn load(go: &Go) -> Result<Page, Problem> {
    let folder = folder().ok_or_else(|| Problem::Said(NO_FOLDER.into()))?;
    let waiting = outbox::waiting(&folder);
    with_fusion(|c, a| {
        let here = Here {
            account: Some(a),
            clock: clock(),
            waiting: &waiting,
            offline: &offline().map(|o| o.all()).unwrap_or_default(),
        };
        let page = screens::load(go, c, &here)?;
        Ok(Page {
            away: away_line(c.old()),
            ..page
        })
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
