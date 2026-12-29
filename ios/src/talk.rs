//! Talk with Fusion (ADR-155): the microphone comes in, the answer is read aloud, and the words of both are on the
//! screen. What's heard, asked and stopped when is settled by [`fusion_phone::talk`]; this is its ears, voice and page.

use std::cell::{Cell, OnceCell, RefCell};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::MainThreadBound;
use fusion_phone::client::{Client, Problem};
use fusion_phone::dictate::{Dictation, Next};
use fusion_phone::now_ms;
use fusion_phone::store::Folder;
use fusion_phone::talk::{Fusion, RATE, Stage, Talk, Who};
use fusion_voice::{Voice, apple, pick, wav};
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, Bool};
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_avf_audio::{
    AVAudioApplication, AVAudioEngine, AVAudioPCMBuffer, AVAudioSession,
    AVAudioSessionCategoryOptions, AVAudioTime,
    AVAudioVoiceProcessingOtherAudioDuckingConfiguration,
    AVAudioVoiceProcessingOtherAudioDuckingLevel, AVSpeechBoundary, AVSpeechSynthesisVoice,
    AVSpeechSynthesisVoiceQuality, AVSpeechSynthesizer, AVSpeechUtterance,
};
use objc2_core_foundation::CGPoint;
use objc2_foundation::{NSArray, NSLocale, NSObjectProtocol, NSTimer};
use objc2_ui_kit::{
    NSLayoutConstraint, NSObjectUIAccessibility, UIApplication, UIApplicationState,
    UIBarButtonItem, UIBarButtonSystemItem, UIButton, UIColor, UIContentSizeCategoryAdjusting,
    UIControlEvents, UILabel, UINavigationController, UIScrollView, UIStackView,
    UIStackViewAlignment, UITextBorderStyle, UITextField, UIView, UIViewController,
};

use crate::draw::{
    TOUCH, boxed, button, doing, fill, give, hint_in, icon_button, label, sized, stack,
};
use crate::list::ask;
use crate::platform::{ns, to_main, with_fusion};
use crate::theme;

/// The owner's Fusion, as every other screen asks it.
struct Computer;

impl Fusion for Computer {
    fn with(
        &self,
        work: &mut dyn FnMut(&Client<'_>) -> Result<(), Problem>,
    ) -> Result<(), Problem> {
        with_fusion(|c, _| work(c))
    }
}

/// Reads aloud. What's read, and with which voice, is asked for from any thread and done on the main one.
#[derive(Default)]
struct Aloud {
    speaking: AtomicBool,
    voices: Mutex<Vec<Voice>>,
}

thread_local! {
    // (the main thread's only)
    static MOUTH: OnceCell<Retained<AVSpeechSynthesizer>> = const { OnceCell::new() };
    static PAGE: RefCell<Weak<TalkPage>> = RefCell::new(Weak::default());
    /// The conversation, which stays when its screen is closed.
    static TALK: RefCell<Option<(Arc<Talk>, Arc<Aloud>)>> = const { RefCell::new(None) };
}

fn mouth<T>(f: impl FnOnce(&AVSpeechSynthesizer) -> T) -> T {
    // SAFETY: a plain new synthesizer, used on the main thread only
    MOUTH.with(|m| f(m.get_or_init(|| unsafe { AVSpeechSynthesizer::new() })))
}

fn page(f: impl FnOnce(&TalkPage)) {
    if let Some(p) = PAGE.with_borrow(Weak::load) {
        f(&p);
    }
}

impl Stage for Aloud {
    fn changed(&self) {
        to_main(|_| page(TalkPage::draw));
    }

    fn say(&self, words: &str) {
        let picked = pick::voice(
            words,
            "",
            &self.voices.lock().unwrap_or_else(PoisonError::into_inner),
        );
        let id = match picked {
            Ok(id) => id,
            Err(language) => {
                let name = pick::name(language);
                let why = format!(
                    "This device has no voice that reads {name}, so the answer is only shown."
                );
                return to_main(move |_| page(|p| p.no_voice(&why)));
            }
        };
        let words = words.to_string();
        self.speaking.store(true, Ordering::SeqCst);
        to_main(move |_| {
            // SAFETY: a new utterance, and a voice of this device's or none (its own choice)
            unsafe {
                let u = AVSpeechUtterance::speechUtteranceWithString(&ns(&words));
                if !id.is_empty() {
                    u.setVoice(AVSpeechSynthesisVoice::voiceWithIdentifier(&ns(&id)).as_deref());
                }
                mouth(|m| m.speakUtterance(&u));
            }
        });
    }

    fn hush(&self) {
        self.speaking.store(false, Ordering::SeqCst);
        to_main(|_| {
            // SAFETY: stops what this app's own synthesizer reads
            mouth(|m| unsafe { m.stopSpeakingAtBoundary(AVSpeechBoundary::Immediate) });
        });
    }

    fn speaking(&self) -> bool {
        self.speaking.load(Ordering::SeqCst)
    }
}

/// The voices of this device. The first time takes a moment.
fn voices() -> Vec<Voice> {
    // SAFETY: a list of the system's, only read
    unsafe {
        AVSpeechSynthesisVoice::speechVoices()
            .iter()
            .map(|v| Voice {
                id: v.identifier().to_string(),
                name: v.name().to_string(),
                language: v.language().to_string(),
                quality: match v.quality() {
                    AVSpeechSynthesisVoiceQuality::Premium => "premium",
                    AVSpeechSynthesisVoiceQuality::Enhanced => "enhanced",
                    _ => "",
                }
                .into(),
            })
            .collect()
    }
}

/// The conversation, begun when there's none.
fn conversation() -> (Arc<Talk>, Arc<Aloud>) {
    if let Some(t) = TALK.with_borrow(Clone::clone) {
        return t;
    }
    let system = system();
    let aloud = Arc::new(Aloud::default());
    let talk = Talk::new(Arc::new(Computer), aloud.clone(), &system);
    TALK.replace(Some((talk.clone(), aloud.clone())));
    learn(&talk, system);
    let a = aloud.clone();
    std::thread::spawn(move || {
        *a.voices.lock().unwrap_or_else(PoisonError::into_inner) = voices();
    });
    (talk, aloud)
}

/// Which languages this device hears by itself.
fn learn(talk: &Arc<Talk>, system: String) {
    let t = talk.clone();
    std::thread::spawn(move || {
        let l = apple::languages();
        t.hears(l.clone());
        // Apple's model for the device's own language, when it isn't here yet. The computer hears until it is
        let same = |x: &String| x.split('-').next() == system.split('-').next();
        if l.can.iter().any(same) && !l.has.iter().any(same) && apple::fetch(&system).is_ok() {
            t.hears(apple::languages());
        }
    });
}

/// The languages of this device, the first of them.
fn system() -> String {
    NSLocale::preferredLanguages()
        .firstObject()
        .map(|l| l.to_string())
        .unwrap_or_default()
}

struct Views {
    scroll: Retained<UIScrollView>,
    lines: Retained<UIStackView>,
    dot: Retained<UIView>,
    state: Retained<UILabel>,
    now: Retained<UILabel>,
    field: Retained<UITextField>,
    microphone: Retained<UIButton>,
    /// What to do while dictating.
    how: Option<Retained<UILabel>>,
}

pub struct State {
    talk: Arc<Talk>,
    aloud: Arc<Aloud>,
    views: OnceCell<Views>,
    drawn: RefCell<Vec<(Who, Retained<UILabel>)>>,
    engine: RefCell<Option<Retained<AVAudioEngine>>>,
    timer: RefCell<Option<Retained<NSTimer>>>,
    /// When the microphone last came back by itself.
    again: Cell<Option<Instant>>,
    told: Cell<bool>,
    /// The keyboard waits for what's said (ADR-175).
    dictation: Option<Arc<Mutex<Dictation>>>,
}

define_class!(
    // SAFETY: UIViewController may be subclassed; its overridden methods call super; TalkPage has no Drop.
    #[unsafe(super(UIViewController))]
    #[thread_kind = MainThreadOnly]
    #[name = "FusionTalk"]
    #[ivars = State]
    pub struct TalkPage;

    unsafe impl NSObjectProtocol for TalkPage {}

    impl TalkPage {
        #[unsafe(method(viewDidLoad))]
        fn view_did_load(&self) {
            // SAFETY: the superclass's own method
            let () = unsafe { msg_send![super(self), viewDidLoad] };
            self.build();
            self.draw();
        }

        #[unsafe(method(viewDidDisappear:))]
        fn view_did_disappear(&self, animated: bool) {
            // SAFETY: the superclass's own method, with its argument
            let () = unsafe { msg_send![super(self), viewDidDisappear: animated] };
            self.close();
        }

        #[unsafe(method(closePressed:))]
        fn close_pressed(&self, _sender: Option<&AnyObject>) {
            self.dismissViewControllerAnimated_completion(true, None);
        }

        #[unsafe(method(newPressed:))]
        fn new_pressed(&self, _sender: Option<&AnyObject>) {
            self.start_over();
        }
    }
);

/// Whether the conversation is open: its microphone and a recording's can't both be on.
pub fn talking() -> bool {
    PAGE.with_borrow(Weak::load).is_some()
}

/// Open the conversation, and turn the microphone on if it may.
pub fn open(on: &UIViewController) {
    if crate::sound::recording() || crate::film::filming() {
        return ask(
            on,
            "A recording is going on",
            "Stop it first, then talk with Fusion.",
            Vec::new(),
        );
    }
    let (talk, aloud) = conversation();
    show(on, talk, aloud, None);
}

/// Close the conversation, if it's open.
pub fn leave() {
    page(|p| p.dismissViewControllerAnimated_completion(false, None));
}

/// The keyboard's microphone was tapped: listen, also once the person is back in the app they were typing in.
pub fn dictate(on: &UIViewController, folder: Folder, id: i64) {
    let (aloud, system) = (Arc::new(Aloud::default()), system());
    let talk = Talk::dictation(Arc::new(Computer), aloud.clone(), &system);
    learn(&talk, system);
    let d = Dictation::begin(folder, talk.clone(), id, now_ms());
    let d = Arc::new(Mutex::new(d));
    show(on, talk, aloud, Some(d.clone()));
    std::thread::spawn(move || {
        let mut quiet = false;
        loop {
            let next = d
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .beat(now_ms());
            match next {
                Next::Listen => {}
                Next::Quiet if quiet => {}
                Next::Quiet => {
                    quiet = true;
                    // (with the microphone off iOS would stop the app before the last words are worked out)
                    let of = d.clone();
                    to_main(move |mtm| {
                        crate::later::hold("Working out your words", mtm);
                        page_of(&of, TalkPage::hush);
                    });
                }
                Next::Over => break,
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let failed = d.lock().unwrap_or_else(PoisonError::into_inner).failed();
        to_main(move |_| {
            page_of(&d, |p| {
                p.hush();
                // (what was wrong stays there to read)
                if !failed {
                    p.dismissViewControllerAnimated_completion(true, None);
                }
            });
            crate::later::let_go();
        });
    });
}

/// The screen of this dictation, if that's still the one that's open.
fn page_of(of: &Arc<Mutex<Dictation>>, f: impl FnOnce(&TalkPage)) {
    page(|p| {
        if let Some(d) = &p.ivars().dictation
            && Arc::ptr_eq(d, of)
        {
            f(p);
        }
    });
}

fn show(
    on: &UIViewController,
    talk: Arc<Talk>,
    aloud: Arc<Aloud>,
    dictation: Option<Arc<Mutex<Dictation>>>,
) {
    crate::player::stop();
    let mtm = on.mtm();
    let title = if dictation.is_some() {
        "Dictate"
    } else {
        "Talk with Fusion"
    };
    let this = TalkPage::alloc(mtm).set_ivars(State {
        talk,
        aloud,
        views: OnceCell::new(),
        drawn: RefCell::default(),
        engine: RefCell::default(),
        timer: RefCell::default(),
        again: Cell::new(None),
        told: Cell::new(false),
        dictation,
    });
    // SAFETY: UIViewController's plain initializer
    let this: Retained<TalkPage> = unsafe { msg_send![super(this), init] };
    this.setTitle(Some(&ns(title)));
    PAGE.replace(Weak::new(&*this));
    let nav = UINavigationController::initWithRootViewController(
        UINavigationController::alloc(mtm),
        &this,
    );
    on.presentViewController_animated_completion(&nav, true, None);
    let to = Weak::new(&*this);
    let tick = RcBlock::new(move |_: NonNull<NSTimer>| {
        if let Some(p) = to.load() {
            p.tick();
        }
    });
    // SAFETY: the block runs on this thread's run loop, the main one
    let timer = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(0.2, true, &tick) };
    this.ivars().timer.replace(Some(timer));
    // (photographed for a check, it doesn't listen: the simulator's microphone is the computer's)
    #[cfg(target_abi = "sim")]
    if std::env::var("FUSION_DO").is_ok() {
        if let Ok(words) = std::env::var("FUSION_TYPE") {
            this.ivars().talk.ask(&words, false);
        }
        return;
    }
    this.turn_on();
}

impl TalkPage {
    fn build(&self) {
        let mtm = self.mtm();
        let Some(view) = self.view() else { return };
        view.setBackgroundColor(Some(&theme::page()));
        const GAP: f64 = 16.0;

        let scroll = UIScrollView::new(mtm);
        scroll.setTranslatesAutoresizingMaskIntoConstraints(false);
        scroll.setAlwaysBounceVertical(true);
        let lines = stack(true, 12.0, mtm);
        scroll.addSubview(&lines);
        view.addSubview(&scroll);

        // what's going on with the microphone, always in sight
        let dot = UIView::new(mtm);
        sized(&dot, Some(10.0), Some(10.0));
        dot.layer().setCornerRadius(5.0);
        let state = label("", &theme::font(15.0, theme::SEMIBOLD), &theme::ink(), mtm);
        let says = stack(false, 8.0, mtm);
        says.setAlignment(UIStackViewAlignment::Center);
        says.addArrangedSubview(&dot);
        says.addArrangedSubview(&state);
        let now = label("", &theme::font(17.0, theme::REGULAR), &theme::quiet(), mtm);

        let field = UITextField::new(mtm);
        hint_in(&field, "Or type it");
        field.setBorderStyle(UITextBorderStyle::None);
        field.setFont(Some(&theme::font(17.0, theme::REGULAR)));
        field.setTextColor(Some(&theme::ink()));
        field.setAdjustsFontForContentSizeCategory(true);
        field.setAccessibilityLabel(Some(&ns("Your question")), mtm);
        let send = |to: Weak<TalkPage>| {
            doing(mtm, move || {
                if let Some(p) = to.load() {
                    p.send();
                }
            })
        };
        // (Return on the keyboard)
        field.addAction_forControlEvents(
            &send(Weak::new(self)),
            UIControlEvents::PrimaryActionTriggered,
        );
        let around = UIView::new(mtm);
        let inner = boxed(&theme::edge(), 1.0, 22.0, &around);
        fill(&inner, &field, 16.0, 2.0);
        around
            .heightAnchor()
            .constraintGreaterThanOrEqualToConstant(TOUCH)
            .setActive(true);
        let go = icon_button("arrow.up.circle.fill", "Send", mtm);
        go.addAction_forControlEvents(&send(Weak::new(self)), UIControlEvents::TouchUpInside);
        let write = stack(false, 8.0, mtm);
        write.setAlignment(UIStackViewAlignment::Center);
        give(&around, 1.0);
        write.addArrangedSubview(&around);
        write.addArrangedSubview(&go);

        let to = Weak::new(self);
        let microphone = button(
            if self.dictates() {
                "Done"
            } else {
                "Turn the microphone on"
            },
            Some(&theme::main()),
            &theme::white(),
            mtm,
            move || {
                if let Some(p) = to.load() {
                    if p.dictates() {
                        p.enough();
                    } else if p.ivars().talk.shown().microphone {
                        p.turn_off();
                    } else {
                        p.turn_on();
                    }
                }
            },
        );
        let foot = stack(true, 10.0, mtm);
        foot.addArrangedSubview(&says);
        foot.addArrangedSubview(&now);
        foot.addArrangedSubview(&microphone);
        let mut told = None;
        if self.dictates() {
            let how = "Go back to your app: swipe right along the bottom edge. Keep talking, and tap Done on the keyboard when you've said it all.";
            let how = label(how, &theme::font(17.0, theme::REGULAR), &theme::ink(), mtm);
            lines.addArrangedSubview(&how);
            told = Some(how);
        } else {
            foot.addArrangedSubview(&write);
        }
        view.addSubview(&foot);

        let room = view.safeAreaLayoutGuide();
        let (inside, frame) = (scroll.contentLayoutGuide(), scroll.frameLayoutGuide());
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
                    .constraintEqualToAnchor_constant(&foot.topAnchor(), -8.0),
                lines
                    .topAnchor()
                    .constraintEqualToAnchor_constant(&inside.topAnchor(), GAP),
                lines
                    .bottomAnchor()
                    .constraintEqualToAnchor_constant(&inside.bottomAnchor(), -GAP),
                lines
                    .leadingAnchor()
                    .constraintEqualToAnchor_constant(&frame.leadingAnchor(), GAP),
                lines
                    .trailingAnchor()
                    .constraintEqualToAnchor_constant(&frame.trailingAnchor(), -GAP),
                foot.leadingAnchor()
                    .constraintEqualToAnchor_constant(&room.leadingAnchor(), GAP),
                foot.trailingAnchor()
                    .constraintEqualToAnchor_constant(&room.trailingAnchor(), -GAP),
                foot.bottomAnchor().constraintEqualToAnchor_constant(
                    &view.keyboardLayoutGuide().topAnchor(),
                    -8.0,
                ),
            ]),
            mtm,
        );
        let nav = self.navigationItem();
        // SAFETY: TalkPage has both methods, which take the sender
        let (close, new) = unsafe {
            (
                UIBarButtonItem::initWithBarButtonSystemItem_target_action(
                    UIBarButtonItem::alloc(mtm),
                    UIBarButtonSystemItem::Close,
                    Some(self),
                    Some(sel!(closePressed:)),
                ),
                UIBarButtonItem::initWithBarButtonSystemItem_target_action(
                    UIBarButtonItem::alloc(mtm),
                    UIBarButtonSystemItem::Compose,
                    Some(self),
                    Some(sel!(newPressed:)),
                ),
            )
        };
        new.setAccessibilityLabel(Some(&ns("New conversation")), mtm);
        nav.setLeftBarButtonItem(Some(&close));
        if !self.dictates() {
            nav.setRightBarButtonItem(Some(&new));
        }
        let _ = self.ivars().views.set(Views {
            scroll,
            lines,
            dot,
            state,
            now,
            field,
            microphone,
            how: told,
        });
    }

    /// Show what's changed, without making again what hasn't.
    fn draw(&self) {
        let mtm = self.mtm();
        let me = self.ivars();
        let Some(v) = me.views.get() else { return };
        let shown = me.talk.shown();
        let set = |l: &UILabel, to: &str| {
            if l.text().is_none_or(|t| t.to_string() != to) {
                l.setText(Some(&ns(to)));
            }
        };
        let mut drawn = me.drawn.borrow_mut();
        for (i, line) in shown.lines.iter().enumerate() {
            match drawn.get(i) {
                Some((_, l)) => set(l, &line.text),
                None => {
                    let ink = match line.who {
                        Who::Trouble => theme::quiet(),
                        _ => theme::ink(),
                    };
                    let l = label(&line.text, &theme::font(17.0, theme::REGULAR), &ink, mtm);
                    let row = UIView::new(mtm);
                    if line.who == Who::You {
                        row.setBackgroundColor(Some(&theme::chip()));
                        row.layer().setCornerRadius(16.0);
                        fill(&row, &l, 14.0, 10.0);
                    } else {
                        fill(&row, &l, 0.0, 4.0);
                    }
                    v.lines.addArrangedSubview(&row);
                    drawn.push((line.who, l));
                }
            }
        }
        drop(drawn);
        let on = shown.microphone;
        let color = if on {
            UIColor::systemRedColor()
        } else {
            theme::edge()
        };
        v.dot.setBackgroundColor(Some(&color));
        let says = match (on, shown.doing.is_empty()) {
            (true, true) => "Microphone on.".to_string(),
            (true, false) => format!("Microphone on. {}", shown.doing),
            (false, true) => "Microphone off.".to_string(),
            (false, false) => format!("Microphone off. {}", shown.doing),
        };
        set(&v.state, &says);
        set(&v.now, &shown.now);
        v.now.setHidden(shown.now.is_empty());
        if let Some(c) = v.microphone.configuration().filter(|_| !self.dictates()) {
            let name = if on {
                "Turn the microphone off"
            } else {
                "Turn the microphone on"
            };
            if c.title().is_none_or(|t| t.to_string() != name) {
                c.setTitle(Some(&ns(name)));
                v.microphone.setConfiguration(Some(&c));
            }
        }
        self.to_the_end(v);
    }

    /// The latest line in sight, unless they've gone back to read.
    fn to_the_end(&self, v: &Views) {
        if v.scroll.isDragging() || v.scroll.isDecelerating() {
            return;
        }
        let was = v.scroll.contentSize().height;
        if let Some(view) = self.view() {
            view.layoutIfNeeded();
        }
        let room = v.scroll.bounds().size.height;
        let inset = v.scroll.adjustedContentInset();
        let tall = v.scroll.contentSize().height;
        let near = v.scroll.contentOffset().y + room >= was - 60.0;
        let end = tall + inset.bottom - room;
        if tall > was && near && end > 0.0 {
            v.scroll
                .setContentOffset_animated(CGPoint::new(0.0, end), true);
        }
    }

    fn dictates(&self) -> bool {
        self.ivars().dictation.is_some()
    }

    /// Everything was said, or nothing more can be heard (`why`): the keyboard gets the words there are.
    fn end(&self, why: &str) {
        if let Some(d) = &self.ivars().dictation {
            let mut d = d.lock().unwrap_or_else(PoisonError::into_inner);
            if why.is_empty() {
                d.enough();
            } else {
                d.trouble(why);
            }
        }
    }

    fn enough(&self) {
        self.end("");
    }

    /// The microphone goes off, and what was said last is still worked out.
    fn hush(&self) {
        self.deaf();
        self.ivars().talk.no_more();
    }

    /// The microphone can't be had, or was lost.
    fn lost(&self, why: &str) {
        self.ivars().talk.trouble(why);
        // (nothing hears them: "Keep talking" would be wrong)
        if let Some(how) = self.ivars().views.get().and_then(|v| v.how.as_ref()) {
            how.setHidden(true);
        }
        self.end(why);
    }

    fn send(&self) {
        let Some(v) = self.ivars().views.get() else {
            return;
        };
        let words = v.field.text().map(|t| t.to_string()).unwrap_or_default();
        if words.trim().is_empty() {
            return;
        }
        v.field.setText(None);
        // (typed, so perhaps where it mustn't be heard)
        self.ivars().talk.ask(&words, false);
    }

    fn start_over(&self) {
        let me = self.ivars();
        me.talk.start_over();
        for v in me.views.get().map(|v| v.lines.arrangedSubviews()).iter() {
            for row in v.iter() {
                row.removeFromSuperview();
            }
        }
        me.drawn.borrow_mut().clear();
        self.draw();
    }

    /// Said once a conversation: the answer itself is on the screen.
    fn no_voice(&self, why: &str) {
        if !self.ivars().told.replace(true) {
            self.ivars().talk.trouble(why);
        }
    }

    fn turn_on(&self) {
        let to = MainThreadBound::new(Weak::new(self), self.mtm());
        let to = Mutex::new(Some(to));
        let done = RcBlock::new(move |yes: Bool| {
            let Some(to) = to.lock().unwrap_or_else(PoisonError::into_inner).take() else {
                return;
            };
            let yes = yes.as_bool();
            to_main(move |mtm| {
                let Some(p) = to.into_inner(mtm).load() else {
                    return;
                };
                if !yes {
                    return p.lost(if p.dictates() {
                        "Fusion can't hear you. In Settings › Apps › Fusion, turn on Microphone."
                    } else {
                        "Fusion can't hear you. In Settings › Apps › Fusion, turn on Microphone. You can type below."
                    });
                }
                // (closed while they were asked)
                if p.ivars().timer.borrow().is_some()
                    && let Err(why) = p.listen()
                {
                    p.deaf();
                    p.lost(&format!(
                        "The microphone didn't start: {why} Another app may be using it."
                    ));
                }
            });
        });
        // SAFETY: the block may run on any thread: it only hands over to the main one
        unsafe { AVAudioApplication::requestRecordPermissionWithCompletionHandler(&done) };
    }

    /// Start the microphone, with what this device plays taken out of what it hears.
    fn listen(&self) -> Result<(), String> {
        let me = self.ivars();
        self.deaf();
        let wrong = |e: Retained<objc2_foundation::NSError>| e.localizedDescription().to_string();
        let (tx, rx) = mpsc::channel::<Vec<f32>>();
        // SAFETY: the session's names hold their own names; the engine, its node and the tap are this screen's own.
        // The tap is put on once, before the engine starts, with a format that has a channel (none stops the app)
        let engine = unsafe {
            let s = AVAudioSession::sharedInstance();
            s.setCategory_mode_options_error(
                &ns("AVAudioSessionCategoryPlayAndRecord"),
                &ns(if self.dictates() {
                    "AVAudioSessionModeDefault"
                } else {
                    "AVAudioSessionModeVoiceChat"
                }),
                AVAudioSessionCategoryOptions::DefaultToSpeaker
                    | AVAudioSessionCategoryOptions::AllowBluetoothHFP,
            )
            .and_then(|()| s.setActive_error(true))
            .map_err(wrong)?;
            let engine = AVAudioEngine::new();
            let input = engine.inputNode();
            // (without it the answer would be heard as talk; with it, only turned down: it's told apart by loudness)
            // (nothing is read while dictating, and the other app's sound is left alone)
            if !self.dictates() && input.setVoiceProcessingEnabled_error(true).is_ok() {
                // the answer is read as loud as it would be
                input.setVoiceProcessingOtherAudioDuckingConfiguration(
                    AVAudioVoiceProcessingOtherAudioDuckingConfiguration {
                        enableAdvancedDucking: Bool::NO,
                        duckingLevel: AVAudioVoiceProcessingOtherAudioDuckingLevel::Min,
                    },
                );
            }
            let format = input.outputFormatForBus(0);
            let rate = format.sampleRate();
            if rate < 1.0 || format.channelCount() == 0 {
                return Err("there's no microphone.".into());
            }
            let from = rate as u32;
            let tap = RcBlock::new(
                move |b: NonNull<AVAudioPCMBuffer>, _: NonNull<AVAudioTime>| {
                    let b = b.as_ref();
                    let channels = b.floatChannelData();
                    if channels.is_null() {
                        return;
                    }
                    // (one channel is enough: every `stride`th sample is its)
                    let (n, every) = (b.frameLength() as usize, b.stride().max(1));
                    if n == 0 {
                        return;
                    }
                    let all = std::slice::from_raw_parts((*channels).as_ptr(), (n - 1) * every + 1);
                    let one: Vec<f32> = all.iter().step_by(every).copied().collect();
                    // (nobody listens any more: nothing to do)
                    let _ = tx.send(wav::resample(&one, from, RATE as u32));
                },
            );
            input.installTapOnBus_bufferSize_format_block(
                0,
                2048,
                Some(&format),
                RcBlock::as_ptr(&tap),
            );
            engine.prepare();
            if let Err(e) = engine.startAndReturnError() {
                input.removeTapOnBus(0);
                return Err(wrong(e));
            }
            engine
        };
        me.engine.replace(Some(engine));
        if self.dictates() {
            // (it came back after a call: what was said before it is kept)
            me.talk.no_more();
        }
        me.talk.microphone(true);
        let talk = me.talk.clone();
        // (ends when the tap, which holds the other end, is gone)
        std::thread::spawn(move || {
            while let Ok(s) = rx.recv() {
                talk.sound(&s);
            }
        });
        Ok(())
    }

    fn deaf(&self) {
        if let Some(e) = self.ivars().engine.take() {
            // SAFETY: this screen's own engine, with the tap put on in `listen`
            unsafe {
                e.inputNode().removeTapOnBus(0);
                e.stop();
            }
        }
    }

    fn turn_off(&self) {
        self.deaf();
        self.ivars().talk.microphone(false);
    }

    /// Five times a second while the screen is open.
    fn tick(&self) {
        let me = self.ivars();
        // SAFETY: this app's own synthesizer
        let reading = mouth(|m| unsafe { m.isSpeaking() });
        me.aloud.speaking.store(reading, Ordering::SeqCst);
        let Some(e) = me.engine.borrow().clone() else {
            return;
        };
        // it never listens unseen, but for the keyboard, which shows that it does
        if !self.dictates()
            && UIApplication::sharedApplication(self.mtm()).applicationState()
                == UIApplicationState::Background
        {
            return self.turn_off();
        }
        // SAFETY: this screen's own engine
        if unsafe { e.isRunning() } {
            return;
        }
        // a call came in, or earphones were put in: once more, then it stays off and says so
        let lately = me
            .again
            .replace(Some(Instant::now()))
            .is_some_and(|t| t.elapsed() < Duration::from_secs(3));
        if lately || self.listen().is_err() {
            if self.dictates() {
                self.hush();
                return self.lost("The microphone stopped: another app or a call took it.");
            }
            self.turn_off();
            me.talk
                .trouble("The microphone stopped. Turn it on again when you're ready.");
        }
    }

    /// The screen is gone: nothing listens and nothing is read any more. What was said stays.
    fn close(&self) {
        let me = self.ivars();
        if let Some(t) = me.timer.take() {
            t.invalidate();
        }
        if self.dictates() {
            // (closed by hand: that was all)
            self.enough();
            self.hush();
        } else {
            self.turn_off();
            me.talk.quiet();
        }
        // SAFETY: the app's own session, given back to how the player finds it
        unsafe {
            let s = AVAudioSession::sharedInstance();
            let _ = s.setActive_error(false);
            let _ = s.setCategory_mode_options_error(
                &ns("AVAudioSessionCategoryPlayback"),
                &ns("AVAudioSessionModeDefault"),
                AVAudioSessionCategoryOptions(0),
            );
        }
    }
}
