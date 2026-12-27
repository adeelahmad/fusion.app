//! Adding things: a recording, photos and videos, files, a web page. Each is kept on this device first
//! ([`fusion_phone::outbox`]) and sent when the owner's Fusion answers.

use std::cell::{Cell, OnceCell, RefCell};
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use block2::RcBlock;
use dispatch2::MainThreadBound;
use fusion_phone::outbox;
use fusion_phone::when::length;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, Bool, NSObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadOnly, class, define_class, msg_send};
use objc2_avf_audio::{AVAudioApplication, AVAudioRecorder, AVAudioSession};
use objc2_core_foundation::CGFloat;
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSItemProvider, NSNumber, NSObjectProtocol, NSString, NSTimer,
    NSURL,
};
use objc2_ui_kit::{
    NSLayoutConstraint, NSTextAlignment, UIAlertActionStyle, UIDocumentInteractionController,
    UIDocumentInteractionControllerDelegate, UIDocumentPickerDelegate,
    UIDocumentPickerViewController, UIFont, UILabel, UIStackViewAlignment, UIViewController,
};
use objc2_uniform_type_identifiers::UTType;

use crate::draw::{button, label, stack};
use crate::list::ask;
use crate::page::{PageView, question};
use crate::platform::{
    NO_FOLDER, background, clock, fetch_page, folder, new_id, ns, to_main, with_fusion,
};
use crate::theme;

/// Send what waits, then show the screen again: once as they wait, once when they've gone.
pub fn send(page: &PageView) {
    page.reload();
    let to = Weak::new(page);
    background(page.mtm(), send_waiting, move |r, _| {
        let Some(p) = to.load() else { return };
        p.reload();
        if let Err(why) = r {
            ask(
                &p,
                "Kept on this device",
                &format!("{why} It's sent the next time Fusion opens here."),
                Vec::new(),
            );
        }
    });
}

/// Blocking.
pub fn send_waiting() -> Result<(), String> {
    let folder = folder().ok_or(NO_FOLDER)?;
    if outbox::waiting(&folder).is_empty() {
        return Ok(());
    }
    with_fusion(|c, _| outbox::send(&folder, c, &|_, _| {}))
        .map(|_| ())
        .map_err(|e| e.to_string())
}

pub struct Answers {
    page: Weak<PageView>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and Picked has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FusionPicked"]
    #[ivars = Answers]
    pub struct Picked;

    unsafe impl NSObjectProtocol for Picked {}

    impl Picked {
        // PHPickerViewControllerDelegate's only method
        #[unsafe(method(picker:didFinishPicking:))]
        fn photos(&self, picker: &UIViewController, results: &NSArray<AnyObject>) {
            picker.dismissViewControllerAnimated_completion(true, None);
            if let Some(p) = self.ivars().page.load()
                && results.count() > 0
            {
                take_photos(&p, results);
            }
        }
    }

    unsafe impl UIDocumentPickerDelegate for Picked {
        #[unsafe(method(documentPicker:didPickDocumentsAtURLs:))]
        fn files(&self, _picker: &UIDocumentPickerViewController, urls: &NSArray<NSURL>) {
            let Some(page) = self.ivars().page.load() else {
                return;
            };
            let all: Vec<PathBuf> = urls
                .iter()
                .filter_map(|u| u.path().map(|p| PathBuf::from(p.to_string())))
                .collect();
            let to = Weak::new(&*page);
            background(page.mtm(), move || take(&all), move |r, _| {
                if let Some(p) = to.load() {
                    taken(&p, r);
                }
            });
        }
    }

    unsafe impl UIDocumentInteractionControllerDelegate for Picked {
        #[unsafe(method_id(documentInteractionControllerViewControllerForPreview:))]
        fn preview_on(&self, _c: &UIDocumentInteractionController) -> Retained<UIViewController> {
            match self.ivars().page.load() {
                Some(p) => p.into_super(),
                None => UIViewController::new(self.mtm()),
            }
        }
    }
);

impl Picked {
    pub fn new(page: &PageView) -> Retained<Picked> {
        let this = Picked::alloc(page.mtm()).set_ivars(Answers {
            page: Weak::new(page),
        });
        // SAFETY: NSObject's init
        unsafe { msg_send![super(this), init] }
    }
}

/// Keep copies of these files. How many couldn't be, with why.
fn take(files: &[PathBuf]) -> Result<(), String> {
    let folder = folder().ok_or(NO_FOLDER)?;
    let mut wrong = Vec::new();
    for f in files {
        let name = f
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Err(e) = outbox::copy(&folder, &new_id(), &name, f) {
            wrong.push(format!("{name}: {e}"));
        }
        // (iOS made this copy for us alone)
        let _ = std::fs::remove_file(f);
    }
    if wrong.is_empty() {
        Ok(())
    } else {
        Err(wrong.join("\n"))
    }
}

fn taken(page: &PageView, r: Result<(), String>) {
    if let Err(why) = r {
        ask(page, "Some files weren't added", &why, Vec::new());
    }
    send(page);
}

pub fn files(page: &PageView) {
    let mtm = page.mtm();
    let Some(any) = UTType::typeWithIdentifier(&ns("public.item")) else {
        return;
    };
    let p = UIDocumentPickerViewController::initForOpeningContentTypes_asCopy(
        UIDocumentPickerViewController::alloc(mtm),
        &NSArray::from_retained_slice(&[any]),
        true,
    );
    p.setAllowsMultipleSelection(true);
    p.setDelegate(Some(ProtocolObject::from_ref(&**page.answers())));
    page.presentViewController_animated_completion(&p, true, None);
}

/// Apple's own photo picker: it runs apart from the app, which sees only what's picked, so it asks for no permission.
pub fn photos(page: &PageView) {
    // SAFETY: PhotosUI is linked into the app: these are its classes and their own methods, called with their own kinds
    // of argument on the main thread; the page keeps the delegate, which the picker holds weakly
    let picker: Retained<UIViewController> = unsafe {
        let c: Retained<AnyObject> = msg_send![class!(PHPickerConfiguration), new];
        // 0: as many as wanted
        let () = msg_send![&*c, setSelectionLimit: 0isize];
        // 1: each as it is, not turned into another format first
        let () = msg_send![&*c, setPreferredAssetRepresentationMode: 1isize];
        let p = msg_send![class!(PHPickerViewController), alloc];
        let p: Option<Retained<UIViewController>> = init_picker(p, &c);
        let Some(p) = p else { return };
        let () = msg_send![&*p, setDelegate: &**page.answers()];
        p
    };
    page.presentViewController_animated_completion(&picker, true, None);
}

/// # Safety
/// `p` is a PHPickerViewController being made, `c` a PHPickerConfiguration.
unsafe fn init_picker(
    p: objc2::rc::Allocated<UIViewController>,
    c: &AnyObject,
) -> Option<Retained<UIViewController>> {
    // SAFETY: its own initializer, with its argument
    unsafe { msg_send![p, initWithConfiguration: c] }
}

fn take_photos(page: &PageView, results: &NSArray<AnyObject>) {
    let left = Arc::new(AtomicUsize::new(results.count()));
    let wrong = Arc::new(AtomicUsize::new(0));
    let to = Arc::new(MainThreadBound::new(Weak::new(page), page.mtm()));
    page.busy(true);
    for r in results {
        // SAFETY: each is a PHPickerResult, whose itemProvider is always there
        let p: Retained<NSItemProvider> = unsafe { msg_send![&*r, itemProvider] };
        let movie = p.hasItemConformingToTypeIdentifier(&ns("public.movie"));
        let kind = if movie {
            "public.movie"
        } else {
            "public.image"
        };
        let (left, wrong, to) = (left.clone(), wrong.clone(), to.clone());
        let done = RcBlock::new(move |url: *mut NSURL, _: *mut NSError| {
            // SAFETY: a valid address or null, for the length of this call
            let from = unsafe { url.as_ref() }.and_then(NSURL::path);
            let kept = from.is_some_and(|p| take(&[PathBuf::from(p.to_string())]).is_ok());
            if !kept {
                wrong.fetch_add(1, Ordering::SeqCst);
            }
            if left.fetch_sub(1, Ordering::SeqCst) == 1 {
                let (wrong, to) = (wrong.load(Ordering::SeqCst), to.clone());
                to_main(move |mtm| {
                    if let Some(p) = to.get(mtm).load() {
                        taken(
                            &p,
                            if wrong == 0 {
                                Ok(())
                            } else {
                                Err(format!("{wrong} couldn't be read from your photos."))
                            },
                        );
                    }
                });
            }
        });
        // SAFETY: the block may run on any thread: it holds only counters and what's handed back to the main one
        unsafe { p.loadFileRepresentationForTypeIdentifier_completionHandler(&ns(kind), &done) };
    }
}

/// A web page, fetched here and added as a file: what this device sees, whoever else could.
pub fn link(page: &PageView) {
    let to = Weak::new(page);
    question(
        page,
        "Add a web page",
        "https://",
        "Add",
        true,
        move |address| {
            let Some(p) = to.load() else { return };
            p.busy(true);
            let to = to.clone();
            background(
                p.mtm(),
                move || -> Result<(), String> {
                    let (address, html) = fetch_page(&address)?;
                    let (name, html) = outbox::web_page(&address, &html);
                    let folder = folder().ok_or(NO_FOLDER)?;
                    let at = outbox::place(&folder, &new_id(), &name)?;
                    std::fs::write(&at, html)
                        .map_err(|e| format!("There's no room for it on this device: {e}"))?;
                    outbox::keep(&at)
                },
                move |r, _| {
                    let Some(p) = to.load() else { return };
                    match r {
                        Ok(()) => send(&p),
                        Err(why) => {
                            p.busy(false);
                            ask(&p, "This page wasn't added", &why, Vec::new());
                        }
                    }
                },
            );
        },
    );
}

pub struct Tape {
    page: Weak<PageView>,
    recorder: OnceCell<Retained<AVAudioRecorder>>,
    file: OnceCell<PathBuf>,
    time: OnceCell<Retained<UILabel>>,
    says: OnceCell<Retained<UILabel>>,
    timer: RefCell<Option<Retained<NSTimer>>>,
    ended: Cell<bool>,
}

define_class!(
    // SAFETY: UIViewController may be subclassed; its overridden method calls super; Recorder has no Drop.
    #[unsafe(super(UIViewController))]
    #[thread_kind = MainThreadOnly]
    #[name = "FusionRecorder"]
    #[ivars = Tape]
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

pub fn record(page: &PageView) {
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
            if yes {
                Recorder::start(&p);
            } else {
                ask(
                    &p,
                    "Fusion can't hear",
                    "Recording needs the microphone. In Settings › Apps › Fusion, turn on Microphone.",
                    Vec::new(),
                );
            }
        });
    });
    // SAFETY: the block may run on any thread: it only hands over to the main one
    unsafe { AVAudioApplication::requestRecordPermissionWithCompletionHandler(&done) };
}

impl Recorder {
    fn start(page: &PageView) {
        let mtm = page.mtm();
        let made = (|| -> Result<_, String> {
            let folder = folder().ok_or(NO_FOLDER)?;
            let c = clock();
            // (a file's name has no colon)
            let name = format!("Recording {}.m4a", c.stamp(c.now as f64));
            let file = outbox::place(&folder, &new_id(), &name)?;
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
            let url = NSURL::fileURLWithPath(&NSString::from_str(&file.to_string_lossy()));
            // SAFETY: the settings are AVFoundation's own names (each constant holds its own name), each with a number
            let r = unsafe {
                let s = AVAudioSession::sharedInstance();
                s.setCategory_error(&ns("AVAudioSessionCategoryPlayAndRecord"))
                    .and_then(|()| s.setActive_error(true))
                    .and_then(|()| {
                        AVAudioRecorder::initWithURL_settings_error(
                            <AVAudioRecorder as objc2::AnyThread>::alloc(),
                            &url,
                            &settings,
                        )
                    })
                    .map_err(|e| e.localizedDescription().to_string())?
            };
            // SAFETY: a recorder just made
            if !unsafe { r.record() } {
                return Err("The microphone didn't start. Another app may be using it.".into());
            }
            Ok((r, file))
        })();
        let (recorder, file) = match made {
            Ok(m) => m,
            Err(why) => return ask(page, "This can't be recorded now", &why, Vec::new()),
        };
        let this = Recorder::alloc(mtm).set_ivars(Tape {
            page: Weak::new(page),
            recorder: recorder.into(),
            file: file.into(),
            time: OnceCell::new(),
            says: OnceCell::new(),
            timer: RefCell::new(None),
            ended: Cell::new(false),
        });
        // SAFETY: UIViewController's plain initializer
        let this: Retained<Recorder> = unsafe { msg_send![super(this), init] };
        // (a slip of the finger doesn't close it)
        this.setModalInPresentation(true);
        let to = Weak::new(&*this);
        let tick = RcBlock::new(move |_: NonNull<NSTimer>| {
            if let Some(r) = to.load() {
                r.tick();
            }
        });
        // SAFETY: the block runs on this thread's run loop, the main one
        let timer =
            unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(0.5, true, &tick) };
        this.ivars().timer.replace(Some(timer));
        page.presentViewController_animated_completion(&this, true, None);
    }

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
        let says = label(
            "Recording",
            &theme::font(17.0, theme::REGULAR),
            &theme::quiet(),
            mtm,
        );
        says.setTextAlignment(NSTextAlignment::Center);
        let s = stack(true, 16.0, mtm);
        s.setAlignment(UIStackViewAlignment::Center);
        s.addArrangedSubview(&time);
        s.addArrangedSubview(&says);
        let on = |f: fn(&Recorder)| {
            let to = Weak::new(self);
            move || {
                if let Some(r) = to.load() {
                    f(&r);
                }
            }
        };
        s.addArrangedSubview(&button(
            "Stop and add",
            Some(&theme::main()),
            &theme::white(),
            mtm,
            on(Recorder::done),
        ));
        s.addArrangedSubview(&button(
            "Pause or continue",
            Some(&theme::chip()),
            &theme::ink(),
            mtm,
            on(Recorder::pause),
        ));
        s.addArrangedSubview(&button(
            "Throw away",
            None,
            &theme::quiet(),
            mtm,
            on(Recorder::throw_away),
        ));
        view.addSubview(&s);
        const EDGE: CGFloat = 24.0;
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
        let _ = self.ivars().time.set(time);
        let _ = self.ivars().says.set(says);
    }

    fn tick(&self) {
        let t = self.ivars();
        let (Some(r), Some(time), Some(says)) = (t.recorder.get(), t.time.get(), t.says.get())
        else {
            return;
        };
        // SAFETY: the recorder is this screen's own
        let (on, at) = unsafe { (r.isRecording(), r.currentTime()) };
        if on {
            time.setText(Some(&ns(&length(at))));
        }
        // (a phone call pauses it too)
        says.setText(Some(&ns(if on {
            "Recording"
        } else {
            "Paused. Press Pause or continue to go on."
        })));
    }

    fn pause(&self) {
        if let Some(r) = self.ivars().recorder.get() {
            // SAFETY: the recorder is this screen's own
            unsafe {
                if r.isRecording() {
                    r.pause();
                } else {
                    let _ = AVAudioSession::sharedInstance().setActive_error(true);
                    r.record();
                }
            }
        }
        self.tick();
    }

    /// Stop, once. None: it was stopped already.
    fn stop(&self) -> Option<&PathBuf> {
        let t = self.ivars();
        if t.ended.replace(true) {
            return None;
        }
        if let Some(timer) = t.timer.take() {
            timer.invalidate();
        }
        // SAFETY: the recorder is this screen's own
        unsafe {
            t.recorder.get()?.stop();
            let _ = AVAudioSession::sharedInstance().setActive_error(false);
        }
        self.dismissViewControllerAnimated_completion(true, None);
        t.file.get()
    }

    fn done(&self) {
        let Some(file) = self.stop() else { return };
        let kept = outbox::keep(file);
        if let Some(p) = self.ivars().page.load() {
            match kept {
                Ok(()) => send(&p),
                Err(why) => ask(&p, "This recording wasn't kept", &why, Vec::new()),
            }
        }
    }

    fn throw_away(&self) {
        let to = Weak::new(self);
        ask(
            self,
            "Throw this recording away?",
            "It can't be brought back.",
            vec![(
                "Throw away",
                UIAlertActionStyle::Destructive,
                Box::new(move || {
                    if let Some(r) = to.load()
                        && let Some(f) = r.stop()
                    {
                        let _ = std::fs::remove_file(f);
                    }
                }),
            )],
        );
    }
}
