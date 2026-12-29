//! The keyboard. `fusion_phone::keyboard` decides what the keys are and what a press does; this draws them, carries
//! out what it answers and, with Full Access, asks the owner's Fusion.
//!
//! No borrow of the state is held while UIKit is called: a change to the text may come straight back as
//! `textDidChange:`.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use fusion_dictionary::writing::{Shown, Writing};
use fusion_dictionary::{Entry, Index};
use fusion_phone::client::Clip;
use fusion_phone::dictate::End;
use fusion_phone::keyboard::{
    Act, Cap, Chip, Do, Field, Fix, Key, Keyboard, Order, Panel, Remote, Row, Shift, fixes, kind_of,
};
use fusion_phone::links::DICTATE;
use fusion_phone::now_ms;
use objc2::rc::{Allocated, Retained, Weak};
use objc2::runtime::{AnyObject, Bool, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_core_foundation::CGFloat;
use objc2_foundation::{
    NSArray, NSBundle, NSDateFormatter, NSDictionary, NSIndexPath, NSInteger, NSLocale, NSNotFound,
    NSObjectProtocol, NSRange, NSString, NSTimer, NSURL,
};
use objc2_ui_kit::{
    NSDirectionalEdgeInsets, NSIndexPathUIKitAdditions, NSLayoutConstraint, NSLineBreakMode,
    NSObjectUIAccessibility, NSTextAlignment, UIAccessibilityTraitKeyboardKey, UIApplication,
    UIButton, UIButtonConfiguration, UIColor, UIControlEvents, UIControlState, UIEvent, UIFont,
    UIGestureRecognizerState, UIInputViewController, UIKeyInput, UIKeyboardAppearance, UILabel,
    UILongPressGestureRecognizer, UIResponder, UIReturnKeyType, UIScrollView, UIScrollViewDelegate,
    UITableView, UITableViewCell, UITableViewDataSource, UITableViewDelegate,
    UITextAutocapitalizationType, UITextChecker, UITextDocumentProxy, UITextInputDelegate,
    UITraitCollection, UITraitEnvironment, UIUserInterfaceIdiom, UIUserInterfaceSizeClass,
    UIUserInterfaceStyle, UIView,
};

use crate::face::{Ground, KeyFace, Pane, Pop, mark, rect, symbol};
use crate::list::{Answered, Item, cell_for, fill};
use crate::platform::{NO_FOLDER, background, folder, new_id, ns, sync, text_trait};
use crate::screens::{clip_text, keep_prompt, look, reword};
use crate::theme;

const BAR: CGFloat = 46.0;
/// The Fusion button and the pencil, at the ends of the bar.
const END: CGFloat = 48.0;
/// The microphone, beside the pencil.
const MICROPHONE: CGFloat = 42.0;
/// An emoji on the bar.
const EMOJI: CGFloat = 40.0;
/// How long the pencil is held for its menu, in seconds.
const HELD: f64 = 0.35;
/// The most words whose spelling is remembered.
const SPELLED: usize = 2000;
/// How long the typing rests before the archive is asked.
const REST_MS: u64 = 300;
/// Held Delete: how often it repeats, and how many turns it waits first.
const REPEAT: f64 = 0.09;
const WAIT: u32 = 4;
/// Sync again when the last one is older than this, as the keyboard opens.
const STALE_MS: i64 = 60_000;
/// How often, in seconds, what the app hears is read while it listens.
const LISTEN: f64 = 0.3;

const FULL_ACCESS: &str =
    "Turn on Allow Full Access for Fusion in Settings › General › Keyboard › Keyboards";

struct Drawn {
    /// All that's drawn is in it. Its height is the keyboard's: iOS sizes the keyboard to it, and room it gives beyond
    /// that is above.
    root: Retained<UIView>,
    bar: Retained<UIView>,
    /// What's being searched for, or a message.
    label: Retained<UILabel>,
    table: Retained<UITableView>,
    height: Retained<NSLayoutConstraint>,
    fusion: Retained<UIButton>,
    /// How many words before the cursor look misspelled.
    count: Retained<UILabel>,
    microphone: Retained<UIButton>,
    pencil: Retained<UIButton>,
    pop: Pop,
}

#[derive(Default)]
pub struct State {
    keyboard: RefCell<Keyboard>,
    index: RefCell<Index>,
    /// The dictionary's file when `index` was read from it.
    stamp: Cell<Option<SystemTime>>,
    drawn: OnceCell<Drawn>,
    caps: RefCell<Vec<Vec<Cap>>>,
    keys: RefCell<Vec<KeyFace>>,
    chips: RefCell<Vec<Chip>>,
    chip_buttons: RefCell<Vec<Retained<UIButton>>>,
    /// The keyboard's width when they were placed last.
    chip_room: Cell<CGFloat>,
    rows: RefCell<Vec<Row>>,
    clips: RefCell<Vec<Clip>>,
    /// Said on the bar until the next press.
    notice: RefCell<String>,
    /// Counts what was looked for: an older answer is dropped.
    turn: Cell<u64>,
    repeat: RefCell<Option<Retained<NSTimer>>>,
    /// The key that shows it's pressed.
    down: Cell<Option<Key>>,
    checker: OnceCell<Retained<UITextChecker>>,
    /// The language iOS checks spelling in, and what it said of the words so far (None: right).
    language: OnceCell<String>,
    spelled: RefCell<HashMap<String, Option<Vec<String>>>>,
    fixes: RefCell<Vec<Fix>>,
    /// 5/4 is 5 April here.
    day_first: OnceCell<bool>,
    /// The pencil's templates and tones; None until they're read.
    templates: RefCell<Option<Shown>>,
    /// What's drawn in place of the keys.
    panel: RefCell<Option<Panel>>,
    pane: RefCell<Option<Pane>>,
    /// The order waited for: the thread that asks for it stops when it's another.
    wanted: Arc<AtomicU64>,
    /// The app listens for this wish, and when to look what it heard.
    hearing: Cell<i64>,
    ears: RefCell<Option<Retained<NSTimer>>>,
}

define_class!(
    // SAFETY: UIInputViewController may be subclassed; its overridden methods call super; FusionKeyboard has no Drop.
    #[unsafe(super(UIInputViewController))]
    #[thread_kind = MainThreadOnly]
    #[name = "FusionKeyboard"]
    #[ivars = State]
    pub struct FusionKeyboard;

    unsafe impl NSObjectProtocol for FusionKeyboard {}

    impl FusionKeyboard {
        // the designated initializer: iOS makes the keyboard through it, and so does -init
        #[unsafe(method_id(initWithNibName:bundle:))]
        fn init_with_nib(this: Allocated<Self>, name: Option<&NSString>, bundle: Option<&NSBundle>) -> Retained<Self> {
            let this = this.set_ivars(State::default());
            // SAFETY: the superclass's own initializer, with its arguments
            unsafe { msg_send![super(this), initWithNibName: name, bundle: bundle] }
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
            self.opened();
        }

        #[unsafe(method(viewWillDisappear:))]
        fn view_will_disappear(&self, animated: bool) {
            self.stop_repeat();
            // (the app goes on listening; the words go in when the keyboard is back)
            self.stop_ears();
            // SAFETY: the superclass's own method, with its argument
            let () = unsafe { msg_send![super(self), viewWillDisappear: animated] };
        }

        // (after: `root` has its size then)
        #[unsafe(method(viewDidLayoutSubviews))]
        fn view_did_layout(&self) {
            // SAFETY: the superclass's own method
            let () = unsafe { msg_send![super(self), viewDidLayoutSubviews] };
            self.arrange();
        }

        // light turned dark, or back, while the keyboard is up: the keys are painted for one of them
        #[unsafe(method(traitCollectionDidChange:))]
        fn traits_changed(&self, old: Option<&UITraitCollection>) {
            // SAFETY: the superclass's own method, with its argument
            let () = unsafe { msg_send![super(self), traitCollectionDidChange: old] };
            self.draw();
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, b: &UIButton) {
            let Some(key) = self.key_of(b) else { return };
            if matches!(key, Key::Return | Key::Search | Key::Globe) {
                return;
            }
            self.pressed(b, key);
            self.press(key);
            if key == Key::Delete {
                self.start_repeat();
            }
        }

        #[unsafe(method(keyUp:))]
        fn key_up(&self, b: &UIButton) {
            self.stop_repeat();
            self.let_go();
            if let Some(key @ (Key::Return | Key::Search)) = self.key_of(b) {
                self.press(key);
            }
        }

        #[unsafe(method(keyLeft:))]
        fn key_left(&self, _b: &UIButton) {
            self.stop_repeat();
            self.let_go();
        }

        #[unsafe(method(fusionPressed:))]
        fn fusion_pressed(&self, _b: &UIButton) {
            self.ivars().notice.borrow_mut().clear();
            self.ivars().keyboard.borrow_mut().help();
            self.refresh();
        }

        #[unsafe(method(microphonePressed:))]
        fn microphone_pressed(&self, _b: &UIButton) {
            self.ivars().notice.borrow_mut().clear();
            let does = self.ivars().keyboard.borrow_mut().listen();
            self.act(does);
            self.refresh();
        }

        #[unsafe(method(pencilPressed:))]
        fn pencil_pressed(&self, _b: &UIButton) {
            self.pencil(false);
        }

        #[unsafe(method(pencilHeld:))]
        fn pencil_held(&self, g: &UILongPressGestureRecognizer) {
            if g.state() == UIGestureRecognizerState::Began {
                self.pencil(true);
            }
        }

        #[unsafe(method(tilePressed:))]
        fn tile_pressed(&self, b: &UIButton) {
            let act = usize::try_from(b.tag()).ok().and_then(|n| {
                let p = self.ivars().panel.borrow();
                let p = p.as_ref()?;
                let all = p.groups.iter().flat_map(|g| &g.1).chain(&p.buttons);
                all.map(|t| t.act.clone()).nth(n)
            });
            if let Some(a) = act {
                self.pick(&a);
            }
        }

        // a tap switches keyboards, a hold lists them: iOS does both
        #[unsafe(method(globe:event:))]
        fn globe(&self, b: &UIButton, event: Option<&UIEvent>) {
            if let (Some(Key::Globe), Some(e)) = (self.key_of(b), event) {
                self.handleInputModeListFromView_withEvent(b, e);
            }
        }

        #[unsafe(method(chipPressed:))]
        fn chip_pressed(&self, b: &UIButton) {
            let chip = usize::try_from(b.tag())
                .ok()
                .and_then(|n| self.ivars().chips.borrow().get(n).cloned());
            if let Some(c) = chip {
                self.ivars().notice.borrow_mut().clear();
                let does = self.ivars().keyboard.borrow_mut().tap(&c);
                self.act(does);
                self.refresh();
            }
        }
    }

    unsafe impl UITextInputDelegate for FusionKeyboard {
        #[unsafe(method(selectionWillChange:))]
        fn selection_will_change(&self, _input: Option<&AnyObject>) {}

        #[unsafe(method(selectionDidChange:))]
        fn selection_did_change(&self, _input: Option<&AnyObject>) {
            self.refresh();
        }

        // (required since iOS 18.4: a keyboard has no use for a chat's messages, and doesn't read them)
        #[unsafe(method(conversationContext:didChange:))]
        fn conversation_did_change(&self, _context: Option<&AnyObject>, _input: Option<&AnyObject>) {}

        #[unsafe(method(textWillChange:))]
        fn text_will_change(&self, _input: Option<&AnyObject>) {}

        #[unsafe(method(textDidChange:))]
        fn text_did_change(&self, _input: Option<&AnyObject>) {
            self.refresh();
        }
    }

    unsafe impl UITableViewDataSource for FusionKeyboard {
        #[unsafe(method(tableView:numberOfRowsInSection:))]
        fn count_rows(&self, _table: &UITableView, _section: NSInteger) -> NSInteger {
            self.ivars().rows.borrow().len() as NSInteger
        }

        #[unsafe(method_id(tableView:cellForRowAtIndexPath:))]
        fn cell(&self, table: &UITableView, at: &NSIndexPath) -> Retained<UITableViewCell> {
            let cell = cell_for(table, self.mtm());
            if let Some(r) = self.row(at) {
                fill(
                    &cell,
                    &Item {
                        title: r.pick.text.chars().take(300).collect(),
                        detail: r.pick.hint.clone(),
                        icon: if !r.pick.entry.is_empty() {
                            "character.book.closed"
                        } else if !r.pick.clip.is_empty() {
                            "doc.on.clipboard"
                        } else {
                            "doc.text.magnifyingglass"
                        },
                        tap: false,
                        delete: false,
                    },
                );
                cell.setBackgroundColor(Some(&UIColor::clearColor()));
            }
            cell
        }
    }

    unsafe impl UIScrollViewDelegate for FusionKeyboard {
        #[unsafe(method(scrollViewDidScroll:))]
        fn scrolled(&self, _view: &UIScrollView) {
            if let Ok(p) = self.ivars().pane.try_borrow()
                && let Some(p) = p.as_ref()
            {
                p.hint();
            }
        }
    }

    unsafe impl UITableViewDelegate for FusionKeyboard {
        #[unsafe(method(tableView:didSelectRowAtIndexPath:))]
        fn selected(&self, _table: &UITableView, at: &NSIndexPath) {
            if let Some(r) = self.row(at) {
                let does = self.ivars().keyboard.borrow_mut().choose(&r);
                self.act(does);
                self.refresh();
            }
        }
    }
);

/// What VoiceOver says for a key that shows a symbol.
fn spoken(k: Key) -> &'static str {
    match k {
        Key::Shift => "Shift",
        Key::Delete => "Delete",
        Key::Globe => "Next keyboard",
        Key::Search => "Search Fusion",
        _ => "",
    }
}

fn edges(across: CGFloat, down: CGFloat) -> NSDirectionalEdgeInsets {
    NSDirectionalEdgeInsets {
        top: down,
        leading: across,
        bottom: down,
        trailing: across,
    }
}

impl FusionKeyboard {
    fn mtm(&self) -> MainThreadMarker {
        MainThreadOnly::mtm(self)
    }

    fn key_of(&self, b: &UIButton) -> Option<Key> {
        let n = usize::try_from(b.tag()).ok()?;
        self.ivars()
            .caps
            .borrow()
            .iter()
            .flatten()
            .nth(n)
            .map(|c| c.key)
    }

    fn row(&self, at: &NSIndexPath) -> Option<Row> {
        let n = usize::try_from(at.row()).ok()?;
        self.ivars().rows.borrow().get(n).cloned()
    }

    fn before(&self) -> String {
        self.textDocumentProxy()
            .documentContextBeforeInput()
            .map(|s| s.to_string())
            .unwrap_or_default()
    }

    fn chosen(&self) -> String {
        self.textDocumentProxy()
            .selectedText()
            .map(|s| s.to_string())
            .unwrap_or_default()
    }

    /// The pencil's templates: those Fusion told of, or the ones that come with it.
    fn templates(&self) -> Shown {
        self.ivars()
            .templates
            .borrow_mut()
            .get_or_insert_with(|| {
                folder().map_or_else(|| Writing::default().shown(), |f| f.templates())
            })
            .clone()
    }

    fn pencil(&self, held: bool) {
        let s = self.ivars();
        s.notice.borrow_mut().clear();
        let (before, selected, all) = (self.before(), self.chosen(), self.templates());
        let field = Field {
            before: &before,
            selected: &selected,
        };
        let does = s.keyboard.borrow_mut().pencil(held, field, &all);
        self.act(does);
        self.refresh();
    }

    /// Something in the panel was tapped.
    fn pick(&self, act: &Act) {
        let s = self.ivars();
        s.notice.borrow_mut().clear();
        let (before, selected, all) = (self.before(), self.chosen(), self.templates());
        let field = Field {
            before: &before,
            selected: &selected,
        };
        let does = s.keyboard.borrow_mut().pick(act, field, &all);
        self.act(does);
        self.refresh();
    }

    /// Have Fusion write it; the answer comes to the panel, unless something else is wanted by then.
    fn write(&self, order: Order) {
        let s = self.ivars();
        let turn = order.turn;
        s.wanted.store(turn, Ordering::Relaxed);
        if !self.hasFullAccess() {
            let why = format!("{FULL_ACCESS} to write with AI.");
            s.keyboard.borrow_mut().written(turn, Err(why));
            return;
        }
        let wanted = s.wanted.clone();
        let to: Weak<Self> = Weak::new(self);
        background(
            self.mtm(),
            move || reword(&order, &|| wanted.load(Ordering::Relaxed) != turn),
            move |r, _| {
                let Some(k) = to.load() else { return };
                let r = r.map_err(|p| p.to_string());
                let shown = k.ivars().keyboard.borrow_mut().written(turn, r);
                if shown {
                    k.draw();
                }
            },
        );
    }

    /// Have the app listen: iOS gives a keyboard no microphone. The app opens, and hears only because of the wish left
    /// in the shared folder just now.
    fn listen(&self) {
        let asked = if self.hasFullAccess() {
            folder()
                .ok_or(NO_FOLDER.to_string())
                .and_then(|f| f.ask_to_listen(now_ms()))
        } else {
            Err(format!("{FULL_ACCESS} to dictate."))
        };
        let mut k = self.ivars().keyboard.borrow_mut();
        match asked {
            Ok(id) => k.listening(id),
            Err(why) => return k.unheard(&why),
        }
        drop(k);
        self.open_app();
    }

    /// Open Fusion's own app. A keyboard has no call for it, so the app it's in is asked, up the chain of responders.
    /// Where that no longer works, the panel says to open Fusion by hand.
    fn open_app(&self) {
        let Some(url) = NSURL::URLWithString(&ns(DICTATE)) else {
            return;
        };
        let name = sel!(openURL:options:completionHandler:);
        let mut at: Option<Retained<UIResponder>> = self.nextResponder();
        while let Some(r) = at {
            if r.respondsToSelector(name) {
                let none: Option<&block2::Block<dyn Fn(Bool)>> = None;
                // (UIApplication takes a dictionary there, and a scene, which comes first on iOS 26, an object of its own
                // or none: given a dictionary, it stops the keyboard)
                let options = r
                    .downcast_ref::<UIApplication>()
                    .map(|_| NSDictionary::<AnyObject, AnyObject>::new());
                let options = options.as_deref();
                // SAFETY: it answers to the method of UIApplication or of UIScene, called with its arguments and no block
                let () = unsafe {
                    msg_send![&*r, openURL: &*url, options: options, completionHandler: none]
                };
                return;
            }
            at = r.nextResponder();
        }
    }

    fn stop_ears(&self) {
        if let Some(t) = self.ivars().ears.take() {
            t.invalidate();
        }
    }

    /// Look now and then what the app heard, for as long as words are waited for. Closed before they came: tell it.
    fn follow_ears(&self) {
        let s = self.ivars();
        let now = s.keyboard.borrow().hearing();
        let was = s.hearing.replace(now);
        if was != 0
            && was != now
            && let Some(f) = folder()
        {
            // (words that went in are taken off the device by the same call)
            let _ = f.stop_listening(was, End::Drop);
        }
        if now == 0 {
            return self.stop_ears();
        }
        if s.ears.borrow().is_some() {
            return;
        }
        let to: Weak<Self> = Weak::new(self);
        let block = block2::RcBlock::new(move |timer: NonNull<NSTimer>| match to.load() {
            Some(k) => k.hear(),
            // SAFETY: the timer passes itself, for the length of this call
            None => unsafe { timer.as_ref() }.invalidate(),
        });
        // SAFETY: scheduled on the main run loop, where the block runs and `self` lives
        let timer =
            unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(LISTEN, true, &block) };
        s.ears.replace(Some(timer));
    }

    fn hear(&self) {
        let said = folder().and_then(|f| f.said());
        let before = self.before();
        let does = self
            .ivars()
            .keyboard
            .borrow_mut()
            .heard(said.as_ref(), &before, now_ms());
        if does.is_empty() {
            return self.draw();
        }
        self.act(does);
        self.refresh();
    }

    fn keep(&self, name: String, ask: String) {
        let to: Weak<Self> = Weak::new(self);
        background(
            self.mtm(),
            move || keep_prompt(&name, &ask),
            move |r, _| {
                let Some(k) = to.load() else { return };
                match r {
                    Ok(all) => drop(k.ivars().templates.replace(Some(all))),
                    Err(p) => k.ivars().keyboard.borrow_mut().not_kept(&p.to_string()),
                }
                k.draw();
            },
        );
    }

    /// The language to check spelling in: the first of the person's that iOS has a dictionary for.
    fn language(&self) -> &str {
        self.ivars().language.get_or_init(|| {
            let has: Vec<String> = UITextChecker::availableLanguages(self.mtm())
                .iter()
                .map(|l| l.to_string())
                .collect();
            NSLocale::preferredLanguages()
                .iter()
                .map(|l| l.to_string().replace('-', "_"))
                .find_map(|l| {
                    let base = l.split('_').next().unwrap_or_default().to_string();
                    has.iter().find(|h| **h == l || **h == base).cloned()
                })
                .unwrap_or_else(|| "en_US".into())
        })
    }

    fn checker(&self) -> Retained<UITextChecker> {
        let mtm = self.mtm();
        self.ivars()
            .checker
            .get_or_init(|| UITextChecker::new(mtm))
            .clone()
    }

    /// iOS's guesses for a word it doesn't know; None: it does.
    fn spell(&self, word: &str) -> Option<Vec<String>> {
        let known = &self.ivars().spelled;
        if let Some(k) = known.borrow().get(word) {
            return k.clone();
        }
        let (c, text, language) = (self.checker(), ns(word), ns(self.language()));
        let whole = NSRange::new(0, word.encode_utf16().count());
        let wrong = c.rangeOfMisspelledWordInString_range_startingAt_wrap_language(
            &text, whole, 0, false, &language,
        );
        let out = (wrong.location != NSNotFound as usize).then(|| {
            c.guessesForWordRange_inString_language(whole, &text, &language)
                .map(|l| l.iter().take(8).map(|s| s.to_string()).collect())
                .unwrap_or_default()
        });
        let mut known = known.borrow_mut();
        if known.len() >= SPELLED {
            known.clear();
        }
        known.insert(word.into(), out.clone());
        out
    }

    fn day_first(&self) -> bool {
        *self.ivars().day_first.get_or_init(|| {
            NSDateFormatter::dateFormatFromTemplate_options_locale(
                &ns("Md"),
                0,
                Some(&NSLocale::currentLocale()),
            )
            .map(|f| f.to_string())
            .is_none_or(|f| f.find('d') < f.find('M'))
        })
    }

    /// What the text field asks of a keyboard.
    fn asked(&self, name: Sel) -> NSInteger {
        let text = self.textDocumentProxy();
        text_trait((*text).as_ref(), name)
    }

    fn dark(&self) -> bool {
        // SAFETY: reading a trait has no requirements
        let style = unsafe { self.traitCollection().userInterfaceStyle() };
        style == UIUserInterfaceStyle::Dark
            || self.asked(sel!(keyboardAppearance)) == UIKeyboardAppearance::Dark.0
    }

    /// The height of a row of keys, and of the search's list.
    fn heights(&self) -> (CGFloat, CGFloat) {
        let t = self.traitCollection();
        // SAFETY: reading a trait has no requirements
        let (idiom, tall) = unsafe { (t.userInterfaceIdiom(), t.verticalSizeClass()) };
        if idiom == UIUserInterfaceIdiom::Pad {
            (64.0, 240.0)
        } else if tall == UIUserInterfaceSizeClass::Compact {
            (38.0, 80.0)
        } else {
            (54.0, 168.0)
        }
    }

    fn build(&self) {
        let mtm = self.mtm();
        let Some(view) = self.view() else { return };
        // (iOS gives a keyboard no touch where nothing is drawn: without this, one between two keys, beside the cross or
        // between the panel's buttons is lost)
        view.setBackgroundColor(Some(&UIColor::colorWithWhite_alpha(0.5, 0.01)));
        let root = UIView::new(mtm);
        root.setTranslatesAutoresizingMaskIntoConstraints(false);
        view.addSubview(&root);
        let bar = UIView::new(mtm);
        let label = UILabel::new(mtm);
        // SAFETY: a label may have a font and a color
        unsafe {
            label.setFont(Some(&UIFont::systemFontOfSize(16.0)));
            label.setTextColor(Some(&UIColor::secondaryLabelColor()));
        }
        label.setNumberOfLines(2);
        label.setAdjustsFontSizeToFitWidth(true);
        label.setMinimumScaleFactor(0.6);
        bar.addSubview(&label);
        let end = |says: &str, action: Sel| {
            let b = UIButton::new(mtm);
            b.setAccessibilityLabel(Some(&ns(says)), mtm);
            // SAFETY: FusionKeyboard has both methods, which take the button
            unsafe {
                b.addTarget_action_forControlEvents(
                    Some(self),
                    action,
                    UIControlEvents::TouchUpInside,
                );
            }
            bar.addSubview(&b);
            b
        };
        let fusion = end("Fusion", sel!(fusionPressed:));
        fusion.setImage_forState(Some(&mark(30.0, &theme::accent())), UIControlState::Normal);
        let count = UILabel::new(mtm);
        // SAFETY: a label may have a font and a color
        unsafe {
            count.setFont(Some(&UIFont::systemFontOfSize_weight(
                11.0,
                theme::SEMIBOLD,
            )));
            count.setTextColor(Some(&UIColor::whiteColor()));
        }
        count.setTextAlignment(NSTextAlignment::Center);
        count.setBackgroundColor(Some(&UIColor::systemRedColor()));
        count.layer().setCornerRadius(8.0);
        count.setClipsToBounds(true);
        count.setHidden(true);
        fusion.addSubview(&count);
        let microphone = end("Dictate", sel!(microphonePressed:));
        // SAFETY: a button may have any color
        unsafe { microphone.setTintColor(Some(&theme::accent())) };
        microphone.setImage_forState(symbol("mic", 20.0).as_deref(), UIControlState::Normal);
        microphone.setAccessibilityHint(
            Some(&ns("Opens Fusion, which listens. Then come back here.")),
            mtm,
        );
        let pencil = end("Write with AI", sel!(pencilPressed:));
        // SAFETY: a button may have any color
        unsafe { pencil.setTintColor(Some(&theme::accent())) };
        pencil.setAccessibilityHint(
            Some(&ns("Double-tap and hold for tones and your own prompts.")),
            mtm,
        );
        // SAFETY: FusionKeyboard has pencilHeld:, which takes the recognizer
        let hold = unsafe {
            UILongPressGestureRecognizer::initWithTarget_action(
                UILongPressGestureRecognizer::alloc(mtm),
                Some(self),
                Some(sel!(pencilHeld:)),
            )
        };
        hold.setMinimumPressDuration(HELD);
        pencil.addGestureRecognizer(&hold);
        let table = UITableView::new(mtm);
        table.setBackgroundColor(Some(&UIColor::clearColor()));
        // SAFETY: FusionKeyboard has the methods of both, and outlives its view
        unsafe {
            table.setDataSource(Some(ProtocolObject::from_ref(self)));
            table.setDelegate(Some(ProtocolObject::from_ref(self)));
        }
        root.addSubview(&bar);
        root.addSubview(&table);
        // (its full height from the start: what's above a keyboard is placed as it comes up, not as it grows)
        let (key, _) = self.heights();
        let height = root
            .heightAnchor()
            .constraintEqualToConstant(BAR + 4.0 * key);
        // (iOS sets a height of its own while the keyboard slides in: this one gives way)
        height.setPriority(999.0);
        let top = root.topAnchor().constraintEqualToAnchor(&view.topAnchor());
        top.setPriority(750.0);
        NSLayoutConstraint::activateConstraints(
            &NSArray::from_retained_slice(&[
                height.clone(),
                top,
                root.topAnchor()
                    .constraintGreaterThanOrEqualToAnchor(&view.topAnchor()),
                root.bottomAnchor()
                    .constraintEqualToAnchor(&view.bottomAnchor()),
                root.leadingAnchor()
                    .constraintEqualToAnchor(&view.leadingAnchor()),
                root.trailingAnchor()
                    .constraintEqualToAnchor(&view.trailingAnchor()),
            ]),
            mtm,
        );
        let _ = self.ivars().drawn.set(Drawn {
            root,
            bar,
            label,
            table,
            height,
            fusion,
            count,
            microphone,
            pencil,
            pop: Pop::new(mtm),
        });
    }

    /// The keyboard came up.
    fn opened(&self) {
        self.reread();
        self.ivars().templates.take();
        let (before, selected) = (self.before(), self.chosen());
        self.ivars().keyboard.borrow_mut().reopened(Field {
            before: &before,
            selected: &selected,
        });
        // what was dictated for it, also when iOS made the keyboard afresh meanwhile
        let id = folder().and_then(|f| f.dictating(now_ms()));
        if let Some(id) = id
            && self.ivars().keyboard.borrow().hearing() != id
        {
            self.ivars().keyboard.borrow_mut().listening(id);
        }
        self.refresh();
        if !self.hasFullAccess() {
            return;
        }
        let Some(f) = folder().filter(|f| f.account().is_some()) else {
            return;
        };
        self.ivars().clips.replace(f.clips());
        if now_ms() - f.synced().at < STALE_MS {
            return;
        }
        let to: Weak<Self> = Weak::new(self);
        // (a sync that fails is tried again next time; the app says why under Set up)
        background(
            self.mtm(),
            || drop(sync()),
            move |(), _| {
                if let Some(k) = to.load() {
                    if let Some(f) = folder() {
                        k.ivars().clips.replace(f.clips());
                        k.ivars().templates.replace(Some(f.templates()));
                    }
                    k.reread();
                    k.refresh();
                }
            },
        );
    }

    /// Read the dictionary again if its file changed.
    fn reread(&self) {
        let s = self.ivars();
        let Some(f) = folder() else { return };
        let stamp = f.stamp();
        if stamp == s.stamp.get() && stamp.is_some() {
            return;
        }
        if let Ok(store) = f.look() {
            s.index.replace(store.index());
            s.stamp.set(stamp);
        }
    }

    fn press(&self, key: Key) {
        let s = self.ivars();
        s.notice.borrow_mut().clear();
        let (before, selected, all) = (self.before(), self.chosen(), self.templates());
        let field = Field {
            before: &before,
            selected: &selected,
        };
        let does = s
            .keyboard
            .borrow_mut()
            .press(key, field, &s.index.borrow(), &all, now_ms());
        self.act(does);
        if matches!(key, Key::Shift | Key::Page(_)) {
            // the text didn't move: only the keys change
            self.draw();
        } else {
            self.refresh();
        }
    }

    fn act(&self, does: Vec<Do>) {
        let text = self.textDocumentProxy();
        for d in does {
            match d {
                Do::Delete(n) => (0..n).for_each(|_| text.deleteBackward()),
                Do::Insert(t) => text.insertText(&ns(&t)),
                Do::NextKeyboard => self.advanceToNextInputMode(),
                Do::Look(q) => self.look(q),
                Do::Used(id) => {
                    if self.hasFullAccess() {
                        // (a use that isn't counted only changes an order)
                        std::thread::spawn(move || {
                            folder()
                                .map(|f| f.dictionary(|s| s.used(&id).map_err(|e| e.to_string())))
                        });
                    }
                }
                Do::Clip(id) => self.whole_clip(id),
                Do::Add(word) => self.add(&word),
                Do::Write(order) => self.write(order),
                Do::Listen => self.listen(),
                Do::Enough(id) => {
                    if let Some(f) = folder() {
                        // (not written: it stops by itself, and Cancel is there)
                        let _ = f.stop_listening(id, End::Enough);
                    }
                }
                Do::Keep { name, ask } => self.keep(name, ask),
            }
        }
    }

    fn add(&self, word: &str) {
        let done = if self.hasFullAccess() {
            folder().ok_or(NO_FOLDER.to_string()).and_then(|f| {
                f.dictionary(|s| {
                    s.add(Entry::new(&new_id(), kind_of(word), word, now_ms()))
                        .map_err(|e| e.to_string())
                })
            })
        } else {
            Err(format!("{FULL_ACCESS} to add words"))
        };
        let said = match done {
            Ok(_) => {
                self.reread();
                std::thread::spawn(|| drop(sync()));
                let short: String = word.chars().take(40).collect();
                format!("Added “{short}”")
            }
            Err(why) => why,
        };
        self.ivars().notice.replace(said);
    }

    fn look(&self, words: String) {
        let s = self.ivars();
        let turn = s.turn.get() + 1;
        s.turn.set(turn);
        if !self.hasFullAccess() {
            self.found(&words, Err(format!("{FULL_ACCESS} to search your archive")));
            return;
        }
        let to: Weak<Self> = Weak::new(self);
        let mtm = self.mtm();
        background(
            mtm,
            || std::thread::sleep(std::time::Duration::from_millis(REST_MS)),
            move |(), mtm| {
                // more was typed: that search answers
                if to.load().is_none_or(|k| k.ivars().turn.get() != turn) {
                    return;
                }
                let asked = words.clone();
                background(
                    mtm,
                    move || look(&asked),
                    move |answer: Answered, _| {
                        if let Some(k) = to.load() {
                            k.found(&words, answer.map_err(|p| p.to_string()));
                        }
                    },
                );
            },
        );
    }

    fn found(
        &self,
        words: &str,
        answer: Result<(Vec<fusion_phone::client::Found>, Vec<Clip>), String>,
    ) {
        let wanted = self.ivars().keyboard.borrow_mut().found(words, answer);
        if wanted {
            self.draw();
        }
    }

    /// Fetch a clip whole, then insert it, if the cursor is still in the same place's text.
    fn whole_clip(&self, id: String) {
        let field = self.textDocumentProxy().documentIdentifier();
        self.ivars()
            .notice
            .replace("Getting the whole clip…".into());
        let to: Weak<Self> = Weak::new(self);
        background(
            self.mtm(),
            move || clip_text(&id),
            move |r, _| {
                let Some(k) = to.load() else { return };
                let now = k.textDocumentProxy();
                let said = match r {
                    Ok(t) if now.documentIdentifier() == field => {
                        now.insertText(&ns(&t));
                        String::new()
                    }
                    Ok(_) => String::new(),
                    Err(p) => p.to_string(),
                };
                k.ivars().notice.replace(said);
                k.refresh();
            },
        );
    }

    fn start_repeat(&self) {
        self.stop_repeat();
        let (to, turns): (Weak<Self>, _) = (Weak::new(self), Cell::new(0));
        let block = block2::RcBlock::new(move |timer: NonNull<NSTimer>| {
            turns.set(turns.get() + 1);
            match to.load() {
                Some(k) if turns.get() > WAIT => k.press(Key::Delete),
                Some(_) => {}
                // SAFETY: the timer passes itself, for the length of this call
                None => unsafe { timer.as_ref() }.invalidate(),
            }
        });
        // SAFETY: scheduled on the main run loop, where the block runs and `self` lives
        let timer =
            unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(REPEAT, true, &block) };
        self.ivars().repeat.replace(Some(timer));
    }

    fn stop_repeat(&self) {
        if let Some(t) = self.ivars().repeat.take() {
            t.invalidate();
        }
    }

    /// The text or the cursor moved: the shift, the bar and the keys follow.
    fn refresh(&self) {
        let before = self.before();
        let caps =
            self.asked(sel!(autocapitalizationType)) == UITextAutocapitalizationType::Sentences.0;
        self.ivars().keyboard.borrow_mut().moved(&before, caps);
        let wrong = {
            let index = self.ivars().index.borrow();
            fixes(&before, &index, &mut |w| self.spell(w))
        };
        self.ivars().fixes.replace(wrong);
        self.draw();
    }

    /// Completions from iOS's own dictionary for the word being typed.
    fn completions(&self, before: &str) -> Vec<String> {
        let word = before
            .rsplit(|c: char| !c.is_alphabetic() && c != '\'')
            .next()
            .unwrap_or_default();
        if word.chars().count() < 2 {
            return Vec::new();
        }
        let checker = self.checker();
        let whole = NSRange::new(0, word.encode_utf16().count());
        checker
            .completionsForPartialWordRange_inString_language(
                whole,
                &ns(word),
                &ns(self.language()),
            )
            .map(|l| l.iter().take(3).map(|s| s.to_string()).collect())
            .unwrap_or_default()
    }

    fn chips(&self) -> Vec<Chip> {
        let s = self.ivars();
        if s.keyboard.borrow().searching().is_some() || s.keyboard.borrow().writing() {
            return Vec::new();
        }
        let selected = self.textDocumentProxy().selectedText();
        if let Some(t) = selected
            .map(|t| t.to_string())
            .filter(|t| !t.trim().is_empty())
        {
            return vec![Chip::Add(t.trim().to_string())];
        }
        let before = self.before();
        let system = self.completions(&before);
        let mut chips =
            s.keyboard
                .borrow()
                .bar(&before, &s.index.borrow(), &system, self.day_first());
        // a word that iOS knows needs no adding (its checker only knows our alphabet's words for sure)
        chips.retain(|c| match c {
            Chip::Add(w) => w.chars().any(|c| c > '\u{24f}') || self.spell(w).is_some(),
            _ => true,
        });
        chips
    }

    fn done_label(&self) -> &'static str {
        match UIReturnKeyType(self.asked(sel!(returnKeyType))) {
            UIReturnKeyType::Go => "go",
            UIReturnKeyType::Search | UIReturnKeyType::Google | UIReturnKeyType::Yahoo => "search",
            UIReturnKeyType::Send => "send",
            UIReturnKeyType::Next => "next",
            UIReturnKeyType::Done => "done",
            UIReturnKeyType::Join => "join",
            _ => "return",
        }
    }

    fn draw(&self) {
        let s = self.ivars();
        let Some(d) = s.drawn.get() else { return };
        let caps = s
            .keyboard
            .borrow()
            .rows(self.needsInputModeSwitchKey(), self.done_label());
        if let Some(v) = self.view() {
            // (a field may ask for a dark keyboard on a light device)
            let asked = self.asked(sel!(keyboardAppearance)) == UIKeyboardAppearance::Dark.0;
            v.setOverrideUserInterfaceStyle(if asked {
                UIUserInterfaceStyle::Dark
            } else {
                UIUserInterfaceStyle::Unspecified
            });
        }
        s.wanted
            .store(s.keyboard.borrow().waits_for(), Ordering::Relaxed);
        self.follow_ears();
        self.draw_keys(caps);
        self.draw_panel();
        self.draw_bar(d);
        let searching = s.keyboard.borrow().searching().is_some();
        if searching {
            let rows = s
                .keyboard
                .borrow()
                .rows_found(&s.index.borrow(), &s.clips.borrow());
            s.rows.replace(rows);
            d.table.reloadData();
        }
        d.table.setHidden(!searching);
        let (key, list) = self.heights();
        let tall = BAR + 4.0 * key + if searching { list } else { 0.0 };
        if d.height.constant() != tall {
            d.height.setConstant(tall);
        }
        if let Some(v) = self.view() {
            v.setNeedsLayout();
        }
    }

    fn draw_panel(&self) {
        let s = self.ivars();
        let (before, selected, all) = (self.before(), self.chosen(), self.templates());
        let field = Field {
            before: &before,
            selected: &selected,
        };
        let now = s.keyboard.borrow().panel(
            field,
            &all,
            &s.fixes.borrow(),
            &s.index.borrow(),
            &s.clips.borrow(),
        );
        for k in s.keys.borrow().iter() {
            k.button.setHidden(now.is_some());
        }
        if *s.panel.borrow() == now {
            return;
        }
        if let Some(old) = s.pane.take() {
            old.remove();
        }
        if let (Some(p), Some(d)) = (&now, s.drawn.get()) {
            let pane = Pane::new(p, &d.root, self, sel!(tilePressed:));
            pane.tell(ProtocolObject::from_ref(self));
            s.pane.replace(Some(pane));
        }
        s.panel.replace(now);
    }

    /// Keep the buttons there are when only their labels changed: a held key must not lose its button.
    fn draw_keys(&self, caps: Vec<Vec<Cap>>) {
        let s = self.ivars();
        let shape = |c: &[Vec<Cap>]| c.iter().map(Vec::len).collect::<Vec<_>>();
        let same = shape(&s.caps.borrow()) == shape(&caps);
        if !same {
            self.stop_repeat();
            self.let_go();
            for k in s.keys.take() {
                k.button.removeFromSuperview();
            }
            let made: Vec<_> = (0..caps.iter().map(Vec::len).sum())
                .map(|n| self.new_key(n))
                .collect();
            s.keys.replace(made);
        }
        s.caps.replace(caps.clone());
        for (k, c) in s.keys.borrow().iter().zip(caps.iter().flatten()) {
            self.dress(k, c);
        }
    }

    fn new_key(&self, n: usize) -> KeyFace {
        let b = UIButton::new(self.mtm());
        b.setTag(n as NSInteger);
        // every finger types, not only the first
        b.setExclusiveTouch(false);
        // SAFETY: a constant of UIKit's
        b.setAccessibilityTraits(unsafe { UIAccessibilityTraitKeyboardKey }, self.mtm());
        // SAFETY: FusionKeyboard has each of these methods, taking the button (and the event)
        unsafe {
            for (action, on) in [
                (sel!(keyDown:), UIControlEvents::TouchDown),
                (sel!(keyUp:), UIControlEvents::TouchUpInside),
                (
                    sel!(keyLeft:),
                    UIControlEvents::TouchUpOutside
                        | UIControlEvents::TouchCancel
                        | UIControlEvents::TouchDragExit,
                ),
                (sel!(globe:event:), UIControlEvents::AllTouchEvents),
            ] {
                b.addTarget_action_forControlEvents(Some(self), action, on);
            }
        }
        if let Some(d) = self.ivars().drawn.get() {
            d.root.addSubview(&b);
        }
        KeyFace::new(b)
    }

    fn ground(&self, key: Key) -> Ground {
        let shift = self.ivars().keyboard.borrow().shift();
        match key {
            Key::Char(_) | Key::Space => Ground::Letter,
            Key::Shift if shift != Shift::Off => Ground::Letter,
            Key::Return if self.goes() => Ground::Go,
            _ => Ground::Side,
        }
    }

    /// Return does more than end a line.
    fn goes(&self) -> bool {
        let k = self.ivars().keyboard.borrow();
        k.searching().is_some()
            || k.saying().is_some()
            || !matches!(self.done_label(), "return" | "next")
    }

    /// A finger is on the key: its letter pops up (a tablet's keys are seen around the finger), or it changes color.
    fn pressed(&self, b: &UIButton, key: Key) {
        let s = self.ivars();
        let Some(d) = s.drawn.get() else { return };
        let keys = s.keys.borrow();
        let Some(k) = usize::try_from(b.tag()).ok().and_then(|n| keys.get(n)) else {
            return;
        };
        // SAFETY: reading a trait has no requirements
        let pad =
            unsafe { self.traitCollection().userInterfaceIdiom() } == UIUserInterfaceIdiom::Pad;
        match key {
            Key::Char(c) if !pad => {
                d.pop.show(&c.to_string(), k.seen(), self.dark(), &d.root);
            }
            // (Shift shows how it stands by itself)
            Key::Shift | Key::Page(_) => {}
            _ => {
                s.down.set(Some(key));
                k.paint(self.ground(key).pressed(), self.dark());
            }
        }
    }

    fn let_go(&self) {
        let s = self.ivars();
        if let Some(d) = s.drawn.get() {
            d.pop.hide();
        }
        if s.down.take().is_some() {
            let caps = s.caps.borrow();
            for (k, c) in s.keys.borrow().iter().zip(caps.iter().flatten()) {
                k.paint(self.ground(c.key), self.dark());
            }
        }
    }

    fn dress(&self, k: &KeyFace, cap: &Cap) {
        let mtm = self.mtm();
        let shift = self.ivars().keyboard.borrow().shift();
        let mut ground = self.ground(cap.key);
        if self.ivars().down.get() == Some(cap.key) {
            ground = ground.pressed();
        }
        k.paint(ground, self.dark());
        let icon = match cap.key {
            Key::Shift if shift == Shift::Lock => "capslock.fill",
            Key::Shift if shift == Shift::Once => "shift.fill",
            Key::Shift => "shift",
            Key::Delete => "delete.left",
            Key::Globe => "globe",
            Key::Search => "magnifyingglass",
            _ => "",
        };
        let size = match cap.key {
            Key::Char(_) => 24.0,
            _ if icon.is_empty() => 16.0,
            _ => 19.0,
        };
        k.show(if icon.is_empty() { &cap.label } else { "" }, icon, size);
        let b = &k.button;
        let name = spoken(cap.key);
        let name = if name.is_empty() { &cap.label } else { name };
        b.setAccessibilityLabel(Some(&ns(name)), mtm);
        let value = match (cap.key, shift) {
            (Key::Shift, Shift::Lock) => "Caps lock",
            (Key::Shift, Shift::Once) => "On",
            _ => "",
        };
        b.setAccessibilityValue(Some(&ns(value)), mtm);
    }

    fn draw_bar(&self, d: &Drawn) {
        let s = self.ivars();
        let notice = s.notice.borrow().clone();
        let chips = if notice.is_empty() {
            self.chips()
        } else {
            Vec::new()
        };
        let said = if !notice.is_empty() {
            notice
        } else if let Some(p) = s.panel.borrow().as_ref() {
            p.title.clone()
        } else if let Some(w) = s.keyboard.borrow().saying() {
            if w.is_empty() {
                "Say what you want, such as: say no, kindly".into()
            } else {
                w.to_string()
            }
        } else if let Some(q) = s.keyboard.borrow().searching() {
            match (q, s.keyboard.borrow().remote()) {
                ("", _) => "Type to search your dictionary and archive".into(),
                (q, Remote::Quiet) => format!("Search: {q}"),
                (q, Remote::Looking) => format!("Search: {q} …"),
                (q, Remote::Failed(why)) => format!("{q}: {why}"),
            }
        } else if chips.is_empty() && !self.hasFullAccess() {
            FULL_ACCESS.into()
        } else {
            String::new()
        };
        d.label.setText(Some(&ns(&said)));
        d.label.setHidden(said.is_empty());
        let (open, helping) = {
            let k = s.keyboard.borrow();
            (k.writing(), k.helping())
        };
        let (icon, says) = if open {
            ("xmark", "Back to the keys")
        } else {
            ("pencil.and.outline", "Write with AI")
        };
        d.microphone.setHidden(open);
        d.pencil
            .setImage_forState(symbol(icon, 21.0).as_deref(), UIControlState::Normal);
        d.pencil.setAccessibilityLabel(Some(&ns(says)), self.mtm());
        let wrong = s.fixes.borrow().len();
        d.count.setText(Some(&ns(&wrong.to_string())));
        d.count.setHidden(wrong == 0 || helping);
        let value = match wrong {
            0 => String::new(),
            1 => "1 word to fix".into(),
            n => format!("{n} words to fix"),
        };
        d.fusion
            .setAccessibilityValue(Some(&ns(&value)), self.mtm());
        if *s.chips.borrow() == chips {
            return;
        }
        s.chips.replace(chips);
        self.make_chips(d);
    }

    /// The suggestions' buttons, new.
    fn make_chips(&self, d: &Drawn) {
        let s = self.ivars();
        for b in s.chip_buttons.take() {
            b.removeFromSuperview();
        }
        let chips = s.chips.borrow();
        let made: Vec<_> = chips
            .iter()
            .enumerate()
            .map(|(n, c)| {
                let b = self.chip(n, c);
                d.bar.addSubview(&b);
                b
            })
            .collect();
        s.chip_buttons.replace(made);
    }

    fn chip(&self, n: usize, chip: &Chip) -> Retained<UIButton> {
        let mtm = self.mtm();
        let (title, says) = match chip {
            // a snippet's first line stands for it
            Chip::Pick { pick, .. } => {
                let line = pick.text.lines().next().unwrap_or_default().to_string();
                (line.clone(), line)
            }
            Chip::Add(w) => (format!("＋ {w}"), format!("Add {w} to your dictionary")),
            Chip::Smart { show, .. } => (show.clone(), show.clone()),
        };
        let b = UIButton::new(mtm);
        let c = UIButtonConfiguration::plainButtonConfiguration(mtm);
        c.setTitle(Some(&ns(&title)));
        c.setTitleLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        c.setBaseForegroundColor(Some(&UIColor::labelColor()));
        c.setContentInsets(edges(6.0, 2.0));
        b.setConfiguration(Some(&c));
        if n > 0 {
            // a thin line between two suggestions
            let line = UIView::new(mtm);
            line.setUserInteractionEnabled(false);
            line.setBackgroundColor(Some(&UIColor::separatorColor()));
            line.setFrame(rect(0.0, BAR / 2.0 - 10.0, 1.0, 20.0));
            b.addSubview(&line);
        }
        b.setTag(n as NSInteger);
        b.setAccessibilityLabel(Some(&ns(&says)), mtm);
        // SAFETY: FusionKeyboard has chipPressed:, which takes the button
        unsafe {
            b.addTarget_action_forControlEvents(
                Some(self),
                sel!(chipPressed:),
                UIControlEvents::TouchUpInside,
            );
        }
        b
    }

    /// Put everything in its place for the view's size now.
    fn arrange(&self) {
        let s = self.ivars();
        let Some(d) = s.drawn.get() else { return };
        let size = d.root.bounds().size;
        let (key, list) = self.heights();
        let list = if d.table.isHidden() { 0.0 } else { list };
        // (iOS 26 can give any keyboard more height than it asks for: the keys take a little of it, and all of it
        // stays at the bottom, by the thumbs)
        let key = ((size.height - BAR - list) / 4.0).clamp(key, key * 1.2);
        let top = (size.height - BAR - list - 4.0 * key).max(0.0);
        d.bar.setFrame(rect(0.0, top, size.width, BAR));
        d.fusion.setFrame(rect(0.0, 0.0, END, BAR));
        d.count.setFrame(rect(END - 19.0, 5.0, 16.0, 16.0));
        d.pencil.setFrame(rect(size.width - END, 0.0, END, BAR));
        let microphone = if d.microphone.isHidden() {
            0.0
        } else {
            MICROPHONE
        };
        d.microphone
            .setFrame(rect(size.width - END - MICROPHONE, 0.0, MICROPHONE, BAR));
        let room = size.width - 2.0 * END - microphone;
        // (turned from lying down to upright, a button can keep its words cut to the size it had: a new one doesn't)
        if s.chip_room.replace(size.width) != size.width {
            self.make_chips(d);
        }
        d.label.setFrame(rect(END + 4.0, 0.0, room - 8.0, BAR));
        d.table.setFrame(rect(0.0, top + BAR, size.width, list));
        let small: Vec<bool> = s.chips.borrow().iter().map(Chip::small).collect();
        let narrow = small.iter().filter(|s| **s).count();
        let words = small.len() - narrow;
        // an emoji takes what it needs, unless there's nothing else
        let emoji = if words == 0 {
            room / narrow.max(1) as CGFloat
        } else {
            EMOJI
        };
        let each = (room - emoji * narrow as CGFloat) / words.max(1) as CGFloat;
        let mut x = END;
        for (b, small) in s.chip_buttons.borrow().iter().zip(small) {
            let w = if small { emoji } else { each };
            b.setFrame(rect(x, 0.0, w, BAR));
            x += w;
        }
        if let Some(p) = s.pane.borrow().as_ref() {
            p.place(rect(0.0, top + BAR + list, size.width, 4.0 * key));
        }
        // SAFETY: reading a trait has no requirements
        let pad =
            unsafe { self.traitCollection().userInterfaceIdiom() } == UIUserInterfaceIdiom::Pad;
        // (lying down, a phone's rows are low)
        let gap = match (pad, key < 45.0) {
            (true, _) => (5.0, 5.0),
            (_, true) => (3.0, 3.0),
            _ => (3.0, 5.5),
        };
        let caps = s.caps.borrow();
        let keys = s.keys.borrow();
        let mut keys = keys.iter();
        let unit = size.width / 10.0;
        for (r, row) in caps.iter().enumerate() {
            let wide: f64 = row.iter().map(|c| c.width).sum();
            let mut x = (size.width - unit * wide) / 2.0;
            let y = top + BAR + list + r as CGFloat * key;
            for (n, (c, k)) in row.iter().zip(keys.by_ref()).enumerate() {
                // the keys beside the last row of letters stand a little apart from it
                let apart = if r == 2 { unit * 0.2 } else { 0.0 };
                let lean = match n {
                    0 => (0.0, apart),
                    n if n + 1 == row.len() => (apart, 0.0),
                    _ => (0.0, 0.0),
                };
                // (a finger beside a short row means its first or last key)
                let side = (size.width - unit * wide) / 2.0;
                let left = if n == 0 { side } else { 0.0 };
                let right = if n + 1 == row.len() { side } else { 0.0 };
                let w = unit * c.width;
                k.place(
                    rect(x - left, y, left + w + right, key),
                    gap,
                    (lean.0 + left, lean.1 + right),
                );
                x += w;
            }
        }
    }
}
