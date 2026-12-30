//! Pictures as they come from the owner's Fusion, its player, and a file opened as it is.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, mpsc};

use dispatch2::{DispatchQueue, MainThreadBound};
use fusion_phone::client::Problem;
use fusion_phone::screens::{For, Plays};
use fusion_phone::store::Secrets;
use fusion_phone::stream::Stream;
use fusion_phone::{offline as files, screens};
use objc2::rc::{Retained, Weak, autoreleasepool};
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
};
use objc2_av_foundation::{
    AVAssetResourceLoader, AVAssetResourceLoaderDelegate, AVAssetResourceLoadingRequest,
    AVPlayerItem, AVURLAsset,
};
use objc2_foundation::{
    NSArray, NSData, NSDictionary, NSError, NSHTTPCookie, NSObject, NSObjectProtocol, NSString,
    NSURL,
};
use objc2_ui_kit::{UIActivityViewController, UIImage, UIImageView};
use objc2_uniform_type_identifiers::UTType;

use crate::list::{ask, in_the_middle};
use crate::page::PageView;
use crate::platform::{Keychain, background, ns, offline, reached, to_main, with_fusion};

/// How many pictures are kept to show again (each is small: 480 pixels a side at most).
const KEPT: usize = 160;
/// How many are asked for at once.
const WORKERS: usize = 4;

type Want = (String, MainThreadBound<Weak<UIImageView>>);

#[derive(Default)]
struct Kept {
    by: HashMap<String, Retained<UIImage>>,
    /// The oldest first.
    order: Vec<String>,
}

thread_local! {
    // (the main thread's only)
    static KEEP: RefCell<Kept> = RefCell::default();
}

fn queue() -> &'static mpsc::Sender<Want> {
    static QUEUE: OnceLock<mpsc::Sender<Want>> = OnceLock::new();
    QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Want>();
        let rx: &'static Mutex<mpsc::Receiver<Want>> = Box::leak(Box::new(Mutex::new(rx)));
        for _ in 0..WORKERS {
            std::thread::spawn(move || {
                loop {
                    let next = rx
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .recv();
                    let Ok((path, to)) = next else { return };
                    // (a picture that doesn't come leaves its grey frame)
                    let Ok(b) = with_fusion(|c, _| c.bytes(&path)) else {
                        to_main(move |mtm| drop(to.into_inner(mtm)));
                        continue;
                    };
                    to_main(move |mtm| {
                        let Some(image) = UIImage::imageWithData(&NSData::with_bytes(&b)) else {
                            return drop(to.into_inner(mtm));
                        };
                        keep(path, &image);
                        if let Some(v) = to.into_inner(mtm).load() {
                            v.setImage(Some(&image));
                        }
                    });
                }
            });
        }
        tx
    })
}

fn keep(path: String, image: &Retained<UIImage>) {
    KEEP.with_borrow_mut(|k| {
        if k.by.insert(path.clone(), image.clone()).is_none() {
            k.order.push(path);
        }
        if k.order.len() > KEPT {
            let oldest = k.order.remove(0);
            k.by.remove(&oldest);
        }
    });
}

/// Unpaired, or paired with another Fusion: what was shown is nobody's business any more.
pub fn forget() {
    KEEP.with_borrow_mut(|k| *k = Kept::default());
}

/// Show the picture this call answers in `v`, once it's here.
pub fn show(path: &str, v: &UIImageView) {
    if let Some(i) = KEEP.with_borrow(|k| k.by.get(path).cloned()) {
        return v.setImage(Some(&i));
    }
    let to = MainThreadBound::new(Weak::new(v), v.mtm());
    let _ = queue().send((path.to_string(), to));
}

/// Where the player finds a recording or video.
pub enum Source {
    /// It asks Fusion by itself, at this address with this token (a Fusion that doesn't lock calls yet).
    Open(String, String),
    /// This app asks for it with this call, locked as every other (ADR-170).
    Locked(String),
    /// A long video in pieces: this app asks for each with this call (ADR-212).
    Pieces(String),
}

/// What answers a player for as long as it plays.
pub enum Behind {
    Nothing,
    Fetches(#[expect(dead_code, reason = "the player only points at it")] Retained<Fetches>),
    Pieces(Stream),
}

/// Where a recording or video is (`clean`: its sound without its noise), and what it is.
pub fn source(id: &str, clean: bool, to: For) -> Result<(Source, Plays), Problem> {
    let token = Keychain.token().ok_or(Problem::Unpaired)?;
    with_fusion(|c, _| {
        let mut plays = screens::plays(c, id, if clean { For::Hearing } else { to })?;
        if plays.pieces {
            return Ok((Source::Pieces(plays.call.clone()), plays));
        }
        if clean {
            plays.call.push_str("&clean=1");
        }
        if c.locks() {
            return Ok((Source::Locked(plays.call.clone()), plays));
        }
        c.address(&plays.call)
            .map(|a| (Source::Open(reached(&a), token), plays))
            .ok_or(Problem::Unreachable)
    })
}

/// The token as a cookie for this address alone: the player sends no header of ours.
fn cookie(url: &NSURL, token: &str) -> Option<Retained<NSHTTPCookie>> {
    let host = url.host()?;
    let of = |s: &str| -> Retained<AnyObject> { ns(s).into() };
    let keys = [ns("Domain"), ns("Path"), ns("Name"), ns("Value")];
    let values: [Retained<AnyObject>; 4] =
        [host.into(), of("/phone/v1/"), of("fusion_phone"), of(token)];
    let all = NSDictionary::from_retained_objects(
        &keys.iter().map(|k| &**k).collect::<Vec<&NSString>>(),
        &values,
    );
    // SAFETY: these are NSHTTPCookie's own names for its parts, each with a string
    unsafe { NSHTTPCookie::cookieWithProperties(&all) }
}

/// What a player plays from there, and what must be kept for as long as it does.
pub fn item(from: &Source, mtm: MainThreadMarker) -> Option<(Retained<AVPlayerItem>, Behind)> {
    match from {
        Source::Open(address, token) => Some((open_item(address, token, mtm)?, Behind::Nothing)),
        Source::Pieces(call) => {
            // SAFETY: from now on, writing to a player that went away is an error like any other instead of the app's
            // end; nothing here waits for that signal
            unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
            let call = call.clone();
            let stream = Stream::open(move |part| {
                with_fusion(|c, _| c.fresh(&format!("{call}&part={part}")))
            })
            .ok()?;
            let url = NSURL::URLWithString(&ns(&stream.address()))?;
            // SAFETY: made on the main thread, with no options
            let item = unsafe {
                let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
                AVPlayerItem::playerItemWithAsset(&asset, mtm)
            };
            Some((item, Behind::Pieces(stream)))
        }
        Source::Locked(call) => {
            // (an address of a kind iOS doesn't know, so that it asks this app)
            let url = NSURL::URLWithString(&ns("fusion-sealed://fusion/media"))?;
            let fetches = Fetches::new(call);
            let queue = DispatchQueue::new("fusion.player", None);
            // SAFETY: made on the main thread; the loader's methods are called on the queue given, and the player keeps
            // what answers them
            unsafe {
                let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
                asset
                    .resourceLoader()
                    .setDelegate_queue(Some(ProtocolObject::from_ref(&*fetches)), Some(&queue));
                Some((
                    AVPlayerItem::playerItemWithAsset(&asset, mtm),
                    Behind::Fetches(fetches),
                ))
            }
        }
    }
}

/// How much of a recording is fetched at once.
const PART: u64 = 1 << 20;

define_class!(
    /// Fetches what a player asks for, a part at a time, each a locked call.
    // SAFETY: NSObject has no rules for its subclasses, and this has no Drop
    #[unsafe(super(NSObject))]
    #[name = "FusionFetches"]
    #[ivars = String]
    pub struct Fetches;

    // SAFETY: NSObjectProtocol has no rules
    unsafe impl NSObjectProtocol for Fetches {}

    // SAFETY: the one method has the protocol's own signature
    unsafe impl AVAssetResourceLoaderDelegate for Fetches {
        #[unsafe(method(resourceLoader:shouldWaitForLoadingOfRequestedResource:))]
        fn wanted(
            &self,
            _: &AVAssetResourceLoader,
            request: &AVAssetResourceLoadingRequest,
        ) -> bool {
            let (call, request) = (self.ivars().clone(), Wanted(request.retain()));
            std::thread::spawn(move || request.answer(&call));
            true
        }
    }
);

impl Fetches {
    fn new(call: &str) -> Retained<Fetches> {
        let this = Fetches::alloc().set_ivars(call.to_string());
        // SAFETY: NSObject's own init
        unsafe { msg_send![super(this), init] }
    }
}

/// One of the player's questions.
struct Wanted(Retained<AVAssetResourceLoadingRequest>);

// SAFETY: a loading request is made to be answered later and from any thread, and only the one it's sent to has this
unsafe impl Send for Wanted {}

impl Wanted {
    fn answer(self, call: &str) {
        // SAFETY: these are a loading request's own methods, called by the one thread that answers it, until it's
        // cancelled or finished
        unsafe {
            let done = autoreleasepool(|_| self.told(call));
            if self.0.isCancelled() {
                return;
            }
            match done {
                Ok(()) => self.0.finishLoading(),
                Err(_) => self.0.finishLoadingWithError(Some(&NSError::new(
                    // NSURLErrorCannotConnectToHost
                    -1004,
                    &ns("NSURLErrorDomain"),
                ))),
            }
        }
    }

    /// # Safety
    /// Only from the thread that answers this.
    unsafe fn told(&self, call: &str) -> Result<(), Problem> {
        // SAFETY: as the caller promises
        unsafe {
            let data = self.0.dataRequest();
            let mut at = data
                .as_ref()
                .and_then(|d| u64::try_from(d.currentOffset()).ok())
                .unwrap_or(0);
            let asked = data.as_ref().map_or(2, |d| {
                if d.requestsAllDataToEndOfResource() {
                    u64::MAX
                } else {
                    u64::try_from(d.requestedLength()).unwrap_or(0)
                }
            });
            let mut end = at.saturating_add(asked);
            let mut first = self.0.contentInformationRequest();
            while at < end && !self.0.isCancelled() {
                let part = with_fusion(|c, _| c.part(call, at, PART.min(end - at)))?;
                if let Some(i) = first.take() {
                    let kind = part.kind.split(';').next().unwrap_or_default().trim();
                    if let Some(t) = UTType::typeWithMIMEType(&ns(kind)) {
                        i.setContentType(Some(&t.identifier()));
                    }
                    i.setContentLength(i64::try_from(part.of).unwrap_or(i64::MAX));
                    i.setByteRangeAccessSupported(true);
                }
                end = end.min(part.of);
                // (a Fusion that sends all of it at once: only what was asked for)
                let most = usize::try_from(end.saturating_sub(at)).unwrap_or(usize::MAX);
                let bytes = part.bytes.get(..most).unwrap_or(&part.bytes);
                if bytes.is_empty() {
                    break;
                }
                if let Some(d) = &data {
                    autoreleasepool(|_| d.respondWithData(&NSData::with_bytes(bytes)));
                }
                at += bytes.len() as u64;
            }
            Ok(())
        }
    }
}

fn open_item(address: &str, token: &str, mtm: MainThreadMarker) -> Option<Retained<AVPlayerItem>> {
    let url = NSURL::URLWithString(&ns(address))?;
    let cookie = cookie(&url, token)?;
    let cookies: Retained<AnyObject> = NSArray::from_retained_slice(&[cookie]).into();
    let bearer: Retained<AnyObject> = ns(&format!("Bearer {token}")).into();
    let headers: Retained<AnyObject> =
        NSDictionary::from_retained_objects(&[&*ns("Authorization")], &[bearer]).into();
    // (the second name isn't in Apple's papers, though players everywhere rely on it: the cookie stands without it)
    let options = NSDictionary::from_retained_objects(
        &[
            &*ns("AVURLAssetHTTPCookiesKey"),
            &*ns("AVURLAssetHTTPHeaderFieldsKey"),
        ],
        &[cookies, headers],
    );
    // SAFETY: the options' own names (a constant holds its own name), each with its kind of value, made on the main thread
    unsafe {
        let asset = AVURLAsset::URLAssetWithURL_options(&url, Some(&options));
        Some(AVPlayerItem::playerItemWithAsset(&asset, mtm))
    }
}

/// Fetch what a call answers and keep it as a file of this name, one at a time: what was fetched before goes.
fn fetched(call: &str, name: &str) -> Result<String, String> {
    let kept = || offline()?.at(call);
    // (the computer didn't answer a moment ago: what's kept here comes at once)
    if crate::platform::kept().is_some_and(|k| k.is_away())
        && let Some(at) = kept()
    {
        return Ok(at.to_string_lossy().into_owned());
    }
    let dir = std::env::temp_dir().join("opened");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let at = dir.join(files::tidy(name));
    let mut got = Ok(0);
    let asked = with_fusion(|c, _| {
        got = files::fetch(c, call, &at);
        Ok(())
    });
    match asked.map_err(|e| e.to_string()).and(got) {
        Ok(_) => Ok(at.to_string_lossy().into_owned()),
        Err(why) => kept()
            .map(|at| at.to_string_lossy().into_owned())
            .ok_or(why),
    }
}

/// Fetch a file and keep it here, to open without the computer.
pub fn keep_file(on: &PageView, call: &str, name: &str) {
    let (call, name, to) = (call.to_string(), name.to_string(), Weak::new(on));
    on.busy(true);
    background(
        on.mtm(),
        move || {
            let o = offline().ok_or_else(|| Problem::Unpaired.to_string())?;
            let mut done = Ok(());
            with_fusion(|c, _| {
                done = o.keep(c, &call, &name);
                Ok(())
            })
            .map_err(|e| e.to_string())
            .and(done)
        },
        move |r, _| {
            let Some(p) = to.load() else { return };
            p.busy(false);
            match r {
                Ok(()) => {
                    p.reload();
                    crate::page::aloud("Kept on this device");
                }
                Err(why) => ask(&p, "This file didn't come", &why, Vec::new()),
            }
        },
    );
}

/// Show a file kept here, from where it can be shared too.
pub fn kept_file(on: &PageView, call: &str) {
    match offline().and_then(|o| o.at(call)) {
        Some(at) if on.preview(&at.to_string_lossy()) => {}
        Some(_) => cannot_show(on),
        None => {
            on.reload();
            ask(
                on,
                "It isn't on this device any more",
                "Get it again from your computer.",
                Vec::new(),
            );
        }
    }
}

fn cannot_show(on: &PageView) {
    ask(
        on,
        "This file can't be shown here",
        "This device has nothing that shows this kind of file. Open it on your computer.",
        Vec::new(),
    );
}

/// Fetch a file and offer what iOS can do with it: send it to somebody, save it, print it.
pub fn send(on: &PageView, call: &str, name: &str) {
    let (call, name, to) = (call.to_string(), name.to_string(), Weak::new(on));
    on.busy(true);
    background(
        on.mtm(),
        move || fetched(&call, &name),
        move |r, mtm| {
            let Some(p) = to.load() else { return };
            p.busy(false);
            let at = match r {
                Ok(at) => at,
                Err(why) => return ask(&p, "This file didn't come", &why, Vec::new()),
            };
            let file: Retained<AnyObject> = NSURL::fileURLWithPath(&ns(&at)).into();
            // SAFETY: a file's address is one of the things this shares
            let sheet = unsafe {
                UIActivityViewController::initWithActivityItems_applicationActivities(
                    UIActivityViewController::alloc(mtm),
                    &NSArray::from_retained_slice(&[file]),
                    None,
                )
            };
            in_the_middle(&sheet, &p);
            p.presentViewController_animated_completion(&sheet, true, None);
        },
    );
}

/// Put the text a call answers on the clipboard.
pub fn copy_from(on: &PageView, call: &str) {
    let (call, to) = (call.to_string(), Weak::new(on));
    on.busy(true);
    background(
        on.mtm(),
        move || with_fusion(|c, _| c.bytes(&call)),
        move |r, _| {
            let Some(p) = to.load() else { return };
            p.busy(false);
            match r {
                Ok(b) => p.copy(&String::from_utf8_lossy(&b)),
                Err(why) => ask(&p, "The text didn't come", &why.to_string(), Vec::new()),
            }
        },
    );
}

/// Fetch the file itself and show it as iOS shows any file, from where it can be shared or saved.
pub fn open(on: &PageView, id: &str, name: &str) {
    let (call, name, to) = (format!("file?id={id}"), name.to_string(), Weak::new(on));
    on.busy(true);
    background(
        on.mtm(),
        move || fetched(&call, &name),
        move |r, _| {
            let Some(p) = to.load() else { return };
            p.busy(false);
            match r {
                Ok(at) if p.preview(&at) => {}
                Ok(_) => cannot_show(&p),
                Err(why) => ask(&p, "This file didn't come", &why, Vec::new()),
            }
        },
    );
}
