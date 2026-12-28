//! Filming with the front or the back camera (ADR-157). What's filmed is kept as it's filmed ([`Reel`]) and sent as it
//! grows. iOS lets no app film with the screen locked or from the background: leaving Fusion ends the video, and what
//! was filmed is kept.

use std::cell::{Cell, OnceCell, RefCell};
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained, MainThreadBound};
use fusion_phone::tape::{self, About, CONSENT, How, Tape};
use fusion_phone::when::length;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{Bool, NSObject, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_av_foundation::{
    AVCaptureAudioDataOutput, AVCaptureAudioDataOutputSampleBufferDelegate, AVCaptureConnection,
    AVCaptureDevice, AVCaptureDeviceInput, AVCaptureDevicePosition,
    AVCaptureDeviceRotationCoordinator, AVCaptureOutput, AVCaptureSession,
    AVCaptureVideoDataOutput, AVCaptureVideoDataOutputSampleBufferDelegate,
    AVCaptureVideoPreviewLayer,
};
use objc2_avf_audio::AVAudioApplication;
use objc2_core_media::CMSampleBuffer;
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSObjectProtocol, NSOperationQueue, NSTimer,
};
use objc2_ui_kit::{UIButton, UILabel, UIStackViewAlignment, UIView, UIViewController};

use crate::capture::send;
use crate::draw::{button, fill, label, stack};
use crate::list::ask;
use crate::page::PageView;
use crate::platform::{NO_FOLDER, clock, folder, new_id, ns, to_main};
use crate::reel::{Picture, Reel, lock, seconds, size_of};
use crate::sound::{
    agreed_words, ask_who, device, free, keep_out_of_backups, send_so_far, show_them,
};
use crate::theme;

/// Something is being filmed. The player, the recorder and the lock screen ask.
static FILMING: AtomicBool = AtomicBool::new(false);
const SEND_EVERY: u32 = 20;

pub fn filming() -> bool {
    FILMING.load(Ordering::SeqCst)
}

/// What's filmed now, as the camera's own thread has it.
#[derive(Default)]
struct Taking {
    tape: Option<Tape>,
    reel: Option<Reel>,
    began: f64,
    at: f64,
    wrong: Option<String>,
}

#[derive(Default)]
pub struct Shared(Mutex<Taking>);

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and Taker has no Drop. What it holds may be used from any
    // thread.
    #[unsafe(super(NSObject))]
    #[name = "FusionTaker"]
    #[ivars = Shared]
    struct Taker;

    unsafe impl NSObjectProtocol for Taker {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for Taker {
        // both outputs call this one, on one queue
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn took(&self, _output: &AVCaptureOutput, b: &CMSampleBuffer, _from: &AVCaptureConnection) {
            let mut t = lock(&self.ivars().0);
            if t.wrong.is_none()
                && let Err(why) = t.take(b)
            {
                t.wrong = Some(why);
            }
        }
    }

    unsafe impl AVCaptureAudioDataOutputSampleBufferDelegate for Taker {}
);

impl Taking {
    fn take(&mut self, b: &CMSampleBuffer) -> Result<(), String> {
        let Some(tape) = &self.tape else {
            return Ok(());
        };
        // SAFETY: a buffer valid for the length of this call
        let at = unsafe { b.presentation_time_stamp() };
        let picture = size_of(b);
        if self.reel.is_none() {
            // (it begins with a picture: a video that begins with sound alone plays black)
            let Some((width, height)) = picture else {
                return Ok(());
            };
            let p = Picture {
                width,
                height,
                bits: 8_000_000,
            };
            self.reel = Some(Reel::begin(tape, p, at)?);
            self.began = seconds(at);
        }
        let Some(reel) = &self.reel else {
            return Ok(());
        };
        if picture.is_some() {
            self.at = seconds(at) - self.began;
            reel.video(b)
        } else {
            reel.sound(b)
        }
    }
}

/// The camera, its screen's own.
struct Camera {
    session: Retained<AVCaptureSession>,
    queue: DispatchRetained<DispatchQueue>,
    taker: Retained<Taker>,
    video: Retained<AVCaptureVideoDataOutput>,
    layer: Retained<AVCaptureVideoPreviewLayer>,
    lens: RefCell<Option<Lens>>,
}

struct Lens {
    input: Retained<AVCaptureDeviceInput>,
    turns: Retained<AVCaptureDeviceRotationCoordinator>,
    front: bool,
}

/// The session is Apple's to use from any thread; starting and stopping it takes time.
struct Session(Retained<AVCaptureSession>);
// SAFETY: as Apple says, `startRunning` and `stopRunning` are called on a queue of the app's own
unsafe impl Send for Session {}

fn said(e: Retained<objc2_foundation::NSError>) -> String {
    e.localizedDescription().to_string()
}

impl Camera {
    fn new() -> Result<Camera, String> {
        // SAFETY: AVFoundation's own classes, set up on the main thread before anything runs; every name is its
        // constant's own
        unsafe {
            let session = AVCaptureSession::new();
            // (the sound session is Fusion's: other apps' sound goes on)
            session.setAutomaticallyConfiguresApplicationAudioSession(false);
            session.beginConfiguration();
            let hd = ns("AVCaptureSessionPreset1920x1080");
            if session.canSetSessionPreset(&hd) {
                session.setSessionPreset(&hd);
            }
            let ear = AVCaptureDevice::defaultDeviceWithMediaType(&ns("soun"))
                .ok_or("There's no microphone here.")?;
            let ear = AVCaptureDeviceInput::deviceInputWithDevice_error(&ear).map_err(said)?;
            if session.canAddInput(&ear) {
                session.addInput(&ear);
            }
            let taker = Taker::alloc().set_ivars(Shared::default());
            let taker: Retained<Taker> = msg_send![super(taker), init];
            let queue = DispatchQueue::new("fusion.film", None);
            let video = AVCaptureVideoDataOutput::new();
            video.setAlwaysDiscardsLateVideoFrames(false);
            video.setSampleBufferDelegate_queue(
                Some(ProtocolObject::from_ref(&*taker)),
                Some(&queue),
            );
            let sound = AVCaptureAudioDataOutput::new();
            sound.setSampleBufferDelegate_queue(
                Some(ProtocolObject::from_ref(&*taker)),
                Some(&queue),
            );
            if !session.canAddOutput(&video) || !session.canAddOutput(&sound) {
                return Err("Another app is using the camera.".into());
            }
            session.addOutput(&video);
            session.addOutput(&sound);
            session.commitConfiguration();
            let layer = AVCaptureVideoPreviewLayer::layerWithSession(&session);
            layer.setVideoGravity(&ns("AVLayerVideoGravityResizeAspectFill"));
            let c = Camera {
                session,
                queue,
                taker,
                video,
                layer,
                lens: RefCell::new(None),
            };
            c.point(false)?;
            Ok(c)
        }
    }

    /// Film with the front camera, or the back one. While it films too.
    fn point(&self, front: bool) -> Result<(), String> {
        let place = if front {
            AVCaptureDevicePosition::Front
        } else {
            AVCaptureDevicePosition::Back
        };
        // SAFETY: as above; one input goes and another comes between begin and commit
        unsafe {
            let eye = AVCaptureDevice::defaultDeviceWithDeviceType_mediaType_position(
                &ns("AVCaptureDeviceTypeBuiltInWideAngleCamera"),
                Some(&ns("vide")),
                place,
            )
            .ok_or("There's no such camera here.")?;
            let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&eye).map_err(said)?;
            let turns = AVCaptureDeviceRotationCoordinator::initWithDevice_previewLayer(
                AVCaptureDeviceRotationCoordinator::alloc(),
                &eye,
                Some(&self.layer),
            );
            self.session.beginConfiguration();
            let before = self.lens.take();
            if let Some(l) = &before {
                self.session.removeInput(&l.input);
            }
            let fits = self.session.canAddInput(&input);
            if fits {
                self.session.addInput(&input);
                self.lens.replace(Some(Lens {
                    input,
                    turns,
                    front,
                }));
            } else if let Some(l) = before {
                self.session.addInput(&l.input);
                self.lens.replace(Some(l));
            }
            self.session.commitConfiguration();
            if !fits {
                return Err("This camera can't be used now.".into());
            }
        }
        self.level();
        Ok(())
    }

    /// Turn the picture as the device is held. What's filmed keeps the way it began: a video's sides can't change.
    fn level(&self) {
        let lens = self.lens.borrow();
        let Some(l) = &*lens else { return };
        // SAFETY: the connections of the session's own outputs, asked first whether they can turn so
        unsafe {
            let turn = |c: Option<Retained<AVCaptureConnection>>, by: f64| {
                if let Some(c) = c
                    && c.isVideoRotationAngleSupported(by)
                {
                    c.setVideoRotationAngle(by);
                }
            };
            turn(
                self.layer.connection(),
                l.turns.videoRotationAngleForHorizonLevelPreview(),
            );
            turn(
                self.video.connectionWithMediaType(&ns("vide")),
                l.turns.videoRotationAngleForHorizonLevelCapture(),
            );
        }
    }

    fn run(&self, on: bool) {
        let s = Session(self.session.clone());
        self.queue.exec_async(move || {
            let s = s;
            // SAFETY: Apple asks for these two off the main thread
            unsafe {
                if on {
                    s.0.startRunning();
                } else {
                    s.0.stopRunning();
                }
            }
        });
    }
}

#[derive(Default)]
struct Parts {
    page: RefCell<Weak<PageView>>,
    camera: OnceCell<Camera>,
    /// What's being filmed.
    tape: RefCell<Option<Tape>>,
    /// The last one, whose people can still be noted while this is open.
    says: OnceCell<Retained<UILabel>>,
    go: OnceCell<Retained<UIButton>>,
    timer: RefCell<Option<Retained<NSTimer>>>,
    looks: Cell<u32>,
    sending: Rc<Cell<bool>>,
}

thread_local! {
    // (the main thread's only)
    static SCREEN: RefCell<Weak<Filmer>> = RefCell::new(Weak::default());
    static LISTENS: Cell<bool> = const { Cell::new(false) };
}

define_class!(
    // SAFETY: UIViewController may be subclassed; its overridden methods call super; Filmer has no Drop.
    #[unsafe(super(UIViewController))]
    #[thread_kind = MainThreadOnly]
    #[name = "FusionFilmer"]
    #[ivars = Parts]
    struct Filmer;

    unsafe impl NSObjectProtocol for Filmer {}

    impl Filmer {
        #[unsafe(method(viewDidLoad))]
        fn view_did_load(&self) {
            // SAFETY: the superclass's own method
            let () = unsafe { msg_send![super(self), viewDidLoad] };
            self.build();
        }

        #[unsafe(method(viewDidLayoutSubviews))]
        fn laid_out(&self) {
            // SAFETY: the superclass's own method
            let () = unsafe { msg_send![super(self), viewDidLayoutSubviews] };
            if let (Some(c), Some(v)) = (self.ivars().camera.get(), self.view()) {
                c.layer.setFrame(v.bounds());
                if self.ivars().tape.borrow().is_none() {
                    c.level();
                }
            }
        }
    }
);

/// Ask for the camera and the microphone, then show the camera.
pub fn open(page: &PageView) {
    if crate::sound::recording() {
        return ask(
            page,
            "Fusion is recording sound",
            "Stop that recording first, then film.",
            Vec::new(),
        );
    }
    let to = std::sync::Arc::new(MainThreadBound::new(Weak::new(page), page.mtm()));
    let seen = RcBlock::new(move |sees: Bool| {
        let (to, sees) = (to.clone(), sees.as_bool());
        let heard = RcBlock::new(move |hears: Bool| {
            let (to, may) = (to.clone(), sees && hears.as_bool());
            to_main(move |mtm| {
                if let Some(p) = to.get(mtm).load() {
                    if may {
                        show(&p);
                    } else {
                        ask(
                            &p,
                            "Fusion can't film",
                            "It needs the camera and the microphone. In Settings › Apps › Fusion, turn on both.",
                            Vec::new(),
                        );
                    }
                }
            });
        });
        // SAFETY: the block may run on any thread: it only hands over to the main one
        unsafe { AVAudioApplication::requestRecordPermissionWithCompletionHandler(&heard) };
    });
    // SAFETY: as above
    unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(&ns("vide"), &seen) };
}

fn show(page: &PageView) {
    crate::player::stop();
    let camera = match crate::sound::listen().and_then(|()| Camera::new()) {
        Ok(c) => c,
        Err(why) => return ask(page, "The camera can't be used now", &why, Vec::new()),
    };
    let this = Filmer::alloc(page.mtm()).set_ivars(Parts {
        page: RefCell::new(Weak::new(page)),
        camera: camera.into(),
        ..Parts::default()
    });
    // SAFETY: UIViewController's plain initializer
    let this: Retained<Filmer> = unsafe { msg_send![super(this), init] };
    this.setModalPresentationStyle(objc2_ui_kit::UIModalPresentationStyle::FullScreen);
    SCREEN.with(|s| s.replace(Weak::new(&*this)));
    hear_about_calls();
    page.presentViewController_animated_completion(&this, true, None);
}

/// A call, or another app beside this one, took the camera.
fn hear_about_calls() {
    if LISTENS.replace(true) {
        return;
    }
    for name in [
        "AVCaptureSessionWasInterruptedNotification",
        "AVCaptureSessionRuntimeErrorNotification",
    ] {
        let heard = RcBlock::new(|_: NonNull<NSNotification>| leaving());
        // SAFETY: the names are the constants' own; on the main queue, where SCREEN is
        unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(&ns(name)),
                None,
                Some(&NSOperationQueue::mainQueue()),
                &heard,
            );
        }
    }
}

/// The app is left, or the camera taken away: what's been filmed is kept.
pub fn leaving() {
    if filming()
        && let Some(s) = SCREEN.with(|s| s.borrow().load())
    {
        s.stop(Some(
            "The video ended when the camera was taken away. What you filmed is kept.",
        ));
    }
}

/// Asked to stop from the lock screen or by a shortcut.
pub fn stop_from_outside(_mtm: MainThreadMarker) -> Result<(), String> {
    if let Some(s) = SCREEN.with(|s| s.borrow().load()) {
        s.stop(None);
    }
    Ok(())
}

impl Filmer {
    fn build(&self) {
        let mtm = self.mtm();
        let Some(view) = self.view() else { return };
        let t = self.ivars();
        let Some(camera) = t.camera.get() else { return };
        view.setBackgroundColor(Some(&objc2_ui_kit::UIColor::blackColor()));
        view.layer().addSublayer(&camera.layer);
        let on = |f: fn(&Filmer)| {
            let to = Weak::new(self);
            move || {
                if let Some(s) = to.load() {
                    f(&s);
                }
            }
        };
        let foot = UIView::new(mtm);
        foot.setBackgroundColor(Some(&theme::page()));
        let s = stack(true, 10.0, mtm);
        s.setAlignment(UIStackViewAlignment::Center);
        let says = label(
            CONSENT,
            &theme::font(15.0, theme::REGULAR),
            &theme::ink(),
            mtm,
        );
        says.setNumberOfLines(0);
        says.setTextAlignment(objc2_ui_kit::NSTextAlignment::Center);
        s.addArrangedSubview(&says);
        let line = |all: [Retained<UIButton>; 3]| {
            let l = stack(false, 10.0, mtm);
            for b in all {
                l.addArrangedSubview(&b);
            }
            l
        };
        let plain = |name: &str, f: fn(&Filmer)| {
            button(name, Some(&theme::chip()), &theme::ink(), mtm, on(f))
        };
        let go = button(
            "Film",
            Some(&theme::main()),
            &theme::white(),
            mtm,
            on(Filmer::press),
        );
        s.addArrangedSubview(&line([
            plain("Other camera", Filmer::turn),
            go.clone(),
            plain("Close", Filmer::close),
        ]));
        let l = stack(false, 10.0, mtm);
        l.addArrangedSubview(&plain("Show everyone", |f| show_them(f)));
        l.addArrangedSubview(&plain("Who agreed", Filmer::who));
        s.addArrangedSubview(&l);
        fill(&foot, &s, 16.0, 12.0);
        foot.setTranslatesAutoresizingMaskIntoConstraints(false);
        view.addSubview(&foot);
        objc2_ui_kit::NSLayoutConstraint::activateConstraints(
            &objc2_foundation::NSArray::from_retained_slice(&[
                foot.leadingAnchor()
                    .constraintEqualToAnchor(&view.leadingAnchor()),
                foot.trailingAnchor()
                    .constraintEqualToAnchor(&view.trailingAnchor()),
                foot.bottomAnchor()
                    .constraintEqualToAnchor(&view.safeAreaLayoutGuide().bottomAnchor()),
            ]),
            mtm,
        );
        let _ = t.says.set(says);
        let _ = t.go.set(go);
        camera.run(true);
    }

    fn name_go(&self, word: &str) {
        if let Some(b) = self.ivars().go.get()
            && let Some(c) = b.configuration()
        {
            c.setTitle(Some(&ns(word)));
            b.setConfiguration(Some(&c));
        }
    }

    fn say(&self, words: &str) {
        if let Some(l) = self.ivars().says.get() {
            l.setText(Some(&ns(words)));
        }
    }

    fn press(&self) {
        if self.ivars().tape.borrow().is_some() {
            self.stop(None);
        } else if let Err(why) = self.start() {
            ask(self, "This can't be filmed now", &why, Vec::new());
        }
    }

    fn start(&self) -> Result<(), String> {
        let t = self.ivars();
        let camera = t.camera.get().ok_or("There's no camera here.")?;
        if tape::room_for(free(), How::Camera) < 30 {
            return Err("There's no room left on this device. Make some, then film again.".into());
        }
        keep_out_of_backups();
        camera.level();
        let c = clock();
        let began = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64());
        let tape = Tape::begin(
            &folder().ok_or(NO_FOLDER)?,
            &new_id(),
            &About {
                name: format!("{} {}.mp4", How::Camera.named(), c.stamp(c.now as f64)),
                on: device(self.mtm()),
                how: How::Camera,
                began,
                ..About::default()
            },
        )?;
        *lock(&camera.taker.ivars().0) = Taking {
            tape: Some(tape.clone()),
            ..Taking::default()
        };
        t.tape.replace(Some(tape));
        FILMING.store(true, Ordering::SeqCst);
        self.name_go("Stop");
        let to = Weak::new(self);
        let look = RcBlock::new(move |_: NonNull<NSTimer>| {
            if let Some(s) = to.load() {
                s.tick();
            }
        });
        // SAFETY: the block runs on this thread's run loop, the main one
        let timer =
            unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(0.5, true, &look) };
        t.timer.replace(Some(timer));
        Ok(())
    }

    fn tick(&self) {
        let t = self.ivars();
        let Some(camera) = t.camera.get() else { return };
        let (at, wrong) = {
            let now = lock(&camera.taker.ivars().0);
            (now.at, now.wrong.clone())
        };
        if let Some(why) = wrong {
            return self.stop(Some(&format!("{why} What you filmed is kept.")));
        }
        let left = tape::room_for(free(), How::Camera);
        if left == 0 {
            return self.stop(Some(
                "This device is full. Fusion stopped filming, and kept what you filmed.",
            ));
        }
        self.say(&format!(
            "Filming, {}, {}",
            length(at),
            tape::room_words(left)
        ));
        t.looks.set(t.looks.get() + 1);
        if t.looks.get().is_multiple_of(SEND_EVERY)
            && let Some(tape) = t.tape.borrow().clone()
        {
            send_so_far(tape, &t.sending);
        }
    }

    fn stop(&self, why: Option<&str>) {
        let t = self.ivars();
        let (Some(camera), Some(tape)) = (t.camera.get(), t.tape.take()) else {
            return;
        };
        if let Some(timer) = t.timer.take() {
            timer.invalidate();
        }
        self.name_go("Film");
        self.say(why.unwrap_or("Kept. It goes to your Fusion as soon as it can."));
        let reel = std::mem::take(&mut *lock(&camera.taker.ivars().0)).reel;
        let to = MainThreadBound::new(t.page.borrow().clone(), self.mtm());
        let to = Mutex::new(Some(to));
        let done = move || {
            let kept = if tape.size() == 0 {
                tape.throw_away();
                Ok(())
            } else {
                tape.end()
            };
            FILMING.store(false, Ordering::SeqCst);
            let to = lock(&to).take();
            to_main(move |mtm| {
                // (also when the app was left meanwhile)
                crate::later::leaving(mtm);
                let Some(p) = to.and_then(|t| t.into_inner(mtm).load()) else {
                    return;
                };
                match kept {
                    Ok(()) => send(&p),
                    Err(why) => ask(&p, "This video wasn't kept", &why, Vec::new()),
                }
            });
        };
        match reel {
            Some(r) => r.end(done),
            None => done(),
        }
    }

    fn turn(&self) {
        let Some(c) = self.ivars().camera.get() else {
            return;
        };
        let front = c.lens.borrow().as_ref().is_some_and(|l| l.front);
        if let Err(why) = c.point(!front) {
            ask(self, "The other camera can't be used", &why, Vec::new());
        }
    }

    fn who(&self) {
        let Some(tape) = self.ivars().tape.borrow().clone() else {
            return self.say("Press Film first, then note who agreed.");
        };
        let to = Weak::new(self);
        ask_who(self, tape, move |names| {
            if let Some(s) = to.load() {
                s.say(&agreed_words(names));
            }
        });
    }

    fn close(&self) {
        self.stop(None);
        if let Some(c) = self.ivars().camera.get() {
            c.run(false);
        }
        SCREEN.with(|s| s.replace(Weak::default()));
        self.dismissViewControllerAnimated_completion(true, None);
    }
}
