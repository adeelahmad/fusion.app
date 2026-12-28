//! Recording sound (ADR-157): what records, which needs no screen, and its screen and bar. It goes on while Fusion is
//! used, while another app is, and with the screen locked. What's recorded is a [`Tape`]: sent to the owner's Fusion
//! as it grows when that answers, kept here in any case, and whole however it ends.
//!
//! It begins only when somebody presses something: here, on the lock screen, or in what they ask Siri.

use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::{CStr, CString, c_char};
use std::ptr::NonNull;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use block2::RcBlock;
use dispatch2::MainThreadBound;
use fusion_phone::outbox;
use fusion_phone::tape::{self, About, CONSENT, How, Length, TO_SHOW, Tape, Why};
use fusion_phone::when::length;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_avf_audio::{
    AVAudioApplication, AVAudioRecorder, AVAudioSession, AVAudioSessionCategoryOptions,
};
use objc2_core_foundation::CGFloat;
use objc2_foundation::{
    NSArray, NSDictionary, NSFileManager, NSNotification, NSNotificationCenter, NSNumber,
    NSObjectProtocol, NSString, NSTimer, NSURL,
};
use objc2_ui_kit::{
    NSLayoutConstraint, NSObjectUIAccessibility, NSTextAlignment, UIAlertActionStyle, UIButton,
    UIDevice, UIFont, UILabel, UIProgressView, UIStackViewAlignment, UIView, UIViewController,
};

use crate::capture::send;
use crate::draw::{button, fill, label, sized, stack};
use crate::list::ask;
use crate::page::PageView;
use crate::platform::{NO_FOLDER, background, clock, folder, new_id, ns, to_main, with_fusion};
use crate::question::question;
use crate::theme;

const PAUSE: &str = "Pause";
/// Seconds between two looks at the recorder.
const TICK: f64 = 0.25;
/// Every this many looks, what's new is sent, and the room left is asked.
const SEND_EVERY: u32 = 40;

const MAY_NOT: &str =
    "Recording needs the microphone. In Settings › Apps › Fusion, turn on Microphone.";
const ASK_FIRST: &str =
    "Open Fusion and press Record once: iOS asks you there whether Fusion may use the microphone.";

/// The recording being made. One at a time, whoever began it.
struct Now {
    tape: Tape,
    /// None in a break.
    recorder: Option<Retained<AVAudioRecorder>>,
    length: Length,
    /// The part's own length when it was last looked at: a call sets the recorder's clock back.
    part: f64,
    left: u64,
    looks: u32,
    sending: Rc<Cell<bool>>,
    timer: Option<Retained<NSTimer>>,
}

/// The foot of a page while it goes on.
struct Bar {
    bar: Retained<UIView>,
    time: Retained<UILabel>,
    says: Retained<UILabel>,
    page: Weak<PageView>,
}

// (the main thread's only)
thread_local! {
    static NOW: RefCell<Option<Now>> = const { RefCell::new(None) };
    static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
    static SCREEN: RefCell<Weak<Recorder>> = RefCell::new(Weak::default());
    static LISTENS: Cell<bool> = const { Cell::new(false) };
}

/// What there is to show of it.
#[derive(Clone, Debug, PartialEq)]
struct State {
    at: f64,
    broke: Option<Why>,
    level: f32,
    left: u64,
}

fn unix() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// The bytes there's room for on this device.
pub fn free() -> u64 {
    let Some(f) = folder() else { return 0 };
    let at = ns(&f.outbox().parent().unwrap_or(&f.outbox()).to_string_lossy());
    NSFileManager::defaultManager()
        .attributesOfFileSystemForPath_error(&at)
        .ok()
        .and_then(|a| a.objectForKey(&ns("NSFileSystemFreeSize")))
        .and_then(|n| n.downcast::<NSNumber>().ok())
        .map_or(0, |n| n.unsignedLongLongValue())
}

/// `iPhone` or `iPad`.
pub fn device(mtm: MainThreadMarker) -> String {
    UIDevice::currentDevice(mtm).model().to_string()
}

/// Recordings are never in the device's backup: they're on their way to the owner's Fusion.
pub fn keep_out_of_backups() {
    let Some(f) = folder() else { return };
    let at = f.outbox();
    let _ = std::fs::create_dir_all(&at);
    let url = NSURL::fileURLWithPath(&ns(&at.to_string_lossy()));
    // SAFETY: the key's constant holds its own name, and its value is a boolean number
    unsafe {
        let _: Bool = msg_send![&*url, setResourceValue: &*NSNumber::new_bool(true),
            forKey: &*ns("NSURLIsExcludedFromBackupKey"),
            error: std::ptr::null_mut::<*mut AnyObject>()];
    }
}

/// Tell the lock screen and the Dynamic Island (`FusionLive` in app/Live.swift): how it stands now, or that it's over.
pub fn live(how: How, state: Option<(f64, Option<Why>)>) {
    // (only the app has it)
    let Some(c) = AnyClass::get(c"FusionLive") else {
        return;
    };
    let how = ns(match how {
        How::Sound => "sound",
        How::Camera => "camera",
        How::Screen => "screen",
    });
    // SAFETY: the class's own two methods, with their own kinds of argument
    unsafe {
        match state {
            Some((at, broke)) => {
                let () = msg_send![c, show: &*how, at: at, going: Bool::new(broke.is_none())];
            }
            None => {
                let () = msg_send![c, over];
            }
        }
    }
}

/// The microphone, for recording. Other apps' sound goes on: iOS gives the microphone back after a call only to an app
/// that lets them.
pub fn listen() -> Result<(), String> {
    // SAFETY: the session is the app's own; the category's constant holds its own name
    unsafe {
        let s = AVAudioSession::sharedInstance();
        s.setCategory_withOptions_error(
            &ns("AVAudioSessionCategoryPlayAndRecord"),
            AVAudioSessionCategoryOptions::MixWithOthers,
        )
        .and_then(|()| s.setActive_error(true))
        .map_err(|e| e.localizedDescription().to_string())?;
        // (a call that only rings doesn't stop it: answering does)
        let _ = s.setPrefersNoInterruptionsFromSystemAlerts_error(true);
    }
    Ok(())
}

/// Record the tape's next part. ADTS: each frame is of use by itself, so whatever stops this leaves a good file.
fn part(tape: &Tape) -> Result<Retained<AVAudioRecorder>, String> {
    let number = |n: i32| -> Retained<AnyObject> { NSNumber::new_i32(n).into() };
    let settings = NSDictionary::from_retained_objects(
        &[
            &*ns("AVFormatIDKey"),
            &*ns("AVSampleRateKey"),
            &*ns("AVNumberOfChannelsKey"),
            &*ns("AVEncoderBitRateKey"),
        ],
        // (AAC, 'aac ')
        &[
            number(0x6161_6320),
            number(44_100),
            number(1),
            number(96_000),
        ],
    );
    let at = tape.next_part(How::Sound);
    let url = NSURL::fileURLWithPath(&NSString::from_str(&at.to_string_lossy()));
    // SAFETY: the settings are AVFoundation's own names (each constant holds its own name), each with a number
    let r = unsafe {
        AVAudioRecorder::initWithURL_settings_error(
            <AVAudioRecorder as objc2::AnyThread>::alloc(),
            &url,
            &settings,
        )
        .map_err(|e| e.localizedDescription().to_string())?
    };
    // (photographed for a check, it shows but doesn't listen: the simulator's microphone is the computer's)
    #[cfg(target_abi = "sim")]
    if std::env::var("FUSION_DO").is_ok() {
        return Ok(r);
    }
    // SAFETY: a recorder just made
    unsafe {
        r.setMeteringEnabled(true);
        if !r.record() {
            return Err("The microphone didn't start. Another app may be using it.".into());
        }
    }
    Ok(r)
}

fn change<T>(f: impl FnOnce(&mut Now) -> T) -> Option<T> {
    NOW.with(|n| n.try_borrow_mut().ok()?.as_mut().map(f))
}

/// A recording goes on: nothing can be played meanwhile, for it would be recorded too.
pub fn recording() -> bool {
    NOW.with(|n| n.try_borrow().map_or(true, |n| n.is_some()))
}

/// Begin, with no screen. The person asked for it just now.
fn begin(mtm: MainThreadMarker) -> Result<(), String> {
    if recording() {
        return Ok(());
    }
    if crate::film::filming() {
        return Err("Fusion is filming. Stop that first.".into());
    }
    if crate::talk::talking() {
        return Err("You're talking with Fusion. Close that first.".into());
    }
    let folder = folder().ok_or(NO_FOLDER)?;
    let left = tape::room_for(free(), How::Sound);
    if left < 60 {
        return Err("There's no room left on this device. Make some, then record again.".into());
    }
    // (or it would be recorded too)
    crate::player::stop();
    keep_out_of_backups();
    listen()?;
    let c = clock();
    // (a file's name has no colon)
    let name = format!("{} {}.aac", How::Sound.named(), c.stamp(c.now as f64));
    let tape = Tape::begin(
        &folder,
        &new_id(),
        &About {
            name,
            on: device(mtm),
            how: How::Sound,
            began: unix(),
            ..About::default()
        },
    )?;
    let recorder = match part(&tape) {
        Ok(r) => r,
        Err(why) => {
            tape.throw_away();
            rest();
            return Err(why);
        }
    };
    let look = RcBlock::new(move |_: NonNull<NSTimer>| tick());
    // SAFETY: the block runs on this thread's run loop, the main one
    let timer = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(TICK, true, &look) };
    NOW.with(|n| {
        n.replace(Some(Now {
            tape,
            recorder: Some(recorder),
            length: Length::default(),
            part: 0.0,
            left,
            looks: 0,
            sending: Rc::default(),
            timer: Some(timer),
        }))
    });
    hear_about_calls();
    live(How::Sound, Some((0.0, None)));
    Ok(())
}

/// The microphone isn't needed now.
fn rest() {
    // SAFETY: the app's own session; 1: others that stopped may go on
    unsafe {
        let _: Bool = msg_send![&*AVAudioSession::sharedInstance(), setActive: false,
            withOptions: 1usize, error: std::ptr::null_mut::<*mut AnyObject>()];
    }
}

/// A call, Siri or a timer took the microphone, or gave it back.
fn hear_about_calls() {
    if LISTENS.replace(true) {
        return;
    }
    let on = |name: &str, what: fn(&NSNotification)| {
        let heard = RcBlock::new(move |n: NonNull<NSNotification>| {
            // SAFETY: the notification is valid for the length of this call
            what(unsafe { n.as_ref() });
        });
        // SAFETY: the names are the constants' own; on the main queue, where the block's thread-locals are. What it
        // answers is kept by the centre for as long as the app runs
        unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(&ns(name)),
                None,
                Some(&objc2_foundation::NSOperationQueue::mainQueue()),
                &heard,
            );
        }
    };
    on("AVAudioSessionInterruptionNotification", |n| {
        let began = n
            .userInfo()
            .and_then(|i| i.objectForKey(&*ns("AVAudioSessionInterruptionTypeKey")))
            .and_then(|t| t.downcast::<NSNumber>().ok())
            .is_some_and(|t| t.unsignedIntegerValue() == 1);
        if began {
            break_off(Why::Interrupted);
        } else {
            try_again();
        }
    });
    // (iOS's own sound stopped working and came back: the recorder there was is dead)
    on("AVAudioSessionMediaServicesWereResetNotification", |_| {
        break_off(Why::Interrupted);
        try_again();
    });
}

/// Record on after a call. Not after a pause: that ends when the person says so.
pub fn try_again() {
    if change(|n| n.length.broke()).flatten() == Some(Why::Interrupted) {
        // (refused while the call still goes on; the next occasion, or Continue, does it)
        let _ = go_on();
    }
}

fn break_off(why: Why) {
    let done = change(|n| {
        let Some(r) = n.recorder.take() else {
            return false;
        };
        // SAFETY: the recorder is this recording's own
        let at = unsafe {
            let at = r.currentTime();
            r.stop();
            at
        };
        n.length.stop(why, at.max(n.part), unix());
        n.part = 0.0;
        true
    });
    if done == Some(true) {
        tell();
        show();
    }
}

fn go_on() -> Result<(), String> {
    if change(|n| n.recorder.is_some()) != Some(false) {
        return Ok(());
    }
    listen()?;
    let r = change(|n| {
        let r = part(&n.tape)?;
        n.recorder = Some(r);
        if let Some(gap) = n.length.go_on(unix()) {
            let _ = n.tape.say(|a| a.gaps.push(gap));
        }
        Ok(())
    });
    tell();
    show();
    r.unwrap_or(Ok(()))
}

fn tell() {
    if let Some(s) = state() {
        live(How::Sound, Some((s.at, s.broke)));
    }
}

fn pause() -> Result<(), String> {
    if change(|n| n.recorder.is_some()) == Some(true) {
        break_off(Why::Paused);
        Ok(())
    } else {
        go_on()
    }
}

/// Stop. None: nothing was being recorded.
fn end() -> Option<Tape> {
    let n = NOW.with(|n| n.try_borrow_mut().ok()?.take())?;
    if let Some(t) = &n.timer {
        t.invalidate();
    }
    if let Some(r) = &n.recorder {
        // SAFETY: the recorder is this recording's own
        unsafe { r.stop() };
    }
    rest();
    live(How::Sound, None);
    if let Some(b) = BAR.with(RefCell::take) {
        b.bar.removeFromSuperview();
        if let Some(p) = b.page.load() {
            p.bar_room(None);
        }
    }
    if let Some(s) = SCREEN.with(|s| s.borrow().load()) {
        s.dismissViewControllerAnimated_completion(true, None);
    }
    Some(n.tape)
}

/// Stop and keep it: it's sent at once if it can be, also when the app isn't open.
fn finish(mtm: MainThreadMarker) -> Result<(), String> {
    let Some(tape) = end() else { return Ok(()) };
    tape.end()?;
    crate::later::leaving(mtm);
    Ok(())
}

fn state() -> Option<State> {
    change(|n| {
        let (part, level) = n.recorder.as_ref().map_or((0.0, 0.0), |r| {
            // SAFETY: the recorder is this recording's own
            unsafe {
                r.updateMeters();
                (r.currentTime(), tape::loud(r.averagePowerForChannel(0)))
            }
        });
        n.part = n.part.max(part);
        State {
            at: n.length.at(n.part),
            broke: n.length.broke(),
            level,
            left: n.left,
        }
    })
}

/// Four times a second, with the screen locked too.
fn tick() {
    // (a call may have stopped it without a word)
    #[cfg(target_abi = "sim")]
    let shown = std::env::var("FUSION_DO").is_ok();
    #[cfg(not(target_abi = "sim"))]
    let shown = false;
    // SAFETY: the recorder is this recording's own
    let dead = change(|n| {
        n.recorder
            .as_ref()
            .is_some_and(|r| unsafe { !r.isRecording() })
    });
    if dead == Some(true) && !shown {
        break_off(Why::Interrupted);
    }
    let more = change(|n| {
        n.looks += 1;
        if !n.looks.is_multiple_of(SEND_EVERY) {
            return None;
        }
        n.left = tape::room_for(free(), How::Sound);
        Some((n.left, n.tape.clone(), n.sending.clone()))
    });
    if let Some((left, tape, sending)) = more.flatten() {
        if left == 0 {
            // (there's room to end it well)
            if let Some(mtm) = MainThreadMarker::new() {
                let page = page();
                let r = finish(mtm);
                if let Some(p) = page {
                    let more = r.err().map(|w| format!(" {w}")).unwrap_or_default();
                    ask(
                        &p,
                        "This device is full",
                        &format!("Fusion stopped recording. What's recorded is kept.{more}"),
                        Vec::new(),
                    );
                }
            }
            return;
        }
        send_so_far(tape, &sending);
    }
    show();
}

/// Send what's new of a recording, unless that's going on.
pub fn send_so_far(tape: Tape, sending: &Rc<Cell<bool>>) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    if sending.replace(true) {
        return;
    }
    let over = sending.clone();
    background(
        mtm,
        move || {
            // (no connection, no harm: all of it is here)
            let _ = with_fusion(|c, _| outbox::send_live(&tape, c));
        },
        move |(), _| over.set(false),
    );
}

fn page() -> Option<Retained<PageView>> {
    SCREEN
        .with(|s| s.borrow().load())
        .and_then(|s| s.ivars().page.borrow().load())
        .or_else(|| BAR.with(|b| b.borrow().as_ref()?.page.load()))
}

/// How it stands, on its screen and its bar.
fn show() {
    let Some(s) = state() else { return };
    let says = match s.broke {
        None => "Recording",
        Some(Why::Paused) => "Paused",
        Some(_) => "Stopped by a call or another app",
    };
    if let Some(screen) = SCREEN.with(|r| r.borrow().load()) {
        screen.show(&s, says);
    }
    BAR.with(|b| {
        if let Some(b) = &*b.borrow() {
            b.time.setText(Some(&ns(&length(s.at))));
            b.says.setText(Some(&ns(says)));
        }
    });
}

/// Show the bar of a recording that goes on at the foot of `on`. False: there's none.
pub fn attach(on: &PageView) -> bool {
    if !recording() {
        return false;
    }
    let (bar, before) = BAR.with(|b| {
        let mut b = b.borrow_mut();
        let b = b.get_or_insert_with(|| made(on.mtm()));
        (
            b.bar.clone(),
            std::mem::replace(&mut b.page, Weak::new(on)).load(),
        )
    });
    if let Some(b) = before.filter(|b| !std::ptr::eq(&**b, on)) {
        b.bar_room(None);
    }
    on.bar_room(Some(&bar));
    show();
    true
}

fn made(mtm: MainThreadMarker) -> Bar {
    let bar = UIView::new(mtm);
    bar.setBackgroundColor(Some(&theme::surface()));
    let time = label(
        "",
        &UIFont::monospacedDigitSystemFontOfSize_weight(17.0, theme::HEAVY),
        &theme::ink(),
        mtm,
    );
    let says = label(
        "Recording",
        &theme::font(15.0, theme::REGULAR),
        &theme::quiet(),
        mtm,
    );
    let line = stack(false, 12.0, mtm);
    line.setAlignment(UIStackViewAlignment::Center);
    line.addArrangedSubview(&time);
    line.addArrangedSubview(&says);
    line.addArrangedSubview(&button(
        "Open",
        Some(&theme::chip()),
        &theme::ink(),
        mtm,
        || {
            if let Some(p) = page() {
                open(&p);
            }
        },
    ));
    fill(&bar, &line, 16.0, 8.0);
    Bar {
        bar,
        time,
        says,
        page: Weak::default(),
    }
}

/// Record, or show the recording that goes on.
pub fn record(page: &PageView) {
    if recording() {
        return open(page);
    }
    let to = MainThreadBound::new(Weak::new(page), page.mtm());
    let to = std::sync::Mutex::new(Some(to));
    let done = RcBlock::new(move |yes: Bool| {
        let Some(to) = to
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        else {
            return;
        };
        let yes = yes.as_bool();
        to_main(move |mtm| {
            let Some(p) = to.into_inner(mtm).load() else {
                return;
            };
            if !yes {
                return ask(&p, "Fusion can't hear", MAY_NOT, Vec::new());
            }
            match begin(mtm) {
                Ok(()) => open(&p),
                Err(why) => ask(&p, "This can't be recorded now", &why, Vec::new()),
            }
        });
    });
    // SAFETY: the block may run on any thread: it only hands over to the main one
    unsafe { AVAudioApplication::requestRecordPermissionWithCompletionHandler(&done) };
}

/// The recording's own screen.
fn open(page: &PageView) {
    if SCREEN.with(|s| s.borrow().load()).is_some() {
        return;
    }
    if let Some(b) = BAR.with(RefCell::take) {
        b.bar.removeFromSuperview();
        if let Some(p) = b.page.load() {
            p.bar_room(None);
        }
    }
    let this = Recorder::alloc(page.mtm()).set_ivars(Parts {
        page: RefCell::new(Weak::new(page)),
        ..Parts::default()
    });
    // SAFETY: UIViewController's plain initializer
    let this: Retained<Recorder> = unsafe { msg_send![super(this), init] };
    // (a slip of the finger doesn't close it)
    this.setModalInPresentation(true);
    SCREEN.with(|s| s.replace(Weak::new(&*this)));
    page.presentViewController_animated_completion(&this, true, None);
    show();
}

#[derive(Default)]
struct Parts {
    page: RefCell<Weak<PageView>>,
    time: OnceCell<Retained<UILabel>>,
    says: OnceCell<Retained<UILabel>>,
    level: OnceCell<Retained<UIProgressView>>,
    pause: OnceCell<Retained<UIButton>>,
    who: OnceCell<Retained<UILabel>>,
}

define_class!(
    // SAFETY: UIViewController may be subclassed; its overridden method calls super; Recorder has no Drop.
    #[unsafe(super(UIViewController))]
    #[thread_kind = MainThreadOnly]
    #[name = "FusionRecorder"]
    #[ivars = Parts]
    struct Recorder;

    unsafe impl NSObjectProtocol for Recorder {}

    impl Recorder {
        #[unsafe(method(viewDidLoad))]
        fn view_did_load(&self) {
            // SAFETY: the superclass's own method
            let () = unsafe { msg_send![super(self), viewDidLoad] };
            self.build();
        }
    }
);

/// A line of quiet text, in the middle.
pub fn quiet(text: &str, size: CGFloat, mtm: MainThreadMarker) -> Retained<UILabel> {
    let l = label(
        text,
        &theme::font(size, theme::REGULAR),
        &theme::quiet(),
        mtm,
    );
    l.setTextAlignment(NSTextAlignment::Center);
    l.setNumberOfLines(0);
    l
}

/// Lay `s` out in the middle of a screen.
pub fn centre(view: &UIView, s: &UIView, mtm: MainThreadMarker) {
    const EDGE: CGFloat = 24.0;
    view.addSubview(s);
    NSLayoutConstraint::activateConstraints(
        &NSArray::from_retained_slice(&[
            s.centerYAnchor()
                .constraintEqualToAnchor(&view.centerYAnchor()),
            s.leadingAnchor()
                .constraintEqualToAnchor_constant(&view.leadingAnchor(), EDGE),
            s.trailingAnchor()
                .constraintEqualToAnchor_constant(&view.trailingAnchor(), -EDGE),
        ]),
        mtm,
    );
}

/// Big enough to read across a table: the others are asked with it.
pub fn show_them(on: &UIViewController) {
    let mtm = on.mtm();
    let sheet = UIViewController::new(mtm);
    let Some(view) = sheet.view() else { return };
    view.setBackgroundColor(Some(&theme::page()));
    let s = stack(true, 32.0, mtm);
    s.setAlignment(UIStackViewAlignment::Center);
    let words = label(
        TO_SHOW,
        &theme::font(40.0, theme::HEAVY),
        &theme::ink(),
        mtm,
    );
    words.setTextAlignment(NSTextAlignment::Center);
    words.setNumberOfLines(0);
    s.addArrangedSubview(&words);
    let to = Weak::new(&*sheet);
    s.addArrangedSubview(&button(
        "Done",
        Some(&theme::chip()),
        &theme::ink(),
        mtm,
        move || {
            if let Some(s) = to.load() {
                s.dismissViewControllerAnimated_completion(true, None);
            }
        },
    ));
    centre(&view, &s, mtm);
    on.presentViewController_animated_completion(&sheet, true, None);
}

/// `Sana and Bilal agreed`, or what a recording with nobody's name says.
pub fn agreed_words(names: &[String]) -> String {
    match names {
        [] => "Nobody's name is noted yet".into(),
        [one] => format!("{one} agreed"),
        [most @ .., last] => format!("{} and {last} agreed", most.join(", ")),
    }
}

/// Ask who agreed, and note it with the recording.
pub fn ask_who(on: &UIViewController, tape: Tape, then: impl Fn(&[String]) + 'static) {
    let names = tape.about().map(|a| a.agreed).unwrap_or_default();
    question(
        on,
        "Who agreed to be recorded?",
        "Names, with commas between",
        &names.join(", "),
        "Save",
        false,
        move |line| {
            let names = tape::names(&line);
            if tape.say(|a| a.agreed.clone_from(&names)).is_ok() {
                then(&names);
            }
        },
    );
}

impl Recorder {
    fn build(&self) {
        let mtm = self.mtm();
        let Some(view) = self.view() else { return };
        view.setBackgroundColor(Some(&theme::page()));
        let time = label(
            "00:00",
            &UIFont::monospacedDigitSystemFontOfSize_weight(56.0, theme::HEAVY),
            &theme::ink(),
            mtm,
        );
        let says = quiet("Recording", 17.0, mtm);
        let level = UIProgressView::new(mtm);
        level.setAccessibilityLabel(Some(&ns("How loud it is")), mtm);
        sized(&level, Some(220.0), Some(6.0));
        let names = change(|n| n.tape.about().map(|a| a.agreed))
            .flatten()
            .unwrap_or_default();
        let who = quiet(&agreed_words(&names), 15.0, mtm);
        let s = stack(true, 14.0, mtm);
        s.setAlignment(UIStackViewAlignment::Center);
        for v in [&**time, &**says] {
            s.addArrangedSubview(v);
        }
        s.addArrangedSubview(&level);
        s.addArrangedSubview(&quiet(CONSENT, 15.0, mtm));
        s.addArrangedSubview(&who);
        let on = |f: fn(&Recorder)| {
            let to = Weak::new(self);
            move || {
                if let Some(r) = to.load() {
                    f(&r);
                }
            }
        };
        let consent = stack(false, 10.0, mtm);
        consent.addArrangedSubview(&button(
            "Show everyone",
            Some(&theme::chip()),
            &theme::ink(),
            mtm,
            on(|r| show_them(r)),
        ));
        consent.addArrangedSubview(&button(
            "Who agreed",
            Some(&theme::chip()),
            &theme::ink(),
            mtm,
            on(Recorder::who),
        ));
        s.addArrangedSubview(&consent);
        s.addArrangedSubview(&button(
            "Stop and add",
            Some(&theme::main()),
            &theme::white(),
            mtm,
            on(Recorder::done),
        ));
        let pause = button(
            PAUSE,
            Some(&theme::chip()),
            &theme::ink(),
            mtm,
            on(Recorder::pause),
        );
        s.addArrangedSubview(&pause);
        s.addArrangedSubview(&button(
            "Use Fusion meanwhile",
            Some(&theme::chip()),
            &theme::ink(),
            mtm,
            on(Recorder::hold),
        ));
        s.addArrangedSubview(&button(
            "Throw away",
            None,
            &theme::quiet(),
            mtm,
            on(Recorder::throw_away),
        ));
        centre(&view, &s, mtm);
        let t = self.ivars();
        let _ = t.time.set(time);
        let _ = t.says.set(says);
        let _ = t.level.set(level);
        let _ = t.pause.set(pause);
        let _ = t.who.set(who);
        show();
    }

    fn show(&self, s: &State, says: &str) {
        let t = self.ivars();
        let (Some(time), Some(label), Some(level), Some(pause)) =
            (t.time.get(), t.says.get(), t.level.get(), t.pause.get())
        else {
            return;
        };
        time.setText(Some(&ns(&length(s.at))));
        label.setText(Some(&ns(&format!("{says}, {}", tape::room_words(s.left)))));
        level.setProgress(s.level);
        let word = if s.broke.is_none() { PAUSE } else { "Continue" };
        if let Some(c) = pause.configuration()
            && c.title().is_none_or(|t| t.to_string() != word)
        {
            c.setTitle(Some(&ns(word)));
            pause.setConfiguration(Some(&c));
        }
    }

    fn who(&self) {
        let Some(tape) = change(|n| n.tape.clone()) else {
            return;
        };
        let to = Weak::new(self);
        ask_who(self, tape, move |names| {
            if let Some(r) = to.load()
                && let Some(l) = r.ivars().who.get()
            {
                l.setText(Some(&ns(&agreed_words(names))));
            }
        });
    }

    /// Close this screen and go on recording.
    fn hold(&self) {
        SCREEN.with(|s| s.replace(Weak::default()));
        self.dismissViewControllerAnimated_completion(true, None);
        let page = self.ivars().page.borrow().load();
        if let Some(p) = page {
            attach(&p);
        }
    }

    fn pause(&self) {
        if let Err(why) = pause() {
            ask(self, "This can't be recorded now", &why, Vec::new());
        }
    }

    fn done(&self) {
        let page = self.ivars().page.borrow().load();
        let Some(tape) = end() else { return };
        let kept = tape.end();
        if let Some(p) = page {
            match kept {
                Ok(()) => send(&p),
                Err(why) => ask(&p, "This recording wasn't kept", &why, Vec::new()),
            }
        }
    }

    fn throw_away(&self) {
        ask(
            self,
            "Throw this recording away?",
            "It can't be brought back.",
            vec![(
                "Throw away",
                UIAlertActionStyle::Destructive,
                Box::new(|| {
                    if let Some(t) = end() {
                        t.throw_away();
                    }
                }),
            )],
        );
    }
}

/// What the lock screen, a widget, the Action button, Siri and Shortcuts ask (shared/Intents.swift): `begin`, `pause`
/// (or go on) and `stop`. Null: done; else why not, which goes back to `fusion_free`. On the main thread.
///
/// # Safety
/// `what` is null or a C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fusion_sound(what: *const c_char) -> *mut c_char {
    let Some(mtm) = MainThreadMarker::new() else {
        // (null would say it's done)
        return CString::from(c"Fusion was asked from the wrong place.").into_raw();
    };
    // SAFETY: the caller's promise
    let what = (!what.is_null()).then(|| unsafe { CStr::from_ptr(what) }.to_bytes());
    let r = match what {
        Some(b"begin") => {
            // SAFETY: a question about this app
            let may = unsafe { AVAudioApplication::sharedInstance().recordPermission().0 };
            // ('undt', 'grnt')
            match may {
                0x756e_6474 => Err(ASK_FIRST.into()),
                0x6772_6e74 => begin(mtm),
                _ => Err(MAY_NOT.into()),
            }
        }
        Some(b"pause") => pause(),
        Some(b"stop") if recording() => finish(mtm),
        Some(b"stop") => crate::film::stop_from_outside(mtm),
        _ => Err("Fusion doesn't know this.".into()),
    };
    match r {
        Ok(()) => std::ptr::null_mut(),
        Err(why) => CString::new(why).unwrap_or_default().into_raw(),
    }
}
