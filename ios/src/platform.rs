//! What the phone's core needs from iOS: the network, the keychain, the folder the app and the keyboard share, and
//! work off the main thread.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{OnceLock, mpsc};
use std::time::Duration;

use block2::{DynBlock, RcBlock};
use dispatch2::{DispatchQueue, MainThreadBound};
use fusion_phone::client::{Account, Answer, Call, Client, Http, Problem};
use fusion_phone::store::{Folder, Secrets};
use fusion_phone::sync::Done;
use fusion_phone::when::Clock;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, MainThreadMarker, define_class, msg_send};
use objc2_foundation::{
    NSBundle, NSData, NSDate, NSDictionary, NSError, NSFileManager, NSHTTPURLResponse,
    NSMutableURLRequest, NSObject, NSObjectProtocol, NSString, NSTimeZone, NSURL, NSURLRequest,
    NSURLResponse, NSURLSession, NSURLSessionConfiguration, NSURLSessionDelegate, NSURLSessionTask,
    NSURLSessionTaskDelegate, NSUUID,
};
use objc2_ui_kit::UIApplication;
use security_framework::passwords::{
    PasswordOptions, delete_generic_password_options, generic_password,
    set_generic_password_options,
};

/// How long an address has to answer, in seconds. The archive's first search may load a model on the computer.
const TIMEOUT: f64 = 20.0;

/// The app group both targets share, from their Info.plist (its name carries the owner's own bundle id).
fn group() -> Option<String> {
    NSBundle::mainBundle()
        .objectForInfoDictionaryKey(&NSString::from_str("FusionAppGroup"))?
        .downcast::<NSString>()
        .ok()
        .map(|s| s.to_string())
}

/// The shared folder. None: the app was signed without its app group.
pub fn folder() -> Option<Folder> {
    let url = NSFileManager::defaultManager()
        .containerURLForSecurityApplicationGroupIdentifier(&NSString::from_str(&group()?))?;
    Some(Folder::new(&PathBuf::from(url.path()?.to_string())))
}

pub const NO_FOLDER: &str = "Fusion can't open its folder on this device. The app was signed without its app group: build it again with ios/README.md.";

/// A new entry's id.
pub fn new_id() -> String {
    NSUUID::new().UUIDString().to_string()
}

/// The phone's token, in the keychain. An app group is a keychain group too, so the keyboard reads it.
pub struct Keychain;

impl Keychain {
    fn options() -> Option<PasswordOptions> {
        let mut o = PasswordOptions::new_generic_password("Fusion", "phone-token");
        o.set_access_group(&group()?);
        Some(o)
    }
}

impl Secrets for Keychain {
    fn token(&self) -> Option<String> {
        String::from_utf8(generic_password(Self::options()?).ok()?).ok()
    }

    fn set_token(&self, token: Option<&str>) -> Result<(), String> {
        /// errSecItemNotFound
        const NONE: i32 = -25300;
        let o = Self::options().ok_or(NO_FOLDER)?;
        match token {
            Some(t) => set_generic_password_options(t.as_bytes(), o)
                .map_err(|e| format!("The keychain didn't keep the pairing: {e}")),
            None => match delete_generic_password_options(o) {
                Err(e) if e.code() != NONE => {
                    Err(format!("The keychain didn't forget the pairing: {e}"))
                }
                _ => Ok(()),
            },
        }
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and NoRedirects has no Drop.
    #[unsafe(super(NSObject))]
    #[name = "FusionNoRedirects"]
    struct NoRedirects;

    unsafe impl NSObjectProtocol for NoRedirects {}
    unsafe impl NSURLSessionDelegate for NoRedirects {}

    unsafe impl NSURLSessionTaskDelegate for NoRedirects {
        // Fusion never redirects: following one would carry the token elsewhere
        #[unsafe(method(URLSession:task:willPerformHTTPRedirection:newRequest:completionHandler:))]
        fn redirected(
            &self,
            _session: &NSURLSession,
            _task: &NSURLSessionTask,
            _response: &NSHTTPURLResponse,
            _request: &NSURLRequest,
            done: &DynBlock<dyn Fn(*mut NSURLRequest)>,
        ) {
            done.call((std::ptr::null_mut(),));
        }
    }
);

impl NoRedirects {
    fn new() -> Retained<Self> {
        // SAFETY: NSObject's init, on a freshly allocated object
        unsafe { msg_send![Self::alloc(), init] }
    }
}

/// Calls over URLSession, waited for on the calling thread (never the main one).
pub struct Net {
    session: Retained<NSURLSession>,
}

impl Net {
    pub fn new() -> Net {
        let c = NSURLSessionConfiguration::ephemeralSessionConfiguration();
        c.setTimeoutIntervalForRequest(TIMEOUT);
        let delegate = NoRedirects::new();
        Net {
            // SAFETY: the delegate has URLSessionTaskDelegate's methods; the session keeps it
            session: unsafe {
                NSURLSession::sessionWithConfiguration_delegate_delegateQueue(
                    &c,
                    Some(ProtocolObject::from_ref(&*delegate)),
                    None,
                )
            },
        }
    }
}

impl Drop for Net {
    fn drop(&mut self) {
        // a session keeps its delegate, and itself, until it's told it's done
        self.session.finishTasksAndInvalidate();
    }
}

impl Http for Net {
    fn send(&self, call: &Call) -> Result<Answer, String> {
        let url = NSURL::URLWithString(&NSString::from_str(&call.url)).ok_or("not an address")?;
        let r = NSMutableURLRequest::requestWithURL(&url);
        r.setHTTPMethod(&NSString::from_str(call.method));
        let set = |k: &str, v: &str| {
            r.setValue_forHTTPHeaderField(Some(&NSString::from_str(v)), &NSString::from_str(k));
        };
        set("Accept", "application/json");
        if let Some(t) = &call.token {
            set("Authorization", &format!("Bearer {t}"));
        }
        if let Some(b) = &call.body {
            set("Content-Type", call.kind);
            r.setHTTPBody(Some(&NSData::with_bytes(b)));
        }
        let (tx, rx) = mpsc::channel();
        let done = RcBlock::new(
            move |data: *mut NSData, response: *mut NSURLResponse, error: *mut NSError| {
                // SAFETY: URLSession passes each as a valid object or null, for the length of this call
                let (data, response, error) =
                    unsafe { (data.as_ref(), response.as_ref(), error.as_ref()) };
                let answer = match response.and_then(|r| r.downcast_ref::<NSHTTPURLResponse>()) {
                    Some(r) if error.is_none() => Ok(Answer {
                        status: u16::try_from(r.statusCode()).unwrap_or(0),
                        body: data.map(NSData::to_vec).unwrap_or_default(),
                    }),
                    _ => Err(error.map_or_else(
                        || "no answer".to_string(),
                        |e| e.localizedDescription().to_string(),
                    )),
                };
                let _ = tx.send(answer);
            },
        );
        // SAFETY: the block may run on any thread: it holds only a channel's sender
        let task = unsafe {
            self.session
                .dataTaskWithRequest_completionHandler(&r, &done)
        };
        task.resume();
        rx.recv_timeout(Duration::from_secs_f64(TIMEOUT + 5.0))
            .unwrap_or_else(|_| {
                task.cancel();
                Err("no answer in time".into())
            })
    }
}

/// `work` on a thread of its own, then `done` with what it gave on the main thread.
pub fn background<T: Send + 'static>(
    mtm: MainThreadMarker,
    work: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(T, MainThreadMarker) + 'static,
) {
    let done = MainThreadBound::new(done, mtm);
    std::thread::spawn(move || {
        let out = work();
        to_main(move |mtm| done.into_inner(mtm)(out, mtm));
    });
}

/// `work` on the main thread, soon.
pub fn to_main(work: impl FnOnce(MainThreadMarker) + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        // (the main queue runs on the main thread)
        if let Some(mtm) = MainThreadMarker::new() {
            work(mtm);
        }
    });
}

/// Open a page in the owner's browser.
pub fn open_web(address: &str, mtm: MainThreadMarker) {
    if let Some(u) = NSURL::URLWithString(&ns(address)) {
        // SAFETY: no options, so none of a wrong type
        unsafe {
            UIApplication::sharedApplication(mtm).openURL_options_completionHandler(
                &u,
                &NSDictionary::new(),
                None,
            );
        }
    }
}

/// A web page as this device gets it, with where it ended up. Nothing of Fusion's goes along. Blocking.
pub fn fetch_page(address: &str) -> Result<(String, String), String> {
    /// The biggest page kept, in bytes.
    const MOST: usize = 20_000_000;
    let address = if address.contains("://") {
        address.to_string()
    } else {
        format!("https://{address}")
    };
    if !address.starts_with("https://") {
        return Err("Only addresses that begin with https:// can be added from here.".into());
    }
    let url = NSURL::URLWithString(&ns(&address)).ok_or("This isn't a web address.")?;
    let (tx, rx) = mpsc::channel();
    let done = RcBlock::new(
        move |data: *mut NSData, response: *mut NSURLResponse, error: *mut NSError| {
            // SAFETY: URLSession passes each as a valid object or null, for the length of this call
            let (data, response, error) =
                unsafe { (data.as_ref(), response.as_ref(), error.as_ref()) };
            let got = match (
                data,
                response.and_then(|r| r.downcast_ref::<NSHTTPURLResponse>()),
            ) {
                (Some(d), Some(r)) if error.is_none() => {
                    let kind = r.MIMEType().map(|m| m.to_string()).unwrap_or_default();
                    if !(200..300).contains(&r.statusCode()) {
                        Err(format!(
                            "The site answered with an error ({}).",
                            r.statusCode()
                        ))
                    } else if !kind.contains("html") {
                        Err("This address is a file, not a page. Save it to Files, then add it from there.".into())
                    } else if d.length() > MOST {
                        Err("This page is too big.".into())
                    } else {
                        let at = r
                            .URL()
                            .and_then(|u| u.absoluteString())
                            .map(|u| u.to_string());
                        Ok((at, String::from_utf8_lossy(&d.to_vec()).into_owned()))
                    }
                }
                _ => Err(error.map_or_else(
                    || "The site didn't answer.".to_string(),
                    |e| e.localizedDescription().to_string(),
                )),
            };
            let _ = tx.send(got);
        },
    );
    let c = NSURLSessionConfiguration::ephemeralSessionConfiguration();
    c.setTimeoutIntervalForRequest(TIMEOUT);
    let session = NSURLSession::sessionWithConfiguration(&c);
    // SAFETY: the block may run on any thread: it holds only a channel's sender
    let task = unsafe {
        session.dataTaskWithRequest_completionHandler(&NSURLRequest::requestWithURL(&url), &done)
    };
    task.resume();
    let got = rx
        .recv_timeout(Duration::from_secs_f64(TIMEOUT * 2.0))
        .unwrap_or_else(|_| Err("The site didn't answer in time.".into()));
    session.invalidateAndCancel();
    got.map(|(at, html)| (at.unwrap_or(address), html))
}

/// The address that answered last, for the next call, whichever thread makes it.
static GOOD: AtomicUsize = AtomicUsize::new(0);

/// Ask the owner's Fusion. Blocking: never on the main thread.
pub fn with_fusion<T>(
    work: impl FnOnce(&Client<'_>, &Account) -> Result<T, Problem>,
) -> Result<T, Problem> {
    let folder = folder().ok_or_else(|| Problem::Said(NO_FOLDER.into()))?;
    let (Some(a), Some(token)) = (folder.account(), Keychain.token()) else {
        return Err(Problem::Unpaired);
    };
    // (one for every call: the second picture shouldn't wait for a new connection)
    static NET: OnceLock<Net> = OnceLock::new();
    let net = NET.get_or_init(Net::new);
    let c = Client::new(net, &a, &token).starting_at(GOOD.load(Ordering::Relaxed));
    let out = work(&c, &a);
    GOOD.store(c.answering(), Ordering::Relaxed);
    out
}

/// The time now and this device's own time zone.
pub fn clock() -> Clock {
    Clock {
        now: fusion_phone::now_ms() / 1000,
        offset: |at| {
            let date = NSDate::dateWithTimeIntervalSince1970(at as f64);
            NSTimeZone::localTimeZone().secondsFromGMTForDate(&date) as i64
        },
    }
}

/// Bring the dictionary in step now. Blocking.
pub fn sync() -> Result<Done, Problem> {
    let folder = folder().ok_or_else(|| Problem::Said(NO_FOLDER.into()))?;
    fusion_phone::sync::sync(&folder, &Keychain, &Net::new())
}

pub fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}
