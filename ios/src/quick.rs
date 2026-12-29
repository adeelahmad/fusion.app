//! What Siri, Shortcuts and the Apple Watch ask (ADR-149), answered here: [`fusion_phone::quick`] with this device's
//! network and folder. `app/Intents.swift` calls the C functions below; `watch.rs` calls [`answer`].
//!
//! Siri waits about 30 seconds, so everything here is over in [`PATIENCE`], whatever the network does.

use std::ffi::{CStr, CString, c_char};
use std::time::{Duration, Instant};

use fusion_phone::client::Client;
use fusion_phone::quick::{File, Quick, Said, With, keep_files, page, run, send_files};
use fusion_phone::store::Secrets;

use crate::platform::{Keychain, NO_FOLDER, Net, fetch_page, folder, kept, new_id, to_main};

/// How long an answer may take.
const PATIENCE: Duration = Duration::from_secs(24);

/// `work` with the owner's Fusion, when this device is paired, and an id for what it adds.
fn with(work: impl FnOnce(&With<'_>) -> Said) -> Said {
    let Some(folder) = folder() else {
        return Said::no(NO_FOLDER);
    };
    let net = Net::until(Instant::now() + PATIENCE);
    let paired = folder.account().zip(Keychain.token());
    let kept = kept();
    let client = paired.as_ref().map(|(a, t)| {
        let c = Client::new(&net, a, t);
        let c = match &kept {
            Some(k) => c.keeping(k),
            None => c,
        };
        (c, a)
    });
    work(&With {
        folder: &folder,
        fusion: client.as_ref().map(|(c, a)| (c, *a)),
        id: new_id(),
    })
}

/// Blocking: never on the main thread.
pub fn answer(q: &Quick) -> Said {
    let said = with(|w| run(q, w));
    // (the widgets and the notices are to show it too)
    if said.ok {
        crate::outside::changed(q);
    }
    said
}

/// Add files that are on this device. All are copied before any is sent, so none is lost to a slow network. Blocking.
pub fn add_files(files: &[File]) -> Said {
    let Some(folder) = folder() else {
        return Said::no(NO_FOLDER);
    };
    match keep_files(&folder, files, &new_id) {
        Ok(kept) => with(|w| send_files(kept, w)),
        Err(why) => Said::no(why),
    }
}

/// Add a web page by its address. Blocking.
pub fn add_page(address: &str) -> Said {
    match fetch_page(address) {
        Ok((address, html)) => with(|w| page(&address, &html, w)),
        Err(why) => Said::no(why),
    }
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
    unsafe { CStr::from_ptr(p) }
        .to_str()
        .ok()
        .map(str::to_string)
}

fn give(said: &Said) -> *mut c_char {
    let text = serde_json::to_string(said).unwrap_or_default();
    // (JSON escapes a zero, so there's none inside)
    CString::new(text).unwrap_or_default().into_raw()
}

/// One question as JSON ([`Quick`]), one answer as JSON ([`Said`]). Blocking: never on the main thread.
///
/// # Safety
/// `question` is null or a C string. The answer goes back to [`fusion_free`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fusion_quick(question: *const c_char) -> *mut c_char {
    // SAFETY: the caller's promise
    let q = unsafe { given(question) }.and_then(|q| serde_json::from_str::<Quick>(&q).ok());
    give(&match q {
        Some(q) => answer(&q),
        None => Said::no("Fusion doesn't know this question."),
    })
}

/// Add files: `[{"at": path, "name": name}]`. Blocking.
///
/// # Safety
/// `files` is null or a C string. The answer goes back to [`fusion_free`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fusion_add(files: *const c_char) -> *mut c_char {
    // SAFETY: the caller's promise
    let files = unsafe { given(files) }.and_then(|f| serde_json::from_str::<Vec<File>>(&f).ok());
    give(&match files {
        Some(f) => add_files(&f),
        None => Said::no("There are no files to add."),
    })
}

/// Add a web page by its address. Blocking.
///
/// # Safety
/// `address` is null or a C string. The answer goes back to [`fusion_free`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fusion_add_page(address: *const c_char) -> *mut c_char {
    // SAFETY: the caller's promise
    give(&match unsafe { given(address) } {
        Some(a) => add_page(&a),
        None => Said::no("There's no address to add."),
    })
}

/// # Safety
/// `answer` came from one of the functions above, and is freed once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fusion_free(answer: *mut c_char) {
    if !answer.is_null() {
        // SAFETY: the caller's promise: it was made by `into_raw`
        drop(unsafe { CString::from_raw(answer) });
    }
}

/// Show what a link of Fusion's own opens, as if it had been tapped; null: start recording. From any thread.
///
/// # Safety
/// `link` is null or a C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fusion_show(link: *const c_char) {
    // SAFETY: the caller's promise
    let link = unsafe { given(link) };
    to_main(move |_| crate::app::show(link));
}
