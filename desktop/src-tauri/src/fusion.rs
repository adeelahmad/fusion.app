//! Fusion's web app as this app's window. The engine is `desktop_core::fusion`; this module does the
//! window's part:
//!
//! - [`prepare`] (first thing in `main`, one thread): Fusion's access token into this process's
//!   environment as `FUSION_WEB_TOKEN`, for the wrapper's header rule (`config/settings.json`,
//!   `wrapper.headers`: `Authorization: Bearer ${FUSION_WEB_TOKEN}`), so the window is signed in.
//! - [`setup`]: when Fusion's web app answers already, the window opens at once. Otherwise a small
//!   window (`starting.html`, the app's own page, no IPC) says Fusion is starting while
//!   `fusion serve` starts with the login shell's environment, and the web app's window replaces it
//!   once the web app and its API answer. When Fusion isn't installed, or doesn't start, that small
//!   window says so and how to fix it. When the drive Fusion's folder was moved to isn't connected (ADR-188),
//!   it says that, waits for it, and then starts again.
//! - [`stop`] (on exit): the `fusion serve` this app started stops with it; one that was running
//!   before is left alone.
//!
//! Closing the small window quits the app (there's nothing else to show).
//!
//! The menu bar icon (right click) also runs Fusion: Pause Workers, Resume Workers, Limit Workers to 1, Limit to
//! Configured, Add File…, Search… ([`tray_action`]), each enabled as Fusion's state allows ([`item_enabled`], kept
//! up to date by [`watch`]). Search… and the global shortcut (`quickShortcut`, [`crate::hotkeys`]) open
//! Quick Search ([`open_quick`]: `quick.html`, a small window that finds your words and snippets, what you copied,
//! lines of the archive and recordings; it puts a text into the app you came from ([`crate::clipboard::insert`]) and
//! opens a recording in the main window). With `minimizeToMenuBar` on, minimizing or closing the window puts the app in the menu bar
//! ([`into_menu_bar`]; macOS: the Dock icon goes until it's shown again).
//!
//! Pop-ups: Fusion's notifications that you set to pop up (Settings › Notifications) are shown as the system's
//! own ([`popups`], with the same five-second look), unless the window is in front: the page shows them then.
//! While this app takes them, the browser leaves them to it.

use desktop_core::fusion as P;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

/// The menu bar's Fusion actions.
pub const A_PAUSE: &str = "pytts_pause";
pub const A_RESUME: &str = "pytts_resume";
pub const A_LIMIT_ONE: &str = "pytts_limit_one";
pub const A_LIMIT_CONFIGURED: &str = "pytts_limit_configured";
pub const A_ADD: &str = "pytts_add_file";
pub const A_SEARCH: &str = "pytts_search";
pub const A_KEYBOARD: &str = "fusion_keyboard";
pub const A_STOP_RECORDING: &str = "fusion_stop_recording";
pub const A_CLIPS_15: &str = "fusion_clips_pause_15";
pub const A_CLIPS_60: &str = "fusion_clips_pause_60";
pub const A_CLIPS_PAUSE: &str = "fusion_clips_pause";
pub const A_CLIPS_RESUME: &str = "fusion_clips_resume";
/// Their labels, in the menu's order.
pub const ACTIONS: [(&str, &str); 12] = [
    (A_STOP_RECORDING, "Stop Recording"),
    (A_PAUSE, "Pause Workers"),
    (A_RESUME, "Resume Workers"),
    (A_LIMIT_ONE, "Limit Workers to 1"),
    (A_LIMIT_CONFIGURED, "Limit to Configured"),
    (A_CLIPS_15, "Pause Clipboard for 15 Minutes"),
    (A_CLIPS_60, "Pause Clipboard for an Hour"),
    (A_CLIPS_PAUSE, "Pause Clipboard Until I Resume"),
    (A_CLIPS_RESUME, "Resume Clipboard"),
    (A_ADD, "Add File\u{2026}"),
    (A_SEARCH, "Search\u{2026}"),
    (A_KEYBOARD, "Set Up Keyboard\u{2026}"),
];
/// The menu bar menu's Fusion part (`wrapper::presence::tray_settings`).
#[cfg(target_os = "macos")]
pub const TRAY_ITEMS: [&str; 12] = [
    A_STOP_RECORDING,
    A_PAUSE,
    A_RESUME,
    A_LIMIT_ONE,
    A_LIMIT_CONFIGURED,
    A_CLIPS_15,
    A_CLIPS_60,
    A_CLIPS_PAUSE,
    A_CLIPS_RESUME,
    A_ADD,
    A_SEARCH,
    A_KEYBOARD,
];
/// The menu's Fusion part; the keyboard and the clipboard history are a Mac's.
#[cfg(not(target_os = "macos"))]
pub const TRAY_ITEMS: [&str; 7] = [A_STOP_RECORDING, A_PAUSE, A_RESUME, A_LIMIT_ONE, A_LIMIT_CONFIGURED, A_ADD, A_SEARCH];
/// Fusion's Settings page, opened in the web app's window by the app menu's Settings… (Cmd+, on a Mac,
/// Ctrl+, elsewhere): the web app's router follows `popstate`, so the page changes without a reload.
/// The web app's box that finds everything (⌘K), from the menu: also where the page can't hear the keys (a PDF's own viewer).
pub const FIND_SCRIPT: &str = "window.fusionFind && window.fusionFind()";
pub const SETTINGS_SCRIPT: &str = "if (location.pathname !== '/settings') { history.pushState(null, '', '/settings'); \
     dispatchEvent(new PopStateEvent('popstate')); }";
/// Started with this, the app opens Quick Search; the running one does when it's started again with it.
pub const SEARCH_ARG: &str = "--search";
/// Quick Search's window.
pub const QUICK: &str = "quick";

/// What Fusion said last: paused, workers limited (`known`: it answered).
#[derive(Default)]
pub struct Live {
    known: AtomicBool,
    paused: AtomicBool,
    limited: AtomicBool,
    /// Cameras, microphones or screens are being recorded (ADR-158).
    recording: AtomicBool,
    /// What the person presses and types is being recorded as a task (ADR-216).
    task: AtomicBool,
    /// The clipboard history is on; until when it's paused (ms since 1970; 0: it isn't, -1: until it's resumed).
    clips: AtomicBool,
    clips_until: AtomicI64,
    /// The window was put in the menu bar (macOS: the Dock icon went with it).
    in_menu_bar: AtomicBool,
    /// The last pop-up shown (Fusion's `seq`), once the first look has said where they are.
    popup_seq: AtomicI64,
    popups_known: AtomicBool,
}

/// The small window shown while fusion starts.
pub const STARTING: &str = "starting";

/// The `fusion serve` this app started, if it did.
#[derive(Default)]
pub struct Started(pub Mutex<Option<P::Serve>>);

/// Fusion's token into this process's environment (call before any other thread starts).
pub fn prepare() {
    if std::env::var_os("FUSION_WEB_TOKEN").is_some() {
        return;
    }
    match P::token(&P::home()) {
        Ok(t) => std::env::set_var("FUSION_WEB_TOKEN", t),
        Err(e) => eprintln!("Fusion: couldn't read or make the access token in {}: {e}", P::home().display()),
    }
}

/// Open the web app's window (`open`) once Fusion answers, starting it first if it isn't running.
pub fn setup(app: &AppHandle, open: fn(&AppHandle) -> tauri::Result<()>) -> tauri::Result<()> {
    app.manage(Started::default());
    let away = P::away(&P::home());
    if away.is_none() && P::answers(P::PORT) && P::answers(P::API_PORT) {
        log::info!("Fusion is running already: opening it");
        return open(app);
    }
    let small = WebviewWindowBuilder::new(app, STARTING, WebviewUrl::App("starting.html".into()))
        .title("Fusion")
        .inner_size(460.0, 320.0)
        .resizable(false)
        .center()
        .build()?;
    let quit = app.clone();
    small.on_window_event(move |e| {
        if matches!(e, tauri::WindowEvent::Destroyed) && quit.get_webview_window(desktop_core::wrapper::LABEL).is_none() {
            quit.exit(0); // closed before Fusion's window opened: nothing else to show
        }
    });
    let app = app.clone();
    std::thread::spawn(move || start(app, small, open));
    Ok(())
}

fn start(app: AppHandle, small: WebviewWindow, open: fn(&AppHandle) -> tauri::Result<()>) {
    let env = desktop_core::wrapper::rules::login_env();
    let Some(exe) = P::find(env) else {
        log::warn!("Fusion isn't installed (not on the login shell's PATH, nor in ~/.local/bin, /opt/homebrew/bin, /usr/local/bin)");
        show(&small, "missing", "");
        return;
    };
    let logs = crate::paths::app_dirs().1.join("logs");
    if !P::answers(P::PORT) {
        match P::Serve::start(&exe, P::PORT, env, &logs) {
            Ok(s) => {
                if let Some(state) = app.try_state::<Started>() {
                    *state.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(s);
                }
            }
            Err(e) => {
                log::error!("couldn't start {} serve: {e}", exe.display());
                show(&small, "failed", &e.to_string());
                return;
            }
        }
    }
    if let Some(to) = P::away(&P::home()) {
        // (`fusion serve` waits for it too, and finds a drive that came back under another name)
        log::warn!("Fusion's folder isn't there: {}", to.display());
        show(&small, "away", &to.display().to_string());
        while P::away(&P::home()).is_some() {
            std::thread::sleep(Duration::from_secs(2));
        }
        // from the start: this process has no access token, as it's in that folder
        log::info!("Fusion's folder is there again: starting again");
        app.restart();
    }
    let ended = || {
        app.try_state::<Started>()
            .is_some_and(|s| s.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_mut().is_some_and(|c| !c.running()))
    };
    if !P::wait_until_up(&[P::PORT, P::API_PORT], Duration::from_secs(120), ended) {
        let why = if ended() { "it stopped as it started" } else { "it didn't answer within two minutes" };
        log::error!("Fusion: {why}");
        let said = app
            .try_state::<Started>()
            .and_then(|s| s.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().and_then(P::Serve::said))
            .filter(|_| ended());
        show(&small, "failed", &said.unwrap_or_else(|| format!("{why}: see {}", logs.join(P::LOG).display())));
        return;
    }
    let main = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Err(e) = open(&main) {
            log::error!("couldn't open Fusion's window: {e}");
            show(&small, "failed", &e.to_string());
            return;
        }
        let _ = small.close();
    });
}

/// Show one of the small window's messages (`missing`, `failed`) with a detail: in its URL's
/// fragment (`#failed:<detail>`), which the page reads when it loads and when it changes, so the
/// message gets there whether or not the page has loaded yet.
fn show(small: &WebviewWindow, what: &str, detail: &str) {
    match small.url() {
        Ok(mut url) => {
            url.set_fragment(Some(&format!("{what}:{}", percent(detail))));
            if let Err(e) = small.navigate(url) {
                log::warn!("couldn't show the {what} message: {e}");
            }
        }
        Err(e) => log::warn!("couldn't show the {what} message: {e}"),
    }
}

/// Percent-encoding for a URL fragment (decodeURIComponent reads it back).
fn percent(text: &str) -> String {
    text.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn percent_round_trips_through_decode_uri_component() {
        assert_eq!(super::percent("it stopped: see /a b/#x%"), "it%20stopped%3A%20see%20/a%20b/%23x%25");
        assert_eq!(super::percent("é"), "%C3%A9");
    }

    /// The menu bar once only changed with `known`: a recording started or a pause went unsaid.
    #[test]
    fn any_value_that_changes_is_a_change() {
        use std::sync::atomic::AtomicBool;
        let was = [AtomicBool::new(true), AtomicBool::new(false), AtomicBool::new(false)];
        let look = |now: [bool; 3]| super::keep([(&was[0], now[0]), (&was[1], now[1]), (&was[2], now[2])]);
        assert!(!look([true, false, false]), "nothing changed");
        assert!(look([true, true, false]), "one changed, the first as it was");
        assert!(!look([true, true, false]), "and it was kept");
        assert!(look([true, false, true]), "two changed at once");
        assert!(!look([true, false, true]), "both were kept");
        assert!(look([false, false, true]), "the first changed alone");
    }

    #[test]
    fn only_a_pressed_button_answers_an_approval() {
        let item = |kind: &str, link: &str| serde_json::json!({"kind": kind, "link": link});
        assert_eq!(super::approval_of(&item("approval", "/approvals?id=42")), Some(42));
        assert_eq!(super::approval_of(&item("approval", "/approvals")), None);
        assert_eq!(super::approval_of(&item("run", "/approvals?id=42")), None);
        assert_eq!(super::approval_of(&serde_json::json!({"kind": "approval"})), None);
        assert_eq!(super::answer_of("Approve"), Some(true));
        assert_eq!(super::answer_of("reject"), Some(false));
        for other in ["Later", "", "closed", "2"] {
            assert_eq!(super::answer_of(other), None, "{other}");
        }
    }
}

/// Stop the `fusion serve` this app started (none: nothing to do).
pub fn stop(app: &AppHandle) {
    if let Some(state) = app.try_state::<Started>() {
        if let Some(mut s) = state.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
            log::info!("stopping fusion serve (pid {})", s.pid());
            s.stop(Duration::from_secs(10));
        }
    }
}

// --------------------------------------------------------------------------- the menu bar's actions

/// Run one of Fusion's menu bar actions; false: not one of them.
pub fn tray_action(app: &AppHandle, id: &str) -> bool {
    match id {
        A_PAUSE => post(app, "/api/pause", json!({"mode": "now", "where": "here"})),
        A_RESUME => post(app, "/api/pause/resume", json!({"where": "here"})),
        A_LIMIT_ONE => post(app, "/api/workers", json!({"limit": 1, "by": "menu bar"})),
        A_LIMIT_CONFIGURED => post(app, "/api/workers", json!({"limit": null, "by": "menu bar"})),
        A_STOP_RECORDING => {
            // (a task being shown, or what the cameras and microphones record: whichever is on)
            let task = app.try_state::<Live>().is_some_and(|l| l.task.load(Ordering::Relaxed));
            post(app, if task { "/api/routines/record/stop" } else { "/api/recorder/stop" }, json!({}));
        }
        A_CLIPS_15 => post(app, "/api/clips/pause", json!({"minutes": 15})),
        A_CLIPS_60 => post(app, "/api/clips/pause", json!({"minutes": 60})),
        A_CLIPS_PAUSE => post(app, "/api/clips/pause", json!({})),
        A_CLIPS_RESUME => post(app, "/api/clips/resume", json!({})),
        A_ADD => add_files(app),
        A_SEARCH => open_quick(app),
        A_KEYBOARD => {
            std::thread::spawn(|| match crate::keyboard::set_up() {
                Ok(m) | Err(m) => notify("Fusion", &m),
            });
        }
        _ => return false,
    }
    true
}

/// Whether a menu item can be chosen now: Pause when not paused, Resume when paused, each limit when it isn't
/// the one in force. Until Fusion answers, its worker items wait.
pub fn item_enabled(app: &AppHandle, action: &str) -> bool {
    let Some(l) = app.try_state::<Live>() else { return true };
    let (known, paused, limited) = (l.known.load(Ordering::Relaxed), l.paused.load(Ordering::Relaxed), l.limited.load(Ordering::Relaxed));
    match action {
        A_PAUSE => known && !paused,
        A_RESUME => known && paused,
        A_LIMIT_ONE => known && !limited,
        A_LIMIT_CONFIGURED => known && limited,
        A_STOP_RECORDING => l.recording.load(Ordering::Relaxed) || l.task.load(Ordering::Relaxed),
        _ => true,
    }
}

/// Whether a menu item is there now: pausing the clipboard history while it's kept, resuming it while it's paused, and
/// neither while it's off.
pub fn item_shown(app: &AppHandle, action: &str) -> bool {
    let Some(l) = app.try_state::<Live>() else { return true };
    let (on, paused) = (l.clips.load(Ordering::Relaxed), l.clips_until.load(Ordering::Relaxed) != 0);
    match action {
        A_CLIPS_15 | A_CLIPS_60 | A_CLIPS_PAUSE => on && !paused,
        A_CLIPS_RESUME => on && paused,
        _ => true,
    }
}

/// The label of an item that says how things are; none: its own.
pub fn item_label(app: &AppHandle, action: &str) -> Option<String> {
    if action != A_CLIPS_RESUME {
        return None;
    }
    let until = app.try_state::<Live>()?.clips_until.load(Ordering::Relaxed);
    (until > 0).then(|| format!("Resume Clipboard (Paused Until {})", crate::clipboard::clock(until)))
}

fn post(app: &AppHandle, path: &'static str, body: Value) {
    let app = app.clone();
    std::thread::spawn(move || {
        match P::Api::local().map_err(|e| e.to_string()).and_then(|api| api.post(path, &body)) {
            Ok(_) => log::info!("Fusion {path}: done"),
            Err(e) => {
                log::warn!("Fusion {path}: {e}");
                notify("Fusion", &format!("That didn't work: {e}"));
            }
        }
        poll(&app);
    });
}

/// Keep the menu's items and the icon's tooltip in step with Fusion (every five seconds, and after each action).
pub fn watch(app: &AppHandle) {
    app.manage(Live::default());
    // a debug build can open Quick Search at start (end-to-end checks, where no keys can be pressed)
    if cfg!(debug_assertions) && std::env::var_os("PYTTS_QUICK_AT_START").is_some() {
        let a = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(8));
            open_quick(&a);
        });
    }
    let app = app.clone();
    std::thread::spawn(move || loop {
        poll(&app);
        std::thread::sleep(Duration::from_secs(5));
    });
}

fn poll(app: &AppHandle) {
    let Some(live) = app.try_state::<Live>() else { return };
    let api = P::Api::local().ok();
    if let Some(api) = api.as_ref() {
        popups(app, &live, api);
    }
    let paused = api.as_ref().and_then(|a| a.get("/api/pause").ok()).map(|v| v["here"]["paused"]["paused"].as_bool().unwrap_or(false));
    let limited = api.as_ref().and_then(|a| a.get("/api/workers").ok()).map(|v| !v["limit"].is_null());
    let recording = api.as_ref().and_then(|a| a.get("/api/recorder").ok()).is_some_and(|v| v["state"].as_str().is_some_and(|s| s != "off"));
    // a task being shown to Fusion (what's pressed and typed): said as plainly as a recording
    let task = api.as_ref().and_then(|a| a.get("/api/routines/record").ok()).is_some_and(|v| v["state"].as_str() == Some("on"));
    let known = paused.is_some() && limited.is_some();
    let (paused, limited) = (paused.unwrap_or(false), limited.unwrap_or(false));
    // every one is looked at and kept (no short cut), and any that differs counts
    let now = [(&live.known, known), (&live.paused, paused), (&live.limited, limited), (&live.recording, recording), (&live.task, task)];
    // (from its settings' file: the same whether Fusion answers or not)
    let rules = desktop_core::clips::Rules::read(&P::home());
    let clips_paused = rules.on && rules.paused(desktop_core::clips::now());
    let until = if clips_paused { rules.until } else { 0 };
    let clips = keep([(&live.clips, rules.on)]) | (live.clips_until.swap(until, Ordering::Relaxed) != until);
    let changed = keep(now) | clips;
    if !changed {
        return;
    }
    let tip = match (known, paused, limited) {
        _ if recording => "Fusion: recording".to_string(),
        _ if task => "Fusion: recording what you press and type".to_string(),
        (false, _, _) => "Fusion: not answering".to_string(),
        (true, true, _) => "Fusion: paused".to_string(),
        (true, false, true) => "Fusion: one file at a time".to_string(),
        _ if clips_paused => "Fusion: clipboard history paused".to_string(),
        _ => "Fusion".to_string(),
    };
    #[cfg(feature = "tray-menu")]
    {
        crate::tray::apply(app, &crate::load_settings(app).config);
        if let Some(t) = app.tray_by_id("main") {
            // (words beside the icon, where the system shows them: a recording is never out of sight)
            let _ = t.set_title((recording || task).then_some("Recording"));
            let _ = t.set_tooltip(Some(&tip));
        }
    }
    let _ = tip;
}

/// Keeps each value, and says whether any of them is new.
fn keep<const N: usize>(now: [(&AtomicBool, bool); N]) -> bool {
    now.into_iter().filter(|(was, is)| was.swap(*is, Ordering::Relaxed) != *is).count() > 0
}

/// The pop-ups Fusion has had since the last look, as the system's notifications (none of the ones from before this
/// app started; none while the window is in front, where the page shows them).
fn popups(app: &AppHandle, live: &Live, api: &P::Api) {
    let after = live.popup_seq.load(Ordering::Relaxed);
    let Ok(v) = api.get(&format!("/api/notifications/popups?after={after}&desktop=1")) else { return };
    let seq = v["seq"].as_i64().unwrap_or(after);
    let first = !live.popups_known.swap(true, Ordering::Relaxed);
    live.popup_seq.store(seq.max(after), Ordering::Relaxed);
    if first || window_in_front(app) {
        return;
    }
    for item in v["items"].as_array().into_iter().flatten() {
        let title = item["title"].as_str().unwrap_or("Fusion");
        let body = item["body"].as_str().unwrap_or("");
        match approval_of(item) {
            Some(id) => ask(title, body, id),
            None => notify(title, body),
        }
    }
}

/// The request an approval's pop-up is about: its link is `/approvals?id=<number>`.
fn approval_of(item: &Value) -> Option<i64> {
    if item["kind"].as_str() != Some("approval") {
        return None;
    }
    item["link"].as_str()?.strip_prefix("/approvals?id=")?.parse().ok()
}

/// An approval's pop-up with Approve and Reject on it, answered without opening Fusion. Each system's own way to ask:
/// a Linux desktop's notification with buttons, macOS's alert that waits a minute and never takes the keyboard's
/// words as a yes (Later is its default), a plain notification on Windows and where neither is there: the request
/// stays on the Approvals page until it's answered.
fn ask(title: &str, body: &str, id: i64) {
    if cfg!(windows) {
        notify(title, body);
        return;
    }
    let (title, body) = (title.to_string(), body.to_string());
    std::thread::spawn(move || {
        let Some(yes) = asked(&title, &body) else { return };
        let done = P::Api::local()
            .map_err(|e| e.to_string())
            .and_then(|api| api.post(&format!("/api/approvals/{id}/answer"), &json!({"approve": yes, "via": "notification"})));
        if let Err(e) = done {
            notify("Your answer wasn't recorded", &e);
        }
    });
}

/// What was pressed (None: neither).
fn asked(title: &str, body: &str) -> Option<bool> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let pressed = |out: std::io::Result<std::process::Output>| -> Option<String> {
        out.ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    #[cfg(target_os = "linux")]
    let said = pressed(
        std::process::Command::new("notify-send")
            .args(["--app-name=Fusion", "--wait", "--action=approve=Approve", "--action=reject=Reject", "--", title, body])
            .output(),
    );
    #[cfg(target_os = "macos")]
    let said = pressed(
        std::process::Command::new("osascript")
            .args([
                "-e",
                "on run argv",
                "-e",
                "set a to display alert (item 1 of argv) message (item 2 of argv) buttons {\"Reject\", \"Approve\", \"Later\"} default button \"Later\" giving up after 60",
                "-e",
                "if gave up of a then return \"\"",
                "-e",
                "return button returned of a",
                "-e",
                "end run",
                "--",
                title,
                body,
            ])
            .output(),
    );
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let said: Option<String> = None;
    if said.is_none() {
        // (a desktop whose notify-send has no buttons, or none at all)
        notify(title, body);
    }
    answer_of(said.as_deref().unwrap_or(""))
}

fn answer_of(pressed: &str) -> Option<bool> {
    match pressed.to_ascii_lowercase().as_str() {
        "approve" => Some(true),
        "reject" => Some(false),
        _ => None,
    }
}

/// The app's window is shown, in front and not minimized.
fn window_in_front(app: &AppHandle) -> bool {
    app.webview_windows()
        .values()
        .any(|w| w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false) && !w.is_minimized().unwrap_or(false))
}

/// Recordings picked in the system's file dialog go first in Fusion's queue.
fn add_files(app: &AppHandle) {
    let _ = app;
    std::thread::spawn(move || {
        let files = match pick_files() {
            Ok(f) => f,
            Err(e) => {
                log::warn!("add file: {e}");
                notify("Fusion", &e);
                return;
            }
        };
        if files.is_empty() {
            return; // cancelled
        }
        match P::Api::local()
            .map_err(|e| e.to_string())
            .and_then(|api| api.post("/api/watch/add", &json!({"files": files, "by": "menu bar"})))
        {
            Ok(v) => {
                let n = v["added"].as_u64().unwrap_or(0);
                let when = if v["paused"].as_bool().unwrap_or(false) { "after Resume" } else { "next" };
                notify("Fusion", &format!("{n} recording{} to transcribe {when}", if n == 1 { "" } else { "s" }));
            }
            Err(e) => notify("Fusion", &format!("Couldn't add them: {e}")),
        }
    });
}

/// The system's dialog for picking files (macOS: AppleScript's; Linux: zenity or kdialog; Windows: PowerShell's).
fn pick_files() -> Result<Vec<String>, String> {
    #[cfg(not(windows))]
    use std::process::Command;
    #[cfg(target_os = "macos")]
    let out = Command::new("osascript")
        .args([
            "-e",
            "set out to \"\"",
            "-e",
            "repeat with f in (choose file with prompt \"Recordings for Fusion to transcribe\" with multiple selections allowed)",
            "-e",
            "set out to out & POSIX path of f & linefeed",
            "-e",
            "end repeat",
            "-e",
            "return out",
        ])
        .output();
    #[cfg(target_os = "linux")]
    let out = Command::new("zenity")
        .args(["--file-selection", "--multiple", "--separator=\n", "--title=Recordings for Fusion to transcribe"])
        .output()
        .or_else(|_| Command::new("kdialog").args(["--getopenfilename", "--multiple", "--separate-output", "."]).output());
    #[cfg(windows)]
    let out = P::quiet("powershell")
        .args([
            "-NoProfile",
            "-Command",
            "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; \
             $d.Multiselect = $true; $d.Title = 'Recordings for Fusion to transcribe'; \
             if ($d.ShowDialog() -eq 'OK') { $d.FileNames -join \"`n\" }",
        ])
        .output();
    let out = out.map_err(|e| format!("no file dialog here ({e})"))?;
    if !out.status.success() {
        return Ok(Vec::new()); // cancelled
    }
    Ok(String::from_utf8_lossy(&out.stdout).lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect())
}

/// A notification: macOS's Notification Centre, a Linux desktop's (notify-send), Windows' toasts; the log
/// either way. The words go to the system as arguments or environment, never as code.
fn notify(title: &str, text: &str) {
    log::info!("{title}: {text}");
    #[cfg(target_os = "macos")]
    {
        let q = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let _ = std::process::Command::new("osascript")
            .args(["-e", &format!("display notification \"{}\" with title \"{}\"", q(text), q(title))])
            .spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("notify-send").args(["--app-name=Fusion", "--", title, text]).spawn();
    }
    #[cfg(windows)]
    {
        let script = "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null; \
            $t = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02); \
            $x = $t.GetElementsByTagName('text'); \
            $x.Item(0).AppendChild($t.CreateTextNode($env:PYTTS_NOTE_TITLE)) > $null; \
            $x.Item(1).AppendChild($t.CreateTextNode($env:PYTTS_NOTE_TEXT)) > $null; \
            [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Fusion').Show([Windows.UI.Notifications.ToastNotification]::new($t))";
        let _ = P::quiet("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", script])
            .env("PYTTS_NOTE_TITLE", title)
            .env("PYTTS_NOTE_TEXT", text)
            .spawn();
    }
}

// --------------------------------------------------------------------------- the menu bar instead of the Dock

/// With `minimizeToMenuBar` on (and the menu bar icon), the window hides into the menu bar: macOS takes the Dock
/// icon away until it's shown again. Returns whether it did.
pub fn into_menu_bar(app: &AppHandle, w: &tauri::Window) -> bool {
    let cfg = crate::wrapper::effective(app);
    if !(cfg.menu_bar_icon && cfg.minimize_to_menu_bar) {
        return false;
    }
    let _ = w.unminimize();
    let _ = w.hide();
    if let Some(l) = app.try_state::<Live>() {
        l.in_menu_bar.store(true, Ordering::Relaxed);
    }
    #[cfg(target_os = "macos")]
    let _ = app.set_dock_visibility(false);
    true
}

/// The window is shown again: the Dock icon too (unless the app lives in the menu bar only).
pub fn out_of_menu_bar(app: &AppHandle) {
    let Some(l) = app.try_state::<Live>() else { return };
    if l.in_menu_bar.swap(false, Ordering::Relaxed) {
        #[cfg(target_os = "macos")]
        {
            let cfg = crate::wrapper::effective(app);
            let _ = app.set_dock_visibility(cfg.dock_icon);
        }
    }
}

// --------------------------------------------------------------------------- Quick Search

/// The app Quick Search was opened from (its process id).
static CAME_FROM: AtomicI32 = AtomicI32::new(0);

/// Quick Search stays while you're in System Settings turning Spotlight's shortcut off, its steps in view.
static STAYS: AtomicBool = AtomicBool::new(false);
/// When Quick Search last hid because it lost the focus.
static LEFT: Mutex<Option<Instant>> = Mutex::new(None);

/// The global shortcut: opens Quick Search, or closes it again when it's in front.
pub fn toggle_quick(app: &AppHandle) {
    let a = app.clone();
    let _ = app.run_on_main_thread(move || {
        let open = a.get_webview_window(QUICK).is_some_and(|w| w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false));
        // (Linux takes the focus from the window as the keys go down, so it has hidden itself by now)
        let just =
            LEFT.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take().is_some_and(|t| t.elapsed() < Duration::from_millis(300));
        if open {
            leave_quick(&a);
        } else if !just {
            open_quick(&a);
        }
    });
}

/// Closes Quick Search and goes back to the app it was opened from.
fn leave_quick(app: &AppHandle) {
    STAYS.store(false, Ordering::Relaxed);
    if let Some(q) = app.get_webview_window(QUICK) {
        let _ = q.hide();
    }
    crate::clipboard::back_to(CAME_FROM.load(Ordering::Relaxed));
}

/// Open Quick Search (made the first time, then shown and hidden): it hides again when it loses the focus.
pub fn open_quick(app: &AppHandle) {
    open_quick_at(app, "quick-open");
}

/// Quick Search with its keys in view: Search Shortcut… in the menu.
pub fn open_quick_keys(app: &AppHandle) {
    open_quick_at(app, "quick-keys");
}

fn open_quick_at(app: &AppHandle, what: &'static str) {
    let a = app.clone();
    let _ = app.run_on_main_thread(move || {
        // where what's picked goes: the app in front now (0: none)
        CAME_FROM.store(crate::clipboard::front().unwrap_or(0), Ordering::Relaxed);
        STAYS.store(false, Ordering::Relaxed);
        #[cfg(feature = "tray-menu")]
        crate::hotkeys::look_again(&a);
        let w = match a.get_webview_window(QUICK) {
            Some(w) => w,
            None => match quick_window(&a, what) {
                Ok(w) => w,
                Err(e) => {
                    log::warn!("quick search: {e}");
                    return;
                }
            },
        };
        on_this_screen(&a, &w);
        let _ = w.show();
        let _ = w.set_focus();
        #[cfg(target_os = "linux")]
        focus_once_shown(w);
        let _ = a.emit_to(QUICK, what, ());
    });
}

/// Linux shows a window a moment after it's asked to, and a window that isn't there yet can't be given the keyboard:
/// the asking is done again until it has it (half a second at most).
#[cfg(target_os = "linux")]
fn focus_once_shown(w: tauri::WebviewWindow) {
    std::thread::spawn(move || {
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(50));
            if w.is_focused().unwrap_or(true) {
                return;
            }
            let _ = w.set_focus();
        }
    });
}

fn quick_window(app: &AppHandle, what: &str) -> tauri::Result<tauri::WebviewWindow> {
    // (a page that's only being made doesn't hear events yet)
    let page = if what == "quick-keys" { "quick.html#keys" } else { "quick.html" };
    let w = WebviewWindowBuilder::new(app, QUICK, WebviewUrl::App(page.into()))
        .title("Search Fusion")
        .inner_size(QUICK_SIZE.0, QUICK_SIZE.1)
        .decorations(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .resizable(false)
        .visible(false)
        .center()
        .build()?;
    #[cfg(not(target_os = "macos"))]
    let _ = w.remove_menu(); // Windows, Linux: the app menu isn't Quick Search's
    let h = w.clone();
    w.on_window_event(move |e| {
        if matches!(e, tauri::WindowEvent::Focused(false)) && !STAYS.load(Ordering::Relaxed) {
            let _ = h.hide();
            *LEFT.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Instant::now());
        }
    });
    Ok(w)
}

/// Quick Search's size, in points.
const QUICK_SIZE: (f64, f64) = (680.0, 460.0);

/// On the screen the pointer is on, in the middle and a third of the free height down.
fn on_this_screen(app: &AppHandle, w: &tauri::WebviewWindow) {
    let here = app.cursor_position().ok().and_then(|p| app.monitor_from_point(p.x, p.y).ok().flatten());
    let Some(m) = here.or_else(|| app.primary_monitor().ok().flatten()) else {
        let _ = w.center();
        return;
    };
    let (at, size, scale) = (m.position(), m.size(), m.scale_factor());
    let x = f64::from(at.x) + (f64::from(size.width) - QUICK_SIZE.0 * scale).max(0.0) / 2.0;
    let y = f64::from(at.y) + (f64::from(size.height) - QUICK_SIZE.1 * scale).max(0.0) / 3.0;
    let _ = w.set_position(tauri::PhysicalPosition::new(x.round() as i32, y.round() as i32));
}

/// macOS let the chosen keys go: Quick Search says so where it's open, a notice where it isn't.
#[cfg(feature = "tray-menu")]
pub fn quick_keys_changed(app: &AppHandle) {
    if app.get_webview_window(QUICK).is_some_and(|w| w.is_visible().unwrap_or(false)) {
        let _ = app.emit_to(QUICK, "quick-keys", ());
    } else if let Some(k) = crate::hotkeys::state()["works"].as_str() {
        notify("Fusion", &format!("{k} opens Quick Search now."));
    }
}

/// Quick Search's search, the same one as ⌘K in the app (`GET /api/spotlight`): `part` is `names` (at once: pages,
/// people, things to do, your dictionary, what you copied), `words` or `files` (what's in the files, by its words and
/// then by meaning too), or `lines` (lines of the archive to put in, `GET /api/dictionary/archive`). `today` is the
/// day here, as `2026-12-31`.
#[tauri::command]
pub async fn fusion_quick_find(q: String, part: String, today: String) -> Result<Value, String> {
    let (q, today) = (P::query(q.trim()), P::query(&today));
    let path = match part.as_str() {
        "lines" => format!("/api/dictionary/archive?q={q}&limit=4"),
        "words" => format!("/api/spotlight?q={q}&part=files&by=words&who=quick"),
        "files" => format!("/api/spotlight?q={q}&part=files&who=quick"),
        _ => format!("/api/spotlight?q={q}&today={today}"),
    };
    let asked = std::thread::spawn(move || P::Api::local().map_err(|e| e.to_string())?.get(&path));
    asked.join().unwrap_or_else(|_| Err("The search stopped. Type again.".into()))
}

/// Shows a page of Fusion in its window (`/file/12?t=30`), or does what an address beginning `!` names there (`text`:
/// what the assistant is given), Quick Search hidden.
fn go(app: &AppHandle, to: &str, text: &str) -> Result<(), String> {
    if !to.starts_with(['/', '!']) || to.starts_with("//") {
        return Err("That isn't a page of Fusion.".into());
    }
    if let Some(q) = app.get_webview_window(QUICK) {
        let _ = q.hide();
    }
    out_of_menu_bar(app);
    let w = app.get_webview_window(desktop_core::wrapper::LABEL).ok_or("Fusion's window isn't open yet")?;
    // as the app's own box does it (no reload); the address itself when the app isn't on the page yet
    let js = format!(
        "(function(u,t){{if(window.fusionDo)window.fusionDo(u,t);else if(u[0]==='/')location.assign(u);}})({},{})",
        Value::String(to.to_string()),
        Value::String(text.to_string())
    );
    w.eval(&js).map_err(|e| e.to_string())?;
    let _ = w.unminimize();
    let _ = w.show();
    let _ = w.set_focus();
    Ok(())
}

/// Open what was picked in Fusion's window, or do it there.
#[tauri::command]
pub fn fusion_quick_go(app: AppHandle, to: String, text: Option<String>) -> Result<(), String> {
    go(&app, &to, &text.unwrap_or_default())
}

/// All of a clip: its type and bytes.
fn clip(id: &str) -> Result<(String, Vec<u8>), String> {
    P::Api::local().map_err(|e| e.to_string())?.get_bytes(&format!("/api/clips/{}/content", P::query(id)))
}

/// Put what was picked into the app Quick Search was opened from: `kind` is `entry` or `clip` (with its `id`, a use
/// counted) or `line`; `text` is what's inserted, but for a clip, whose own content is.
#[tauri::command]
pub async fn fusion_quick_insert(app: AppHandle, kind: String, id: String, text: String) -> Result<Value, String> {
    use crate::clipboard::{insert, Inserted, What};
    let what = if kind == "clip" {
        let (mime, bytes) = clip(&id)?;
        if mime.starts_with("image/") {
            What::Picture { mime, bytes }
        } else {
            What::Text(String::from_utf8_lossy(&bytes).into_owned())
        }
    } else {
        What::Text(text)
    };
    let used = match kind.as_str() {
        "entry" => Some(format!("/api/dictionary/{}/used", P::query(&id))),
        "clip" => Some(format!("/api/clips/{}/used", P::query(&id))),
        _ => None,
    };
    if let Some(path) = used {
        std::thread::spawn(move || P::Api::local().ok().map(|a| a.post(&path, &json!({}))));
    }
    if cfg!(target_os = "macos") {
        if let Some(q) = app.get_webview_window(QUICK) {
            let _ = q.hide();
        }
    }
    let from = CAME_FROM.load(Ordering::Relaxed);
    let did = insert(&what, (from != 0).then_some(from));
    if did == Inserted::Ready {
        let how = if crate::clipboard::accessible(false) {
            "Fusion didn't know which app to put it in."
        } else {
            "To let Fusion insert it for you, turn on Fusion in System Settings \u{203a} Privacy & Security \u{203a} Accessibility."
        };
        notify("Copied. Press \u{2318}V to insert it", how);
    }
    let text = match (did, what) {
        (Inserted::Copy, What::Text(t)) => Value::String(t),
        _ => Value::Null,
    };
    Ok(json!({ "did": did, "text": text }))
}

/// Keep a clip or a line of the archive as a snippet in the dictionary; true: it's new there.
#[tauri::command]
pub async fn fusion_quick_keep(kind: String, id: String, text: String) -> Result<bool, String> {
    let text = if kind == "clip" { String::from_utf8(clip(&id)?.1).map_err(|_| "Only text can be a snippet.")? } else { text };
    let api = P::Api::local().map_err(|e| e.to_string())?;
    let v = api.post("/api/dictionary", &json!({"kind": "snippet", "text": text}))?;
    Ok(v["new"].as_bool().unwrap_or(false))
}

/// Hide Quick Search (Escape), and go back to the app it was opened from, or `stay` in the one in front now.
#[tauri::command]
pub fn fusion_quick_hide(app: AppHandle, stay: Option<bool>) {
    if stay == Some(true) {
        CAME_FROM.store(0, Ordering::Relaxed); // (you're in another app by now)
    }
    leave_quick(&app);
}

/// Quick Search's keys ([`crate::hotkeys::state`]), after new ones when `keys` is given: checked, bound, and saved in
/// Preferences.
#[cfg(feature = "tray-menu")]
#[tauri::command]
pub fn fusion_quick_shortcut(app: AppHandle, keys: Option<String>) -> Result<Value, String> {
    if let Some(k) = keys {
        crate::wrapper::wrapper_set(app.clone(), json!({"quickShortcut": k.trim()})).map_err(|e| e.to_string())?;
    } else {
        crate::hotkeys::look_again(&app);
    }
    if crate::hotkeys::state()["waiting"].is_null() {
        STAYS.store(false, Ordering::Relaxed);
    }
    Ok(crate::hotkeys::state())
}

/// New keys are being pressed (`on`), so the ones in force must not close Quick Search; or no longer.
#[cfg(feature = "tray-menu")]
#[tauri::command]
pub fn fusion_quick_listen(app: AppHandle, on: bool) {
    crate::hotkeys::rest(&app, on);
}

/// Opens the Mac's keyboard settings; Quick Search moves to the corner and stays, with the steps.
#[cfg(feature = "tray-menu")]
#[tauri::command]
pub fn fusion_quick_system(app: AppHandle) -> Result<(), String> {
    crate::hotkeys::open_settings()?;
    STAYS.store(true, Ordering::Relaxed);
    if let Some(w) = app.get_webview_window(QUICK) {
        if let Ok(Some(m)) = w.current_monitor() {
            let gap = (40.0 * m.scale_factor()) as i32;
            let _ = w.set_position(tauri::PhysicalPosition::new(m.position().x + gap, m.position().y + gap));
        }
    }
    Ok(())
}
