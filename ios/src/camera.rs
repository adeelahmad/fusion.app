//! The camera, and paper scanned into one PDF: what they give is kept as a file, like anything else that's added.

use std::cell::Cell;
use std::rc::Rc;

use block2::RcBlock;
use fusion_phone::outbox;
use fusion_phone::sent::{self, With};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{AnyThread, MainThreadOnly, class, msg_send};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSData, NSDictionary, NSString, NSURL};
use objc2_ui_kit::{
    UIGraphicsPDFRenderer, UIGraphicsPDFRendererContext, UIImage, UIImagePickerController,
    UIImagePickerControllerSourceType, UIViewController,
};

use crate::capture::{place, taken};
use crate::list::ask;
use crate::page::PageView;
use crate::platform::{NO_FOLDER, clock, folder, ns};

/// `Photo 2026-12-27 14.05.jpg`: a file's name for what's made now.
fn named(what: &str, ending: &str) -> String {
    let c = clock();
    format!("{what} {}.{ending}", c.stamp(c.now as f64))
}

/// Apple's own camera, for a photo. (Fusion films by itself, `film.rs`: Apple's keeps a video only once it's over.)
pub fn open(page: &PageView) {
    let mtm = page.mtm();
    if !UIImagePickerController::isSourceTypeAvailable(
        UIImagePickerControllerSourceType::Camera,
        mtm,
    ) {
        return ask(
            page,
            "There's no camera here",
            "Add a photo you have already with Photos.",
            Vec::new(),
        );
    }
    let p = UIImagePickerController::new(mtm);
    p.setSourceType(UIImagePickerControllerSourceType::Camera);
    p.setMediaTypes(&NSArray::from_retained_slice(&[ns("public.image")]));
    // SAFETY: the page keeps its delegate, which has the two methods the camera calls (capture.rs) and which the
    // camera holds weakly
    unsafe {
        let () = msg_send![&*p, setDelegate: &**page.answers()];
    }
    page.presentViewController_animated_completion(&p, true, None);
}

/// A photo was taken.
pub fn took(page: &PageView, info: &NSDictionary<NSString, AnyObject>) {
    // (each constant holds its own name)
    let of = |k: &str| info.objectForKey(&ns(k));
    let photo = of("UIImagePickerControllerOriginalImage")
        .and_then(|i| i.downcast::<UIImage>().ok())
        .and_then(|i| i.jpeg_representation(0.92));
    taken(
        page,
        written(
            &named("Photo", "jpg"),
            photo.as_deref(),
            &sent::on(&page.go()),
        ),
    );
}

fn written(name: &str, data: Option<&NSData>, with: &With) -> Result<(), String> {
    let data = data.ok_or("The camera gave no picture. Try again.")?;
    let folder = folder().ok_or(NO_FOLDER)?;
    let at = place(&folder, name, with)?;
    std::fs::write(&at, data.to_vec())
        .map_err(|e| format!("There's no room for it on this device: {e}"))?;
    outbox::keep(&at)
}

/// Apple's scanner: it finds the paper's edges and straightens each page.
pub fn scan(page: &PageView) {
    let can = AnyClass::get(c"VNDocumentCameraViewController").is_some_and(|c| {
        // SAFETY: VisionKit is linked into the app, and this is the class's own question
        unsafe { msg_send![c, isSupported] }
    });
    if !can {
        return ask(
            page,
            "This device can't scan",
            "It needs a camera. Add a PDF or a photo you have already with Add files or Photos.",
            Vec::new(),
        );
    }
    // SAFETY: as above; the page keeps the delegate, which has the three methods the scanner calls (capture.rs)
    let view: Retained<UIViewController> = unsafe {
        let v: Retained<UIViewController> = msg_send![class!(VNDocumentCameraViewController), new];
        let () = msg_send![&*v, setDelegate: &**page.answers()];
        v
    };
    page.presentViewController_animated_completion(&view, true, None);
}

/// The width of a page in the PDF, in points: A4's.
const WIDTH: f64 = 595.0;

/// Pages were scanned: one PDF of them all.
pub fn scanned(page: &PageView, scan: &AnyObject) {
    // SAFETY: a VNDocumentCameraScan, whose own methods these are
    let count: usize = unsafe { msg_send![scan, pageCount] };
    if count == 0 {
        return;
    }
    let made = (|| {
        let folder = folder().ok_or(NO_FOLDER)?;
        let at = place(&folder, &named("Scan", "pdf"), &sent::on(&page.go()))?;
        let url = NSURL::fileURLWithPath(&NSString::from_str(&at.to_string_lossy()));
        let whole = CGRect::new(CGPoint::ZERO, CGSize::new(WIDTH, WIDTH * 1.414));
        let to = UIGraphicsPDFRenderer::initWithBounds(UIGraphicsPDFRenderer::alloc(), whole);
        let drawn = Rc::new(Cell::new(0));
        let (counted, scan) = (drawn.clone(), objc2::Message::retain(scan));
        let draw = RcBlock::new(move |c: std::ptr::NonNull<UIGraphicsPDFRendererContext>| {
            for i in 0..count {
                // (a page at a time, and as JPEG: a PDF keeps it so, and ten pages stay a few megabytes)
                objc2::rc::autoreleasepool(|_| {
                    // SAFETY: a page there is, counted above; the context is valid for the length of this call
                    let (image, c): (Option<Retained<UIImage>>, _) =
                        unsafe { (msg_send![&*scan, imageOfPageAtIndex: i], c.as_ref()) };
                    let Some(image) = image
                        .and_then(|i| i.jpeg_representation(0.6))
                        .and_then(|d| UIImage::imageWithData(&d))
                    else {
                        return;
                    };
                    // SAFETY: an image just made
                    let size = unsafe { image.size() };
                    if size.width <= 0.0 {
                        return;
                    }
                    let bounds = CGRect::new(
                        CGPoint::ZERO,
                        CGSize::new(WIDTH, WIDTH * size.height / size.width),
                    );
                    // SAFETY: an empty dictionary has no value of a wrong type
                    unsafe { c.beginPageWithBounds_pageInfo(bounds, &NSDictionary::new()) };
                    image.drawInRect(bounds);
                    counted.set(counted.get() + 1);
                });
            }
        });
        // SAFETY: the block is called before this returns
        unsafe {
            to.writePDFToURL_withActions_error(&url, RcBlock::as_ptr(&draw))
                .map_err(|e| e.localizedDescription().to_string())?;
        }
        if drawn.get() < count {
            let _ = std::fs::remove_file(&at);
            return Err("A page couldn't be read. Scan them again.".to_string());
        }
        outbox::keep(&at)
    })();
    taken(page, made);
}

/// The scanner stopped by itself: the camera isn't allowed, most often.
pub fn scan_failed(page: &PageView) {
    ask(
        page,
        "Nothing was scanned",
        "Scanning needs the camera. In Settings › Apps › Fusion, turn on Camera.",
        Vec::new(),
    );
}
