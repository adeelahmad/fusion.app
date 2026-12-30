//! The global shortcut that opens Quick Search (`quickShortcut`): Option+Space unless changed, Cmd+Space in
//! Spotlight's place, or any other keys.
//!
//! macOS keeps Cmd+Space for Spotlight until that's turned off in System Settings, and an app can't do it for you
//! ([`desktop_core::hotkeys`] says who has which keys). Chosen while it's taken, the usual keys go on opening Quick
//! Search, and Fusion takes the new ones as soon as macOS lets them go ([`look_again`], every two seconds for a
//! while, and each time Quick Search opens or shows its keys).
//!
//! Everything here is for the main thread (as commands that aren't `async` are): the plugin registers keys there.

use desktop_core::hotkeys::{holder, said, USUAL};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

#[derive(Default)]
struct Keys {
    /// The keys chosen (empty: none).
    want: String,
    /// The keys registered now.
    bound: Option<String>,
    /// What macOS uses the chosen keys for, while it does.
    waiting: Option<&'static str>,
    /// Why there are none, when there should be.
    problem: Option<String>,
}

static KEYS: Mutex<Keys> = Mutex::new(Keys { want: String::new(), bound: None, waiting: None, problem: None });
static WATCHED: AtomicBool = AtomicBool::new(false);

fn keys() -> MutexGuard<'static, Keys> {
    KEYS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `keys` in the words on this computer's keyboard.
fn name(keys: &str) -> String {
    said(keys, std::env::consts::OS)
}

/// What macOS itself uses `keys` for.
#[cfg(target_os = "macos")]
fn held(keys: &str) -> Option<&'static str> {
    holder(&table(), keys)
}

#[cfg(not(target_os = "macos"))]
fn held(_keys: &str) -> Option<&'static str> {
    let _ = holder;
    None
}

/// macOS's own shortcuts, as they are now.
#[cfg(target_os = "macos")]
fn table() -> Value {
    use objc2::AnyThread;
    use objc2_foundation::{NSJSONSerialization, NSJSONWritingOptions, NSString, NSUserDefaults};
    let there = NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&NSString::from_str("com.apple.symbolichotkeys")))
        .and_then(|d| d.dictionaryForKey(&NSString::from_str("AppleSymbolicHotKeys")));
    let Some(t) = there else { return Value::Null };
    // SAFETY: a dictionary out of the preferences; what JSON can't write is refused here instead of raising below.
    if !unsafe { NSJSONSerialization::isValidJSONObject(&t) } {
        return Value::Null;
    }
    // SAFETY: checked just above.
    let bytes = unsafe { NSJSONSerialization::dataWithJSONObject_options_error(&t, NSJSONWritingOptions::empty()) };
    bytes.ok().and_then(|b| serde_json::from_slice(&b.to_vec()).ok()).unwrap_or(Value::Null)
}

/// Registers `to` (none: no keys) in place of the keys registered now, which stay when `to` can't be had.
fn put(app: &AppHandle, k: &mut Keys, to: Option<&str>) -> Result<(), String> {
    if k.bound.as_deref() == to {
        return Ok(());
    }
    let gs = app.global_shortcut();
    if let Some(new) = to {
        gs.on_shortcut(new, |app, _, e| {
            if e.state == ShortcutState::Pressed {
                crate::fusion::toggle_quick(app);
            }
        })
        .map_err(|e| {
            log::warn!("quick search on {new}: {e}");
            format!("{} can't be used: another app or the system has it. Choose other keys.", name(new))
        })?;
        log::info!("quick search on {new}");
    }
    if let Some(old) = std::mem::replace(&mut k.bound, to.map(String::from)) {
        let _ = gs.unregister(old.as_str());
    }
    Ok(())
}

/// Opens Quick Search with `keys` from now on (empty: with none). An error: they can't be had, and nothing changed.
pub fn bind(app: &AppHandle, keys: &str) -> Result<(), String> {
    let (want, mut k) = (keys.trim(), self::keys());
    let waiting = held(want);
    let to = if waiting.is_some() { USUAL } else { want };
    put(app, &mut k, (!to.is_empty() && held(to).is_none()).then_some(to))?;
    *k = Keys { want: want.into(), bound: k.bound.take(), waiting, problem: None };
    drop(k);
    if waiting.is_some() {
        watch(app);
    }
    Ok(())
}

/// The keys at the start of the app: ones that can't be had are said in Quick Search.
pub fn start(app: &AppHandle, keys: &str) {
    if let Err(e) = bind(app, keys) {
        let mut k = self::keys();
        k.want = keys.trim().into();
        k.problem = Some(e);
    }
}

/// Takes the keys chosen once macOS has let them go; true when it just did.
pub fn look_again(app: &AppHandle) -> bool {
    let want = {
        let k = keys();
        if k.waiting.is_none() || held(&k.want).is_some() {
            return false;
        }
        k.want.clone()
    };
    match bind(app, &want) {
        Ok(()) => true,
        Err(e) => {
            let mut k = keys();
            k.waiting = None;
            k.problem = Some(e);
            false
        }
    }
}

/// Looks every two seconds, for ten minutes, whether the keys are free.
fn watch(app: &AppHandle) {
    if WATCHED.swap(true, Ordering::Relaxed) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        for _ in 0..300 {
            std::thread::sleep(Duration::from_secs(2));
            let a = app.clone();
            let _ = app.run_on_main_thread(move || {
                if look_again(&a) {
                    crate::fusion::quick_keys_changed(&a);
                }
            });
            if keys().waiting.is_none() {
                break;
            }
        }
        WATCHED.store(false, Ordering::Relaxed);
    });
}

/// While new keys are being pressed in Quick Search, the ones in force do nothing.
pub fn rest(app: &AppHandle, resting: bool) {
    let mut k = keys();
    if resting {
        let _ = put(app, &mut k, None);
    } else if k.bound.is_none() {
        let want = k.want.clone();
        drop(k);
        start(app, &want);
    }
}

/// What to show about the keys: `keys` as saved, `said` as on the keyboard, `works` the ones that open Quick Search
/// now, `waiting` what macOS uses the chosen ones for, `problem` why they don't work.
pub fn state() -> Value {
    let k = keys();
    json!({
        "keys": k.want,
        "said": name(&k.want),
        "works": k.bound.as_deref().map(name),
        "waiting": k.waiting,
        "problem": k.problem,
        "os": std::env::consts::OS,
    })
}

/// After a change in Preferences: what is still to do, if anything.
pub fn left_to_do() -> Option<String> {
    let k = keys();
    let who = k.waiting?;
    Some(format!("macOS still uses {} for {who}. Fusion › Search Shortcut… shows how to turn that off.", name(&k.want)))
}

/// Opens the computer's keyboard settings, where Spotlight's shortcut is turned off.
#[cfg(target_os = "macos")]
pub fn open_settings() -> Result<(), String> {
    let url = "x-apple.systempreferences:com.apple.Keyboard-Settings.extension?Shortcuts";
    std::process::Command::new("open").arg(url).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Only a Mac has keys to give up.
#[cfg(not(target_os = "macos"))]
pub fn open_settings() -> Result<(), String> {
    Err("Open your computer's keyboard settings.".into())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn this_macs_own_shortcuts_can_be_read() {
        // whatever it says, reading must not raise; a table that's there has entries by number
        let t = super::table();
        assert!(t.is_null() || t.as_object().is_some_and(|o| o.keys().all(|k| k.parse::<u32>().is_ok())));
    }
}
