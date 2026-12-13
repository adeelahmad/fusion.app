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
//!   window says so and how to fix it.
//! - [`stop`] (on exit): the `fusion serve` this app started stops with it; one that was running
//!   before is left alone.
//!
//! Closing the small window quits the app (there's nothing else to show).
//!
//! The menu bar icon (right click) also runs Fusion: Pause Workers, Resume Workers, Limit Workers to 1, Limit to
//! Configured, Add File…, Search… ([`tray_action`]), each enabled as Fusion's state allows ([`item_enabled`], kept
//! up to date by [`watch`]). Search… and the global shortcut (`quickShortcut`, Alt+Space unless changed) open
//! Quick Search ([`open_quick`]: `quick.html`, a small window that searches the transcripts and opens one in the
//! main window). With `minimizeToMenuBar` on, minimizing or closing the window puts the app in the menu bar
//! ([`into_menu_bar`]; macOS: the Dock icon goes until it's shown again).
//!
//! Pop-ups: Fusion's notifications that you set to pop up (Settings › Notifications) are shown as the system's
//! own ([`popups`], with the same five-second look), unless the window is in front: the page shows them then.
//! While this app takes them, the browser leaves them to it.

use desktop_core::fusion as P;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

/// The menu bar's Fusion actions.
pub const A_PAUSE: &str = "pytts_pause";
pub const A_RESUME: &str = "pytts_resume";
pub const A_LIMIT_ONE: &str = "pytts_limit_one";
pub const A_LIMIT_CONFIGURED: &str = "pytts_limit_configured";
pub const A_ADD: &str = "pytts_add_file";
pub const A_SEARCH: &str = "pytts_search";
/// Their labels, in the menu's order.
pub const ACTIONS: [(&str, &str); 6] = [
    (A_PAUSE, "Pause Workers"),
    (A_RESUME, "Resume Workers"),
    (A_LIMIT_ONE, "Limit Workers to 1"),
    (A_LIMIT_CONFIGURED, "Limit to Configured"),
    (A_ADD, "Add File\u{2026}"),
    (A_SEARCH, "Search\u{2026}"),
];
/// The menu bar menu's Fusion part (`wrapper::presence::tray_settings`).
pub const TRAY_ITEMS: [&str; 6] = [A_PAUSE, A_RESUME, A_LIMIT_ONE, A_LIMIT_CONFIGURED, A_ADD, A_SEARCH];
/// Fusion's Settings page, opened in the web app's window by the app menu's Settings… (Cmd+, on a Mac,
/// Ctrl+, elsewhere): the web app's router follows `popstate`, so the page changes without a reload.
pub const SETTINGS_SCRIPT: &str = "if (location.pathname !== '/settings') { history.pushState(null, '', '/settings'); \
     dispatchEvent(new PopStateEvent('popstate')); }";
/// Quick Search's window.
pub const QUICK: &str = "quick";

/// What Fusion said last: paused, workers limited (`known`: it answered).
#[derive(Default)]
pub struct Live {
    known: AtomicBool,
    paused: AtomicBool,
    limited: AtomicBool,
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
    if P::answers(P::PORT) && P::answers(P::API_PORT) {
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
    let ended = || {
        app.try_state::<Started>()
            .is_some_and(|s| s.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_mut().is_some_and(|c| !c.running()))
    };
    if !P::wait_until_up(&[P::PORT, P::API_PORT], Duration::from_secs(120), ended) {
        let why = if ended() { "it stopped as it started" } else { "it didn't answer within two minutes" };
        log::error!("Fusion: {why}");
        show(&small, "failed", &format!("{why}: see {}", logs.join(P::LOG).display()));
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
        A_ADD => add_files(app),
        A_SEARCH => open_quick(app),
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
        _ => true,
    }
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
    let known = paused.is_some() && limited.is_some();
    let (paused, limited) = (paused.unwrap_or(false), limited.unwrap_or(false));
    let changed = live.known.swap(known, Ordering::Relaxed)
        != known | (live.paused.swap(paused, Ordering::Relaxed) != paused) | (live.limited.swap(limited, Ordering::Relaxed) != limited);
    if !changed {
        return;
    }
    let tip = match (known, paused, limited) {
        (false, _, _) => "Fusion: not answering".to_string(),
        (true, true, _) => "Fusion: paused".to_string(),
        (true, false, true) => "Fusion: one file at a time".to_string(),
        _ => "Fusion".to_string(),
    };
    #[cfg(feature = "tray-menu")]
    {
        crate::tray::apply(app, &crate::load_settings(app).config);
        if let Some(t) = app.tray_by_id("main") {
            let _ = t.set_tooltip(Some(&tip));
        }
    }
    let _ = tip;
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
        notify(title, item["body"].as_str().unwrap_or(""));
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
    let out = Command::new("powershell")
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
        let _ = std::process::Command::new("powershell")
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

/// Open Quick Search (made the first time, then shown and hidden): it hides again when it loses the focus.
pub fn open_quick(app: &AppHandle) {
    let a = app.clone();
    let _ = app.run_on_main_thread(move || {
        let w = match a.get_webview_window(QUICK) {
            Some(w) => w,
            None => match WebviewWindowBuilder::new(&a, QUICK, WebviewUrl::App("quick.html".into()))
                .title("Search Fusion")
                .inner_size(680.0, 460.0)
                .decorations(false)
                .always_on_top(true)
                .skip_taskbar(true)
                .resizable(false)
                .visible(false)
                .center()
                .build()
            {
                Ok(w) => {
                    #[cfg(not(target_os = "macos"))]
                    let _ = w.remove_menu(); // Windows, Linux: the app menu isn't Quick Search's
                    let h = w.clone();
                    w.on_window_event(move |e| {
                        if let tauri::WindowEvent::Focused(false) = e {
                            let _ = h.hide();
                        }
                    });
                    w
                }
                Err(e) => {
                    log::warn!("quick search: {e}");
                    return;
                }
            },
        };
        let _ = w.center();
        let _ = w.show();
        let _ = w.set_focus();
        let _ = a.emit_to(QUICK, "quick-open", ());
    });
}

/// The global shortcut that opens Quick Search (`quickShortcut`); empty: none. Replaces the one bound before.
#[cfg(feature = "tray-menu")]
pub fn bind_quick(app: &AppHandle, keys: &str) -> Result<(), String> {
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
    static BOUND: Mutex<Option<String>> = Mutex::new(None);
    let gs = app.global_shortcut();
    let mut bound = BOUND.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(old) = bound.take() {
        let _ = gs.unregister(old.as_str());
    }
    let keys = keys.trim();
    if keys.is_empty() {
        return Ok(());
    }
    gs.on_shortcut(keys, |app, _, e| {
        if e.state == ShortcutState::Pressed {
            open_quick(app);
        }
    })
    .map_err(|e| format!("{keys}: {e} (another app may be using these keys)"))?;
    *bound = Some(keys.to_string());
    log::info!("quick search on {keys}");
    Ok(())
}

/// Quick Search's search: Fusion's own (the words, and their other spellings when Sonic runs).
#[tauri::command]
pub fn fusion_quick_search(q: String) -> Result<Value, String> {
    let q = q.trim();
    if q.is_empty() {
        return Ok(json!({"results": [], "total": 0}));
    }
    let api = P::Api::local().map_err(|e| e.to_string())?;
    api.get(&format!("/api/search?q={}&per=8", P::query(q)))
}

/// Open a recording (at a time) in Fusion's window, Quick Search hidden.
#[tauri::command]
pub fn fusion_quick_open(app: AppHandle, id: i64, t: Option<f64>) -> Result<(), String> {
    if let Some(q) = app.get_webview_window(QUICK) {
        let _ = q.hide();
    }
    out_of_menu_bar(&app);
    let w = app.get_webview_window(desktop_core::wrapper::LABEL).ok_or("Fusion's window isn't open yet")?;
    let to = format!("/file/{id}{}", t.map(|t| format!("?t={}", t.max(0.0).floor() as i64)).unwrap_or_default());
    // the web app's own router (no reload); the address itself when that isn't there
    let js = format!(
        "(function(u){{try{{history.pushState(null,'',u);dispatchEvent(new PopStateEvent('popstate'));}}catch(e){{location.assign(u);}}}})({})",
        Value::String(to)
    );
    w.eval(&js).map_err(|e| e.to_string())?;
    let _ = w.unminimize();
    let _ = w.show();
    let _ = w.set_focus();
    Ok(())
}

/// Hide Quick Search (Escape).
#[tauri::command]
pub fn fusion_quick_hide(app: AppHandle) {
    if let Some(q) = app.get_webview_window(QUICK) {
        let _ = q.hide();
    }
}

/// Quick Search's shortcut: the one in force, or (keys given) a new one, checked, saved in Preferences and bound.
#[tauri::command]
pub fn fusion_quick_shortcut(app: AppHandle, keys: Option<String>) -> Result<String, String> {
    if let Some(k) = keys {
        crate::wrapper::wrapper_set(app.clone(), json!({"quickShortcut": k.trim()})).map_err(|e| e.to_string())?;
    }
    Ok(crate::wrapper::effective(&app).quick_shortcut)
}
