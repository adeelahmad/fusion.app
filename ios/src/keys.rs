//! The keyboard. `fusion_phone::keyboard` decides what the keys are and what a press does; this draws them, carries
//! out what it answers and, with Full Access, asks the owner's Fusion.
//!
//! No borrow of the state is held while UIKit is called: a change to the text may come straight back as
//! `textDidChange:`.

use std::cell::{Cell, OnceCell, RefCell};
use std::ptr::NonNull;
use std::time::SystemTime;

use fusion_dictionary::{Entry, Index};
use fusion_phone::client::Clip;
use fusion_phone::keyboard::{Cap, Chip, Do, Key, Keyboard, Remote, Row, Shift, kind_of};
use fusion_phone::now_ms;
use objc2::rc::{Allocated, Retained, Weak};
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSBundle, NSIndexPath, NSInteger, NSObjectProtocol, NSRange, NSString, NSTimer,
};
use objc2_ui_kit::{
    NSDirectionalEdgeInsets, NSIndexPathUIKitAdditions, NSLayoutConstraint, NSLineBreakMode,
    NSObjectUIAccessibility, UIAccessibilityTraitKeyboardKey, UIButton, UIButtonConfiguration,
    UIColor, UIControlEvents, UIEvent, UIFont, UIImage, UIInputViewController, UIKeyInput,
    UIKeyboardAppearance, UILabel, UIReturnKeyType, UIScrollViewDelegate, UITableView,
    UITableViewCell, UITableViewDataSource, UITableViewDelegate, UITextAutocapitalizationType,
    UITextChecker, UITextDocumentProxy, UITextInputDelegate, UITraitEnvironment,
    UIUserInterfaceIdiom, UIUserInterfaceSizeClass, UIUserInterfaceStyle, UIView,
};

use crate::list::{Answered, Item, cell_for, fill};
use crate::platform::{NO_FOLDER, background, folder, new_id, ns, sync, text_trait};
use crate::screens::{clip_text, look};

const BAR: CGFloat = 44.0;
/// How long the typing rests before the archive is asked.
const REST_MS: u64 = 300;
/// Held Delete: how often it repeats, and how many turns it waits first.
const REPEAT: f64 = 0.09;
const WAIT: u32 = 4;
/// Sync again when the last one is older than this, as the keyboard opens.
const STALE_MS: i64 = 60_000;

const FULL_ACCESS: &str =
    "Turn on Allow Full Access for Fusion in Settings › General › Keyboard › Keyboards";

struct Drawn {
    bar: Retained<UIView>,
    /// What's being searched for, or a message.
    label: Retained<UILabel>,
    table: Retained<UITableView>,
    height: Retained<NSLayoutConstraint>,
}

#[derive(Default)]
pub struct State {
    keyboard: RefCell<Keyboard>,
    index: RefCell<Index>,
    /// The dictionary's file when `index` was read from it.
    stamp: Cell<Option<SystemTime>>,
    drawn: OnceCell<Drawn>,
    caps: RefCell<Vec<Vec<Cap>>>,
    keys: RefCell<Vec<Retained<UIButton>>>,
    chips: RefCell<Vec<Chip>>,
    chip_buttons: RefCell<Vec<Retained<UIButton>>>,
    rows: RefCell<Vec<Row>>,
    clips: RefCell<Vec<Clip>>,
    /// Said on the bar until the next press.
    notice: RefCell<String>,
    /// Counts what was looked for: an older answer is dropped.
    turn: Cell<u64>,
    repeat: RefCell<Option<Retained<NSTimer>>>,
    checker: OnceCell<Retained<UITextChecker>>,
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
            // SAFETY: the superclass's own method, with its argument
            let () = unsafe { msg_send![super(self), viewWillDisappear: animated] };
        }

        #[unsafe(method(viewWillLayoutSubviews))]
        fn view_will_layout(&self) {
            // SAFETY: the superclass's own method
            let () = unsafe { msg_send![super(self), viewWillLayoutSubviews] };
            self.arrange();
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, b: &UIButton) {
            let Some(key) = self.key_of(b) else { return };
            if matches!(key, Key::Return | Key::Search | Key::Globe) {
                return;
            }
            self.press(key);
            if key == Key::Delete {
                self.start_repeat();
            }
        }

        #[unsafe(method(keyUp:))]
        fn key_up(&self, b: &UIButton) {
            self.stop_repeat();
            if let Some(key @ (Key::Return | Key::Search)) = self.key_of(b) {
                self.press(key);
            }
        }

        #[unsafe(method(keyLeft:))]
        fn key_left(&self, _b: &UIButton) {
            self.stop_repeat();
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

    unsafe impl UIScrollViewDelegate for FusionKeyboard {}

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

fn rect(x: CGFloat, y: CGFloat, w: CGFloat, h: CGFloat) -> CGRect {
    CGRect::new(CGPoint::new(x, y), CGSize::new(w.max(0.0), h.max(0.0)))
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
        let table = UITableView::new(mtm);
        table.setBackgroundColor(Some(&UIColor::clearColor()));
        // SAFETY: FusionKeyboard has the methods of both, and outlives its view
        unsafe {
            table.setDataSource(Some(ProtocolObject::from_ref(self)));
            table.setDelegate(Some(ProtocolObject::from_ref(self)));
        }
        view.addSubview(&bar);
        view.addSubview(&table);
        // (its full height from the start: what's above a keyboard is placed as it comes up, not as it grows)
        let (key, _) = self.heights();
        let height = view
            .heightAnchor()
            .constraintEqualToConstant(BAR + 4.0 * key);
        // (iOS sets a height of its own while the keyboard slides in: this one gives way)
        height.setPriority(999.0);
        height.setActive(true);
        let _ = self.ivars().drawn.set(Drawn {
            bar,
            label,
            table,
            height,
        });
    }

    /// The keyboard came up.
    fn opened(&self) {
        self.reread();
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
        let before = self.before();
        let does = s
            .keyboard
            .borrow_mut()
            .press(key, &before, &s.index.borrow(), now_ms());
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
        let mtm = self.mtm();
        let checker = self
            .ivars()
            .checker
            .get_or_init(|| UITextChecker::new(mtm))
            .clone();
        let whole = NSRange::new(0, word.encode_utf16().count());
        checker
            .completionsForPartialWordRange_inString_language(whole, &ns(word), &ns("en_US"))
            .map(|l| l.iter().take(3).map(|s| s.to_string()).collect())
            .unwrap_or_default()
    }

    fn chips(&self) -> Vec<Chip> {
        let s = self.ivars();
        if s.keyboard.borrow().searching().is_some() {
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
        s.keyboard.borrow().bar(&before, &s.index.borrow(), &system)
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
        self.draw_keys(caps);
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
        let view = self.view();
        // (iOS 26 may have given room enough for the search's list already; asked for more, it takes most of the screen)
        let fits = searching
            && view
                .as_ref()
                .is_some_and(|v| v.bounds().size.height >= tall);
        if !fits && d.height.constant() != tall {
            d.height.setConstant(tall);
        }
        if let Some(v) = view {
            v.setNeedsLayout();
        }
    }

    /// Keep the buttons there are when only their labels changed: a held key must not lose its button.
    fn draw_keys(&self, caps: Vec<Vec<Cap>>) {
        let s = self.ivars();
        let shape = |c: &[Vec<Cap>]| c.iter().map(Vec::len).collect::<Vec<_>>();
        let same = shape(&s.caps.borrow()) == shape(&caps);
        if !same {
            self.stop_repeat();
            for b in s.keys.take() {
                b.removeFromSuperview();
            }
            let made: Vec<_> = (0..caps.iter().map(Vec::len).sum())
                .map(|n| self.new_key(n))
                .collect();
            s.keys.replace(made);
        }
        s.caps.replace(caps.clone());
        let keys = s.keys.borrow().clone();
        for (b, c) in keys.iter().zip(caps.iter().flatten()) {
            self.dress(b, c);
        }
    }

    fn new_key(&self, n: usize) -> Retained<UIButton> {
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
        if let Some(v) = self.view() {
            v.addSubview(&b);
        }
        b
    }

    fn dress(&self, b: &UIButton, cap: &Cap) {
        let mtm = self.mtm();
        let shift = self.ivars().keyboard.borrow().shift();
        let letter = matches!(cap.key, Key::Char(_) | Key::Space);
        let lit = letter || (cap.key == Key::Shift && shift != Shift::Off);
        let back = match (self.dark(), lit) {
            (true, true) => UIColor::colorWithWhite_alpha(1.0, 0.30),
            (true, false) => UIColor::colorWithWhite_alpha(1.0, 0.12),
            (false, true) => UIColor::whiteColor(),
            (false, false) => UIColor::colorWithWhite_alpha(0.0, 0.16),
        };
        let c = UIButtonConfiguration::plainButtonConfiguration(mtm);
        let ink = if self.dark() {
            UIColor::whiteColor()
        } else {
            UIColor::blackColor()
        };
        c.setBaseForegroundColor(Some(&ink));
        c.setContentInsets(edges(2.0, 2.0));
        c.setTitleLineBreakMode(NSLineBreakMode::ByClipping);
        let background = c.background();
        background.setBackgroundColor(Some(&back));
        background.setCornerRadius(6.0);
        // the gaps between the keys belong to the keys: a touch there still types
        background.setBackgroundInsets(edges(3.0, 5.0));
        c.setBackground(&background);
        let symbol = match cap.key {
            Key::Shift if shift == Shift::Lock => "capslock.fill",
            Key::Shift if shift == Shift::Once => "shift.fill",
            Key::Shift => "shift",
            Key::Delete => "delete.left",
            Key::Globe => "globe",
            Key::Search => "magnifyingglass",
            _ => "",
        };
        if symbol.is_empty() {
            c.setTitle(Some(&ns(&cap.label)));
        } else {
            c.setImage(UIImage::systemImageNamed(&ns(symbol)).as_deref());
        }
        b.setConfiguration(Some(&c));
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
        if *s.chips.borrow() == chips {
            return;
        }
        for b in s.chip_buttons.take() {
            b.removeFromSuperview();
        }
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
        s.chips.replace(chips);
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
        };
        let b = UIButton::new(mtm);
        let c = UIButtonConfiguration::plainButtonConfiguration(mtm);
        c.setTitle(Some(&ns(&title)));
        c.setTitleLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        c.setBaseForegroundColor(Some(&UIColor::labelColor()));
        c.setContentInsets(edges(6.0, 2.0));
        b.setConfiguration(Some(&c));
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
        let (Some(d), Some(view)) = (s.drawn.get(), self.view()) else {
            return;
        };
        let size = view.bounds().size;
        let (key, list) = self.heights();
        let list = if d.table.isHidden() { 0.0 } else { list };
        // (iOS 26 can give any keyboard more height than it asks for: the keys take a little of it, and all of it
        // stays at the bottom, by the thumbs)
        let key = ((size.height - BAR - list) / 4.0).clamp(key, key * 1.2);
        let top = (size.height - BAR - list - 4.0 * key).max(0.0);
        d.bar.setFrame(rect(0.0, top, size.width, BAR));
        d.label.setFrame(rect(12.0, 0.0, size.width - 24.0, BAR));
        d.table.setFrame(rect(0.0, top + BAR, size.width, list));
        let buttons = s.chip_buttons.borrow().clone();
        let each = size.width / buttons.len().max(1) as CGFloat;
        for (n, b) in buttons.iter().enumerate() {
            b.setFrame(rect(n as CGFloat * each, 0.0, each, BAR));
        }
        let caps = s.caps.borrow().clone();
        let keys = s.keys.borrow().clone();
        let mut keys = keys.iter();
        for (r, row) in caps.iter().enumerate() {
            let wide: f64 = row.iter().map(|c| c.width).sum();
            // the letters' rows are ten wide, the shorter one in the middle; the rows with Shift and Space fill theirs
            let unit = size.width / if r < 2 { 10.0 } else { wide };
            let mut x = (size.width - unit * wide) / 2.0;
            let y = top + BAR + list + r as CGFloat * key;
            for (c, b) in row.iter().zip(keys.by_ref()) {
                b.setFrame(rect(x, y, unit * c.width, key));
                x += unit * c.width;
            }
        }
    }
}
