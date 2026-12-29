//! What the phone's core needs from iOS: the network, the keychain, the folder the app and the keyboard share, and
//! work off the main thread.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use block2::{DynBlock, RcBlock};
use dispatch2::{DispatchQueue, MainThreadBound};
use fusion_phone::client::{Account, Answer, Call, Client, Http, Problem};
use fusion_phone::kept::Kept;
use fusion_phone::offline::Offline;
use fusion_phone::store::{Folder, Secrets};
use fusion_phone::sync::Done;
use fusion_phone::when::Clock;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{AnyThread, MainThreadMarker, class, define_class, msg_send};
use objc2_foundation::{
    NSBundle, NSData, NSDate, NSDictionary, NSError, NSFileManager, NSHTTPURLResponse, NSInteger,
    NSMutableURLRequest, NSNumber, NSObject, NSObjectProtocol, NSSearchPathDirectory,
    NSSearchPathDomainMask, NSString, NSTimeZone, NSURL, NSURLIsExcludedFromBackupKey,
    NSURLRequest, NSURLResponse, NSURLSession, NSURLSessionConfiguration, NSURLSessionDelegate,
    NSURLSessionTask, NSURLSessionTaskDelegate, NSUUID, NSUserDefaults,
};
use objc2_ui_kit::{UIApplication, UIViewController};
use security_framework::access_control::{ProtectionMode, SecAccessControl};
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

/// Fusion's own place in the Files app (On My iPhone › Fusion): what's put in it is sent, and leaves it.
pub fn drop_folder() -> Option<PathBuf> {
    let all = NSFileManager::defaultManager().URLsForDirectory_inDomains(
        NSSearchPathDirectory::DocumentDirectory,
        NSSearchPathDomainMask::UserDomainMask,
    );
    let at = PathBuf::from(all.firstObject()?.path()?.to_string()).join("Send to Fusion");
    // (there from the first start, and again when it was taken away: Files shows no empty app)
    std::fs::create_dir_all(&at).ok()?;
    Some(at)
}

pub const NO_FOLDER: &str = "Fusion can't open its folder on this device. The app was signed without its app group: build it again with ios/README.md.";

/// A new entry's id.
pub fn new_id() -> String {
    NSUUID::new().UUIDString().to_string()
}

/// How `v`, or what it passes its messages on to, answers `name`: None, not at all.
fn answers(v: &AnyObject, name: Sel) -> Option<()> {
    // SAFETY: every NSObject and NSProxy has this method, which takes a selector and answers an object or nil
    let how: *mut AnyObject = unsafe { msg_send![v, methodSignatureForSelector: name] };
    (!how.is_null()).then_some(())
}

/// Set one of UITextInputTraits' numbers (what Return says, the kind of keyboard). A UITextField, and the keyboard's
/// way to the text, have no such methods of their own: they pass the message on, so objc2's check of the class, in a
/// debug build, would stop the app.
pub fn set_text_trait(v: &AnyObject, name: Sel, to: NSInteger) {
    if answers(v, name).is_some() {
        // SAFETY: objc_msgSend is called as the type of the method it reaches, which `v` answers: all of these set an
        // NSInteger and return nothing
        unsafe {
            let send: unsafe extern "C-unwind" fn(*const AnyObject, Sel, NSInteger) =
                std::mem::transmute(objc2::ffi::objc_msgSend as unsafe extern "C-unwind" fn());
            send(v, name, to);
        }
    }
}

/// Read one of them; 0, each one's own default, where there's none.
pub fn text_trait(v: &AnyObject, name: Sel) -> NSInteger {
    if answers(v, name).is_none() {
        return 0;
    }
    // SAFETY: as above: all of these take nothing and answer an NSInteger
    unsafe {
        let send: unsafe extern "C-unwind" fn(*const AnyObject, Sel) -> NSInteger =
            std::mem::transmute(objc2::ffi::objc_msgSend as unsafe extern "C-unwind" fn());
        send(v, name)
    }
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
            Some(t) => {
                // (one kept before can't be told from here when it may be read: it's made anew)
                self.set_token(None)?;
                // read while the device is locked too, once it's been unlocked since it started: the Watch asks this
                // device in a pocket. Never in a backup for another device
                let mut o = o;
                o.set_access_control(
                    SecAccessControl::create_with_protection(
                        Some(ProtectionMode::AccessibleAfterFirstUnlockThisDeviceOnly),
                        0,
                    )
                    .map_err(|e| format!("The keychain didn't keep the pairing: {e}"))?,
                );
                set_generic_password_options(t.as_bytes(), o)
                    .map_err(|e| format!("The keychain didn't keep the pairing: {e}"))
            }
            None => match delete_generic_password_options(o) {
                Err(e) if e.code() != NONE => {
                    Err(format!("The keychain didn't forget the pairing: {e}"))
                }
                _ => Ok(()),
            },
        }
    }
}

/// A device paired before the Watch app came keeps its token for an unlocked screen only: keep it again, once.
pub fn renew_token() {
    let (d, done) = (
        NSUserDefaults::standardUserDefaults(),
        ns("FusionTokenWhileLocked"),
    );
    if d.boolForKey(&done) {
        return;
    }
    if let Some(t) = Keychain.token()
        && Keychain.set_token(Some(&t)).is_err()
    {
        // (the pairing mustn't go with it: as it was, and tried again the next time)
        if let Some(o) = Keychain::options() {
            let _ = set_generic_password_options(t.as_bytes(), o);
        }
        return;
    }
    d.setBool_forKey(true, &done);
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
    /// When everything asked of it must be over.
    end: Option<Instant>,
}

impl Net {
    pub fn new() -> Net {
        Self::make(None, true)
    }

    /// One whose calls are all over by `end`, answered or not.
    pub fn until(end: Instant) -> Net {
        Self::make(Some(end), true)
    }

    /// One that keeps off mobile data and anyone's hotspot: without Wi-Fi nothing answers.
    pub fn on_wifi() -> Net {
        Self::make(None, false)
    }

    fn make(end: Option<Instant>, mobile: bool) -> Net {
        let c = NSURLSessionConfiguration::ephemeralSessionConfiguration();
        c.setTimeoutIntervalForRequest(TIMEOUT);
        c.setAllowsExpensiveNetworkAccess(mobile);
        let delegate = NoRedirects::new();
        Net {
            end,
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

/// Where an address is asked for. The simulator isn't on the mesh, but it runs on the computer Fusion runs on: there
/// the mesh's address is this computer's own.
pub fn reached(url: &str) -> String {
    #[cfg(target_abi = "sim")]
    if let Some(rest) = url.strip_prefix("http://10.73.")
        && let Some(port) = rest.find(':')
    {
        return format!("http://127.0.0.1{}", &rest[port..]);
    }
    url.to_string()
}

impl Http for Net {
    fn send(&self, call: &Call) -> Result<Answer, String> {
        let mut most = TIMEOUT + 5.0;
        if let Some(end) = self.end {
            most = most.min(end.saturating_duration_since(Instant::now()).as_secs_f64());
            if most < 0.5 {
                return Err("no answer in time".into());
            }
        }
        let url = NSURL::URLWithString(&ns(&reached(&call.url))).ok_or("not an address")?;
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
        rx.recv_timeout(Duration::from_secs_f64(most))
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

/// This is Search in Fusion or Share, over another app, and not the app itself.
pub fn in_extension() -> bool {
    NSBundle::mainBundle()
        .bundlePath()
        .to_string()
        .ends_with(".appex")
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

/// Open one of Fusion's own pages over this screen. Safari shows it, so its sign-in lasts and the app never sees it.
pub fn open_inside(on: &UIViewController, address: &str) {
    // (it stops the app when given anything else)
    if !address.starts_with("https://") && !address.starts_with("http://") {
        return;
    }
    let Some(u) = NSURL::URLWithString(&ns(address)) else {
        return;
    };
    // SAFETY: SafariServices is linked into the app; its class makes a view controller from a web address
    unsafe {
        let made: Allocated<UIViewController> = msg_send![class!(SFSafariViewController), alloc];
        let view: Retained<UIViewController> = msg_send![made, initWithURL: &*u];
        on.presentViewController_animated_completion(&view, true, None);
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

/// What Fusion answered before, for when the computer is away: in the app's own caches, out of its keyboard's reach.
/// None: not paired.
pub fn kept() -> Option<Arc<Kept>> {
    static KEPT: Mutex<Option<(String, Arc<Kept>)>> = Mutex::new(None);
    let whose = folder()?.account()?.id;
    let mut k = KEPT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((_, k)) = k.as_ref().filter(|(of, _)| *of == whose) {
        return Some(k.clone());
    }
    let dir = NSFileManager::defaultManager()
        .URLsForDirectory_inDomains(
            NSSearchPathDirectory::CachesDirectory,
            NSSearchPathDomainMask::UserDomainMask,
        )
        .firstObject()?
        .path()?;
    let new = Arc::new(Kept::new(
        &PathBuf::from(dir.to_string()).join("kept"),
        &whose,
    ));
    *k = Some((whose, new.clone()));
    Some(new)
}

/// The files kept on this device: where iOS never clears them by itself. None: not paired.
pub fn offline() -> Option<Offline> {
    let whose = folder()?.account()?.id;
    let dir = NSFileManager::defaultManager()
        .URLsForDirectory_inDomains(
            NSSearchPathDirectory::ApplicationSupportDirectory,
            NSSearchPathDomainMask::UserDomainMask,
        )
        .firstObject()?
        .path()?;
    let at = PathBuf::from(dir.to_string()).join("offline");
    let o = Offline::new(&at, &whose);
    // (they can be fetched again, so they stay out of the phone's own backups, as Apple asks)
    let url = NSURL::fileURLWithPath(&ns(&at.to_string_lossy()));
    let yes = NSNumber::new_bool(true);
    // SAFETY: the key is Foundation's own, and its value a number that says yes or no
    let _ = unsafe { url.setResourceValue_forKey_error(Some(&yes), NSURLIsExcludedFromBackupKey) };
    Some(o)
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
    over(NET.get_or_init(Net::new), &a, &token, work)
}

/// The same over a connection of its own.
pub fn with_fusion_over<T>(
    net: &Net,
    work: impl FnOnce(&Client<'_>, &Account) -> Result<T, Problem>,
) -> Result<T, Problem> {
    let folder = folder().ok_or_else(|| Problem::Said(NO_FOLDER.into()))?;
    let (Some(a), Some(token)) = (folder.account(), Keychain.token()) else {
        return Err(Problem::Unpaired);
    };
    // (that this one doesn't answer says nothing of whether the computer is away)
    work(&Client::new(net, &a, &token), &a)
}

fn over<T>(
    net: &Net,
    a: &Account,
    token: &str,
    work: impl FnOnce(&Client<'_>, &Account) -> Result<T, Problem>,
) -> Result<T, Problem> {
    let kept = kept();
    let mut c = Client::new(net, a, token).starting_at(GOOD.load(Ordering::Relaxed));
    if let Some(k) = &kept {
        c = c.keeping(k);
    }
    let out = work(&c, a);
    GOOD.store(c.answering(), Ordering::Relaxed);
    if matches!(out, Err(Problem::Unpaired))
        && let Some(o) = offline()
    {
        o.clear();
    }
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
    let done = fusion_phone::sync::sync(&folder, &Keychain, &Net::new());
    if let Some(k) = kept() {
        k.heard(done != Err(Problem::Unreachable));
    }
    done
}

pub fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}
