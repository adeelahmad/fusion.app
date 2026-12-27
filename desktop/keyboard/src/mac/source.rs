//! Telling macOS about the keyboard (Text Input Sources, part of Carbon that's still how it's done).

use super::ID;
use objc2::rc::Retained;
use objc2_foundation::{NSArray, NSBundle, NSDictionary, NSObject, NSString, NSURL};

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    static kTISPropertyBundleID: &'static NSString;
    fn TISRegisterInputSource(location: &NSURL) -> i32;
    fn TISCreateInputSourceList(properties: &NSDictionary<NSString, NSString>, include_all: u8) -> *mut NSArray<NSObject>;
    fn TISEnableInputSource(source: &NSObject) -> i32;
}

/// Registers the app this program is in as an input source and turns it on; false: it's to be added in System
/// Settings by hand.
pub fn register() -> Result<bool, String> {
    let url = NSBundle::mainBundle().bundleURL();
    // SAFETY: an NSURL is a CFURL (toll-free bridged), alive for the call.
    let code = unsafe { TISRegisterInputSource(&url) };
    if code != 0 {
        return Err(format!("error {code}"));
    }
    // SAFETY: a constant of Carbon's, a CFString (an NSString).
    let key = unsafe { kTISPropertyBundleID };
    let wanted = NSDictionary::from_slices(&[key], &[&*NSString::from_str(ID)]);
    // SAFETY: the dictionary is a CFDictionary, alive for the call; the answer (or null) is ours to release ("Create").
    let found = unsafe { Retained::from_raw(TISCreateInputSourceList(&wanted, 1)) };
    // SAFETY: the list holds input sources, each alive while the list is.
    Ok(found.is_some_and(|list| !list.is_empty() && list.iter().all(|s| unsafe { TISEnableInputSource(&s) } == 0)))
}
