//! Apple's on-device speech recognition on Macs with macOS 26 or later (`apple/Ear.swift`, ADR-155). It hears on this
//! computer only and needs no permission of its own: the page has the microphone.
//!
//! Elsewhere, and where Swift was missing when Fusion was built, [`languages`] is empty and nothing here is used.

use serde::Deserialize;

/// The languages Apple hears here (BCP-47): all of them, and those whose model is on this computer.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Languages {
    pub can: Vec<String>,
    pub has: Vec<String>,
}

/// What an [`Ear`] has heard so far.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Words {
    /// Settled.
    pub said: String,
    /// The latest words: they may still change.
    pub maybe: String,
    /// Everything given has been heard, or it stopped.
    pub over: bool,
    /// Why it stopped, when it did.
    pub wrong: String,
}

impl Words {
    pub fn all(&self) -> String {
        format!("{}{}", self.said, self.maybe).trim().to_string()
    }
}

#[cfg(all(apple_ear, target_os = "ios"))]
pub use given::{Table, provide};
pub use imp::{Ear, fetch, languages};

/// On the iPhone the functions come from the app as it starts: its keyboard has the same Rust and no `Ear.swift`.
#[cfg(all(apple_ear, target_os = "ios"))]
mod given {
    use std::ffi::{c_char, c_void};
    use std::sync::OnceLock;

    /// `Ear.swift`'s functions, in the order `ios/app/main.c` has them.
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Table {
        pub languages: unsafe extern "C" fn() -> *mut c_char,
        pub fetch: unsafe extern "C" fn(*const c_char) -> *mut c_char,
        pub open: unsafe extern "C" fn(*const c_char) -> *mut c_void,
        pub add: unsafe extern "C" fn(*mut c_void, *const f32, isize),
        pub end: unsafe extern "C" fn(*mut c_void),
        pub words: unsafe extern "C" fn(*mut c_void) -> *mut c_char,
        pub close: unsafe extern "C" fn(*mut c_void),
        pub free: unsafe extern "C" fn(*mut c_char),
    }

    static TABLE: OnceLock<Table> = OnceLock::new();

    /// Once, before anything is heard. Without it this device hears nothing by itself.
    pub fn provide(t: Table) {
        let _ = TABLE.set(t);
    }

    pub(super) fn table() -> Option<&'static Table> {
        TABLE.get()
    }
}

#[cfg(not(apple_ear))]
mod imp {
    use super::{Languages, Words};

    pub fn languages() -> Languages {
        Languages::default()
    }

    pub fn fetch(_: &str) -> Result<(), String> {
        Err("Apple's speech recognition isn't on this computer.".into())
    }

    /// Never made here.
    pub struct Ear(std::convert::Infallible);

    impl Ear {
        pub fn open(_: &str) -> Option<Ear> {
            None
        }
        pub fn add(&self, _: &[f32]) {
            match self.0 {}
        }
        pub fn end(&self) {
            match self.0 {}
        }
        pub fn words(&self) -> Words {
            match self.0 {}
        }
    }
}

#[cfg(apple_ear)]
mod imp {
    use super::{Languages, Words};
    use std::ffi::{CStr, CString, c_char, c_void};
    use std::ptr::NonNull;

    #[cfg(target_os = "ios")]
    use from_the_app::*;

    /// The same names as on the Mac, through the app's table. Without one, nothing is ever opened.
    #[cfg(target_os = "ios")]
    mod from_the_app {
        use super::super::given::table;
        use std::ffi::{c_char, c_void};
        use std::ptr::null_mut;

        pub unsafe fn fusion_ear_languages() -> *mut c_char {
            // SAFETY: Swift's own function; it takes nothing
            table().map_or(null_mut(), |t| unsafe { (t.languages)() })
        }
        pub unsafe fn fusion_ear_fetch(l: *const c_char) -> *mut c_char {
            // SAFETY: the caller's promises are the function's
            table().map_or(null_mut(), |t| unsafe { (t.fetch)(l) })
        }
        pub unsafe fn fusion_ear_open(l: *const c_char) -> *mut c_void {
            // SAFETY: the caller's promises are the function's
            table().map_or(null_mut(), |t| unsafe { (t.open)(l) })
        }
        pub unsafe fn fusion_ear_add(e: *mut c_void, s: *const f32, n: isize) {
            if let Some(t) = table() {
                // SAFETY: the caller's promises are the function's
                unsafe { (t.add)(e, s, n) }
            }
        }
        pub unsafe fn fusion_ear_end(e: *mut c_void) {
            if let Some(t) = table() {
                // SAFETY: the caller's promises are the function's
                unsafe { (t.end)(e) }
            }
        }
        pub unsafe fn fusion_ear_words(e: *mut c_void) -> *mut c_char {
            // SAFETY: the caller's promises are the function's
            table().map_or(null_mut(), |t| unsafe { (t.words)(e) })
        }
        pub unsafe fn fusion_ear_close(e: *mut c_void) {
            if let Some(t) = table() {
                // SAFETY: the caller's promises are the function's
                unsafe { (t.close)(e) }
            }
        }
        pub unsafe fn fusion_ear_free(s: *mut c_char) {
            if let Some(t) = table() {
                // SAFETY: the caller's promises are the function's
                unsafe { (t.free)(s) }
            }
        }
    }

    #[cfg(not(target_os = "ios"))]
    unsafe extern "C" {
        fn fusion_ear_languages() -> *mut c_char;
        fn fusion_ear_fetch(language: *const c_char) -> *mut c_char;
        fn fusion_ear_open(language: *const c_char) -> *mut c_void;
        fn fusion_ear_add(ear: *mut c_void, samples: *const f32, count: isize);
        fn fusion_ear_end(ear: *mut c_void);
        fn fusion_ear_words(ear: *mut c_void) -> *mut c_char;
        fn fusion_ear_close(ear: *mut c_void);
        fn fusion_ear_free(text: *mut c_char);
    }

    /// Text from Swift, copied and given back.
    ///
    /// # Safety
    /// `p` is null or a string from one of the functions above that nothing else has freed.
    unsafe fn taken(p: *mut c_char) -> String {
        if p.is_null() {
            return String::new();
        }
        // SAFETY: not null, and strdup's, so it ends with a zero; it's freed once, here
        unsafe {
            let s = CStr::from_ptr(p).to_string_lossy().into_owned();
            fusion_ear_free(p);
            s
        }
    }

    pub fn languages() -> Languages {
        // SAFETY: takes nothing and gives a string of its own
        let s = unsafe { taken(fusion_ear_languages()) };
        serde_json::from_str(&s).unwrap_or_default()
    }

    /// Apple's model for a language, fetched by the system. Waits for it.
    pub fn fetch(language: &str) -> Result<(), String> {
        let l = CString::new(language).map_err(|_| "That isn't a language.".to_string())?;
        // SAFETY: `l` is a string for as long as the call takes
        let why = unsafe { taken(fusion_ear_fetch(l.as_ptr())) };
        if why.is_empty() { Ok(()) } else { Err(why) }
    }

    /// One thing being said.
    pub struct Ear(NonNull<c_void>);

    // SAFETY: the Swift object behind it takes calls from any thread (its state is behind a lock, and its stream of
    // sound is thread-safe)
    unsafe impl Send for Ear {}
    // SAFETY: as above
    unsafe impl Sync for Ear {}

    impl Ear {
        pub fn open(language: &str) -> Option<Ear> {
            let l = CString::new(language).ok()?;
            // SAFETY: `l` is a string for as long as the call takes; what comes back is ours until it's closed
            NonNull::new(unsafe { fusion_ear_open(l.as_ptr()) }).map(Ear)
        }

        /// 16 kHz mono samples.
        pub fn add(&self, samples: &[f32]) {
            let n = isize::try_from(samples.len()).unwrap_or(0);
            // SAFETY: the pointer and count are one slice's, copied before the call returns; the ear is open
            unsafe { fusion_ear_add(self.0.as_ptr(), samples.as_ptr(), n) }
        }

        /// Nothing more is said.
        pub fn end(&self) {
            // SAFETY: the ear is open
            unsafe { fusion_ear_end(self.0.as_ptr()) }
        }

        pub fn words(&self) -> Words {
            // SAFETY: the ear is open, and the string that comes back is ours
            let s = unsafe { taken(fusion_ear_words(self.0.as_ptr())) };
            serde_json::from_str(&s).unwrap_or_default()
        }
    }

    impl Drop for Ear {
        fn drop(&mut self) {
            // SAFETY: open until now, and closed once
            unsafe { fusion_ear_close(self.0.as_ptr()) }
        }
    }
}
