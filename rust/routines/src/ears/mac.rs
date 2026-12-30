//! Presses and keys on a Mac: an event tap that only listens, on a thread of its own, there from Record to Stop.
//!
//! macOS gives a tap no keys while a password field has them ("secure input"), so a password never comes this far.
//! That it began is asked for by itself, and is all that's said of it ([`Raw::Private`]).
#![expect(
    unsafe_code,
    reason = "the system's own C calls: CoreGraphics' event taps and CoreFoundation's run loop"
)]

use std::ffi::{c_long, c_void};
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use super::Ears;
use crate::listen::{Came, Raw};

#[repr(C)]
#[derive(Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
}

type Callback = unsafe extern "C" fn(*mut c_void, u32, *mut c_void, *mut c_void) -> *mut c_void;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events: u64,
        callback: Callback,
        info: *mut c_void,
    ) -> *mut c_void;
    fn CGEventTapEnable(tap: *mut c_void, enable: bool);
    fn CGEventGetLocation(event: *mut c_void) -> Point;
    fn CGEventGetIntegerValueField(event: *mut c_void, field: u32) -> i64;
    fn CGEventGetFlags(event: *mut c_void) -> u64;
    fn CGEventKeyboardGetUnicodeString(
        event: *mut c_void,
        most: usize,
        had: *mut usize,
        to: *mut u16,
    );
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopDefaultMode: *const c_void;
    fn CFMachPortCreateRunLoopSource(
        allocator: *const c_void,
        port: *mut c_void,
        order: c_long,
    ) -> *mut c_void;
    fn CFMachPortInvalidate(port: *mut c_void);
    fn CFRunLoopGetCurrent() -> *mut c_void;
    fn CFRunLoopAddSource(run_loop: *mut c_void, source: *mut c_void, mode: *const c_void);
    fn CFRunLoopRunInMode(mode: *const c_void, seconds: f64, one: u8) -> i32;
    fn CFRelease(what: *const c_void);
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> u8;
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn IsSecureEventInputEnabled() -> u8;
}

const LEFT_DOWN: u32 = 1;
const RIGHT_DOWN: u32 = 3;
const KEY_DOWN: u32 = 10;
const SCROLL: u32 = 22;
/// The system turned the tap off: it answered too slowly, or by the person's doing.
const TURNED_OFF: [u32; 2] = [0xFFFF_FFFE, 0xFFFF_FFFF];

const TIMES: u32 = 1;
const KEY_CODE: u32 = 9;
const SCROLLED: u32 = 11;

const SHIFT: u64 = 1 << 17;
const CTRL: u64 = 1 << 18;
const ALT: u64 = 1 << 19;
const CMD: u64 = 1 << 20;

const ALLOW: &str = "Fusion needs your OK to see what you press while you record. Turn on Fusion in System Settings › Privacy & Security › Accessibility, then press Record again.";

pub struct Tap {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Ears for Tap {
    fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Told {
    to: Sender<Came>,
    port: *mut c_void,
}

pub fn listen(to: Sender<Came>) -> Result<Tap, String> {
    // SAFETY: a plain call without arguments.
    if unsafe { AXIsProcessTrusted() } == 0 {
        return Err(ALLOW.into());
    }
    let stop = Arc::new(AtomicBool::new(false));
    let told = stop.clone();
    let (up, came_up) = channel();
    let thread = std::thread::Builder::new()
        .name("recording a task".into())
        .spawn(move || run(to, &told, &up))
        .map_err(|e| format!("Recording couldn't start: {e}"))?;
    match came_up.recv_timeout(Duration::from_secs(5)) {
        Ok(true) => Ok(Tap {
            stop,
            thread: Some(thread),
        }),
        _ => {
            stop.store(true, Ordering::Relaxed);
            Err(ALLOW.into())
        }
    }
}

fn run(to: Sender<Came>, stop: &AtomicBool, up: &Sender<bool>) {
    let mut told = Box::new(Told {
        to,
        port: ptr::null_mut(),
    });
    let info: *mut Told = &raw mut *told;
    let events = (1u64 << LEFT_DOWN) | (1 << RIGHT_DOWN) | (1 << KEY_DOWN) | (1 << SCROLL);
    // SAFETY: a session tap (1) after the others (1: tail) that only listens (1), with a static callback. `info`
    // points at `told`, which lives until the tap is invalidated below, on this same thread.
    let port = unsafe { CGEventTapCreate(1, 1, 1, events, heard, info.cast()) };
    if port.is_null() {
        let _ = up.send(false);
        return;
    }
    // SAFETY: `info` is `told`, and the tap hasn't run yet: its source isn't in a run loop.
    unsafe { (*info).port = port };
    // SAFETY: `port` is the live port made above; the source is added to this thread's own run loop and released once
    // the loop holds it.
    unsafe {
        let source = CFMachPortCreateRunLoopSource(ptr::null(), port, 0);
        CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopDefaultMode);
        CFRelease(source);
        CGEventTapEnable(port, true);
    }
    let _ = up.send(true);
    let mut private = false;
    while !stop.load(Ordering::Relaxed) {
        // SAFETY: this thread's own run loop; the callback runs inside this call and nowhere else.
        unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.1, 0) };
        // SAFETY: a plain call without arguments.
        let now = unsafe { IsSecureEventInputEnabled() } != 0;
        if now && !private {
            // SAFETY: `info` is `told`, alive here, and no callback is running.
            let _ = unsafe { &*info }.to.send(Came::now(Raw::Private));
        }
        private = now;
    }
    // SAFETY: `port` is live; once invalidated it calls back no more, so `told` can go.
    unsafe {
        CGEventTapEnable(port, false);
        CFMachPortInvalidate(port);
        CFRelease(port);
    }
    drop(told);
}

/// # Safety
/// `info` is the [`Told`] of a running tap, and `event` the event it was called with.
unsafe extern "C" fn heard(
    _: *mut c_void,
    kind: u32,
    event: *mut c_void,
    info: *mut c_void,
) -> *mut c_void {
    // SAFETY: see above: it lives as long as the tap.
    let told = unsafe { &*info.cast::<Told>() };
    if TURNED_OFF.contains(&kind) {
        // SAFETY: the tap's own live port.
        unsafe { CGEventTapEnable(told.port, true) };
        return event;
    }
    // SAFETY: `event` is live for this call.
    if let Some(raw) = unsafe { read(kind, event) } {
        let _ = told.to.send(Came::now(raw));
    }
    event
}

/// # Safety
/// `event` is a live event of this kind.
unsafe fn read(kind: u32, event: *mut c_void) -> Option<Raw> {
    // SAFETY: as the caller says.
    let field = |f| unsafe { CGEventGetIntegerValueField(event, f) };
    match kind {
        LEFT_DOWN | RIGHT_DOWN => {
            // SAFETY: as the caller says.
            let at = unsafe { CGEventGetLocation(event) };
            Some(Raw::Down {
                x: at.x,
                y: at.y,
                right: kind == RIGHT_DOWN,
                times: u8::try_from(field(TIMES).clamp(1, 3)).unwrap_or(1),
            })
        }
        SCROLL => match field(SCROLLED) {
            0 => None,
            n => Some(Raw::Scroll { up: n > 0 }),
        },
        KEY_DOWN => {
            // SAFETY: a plain call without arguments.
            if unsafe { IsSecureEventInputEnabled() } != 0 {
                return Some(Raw::Private);
            }
            let (mut had, mut buf) = (0usize, [0u16; 8]);
            // SAFETY: as the caller says; `buf` has room for the 8 it may write.
            let flags = unsafe {
                CGEventKeyboardGetUnicodeString(event, buf.len(), &raw mut had, buf.as_mut_ptr());
                CGEventGetFlags(event)
            };
            let wrote = String::from_utf16_lossy(&buf[..had.min(buf.len())]);
            super::key(
                field(KEY_CODE),
                &wrote,
                [CMD, CTRL, ALT, SHIFT].map(|m| flags & m != 0),
            )
        }
        _ => None,
    }
}
