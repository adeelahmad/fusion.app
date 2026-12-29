//! Adding things: a recording, photos and videos, files, a web page. Each is kept on this device first
//! ([`fusion_phone::outbox`]) and sent when the owner's Fusion answers.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use block2::RcBlock;
use dispatch2::MainThreadBound;
use fusion_phone::sent::{self, With};
use fusion_phone::store::Folder;
use fusion_phone::{changes, outbox};
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, NSObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadOnly, class, define_class, msg_send};
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSItemProvider, NSObjectProtocol, NSString, NSURL,
};
use objc2_ui_kit::{
    UIDocumentInteractionController, UIDocumentInteractionControllerDelegate,
    UIDocumentPickerDelegate, UIDocumentPickerViewController, UIViewController,
};
use objc2_uniform_type_identifiers::UTType;

use crate::camera;
use crate::list::ask;
use crate::page::PageView;
use crate::platform::{
    NO_FOLDER, background, drop_folder, fetch_page, folder, new_id, ns, to_main, with_fusion,
};
use crate::question::question;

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

/// Take in what was put in Fusion's folder in the Files app, then send all that waits for Fusion: the changes made
/// here, then what was added. Blocking.
pub fn send_waiting() -> Result<(), String> {
    let folder = folder().ok_or(NO_FOLDER)?;
    // (kept there until this device is paired: there's nowhere to send it)
    let taken = match drop_folder().filter(|_| folder.account().is_some()) {
        Some(put) => outbox::take_from(&folder, &put, &new_id).map(|_| ()),
        None => Ok(()),
    };
    if some_wait(&folder) {
        with_fusion(|c, _| {
            changes::send(&folder, c)?;
            outbox::send(&folder, c, &|_, _| {})
        })
        .map_err(|e| e.to_string())?;
    }
    taken
}

/// Whether anything waits to be sent.
pub fn some_wait(folder: &Folder) -> bool {
    changes::waiting(folder) > 0 || outbox::some_wait(folder)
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

        // the camera's two (UIImagePickerControllerDelegate)
        #[unsafe(method(imagePickerController:didFinishPickingMediaWithInfo:))]
        fn took(&self, picker: &UIViewController, info: &NSDictionary<NSString, AnyObject>) {
            picker.dismissViewControllerAnimated_completion(true, None);
            if let Some(p) = self.ivars().page.load() {
                camera::took(&p, info);
            }
        }

        #[unsafe(method(imagePickerControllerDidCancel:))]
        fn no_photo(&self, picker: &UIViewController) {
            picker.dismissViewControllerAnimated_completion(true, None);
        }

        // the scanner's three (VNDocumentCameraViewControllerDelegate)
        #[unsafe(method(documentCameraViewController:didFinishWithScan:))]
        fn scanned(&self, scanner: &UIViewController, scan: &AnyObject) {
            scanner.dismissViewControllerAnimated_completion(true, None);
            if let Some(p) = self.ivars().page.load() {
                camera::scanned(&p, scan);
            }
        }

        #[unsafe(method(documentCameraViewControllerDidCancel:))]
        fn no_scan(&self, scanner: &UIViewController) {
            scanner.dismissViewControllerAnimated_completion(true, None);
        }

        #[unsafe(method(documentCameraViewController:didFailWithError:))]
        fn scan_failed(&self, scanner: &UIViewController, _why: &NSError) {
            // (an alert can't open over a screen that's closing)
            let to = self.ivars().page.clone();
            let then = RcBlock::new(move || {
                if let Some(p) = to.load() {
                    camera::scan_failed(&p);
                }
            });
            scanner.dismissViewControllerAnimated_completion(true, Some(&then));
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
            let with = sent::on(&page.go());
            background(page.mtm(), move || take(&all, &with), move |r, _| {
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

/// A place in the outbox for a file added on a screen, with what goes with it from there ([`sent::on`]).
pub fn place(folder: &Folder, name: &str, with: &With) -> Result<PathBuf, String> {
    let id = new_id();
    goes_with(folder, &id, with)?;
    outbox::place(folder, &id, name)
}

fn goes_with(folder: &Folder, id: &str, with: &With) -> Result<(), String> {
    if with.is_empty() {
        return Ok(());
    }
    sent::put(folder, &[id.into()], &[], with)
}

/// Keep copies of these files, with what goes with each. How many couldn't be, with why.
fn take(files: &[PathBuf], with: &With) -> Result<(), String> {
    let folder = folder().ok_or(NO_FOLDER)?;
    let mut wrong = Vec::new();
    for f in files {
        let name = f
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let id = new_id();
        if let Err(e) =
            goes_with(&folder, &id, with).and_then(|()| outbox::copy(&folder, &id, &name, f))
        {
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

pub fn taken(page: &PageView, r: Result<(), String>) {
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
    let with = Arc::new(sent::on(&page.go()));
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
        let (left, wrong, to, with) = (left.clone(), wrong.clone(), to.clone(), with.clone());
        let done = RcBlock::new(move |url: *mut NSURL, _: *mut NSError| {
            // SAFETY: a valid address or null, for the length of this call
            let from = unsafe { url.as_ref() }.and_then(NSURL::path);
            let kept = from.is_some_and(|p| take(&[PathBuf::from(p.to_string())], &with).is_ok());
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
        "",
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
