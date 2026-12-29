//! Siri, Shortcuts and links from other apps (ADR-149), on the computer Fusion runs on. The questions, the answers and
//! the links are the iPhone's ([`fusion_phone::quick`], [`fusion_phone::links`]); this asks Fusion here, with the
//! token of its home, and shows the results in the window.
//!
//! - **Links** ([`open_link`]): `fusion://x-callback-url/…` opens a page. Adding something, or giving an answer to
//!   another app, is asked about first (a Mac's own dialog; elsewhere such a link only opens the page).
//! - **Siri and Shortcuts** ([`mac`]): Apple only takes them from Swift (`ios/shared/Intents.swift`, built by
//!   `scripts/shortcuts.sh`), which calls the C functions here, as in `ios/src/quick.rs`.

use desktop_core::fusion::query as encode;
use fusion_phone::links::{self, Link};
use fusion_phone::page::Go;
use std::sync::OnceLock;
use std::time::Duration;
use tauri::{AppHandle, Manager};

const CALLS: &str = "fusion://x-callback-url/";

static APP: OnceLock<AppHandle> = OnceLock::new();

/// The app has started: Siri and Shortcuts may open its window, and what waited goes to Fusion.
pub fn ready(app: &AppHandle) {
    let _ = APP.set(app.clone());
    #[cfg(target_os = "macos")]
    mac::send_what_waits();
}

/// A file's page, by its reference (a recording's is by its number).
fn file(id: &str) -> String {
    id.strip_prefix('m').map_or_else(|| format!("resource/{id}"), |n| format!("file/{n}"))
}

/// The web app's page for a screen of the iPhone's.
fn page(go: &Go) -> String {
    match go {
        Go::Results { words, .. } | Go::Answer { words, .. } => format!("find?q={}", encode(words)),
        Go::Library { .. } => "resources?tab=all".into(),
        Go::Item { id, .. }
        | Go::Lines { id, .. }
        | Go::Find { id, .. }
        | Go::Chapters { id, .. }
        | Go::Written { id, .. }
        | Go::Doc { of: id, .. } => file(id),
        Go::People { .. } => "people".into(),
        Go::Person { name } => format!("people/{}", encode(name)),
        Go::Capture => "capture".into(),
        Go::Review | Go::ReviewOf { .. } | Go::Waiting => "review".into(),
        Go::Homes => "homes".into(),
        Go::InHome { id, .. } => format!("homes/{id}"),
        Go::Todos { .. } => "todos".into(),
        Go::Collections => "collections".into(),
        Go::Collection { id, .. } => format!("collections/{id}"),
        Go::Tags => "tags".into(),
        Go::Kinds => "kinds".into(),
        Go::Day { .. } => "day".into(),
        Go::Topics { .. } => "graph".into(),
        Go::Thing { id, .. } => format!("graph/node/{}", encode(id)),
        Go::CatchUp | Go::CatchUpWith { .. } => "catch-up".into(),
        Go::Files { .. } => "resources?tab=all".into(),
        Go::Fields { target } if target.starts_with(['m', 'x']) => file(target),
        Go::Ideas => "dictionary/ideas".into(),
        Go::Clips { .. } => "clipboard".into(),
        Go::Alerts => "settings/notifications".into(),
        Go::Dictionary | Go::Copy => "dictionary".into(),
        Go::SetUp => "settings/phones".into(),
        Go::Papers { .. } | Go::Paper { .. } => "papers".into(),
        Go::Family => "family".into(),
        // (Home, for what the web app has no page for, and for a screen the phone gets later: it mustn't stop the build)
        _ => String::new(),
    }
}

/// The window on `path`, as soon as there is one: a link may have started Fusion.
fn show(app: &AppHandle, path: String) {
    let app = app.clone();
    std::thread::spawn(move || {
        for _ in 0..240 {
            if app.get_webview_window(desktop_core::wrapper::LABEL).is_some() {
                return crate::wrapper::open_link(&app, &format!("fusion://{path}"));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    });
}

/// Open a link of Fusion's: an x-callback link does what it asks for, any other is a page of the web app.
pub fn open_link(app: &AppHandle, link: &str) {
    if !link.to_ascii_lowercase().starts_with(CALLS) {
        return crate::wrapper::open_link(app, link);
    }
    match links::parse(link) {
        Ok(Link::Open(go)) => show(app, page(&go)),
        // the phone's own: a computer has nothing to do for them
        Ok(Link::Pair(_) | Link::Dictate) => {}
        #[cfg(target_os = "macos")]
        Ok(Link::Add { what, back }) => mac::add(app, what, back),
        #[cfg(target_os = "macos")]
        Ok(Link::Answer { what, back }) => mac::answer(app, what, back),
        #[cfg(not(target_os = "macos"))]
        Ok(Link::Add { .. }) => show(app, "capture".into()),
        #[cfg(not(target_os = "macos"))]
        Ok(Link::Answer { what, .. }) => {
            use fusion_phone::quick::Quick;
            if let Quick::Ask { words } | Quick::Search { words, .. } = what {
                show(app, page(&Go::results(&words)));
            }
        }
        Err(why) => {
            log::warn!("a link couldn't be opened: {why}");
            #[cfg(target_os = "macos")]
            mac::say(app, "This link can't be opened", &why);
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{open_link, show, AppHandle, Duration, APP};
    use desktop_core::fusion as P;
    use fusion_phone::client::{Account, Answer, Call, Client, Http, Problem};
    use fusion_phone::links::{Add, Back};
    use fusion_phone::outbox;
    use fusion_phone::quick::{keep_files, page, run, send_files, File, Quick, Said, With};
    use fusion_phone::store::Folder;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSApplication, NSWorkspace};
    use objc2_foundation::{NSString, NSURL};
    use std::ffi::{c_char, CStr, CString};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Instant, SystemTime, UNIX_EPOCH};
    use tauri::Manager;

    /// How long an answer may take: Siri waits about 30 seconds.
    const PATIENCE: Duration = Duration::from_secs(24);
    const HERE: &str = "http://127.0.0.1:8767";

    /// Fusion on this computer, until a moment.
    struct Here {
        api: P::Api,
        until: Instant,
    }

    impl Http for Here {
        fn send(&self, call: &Call) -> Result<Answer, String> {
            let path = call.url.strip_prefix(HERE).ok_or("another address")?;
            let left = self.until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("out of time".into());
            }
            let body = call.body.as_deref().map(|b| (b, call.kind));
            self.api.call(call.method, path, body, left).map(|(status, body)| Answer { status, body })
        }
    }

    /// What's kept until Fusion answers.
    fn folder() -> Folder {
        Folder::new(&P::space_home(&P::home()).join("shortcuts"))
    }

    /// Letters and digits, new each time.
    fn new_id() -> String {
        static N: AtomicU32 = AtomicU32::new(0);
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        format!("{now:x}{:x}{:x}", std::process::id(), N.fetch_add(1, Ordering::Relaxed))
    }

    fn with<T>(patience: Duration, work: impl FnOnce(&With<'_>) -> T) -> T {
        let until = Instant::now() + patience;
        // (Siri may have just opened Fusion)
        P::wait_until_up(&[P::API_PORT], patience / 2, || false);
        let account = Account {
            id: "here".into(),
            name: "This computer".into(),
            addresses: vec![HERE.into()],
            clips: true,
            library: true,
            change: true,
            ..Account::default()
        };
        let here = P::Api::local().ok().map(|api| Here { api, until });
        let client = here.as_ref().map(|h| Client::new(h, &account, ""));
        work(&With { folder: &folder(), fusion: client.as_ref().map(|c| (c, &account)), id: new_id() })
    }

    /// What went wrong, in this computer's words: the iPhone's speak of a tunnel and of pairing.
    fn here(mut said: Said) -> Said {
        if said.say == Problem::Unreachable.to_string() || said.say == Problem::Unpaired.to_string() {
            said.say = "Fusion doesn't answer. Open it, wait until it's ready, then try again.".into();
        } else if said.kept {
            said.say = "Kept for now. Fusion takes it in the next time it starts.".into();
            said.text.clone_from(&said.say);
        }
        said
    }

    fn quick(q: &Quick) -> Said {
        here(with(PATIENCE, |w| run(q, w)))
    }

    fn add_page(address: &str) -> Said {
        match P::web_page(address, Duration::from_secs(12)) {
            Ok((address, html)) => here(with(PATIENCE / 2, |w| page(&address, &html, w))),
            Err(why) => Said::no(why),
        }
    }

    fn add_files(files: &[File]) -> Said {
        match keep_files(&folder(), files, &new_id) {
            Ok(kept) => here(with(PATIENCE, |w| send_files(kept, w))),
            Err(why) => Said::no(why),
        }
    }

    /// Notes and files that Fusion didn't take when they were added.
    pub fn send_what_waits() {
        std::thread::spawn(|| {
            for w in outbox::waiting(&folder()) {
                with(Duration::from_secs(600), |to| {
                    if let Some((c, _)) = to.fusion {
                        if let Err(e) = outbox::send_one(to.folder, c, &w.id) {
                            log::warn!("{} still waits to be added: {e}", w.name);
                        }
                    }
                });
            }
        });
    }

    /// A question over every window: whether the first button was pressed. On the main thread.
    fn yes(title: &str, words: &str, yes: &str, no: Option<&str>, mtm: MainThreadMarker) -> bool {
        let a = NSAlert::new(mtm);
        a.setMessageText(&NSString::from_str(title));
        a.setInformativeText(&NSString::from_str(words));
        a.addButtonWithTitle(&NSString::from_str(yes));
        if let Some(no) = no {
            a.addButtonWithTitle(&NSString::from_str(no));
        }
        #[expect(deprecated, reason = "activate() alone doesn't bring an app forward that a link opened")]
        NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
        a.runModal() == NSAlertFirstButtonReturn
    }

    fn on_main(app: &AppHandle, work: impl FnOnce(MainThreadMarker) + Send + 'static) {
        let _ = app.run_on_main_thread(move || {
            if let Some(mtm) = MainThreadMarker::new() {
                work(mtm);
            }
        });
    }

    pub fn say(app: &AppHandle, title: &str, words: &str) {
        let (title, words) = (title.to_string(), words.to_string());
        on_main(app, move |mtm| {
            yes(&title, &words, "OK", None, mtm);
        });
    }

    /// Open another app's link. `links` checked that it's no web page's, and none of Fusion's own.
    fn open(at: Option<String>) {
        if let Some(url) = at.and_then(|at| NSURL::URLWithString(&NSString::from_str(&at))) {
            NSWorkspace::sharedWorkspace().openURL(&url);
        }
    }

    fn start(text: &str, most: usize) -> String {
        let mut out: String = text.chars().take(most).collect();
        if out.len() < text.len() {
            out.push('…');
        }
        out
    }

    /// Shows what a link wants added, and adds it once the owner says so.
    pub fn add(app: &AppHandle, what: Add, back: Option<Back>) {
        let to = app.clone();
        on_main(app, move |mtm| {
            let mut words = start(&what.shown(), 600);
            if let Some(b) = &back {
                words = format!("{words}\n\n{} asks for this.", b.who());
            }
            if !yes(what.asks(), &words, "Add", Some("Don’t add"), mtm) {
                return open(back.and_then(|b| b.cancelled()));
            }
            std::thread::spawn(move || {
                let said = match what.quick() {
                    Ok(q) => quick(&q),
                    Err(address) => add_page(&address),
                };
                match back.and_then(|b| b.told(&said)) {
                    Some(at) => open(Some(at)),
                    None => say(&to, if said.ok { "Added" } else { "This wasn't added" }, &said.say),
                }
            });
        });
    }

    /// An answer for another app, once the owner says so: asked each time.
    pub fn answer(app: &AppHandle, what: Quick, back: Back) {
        let (Quick::Ask { words } | Quick::Search { words, .. }) = &what else { return };
        let words = format!(
            "{} asks your Fusion: “{}”\n\nThe answer can hold what people said and what's in your files.",
            back.who(),
            start(words, 300)
        );
        on_main(app, move |mtm| {
            if yes("Send an answer to another app?", &words, "Allow once", Some("Don’t allow"), mtm) {
                std::thread::spawn(move || open(back.told(&quick(&what))));
            } else {
                open(back.cancelled());
            }
        });
    }

    /// A C string as Rust's. None: null, or not UTF-8.
    ///
    /// # Safety
    /// `p` is null or a string that ends in a zero and stays for the length of the call.
    unsafe fn given(p: *const c_char) -> Option<String> {
        if p.is_null() {
            return None;
        }
        // SAFETY: the caller's promise
        unsafe { CStr::from_ptr(p) }.to_str().ok().map(str::to_string)
    }

    fn give(said: &Said) -> *mut c_char {
        // (JSON escapes a zero, so there's none inside)
        CString::new(serde_json::to_string(said).unwrap_or_default()).unwrap_or_default().into_raw()
    }

    /// One question as JSON, one answer as JSON. Blocking: never on the main thread.
    ///
    /// # Safety
    /// `question` is null or a C string. The answer goes back to [`fusion_free`].
    #[no_mangle]
    pub unsafe extern "C" fn fusion_quick(question: *const c_char) -> *mut c_char {
        // SAFETY: the caller's promise
        let q = unsafe { given(question) }.and_then(|q| serde_json::from_str::<Quick>(&q).ok());
        give(&q.map_or_else(|| Said::no("Fusion doesn't know this question."), |q| quick(&q)))
    }

    /// Add files: `[{"at": path, "name": name}]`. Blocking.
    ///
    /// # Safety
    /// `files` is null or a C string. The answer goes back to [`fusion_free`].
    #[no_mangle]
    pub unsafe extern "C" fn fusion_add(files: *const c_char) -> *mut c_char {
        // SAFETY: the caller's promise
        let files = unsafe { given(files) }.and_then(|f| serde_json::from_str::<Vec<File>>(&f).ok());
        give(&files.map_or_else(|| Said::no("There are no files to add."), |f| add_files(&f)))
    }

    /// Add a web page by its address. Blocking.
    ///
    /// # Safety
    /// `address` is null or a C string. The answer goes back to [`fusion_free`].
    #[no_mangle]
    pub unsafe extern "C" fn fusion_add_page(address: *const c_char) -> *mut c_char {
        // SAFETY: the caller's promise
        let address = unsafe { given(address) };
        give(&address.map_or_else(|| Said::no("There's no address to add."), |a| add_page(&a)))
    }

    /// # Safety
    /// `answer` came from one of the functions above, and is freed once.
    #[no_mangle]
    pub unsafe extern "C" fn fusion_free(answer: *mut c_char) {
        if !answer.is_null() {
            // SAFETY: the caller's promise: it was made by `into_raw`
            drop(unsafe { CString::from_raw(answer) });
        }
    }

    /// Show what a link of Fusion's own opens; null: where a recording starts. From any thread.
    ///
    /// # Safety
    /// `link` is null or a C string.
    #[no_mangle]
    pub unsafe extern "C" fn fusion_show(link: *const c_char) {
        // SAFETY: the caller's promise
        let link = unsafe { given(link) };
        let Some(app) = APP.get() else { return };
        match link {
            Some(link) => open_link(app, &link),
            None => show(app, "capture".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_open_the_web_apps_pages() {
        let at = |link: &str| match links::parse(link) {
            Ok(Link::Open(go)) => page(&go),
            other => panic!("{link}: {other:?}"),
        };
        assert_eq!(at("fusion://x-callback-url/search?q=rent%20due"), "find?q=rent%20due");
        assert_eq!(at("fusion://x-callback-url/open?ref=m12&name=a.wav"), "file/12");
        assert_eq!(at("fusion://x-callback-url/open?ref=x7"), "resource/x7");
        assert_eq!(at("fusion://x-callback-url/open?person=Sara%20Malik"), "people/Sara%20Malik");
        assert_eq!(at("fusion://x-callback-url/record"), "capture");
        assert_eq!(at("fusion://x-callback-url/open?screen=home"), "");
    }
}
