//! A real Mac: the screen read through Accessibility, things pressed through it, and keys pressed as a keyboard
//! would. Every step goes only to the app that's in front, and typing stops the moment another one comes there.
//!
//! macOS asks once whether Fusion may do this (System Settings › Privacy & Security › Accessibility); [`allowed`] and
//! [`ask`] tell and ask.

use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace};
use objc2_application_services::{
    AXCopyMultipleAttributeOptions, AXError, AXIsProcessTrusted, AXIsProcessTrustedWithOptions,
    AXUIElement, AXValue, AXValueType,
};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CFURL, CGPoint, Type,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventType, CGMouseButton, CGScrollEventUnit,
};
use objc2_foundation::NSString;

use crate::desk::{Desk, Place};
use crate::eyes;
use crate::screen::{Element, Frame, Role, Screen, Target, plain, tidy};
use crate::step::{Side, Step, Way};

/// The most things looked at in a window, and the longest it takes.
const MOST: usize = 4000;
const LOOKING: Duration = Duration::from_millis(2500);
/// Marks keys and clicks as Fusion's own (the clipboard's keeper and the recorder look for it).
pub const OURS: i64 = 0x0046_5553;

/// Whether macOS lets Fusion use other apps.
pub fn allowed() -> bool {
    // SAFETY: takes nothing and gives a yes or no.
    unsafe { AXIsProcessTrusted() }
}

/// The same, with macOS offering to open its settings when it doesn't.
pub fn ask() -> bool {
    let key = CFString::from_static_str("AXTrustedCheckOptionPrompt");
    let options = CFDictionary::from_slices(&[&*key], &[CFBoolean::new(true)]);
    // SAFETY: a dictionary of a string and a yes, alive for the call; the function only reads it.
    unsafe { AXIsProcessTrustedWithOptions(Some(options.as_opaque())) }
}

/// Something on the screen, as Accessibility holds it.
#[derive(Clone, PartialEq)]
struct Ax(CFRetained<AXUIElement>);

fn name(s: &'static str) -> CFRetained<CFString> {
    CFString::from_static_str(s)
}

fn text_of(v: &CFType) -> Option<String> {
    if let Some(s) = v.downcast_ref::<CFString>() {
        return Some(s.to_string());
    }
    if let Some(n) = v.downcast_ref::<CFNumber>() {
        return n.as_f64().map(|n| n.to_string());
    }
    if let Some(b) = v.downcast_ref::<CFBoolean>() {
        return Some(if b.as_bool() { "1" } else { "0" }.into());
    }
    v.downcast_ref::<CFURL>().map(|u| u.string().to_string())
}

/// A point or a size out of the box Accessibility puts one in.
fn pair(v: &CFType, kind: AXValueType) -> Option<(f64, f64)> {
    let v = v.downcast_ref::<AXValue>()?;
    let mut out = [0f64; 2];
    // SAFETY: a CGPoint and a CGSize are two f64 one after the other, which `out` has room for; `value` writes only
    // when the box holds the kind that's asked for.
    let got = unsafe { v.value(kind, NonNull::from(&mut out).cast::<c_void>()) };
    got.then_some((out[0], out[1]))
}

impl Ax {
    fn of_app(pid: i32) -> Ax {
        // SAFETY: any number is fine; one of no app gives an element that answers nothing.
        let app = unsafe { AXUIElement::new_application(pid) };
        // SAFETY: sets how long this element's own calls may take; an app that hangs mustn't hang Fusion.
        unsafe { app.set_messaging_timeout(1.5) };
        Ax(app)
    }

    fn get(&self, attribute: &'static str) -> Option<CFRetained<CFType>> {
        let mut v: *const CFType = std::ptr::null();
        // SAFETY: `v` is a place for one pointer; on success it holds an object this call has retained for us.
        let e = unsafe {
            self.0
                .copy_attribute_value(&name(attribute), NonNull::from(&mut v))
        };
        let v = NonNull::new(v.cast_mut()).filter(|_| e == AXError::Success)?;
        // SAFETY: a retained, non-null object, whose count is ours to keep (the Copy rule).
        Some(unsafe { CFRetained::from_raw(v) })
    }

    fn text(&self, attribute: &'static str) -> Option<String> {
        text_of(&*self.get(attribute)?)
    }

    fn flag(&self, attribute: &'static str) -> bool {
        self.text(attribute).as_deref() == Some("1")
    }

    fn one(&self, attribute: &'static str) -> Option<Ax> {
        self.get(attribute)?.downcast::<AXUIElement>().ok().map(Ax)
    }

    fn many(&self, attribute: &'static str) -> Vec<Ax> {
        self.get(attribute).map_or_else(Vec::new, |v| elements(&v))
    }

    fn set(&self, attribute: &'static str, value: &CFType) -> bool {
        // SAFETY: both are live objects of the types the call takes; an attribute that can't be set gives an error.
        unsafe { self.0.set_attribute_value(&name(attribute), value) == AXError::Success }
    }

    fn does(&self, action: &'static str) -> bool {
        // SAFETY: a live string; an action it doesn't have gives an error. (An app that opens a dialog answers only
        // when it's closed: the time runs out and that counts as done.)
        let e = unsafe { self.0.perform_action(&name(action)) };
        e == AXError::Success || e == AXError::CannotComplete
    }

    /// All that's asked of a thing in one call: a window has thousands, and each call goes to the app and back.
    fn all(&self) -> Option<Vec<CFRetained<CFType>>> {
        thread_local! {
            static ASKED: CFRetained<CFArray<CFString>> =
                CFArray::from_retained_objects(&ASK.map(CFString::from_static_str));
        }
        let mut v: *const CFArray = std::ptr::null();
        let e = ASKED.with(|a| {
            // SAFETY: an array of strings, and a place for one pointer. With no options, what it doesn't have comes
            // as a value that says so, in its place.
            unsafe {
                self.0.copy_multiple_attribute_values(
                    a.as_opaque(),
                    AXCopyMultipleAttributeOptions::empty(),
                    NonNull::from(&mut v),
                )
            }
        });
        let v = NonNull::new(v.cast_mut()).filter(|_| e == AXError::Success)?;
        // SAFETY: a retained, non-null array, whose count is ours to keep (the Copy rule).
        let v = unsafe { CFRetained::from_raw(v) };
        // SAFETY: everything Accessibility puts in it is a Core Foundation object.
        let v = unsafe { CFRetained::cast_unchecked::<CFArray<CFType>>(v) };
        (v.len() == ASK.len()).then(|| v.to_vec())
    }

    fn pid(&self) -> Option<i32> {
        let mut pid = 0;
        // SAFETY: `pid` is a place for one number.
        let e = unsafe { self.0.pid(NonNull::from(&mut pid)) };
        (e == AXError::Success).then_some(pid)
    }

    fn frame(&self) -> Option<Frame> {
        let (x, y) = pair(&*self.get("AXPosition")?, AXValueType::CGPoint)?;
        let (w, h) = pair(&*self.get("AXSize")?, AXValueType::CGSize)?;
        Some([x, y, w, h])
    }
}

/// What's asked of every thing, in this order.
const ASK: [&str; 15] = [
    "AXRole",
    "AXSubrole",
    "AXTitle",
    "AXDescription",
    "AXValue",
    "AXEnabled",
    "AXFocused",
    "AXSelected",
    "AXPosition",
    "AXSize",
    "AXChildren",
    "AXHelp",
    "AXPlaceholderValue",
    "AXTitleUIElement",
    "AXVisibleRows",
];

fn elements(v: &CFType) -> Vec<Ax> {
    let Some(a) = v.downcast_ref::<CFArray>() else {
        return Vec::new();
    };
    // SAFETY: everything in an array Accessibility gives is a Core Foundation object.
    let a = unsafe { &*std::ptr::from_ref(a).cast::<CFArray<CFType>>() };
    a.iter()
        .filter_map(|e| e.downcast::<AXUIElement>().ok().map(Ax))
        .collect()
}

/// A field a password was typed into. An app can show the letters again ("show password"): what's in it stays out of
/// what a model reads until its page or window is gone.
struct Told {
    on: Ax,
    pid: i32,
    window: String,
    address: String,
}

/// Looking: what's found, and each thing's own handle beside it.
struct Walk {
    found: Vec<Element>,
    handles: Vec<Ax>,
    until: Instant,
    seen: usize,
    view: Frame,
}

struct Front {
    pid: i32,
    app: Ax,
}

/// This Mac.
pub struct Mac {
    told: Vec<Told>,
}

impl Mac {
    /// This Mac, if Fusion may use its apps.
    pub fn here() -> Result<Mac, String> {
        if allowed() {
            Ok(Mac { told: Vec::new() })
        } else {
            Err(
                "Fusion isn't allowed to use apps yet. Turn Fusion on in System Settings › Privacy & Security › \
                 Accessibility."
                    .into(),
            )
        }
    }

    fn read(&mut self) -> Result<(Screen, Vec<Ax>, Front), String> {
        autoreleasepool(|_| self.read_now())
    }

    fn read_now(&mut self) -> Result<(Screen, Vec<Ax>, Front), String> {
        let front = front()?;
        let running = running(front.pid);
        let of = |s: Option<Retained<NSString>>| s.map(|s| s.to_string()).unwrap_or_default();
        let mut s = Screen {
            app: of(running.as_ref().and_then(|r| r.localizedName())),
            id: of(running.as_ref().and_then(|r| r.bundleIdentifier())),
            ..Screen::default()
        };
        // (apps made with web pages say what's in them only once they're asked to)
        front.app.set("AXManualAccessibility", CFBoolean::new(true));
        let window = front
            .app
            .one("AXFocusedWindow")
            .or_else(|| front.app.one("AXMainWindow"))
            .or_else(|| front.app.many("AXWindows").into_iter().next());
        let mut w = Walk {
            found: Vec::new(),
            handles: Vec::new(),
            until: Instant::now() + LOOKING,
            seen: 0,
            view: [
                f64::MIN / 4.0,
                f64::MIN / 4.0,
                f64::MAX / 2.0,
                f64::MAX / 2.0,
            ],
        };
        if let Some(menu) = front.app.one("AXMenuBar") {
            // the menu that's open, if one is
            for bar in menu.many("AXChildren") {
                if bar.flag("AXSelected") {
                    let title = bar.text("AXTitle").unwrap_or_default();
                    w.inside(&bar, &[title], 0);
                }
            }
        }
        if let Some(window) = &window {
            s.window = window.text("AXTitle").unwrap_or_default();
            if let Some(f) = window.frame() {
                w.view = f;
                s.frame = f;
            }
            // a question on top of the window is all that can be answered
            let sheet = window
                .many("AXChildren")
                .into_iter()
                .find(|c| c.text("AXRole").as_deref() == Some("AXSheet"));
            match sheet {
                Some(sheet) => {
                    w.view = sheet.frame().unwrap_or(w.view);
                    w.inside(&sheet, &[], 0);
                }
                None => w.inside(window, &[], 0),
            }
            s.address = web_area(window, 0).unwrap_or_default();
        } else {
            w.inside(&front.app, &[], 0);
        }
        s.elements = w.found;
        self.told
            .retain(|t| t.pid != front.pid || (t.window == s.window && t.address == s.address));
        for (e, h) in s.elements.iter_mut().zip(&w.handles) {
            if e.role == Role::Field && self.told.iter().any(|t| t.on == *h) {
                e.secret = true;
            }
            if e.secret {
                e.value.clear();
            }
        }
        // what the app doesn't name: the words beside it, then what can be read on it
        eyes::fill(&mut s);
        let mut handles = w.handles;
        // (what was only read has no handle: it's pressed where it is)
        while handles.len() < s.elements.len() {
            handles.push(front.app.clone());
        }
        Ok((s, handles, front))
    }

    /// The thing `t` names, looked for afresh, for up to two seconds.
    fn find(&mut self, t: &Target) -> Result<(Element, Ax, Front), String> {
        let until = Instant::now() + Duration::from_secs(2);
        loop {
            let (s, handles, front) = self.read()?;
            if let Some(i) = s.find(t) {
                return Ok((s.elements[i].clone(), handles[i].clone(), front));
            }
            if s.id != t.app {
                return Err(format!(
                    "{} is in front, not the app this is for.",
                    if s.app.is_empty() {
                        "Another app"
                    } else {
                        &s.app
                    }
                ));
            }
            if Instant::now() > until {
                return Err(format!(
                    "There is no {} “{}” on the screen.",
                    t.role.word(),
                    tidy(&t.name, 60)
                ));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// Until nothing changes any more, three seconds at most.
    fn settle(&mut self) {
        std::thread::sleep(Duration::from_millis(150));
        let until = Instant::now() + Duration::from_secs(3);
        let mut last = None;
        while Instant::now() < until && !crate::turn::stopping() {
            let now = self
                .read()
                .ok()
                .map(|(s, _, f)| (f.pid, s.window, s.address, s.elements));
            if now.is_some() && now == last {
                return;
            }
            last = now;
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    fn press(&mut self, on: &Target, button: Side, times: u8) -> Result<(), String> {
        let (e, h, _) = self.find(on)?;
        if !e.enabled {
            return Err(format!("“{}” can't be pressed for now.", tidy(&e.name, 60)));
        }
        if !e.read {
            h.does("AXScrollToVisible");
            if button == Side::Left && times == 1 {
                let done = match e.role {
                    Role::Row => h.set("AXSelected", CFBoolean::new(true)),
                    Role::Field => h.set("AXFocused", CFBoolean::new(true)),
                    _ => h.does("AXPress"),
                };
                if done {
                    return Ok(());
                }
            }
            if button == Side::Right && h.does("AXShowMenu") {
                return Ok(());
            }
        }
        // (it may have moved into view)
        let f = if e.read { None } else { h.frame() }.unwrap_or(e.frame);
        if f[2] < 1.0 || f[3] < 1.0 {
            return Err(format!("“{}” can't be reached.", tidy(&e.name, 60)));
        }
        click([f[0] + f[2] / 2.0, f[1] + f[3] / 2.0], button, times)
    }

    /// Put the keys in `on`. The error says when they didn't go there.
    fn focus(&mut self, e: &Element, h: &Ax, front: &Front) -> Result<(), String> {
        let there = |front: &Front| {
            front.app.one("AXFocusedUIElement").is_some_and(|f| {
                // (a field inside the one that's named, as a search box has, counts)
                f == *h
                    || f.one("AXParent").is_some_and(|p| p == *h)
                    || h.one("AXParent").is_some_and(|p| p == f)
            })
        };
        h.does("AXScrollToVisible");
        h.set("AXFocused", CFBoolean::new(true));
        std::thread::sleep(Duration::from_millis(60));
        if there(front) {
            return Ok(());
        }
        let f = h.frame().unwrap_or(e.frame);
        click([f[0] + f[2] / 2.0, f[1] + f[3] / 2.0], Side::Left, 1)?;
        std::thread::sleep(Duration::from_millis(150));
        if there(front) {
            return Ok(());
        }
        Err(format!(
            "The keys don't go to “{}”, so nothing was typed.",
            tidy(&e.name, 60)
        ))
    }

    fn write(&mut self, on: Option<&Target>, text: &str) -> Result<(), String> {
        let pid = match on {
            Some(on) => {
                let (e, h, front) = self.find(on)?;
                if e.secret {
                    return Err("Passwords are yours to type.".into());
                }
                self.focus(&e, &h, &front)?;
                if !e.value.is_empty() {
                    keys("cmd+a")?;
                    if text.is_empty() {
                        keys("delete")?;
                    }
                }
                front.pid
            }
            None => {
                let front = front()?;
                let to = front.app.one("AXFocusedUIElement");
                if to.is_some_and(|f| secret(&f)) {
                    return Err("Passwords are yours to type.".into());
                }
                front.pid
            }
        };
        letters(text, &mut || {
            if crate::turn::stopping() {
                return Err("Stopped.".into());
            }
            if front()?.pid != pid {
                return Err("Another app came to the front, so the typing stopped.".into());
            }
            Ok(())
        })
    }

    fn menu(&mut self, path: &[String]) -> Result<(), String> {
        let app = front()?.app;
        let bar = app
            .one("AXMenuBar")
            .ok_or("This app has no menus.".to_string())?;
        let mut at = bar.many("AXChildren");
        let mut chosen: Option<Ax> = None;
        for (i, want) in path.iter().enumerate() {
            let named = |m: &Ax| plain(&m.text("AXTitle").unwrap_or_default());
            let Some(m) = at.iter().find(|m| named(m) == plain(want)) else {
                let has: Vec<String> = at
                    .iter()
                    .filter_map(|m| m.text("AXTitle"))
                    .filter(|t| !t.is_empty())
                    .take(40)
                    .map(|t| tidy(&t, 40))
                    .collect();
                return Err(format!(
                    "There is no {} in {}. There is: {}.",
                    tidy(want, 60),
                    if i == 0 {
                        "the menu bar".to_string()
                    } else {
                        tidy(&path[i - 1], 60)
                    },
                    has.join(", ")
                ));
            };
            chosen = Some(m.clone());
            if i + 1 < path.len() {
                at = m
                    .many("AXChildren")
                    .iter()
                    .flat_map(|menu| menu.many("AXChildren"))
                    .collect();
            }
        }
        let m = chosen.ok_or("Say which menu.")?;
        if !m.flag("AXEnabled") {
            return Err(format!("{} is off for now.", path.join(" > ")));
        }
        if m.does("AXPress") {
            Ok(())
        } else {
            Err(format!("{} couldn't be chosen.", path.join(" > ")))
        }
    }

    fn scroll(&mut self, on: Option<&Target>, way: Way) -> Result<(), String> {
        let f = match on {
            Some(on) => self.find(on)?.0.frame,
            None => {
                let app = front()?.app;
                app.one("AXFocusedWindow")
                    .and_then(|w| w.frame())
                    .ok_or("There is no window to scroll.".to_string())?
            }
        };
        let at = CGPoint {
            x: f[0] + f[2] / 2.0,
            y: f[1] + f[3] / 2.0,
        };
        mine(at)?;
        let lines = if way == Way::Down { -12 } else { 12 };
        let e = CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Line, 1, lines, 0, 0);
        CGEvent::set_location(e.as_deref(), at);
        post(e.as_deref());
        Ok(())
    }
}

impl Desk for Mac {
    fn look(&mut self) -> Result<Screen, String> {
        self.read().map(|(s, _, _)| s)
    }

    fn act(&mut self, step: &Step) -> Result<(), String> {
        match step {
            Step::Open { app } => open(app)?,
            Step::Press { on, button, times } => self.press(on, *button, *times)?,
            Step::Type { secret: true, .. } => return Err("Passwords are yours to type.".into()),
            Step::Type { on, text, .. } => self.write(on.as_ref(), text)?,
            Step::Keys { keys: k } => keys(k)?,
            Step::Menu { path } => self.menu(path)?,
            Step::Scroll { on, way } => self.scroll(on.as_ref(), *way)?,
            Step::Wait { seconds } => {
                std::thread::sleep(Duration::from_secs_f64(seconds.clamp(0.0, 30.0)));
                return Ok(());
            }
        }
        self.settle();
        Ok(())
    }

    fn type_secret(&mut self, on: &Target, text: &str) -> Result<(), String> {
        let (e, h, front_app) = self.find(on)?;
        if !e.secret {
            return Err(format!("“{}” isn't a password field.", tidy(&e.name, 60)));
        }
        self.focus(&e, &h, &front_app)?;
        // (its page may show the letters later: what's in it stays hidden from here on)
        let s = self.look()?;
        self.told.push(Told {
            on: h.clone(),
            pid: front_app.pid,
            window: s.window,
            address: s.address,
        });
        keys("cmd+a")?;
        letters(text, &mut || {
            if crate::turn::stopping() {
                return Err("Stopped.".into());
            }
            let now = front()?;
            let to = now.app.one("AXFocusedUIElement");
            if now.pid == front_app.pid && to.is_some_and(|f| f == h) {
                Ok(())
            } else {
                Err("The keys went somewhere else, so the typing stopped.".into())
            }
        })
    }

    fn place(&mut self, on: &Target) -> Place {
        let Ok((_, h, front)) = self.find(on) else {
            return Place::default();
        };
        let app = running(front.pid)
            .and_then(|r| r.bundleIdentifier())
            .map(|s| s.to_string())
            .unwrap_or_default();
        // the nearest page around it: a frame says its own address, not its page's
        let mut at = Some(h);
        let mut site = String::new();
        for _ in 0..200 {
            let Some(h) = at else { break };
            if h.text("AXRole").as_deref() == Some("AXWebArea") {
                site = h.text("AXURL").unwrap_or_default();
                break;
            }
            at = h.one("AXParent");
        }
        Place { app, site }
    }

    fn apps(&mut self) -> Vec<String> {
        // the open ones first
        let mut out: Vec<String> = autoreleasepool(|_| {
            NSWorkspace::sharedWorkspace()
                .runningApplications()
                .iter()
                .filter(|a| a.activationPolicy() == NSApplicationActivationPolicy::Regular)
                .filter_map(|a| a.localizedName().map(|n| n.to_string()))
                .collect()
        });
        let mut rest: Vec<String> = installed().into_iter().map(|(n, _)| n).collect();
        rest.sort_by_key(|n| n.to_lowercase());
        for n in rest {
            if !out.iter().any(|o| plain(o) == plain(&n)) {
                out.push(n);
            }
        }
        out
    }
}

fn running(pid: i32) -> Option<Retained<NSRunningApplication>> {
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
}

/// The app in front. (Asked of Accessibility: AppKit only knows while its own loop turns, which Fusion's doesn't.)
fn front() -> Result<Front, String> {
    // SAFETY: takes nothing and gives an element for the whole computer.
    let all = Ax(unsafe { AXUIElement::new_system_wide() });
    let app = all.one("AXFocusedApplication");
    let pid = app
        .and_then(|a| a.pid())
        .ok_or("No app is in front.".to_string())?;
    Ok(Front {
        pid,
        app: Ax::of_app(pid),
    })
}

fn secret(h: &Ax) -> bool {
    h.text("AXSubrole").as_deref() == Some("AXSecureTextField")
}

/// The address of the page a window shows: the first one down its tree, not too deep.
fn web_area(h: &Ax, deep: usize) -> Option<String> {
    if h.text("AXRole").as_deref() == Some("AXWebArea") {
        return h.text("AXURL");
    }
    if deep > 14 {
        return None;
    }
    h.many("AXChildren")
        .iter()
        .take(30)
        .find_map(|c| web_area(c, deep + 1))
}

fn role(ax: &str, sub: &str, parent: &str) -> Role {
    match (ax, sub) {
        (_, "AXSwitch" | "AXToggle") => Role::Switch,
        (_, "AXTabButton") => Role::Tab,
        ("AXRadioButton", _) if parent == "AXTabGroup" => Role::Tab,
        (
            "AXButton" | "AXMenuButton" | "AXDisclosureTriangle" | "AXColorWell" | "AXDockItem",
            _,
        ) => Role::Button,
        ("AXTextField" | "AXTextArea" | "AXComboBox" | "AXSearchField" | "AXDateField", _) => {
            Role::Field
        }
        ("AXCheckBox", _) => Role::Checkbox,
        ("AXRadioButton", _) => Role::Radio,
        ("AXPopUpButton", _) => Role::Choice,
        ("AXMenuItem", _) => Role::MenuItem,
        ("AXRow", _) => Role::Row,
        ("AXLink", _) => Role::Link,
        ("AXSlider" | "AXIncrementor" | "AXStepper", _) => Role::Slider,
        ("AXStaticText" | "AXHeading", _) => Role::Text,
        ("AXImage", _) => Role::Picture,
        _ => Role::Other,
    }
}

impl Walk {
    fn inside(&mut self, h: &Ax, groups: &[String], deep: usize) {
        let kids = h.many("AXChildren");
        let role = h.text("AXRole").unwrap_or_default();
        for k in kids {
            self.add(&k, &role, groups, deep + 1);
        }
    }

    /// The words in a row or a cell, in order.
    fn words(&mut self, h: &Ax, deep: usize, out: &mut Vec<String>) {
        if out.len() >= 6 || deep > 8 || self.seen > MOST || Instant::now() > self.until {
            return;
        }
        self.seen += 1;
        let Some(a) = h.all() else { return };
        let says = |i: usize| text_of(&a[i]).filter(|s| !s.trim().is_empty());
        let r = says(0).unwrap_or_default();
        if secret(h) {
            return;
        }
        let said = match r.as_str() {
            "AXStaticText" | "AXTextField" | "AXTextArea" | "AXHeading" => says(4).or(says(2)),
            "AXImage" | "AXButton" | "AXCheckBox" => None,
            _ => says(3),
        };
        match said {
            Some(s) => out.push(s),
            None => {
                for k in elements(&a[10]) {
                    self.words(&k, deep + 1, out);
                }
            }
        }
    }

    fn add(&mut self, h: &Ax, parent: &str, groups: &[String], deep: usize) {
        if self.seen >= MOST || deep > 60 || Instant::now() > self.until {
            return;
        }
        self.seen += 1;
        let Some(a) = h.all() else { return };
        let says = |i: usize| text_of(&a[i]).filter(|s| !s.trim().is_empty());
        let (ax, sub) = (says(0).unwrap_or_default(), says(1).unwrap_or_default());
        let place = pair(&a[8], AXValueType::CGPoint).zip(pair(&a[9], AXValueType::CGSize));
        let frame: Frame = place.map_or([0.0; 4], |((x, y), (w, h))| [x, y, w, h]);
        // what's scrolled out of the window isn't on the screen (menus reach outside it)
        let [l, t, w, hi] = self.view;
        let out = place.is_some()
            && ax != "AXMenu"
            && ax != "AXMenuItem"
            && (frame[0] >= l + w
                || frame[1] >= t + hi
                || frame[0] + frame[2] <= l
                || frame[1] + frame[3] <= t);
        if out && frame[2] > 0.0 && frame[3] > 0.0 {
            return;
        }
        let r = role(&ax, &sub, parent);
        let is_secret = sub == "AXSecureTextField";
        let titled = || {
            a[13]
                .downcast_ref::<AXUIElement>()
                .map(|t| Ax(t.retain()))
                .and_then(|t| t.text("AXValue").or_else(|| t.text("AXTitle")))
                .filter(|s| !s.trim().is_empty())
        };
        let mut groups = groups.to_vec();
        match r {
            Role::Other => {
                // a group with a name says where what's in it is
                if matches!(
                    ax.as_str(),
                    "AXGroup"
                        | "AXToolbar"
                        | "AXOutline"
                        | "AXTable"
                        | "AXList"
                        | "AXSheet"
                        | "AXScrollArea"
                        | "AXTabGroup"
                        | "AXSplitGroup"
                        | "AXLandmarkNavigation"
                ) && let Some(n) = says(2).or_else(|| says(3))
                    && groups.last() != Some(&n)
                {
                    groups.push(n);
                }
            }
            Role::Text => {
                if let Some(n) = says(4).or_else(|| says(2)).or_else(|| says(3)) {
                    let mut e = Element::new(Role::Text, &n);
                    e.frame = frame;
                    e.inside = groups;
                    self.keep(e, h);
                } else {
                    self.inside(h, &groups, deep);
                }
                return;
            }
            _ => {
                let mut n = says(2).or_else(|| says(3)).or_else(titled);
                let mut e = Element::new(r, "");
                match r {
                    Role::Row => {
                        let mut words = Vec::new();
                        for k in elements(&a[10]) {
                            self.words(&k, 0, &mut words);
                        }
                        words.dedup();
                        n = n.or_else(|| (!words.is_empty()).then(|| words.join(" · ")));
                    }
                    Role::Field => {
                        n = n.or_else(|| says(12));
                        if !is_secret {
                            e.value = text_of(&a[4])
                                .unwrap_or_default()
                                .chars()
                                .take(4000)
                                .collect();
                        }
                    }
                    Role::Checkbox | Role::Switch => {
                        e.value = match says(4).as_deref() {
                            Some("1") => "on",
                            Some("2") => "partly on",
                            _ => "off",
                        }
                        .into();
                    }
                    Role::Radio | Role::Tab => e.picked = says(4).as_deref() == Some("1"),
                    Role::Choice | Role::Slider => e.value = says(4).unwrap_or_default(),
                    Role::Link if n.is_none() => {
                        let mut words = Vec::new();
                        for k in elements(&a[10]) {
                            self.words(&k, 0, &mut words);
                        }
                        n = (!words.is_empty()).then(|| words.join(" "));
                    }
                    _ => {}
                }
                e.name = n
                    .or_else(|| says(11))
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                e.enabled = text_of(&a[5]).as_deref() != Some("0");
                e.focused = says(6).as_deref() == Some("1");
                e.picked |= says(7).as_deref() == Some("1");
                e.secret = is_secret || r == Role::Field && crate::screen::private(&e.name);
                if e.secret {
                    e.value.clear();
                }
                e.inside.clone_from(&groups);
                e.frame = frame;
                // (lines between menu items, and pictures that only decorate)
                let nothing = matches!(r, Role::MenuItem | Role::Picture) && e.name.is_empty();
                if !nothing {
                    self.keep(e, h);
                }
                // buttons in a row can be pressed too; its words were read above
                if r == Role::Row {
                    let from = self.found.len();
                    for k in elements(&a[10]) {
                        self.add(&k, &ax, &groups, deep + 1);
                    }
                    self.only_extra(from);
                    return;
                }
                if !matches!(r, Role::MenuItem | Role::Choice | Role::Tab) {
                    // (a button's own words say its name again)
                    return;
                }
            }
        }
        // a long list says which of its rows can be seen
        let rows = elements(&a[14]);
        let kids = if rows.is_empty() {
            elements(&a[10])
        } else {
            rows
        };
        for k in kids {
            self.add(&k, &ax, &groups, deep + 1);
        }
    }

    fn keep(&mut self, e: Element, h: &Ax) {
        self.found.push(e);
        self.handles.push(h.clone());
    }

    /// Of what a row holds (from `from` on), only what does something its row doesn't.
    fn only_extra(&mut self, from: usize) {
        let row = self
            .found
            .get(from.wrapping_sub(1))
            .map(|r| r.name.clone())
            .unwrap_or_default();
        let mut i = from;
        while i < self.found.len() {
            let e = &self.found[i];
            let again = e.role == Role::Field && !e.focused && row.contains(e.value.as_str());
            if matches!(e.role, Role::Text | Role::Picture) || again {
                self.found.remove(i);
                self.handles.remove(i);
            } else {
                i += 1;
            }
        }
    }
}

/// Whether a point belongs to the app in front: a click mustn't land in a window that came over it.
fn mine(at: CGPoint) -> Result<(), String> {
    let f = front()?;
    // SAFETY: takes nothing and gives an element for the whole computer.
    let all = Ax(unsafe { AXUIElement::new_system_wide() });
    let mut e: *const AXUIElement = std::ptr::null();
    #[expect(clippy::cast_possible_truncation, reason = "points on a screen")]
    // SAFETY: `e` is a place for one pointer; on success it holds an object this call has retained for us.
    let err = unsafe {
        all.0
            .copy_element_at_position(at.x as f32, at.y as f32, NonNull::from(&mut e))
    };
    let Some(e) = NonNull::new(e.cast_mut()).filter(|_| err == AXError::Success) else {
        return Ok(()); // (some apps don't say)
    };
    // SAFETY: a retained, non-null element, whose count is ours to keep (the Copy rule).
    let e = Ax(unsafe { CFRetained::from_raw(e) });
    match e.pid() {
        // (menus and panels an app shows may belong to a helper of macOS's own)
        Some(p)
            if p != f.pid
                && running(p).is_some_and(|r| {
                    r.activationPolicy() == NSApplicationActivationPolicy::Regular
                }) =>
        {
            Err("Another app's window is in the way.".into())
        }
        _ => Ok(()),
    }
}

fn click(at: [f64; 2], button: Side, times: u8) -> Result<(), String> {
    let at = CGPoint { x: at[0], y: at[1] };
    mine(at)?;
    let (down, up, b) = match button {
        Side::Left => (
            CGEventType::LeftMouseDown,
            CGEventType::LeftMouseUp,
            CGMouseButton::Left,
        ),
        Side::Right => (
            CGEventType::RightMouseDown,
            CGEventType::RightMouseUp,
            CGMouseButton::Right,
        ),
    };
    let moved = CGEvent::new_mouse_event(None, CGEventType::MouseMoved, at, b);
    post(moved.as_deref());
    std::thread::sleep(Duration::from_millis(30));
    for n in 1..=i64::from(times.clamp(1, 3)) {
        for kind in [down, up] {
            let e = CGEvent::new_mouse_event(None, kind, at, b);
            CGEvent::set_integer_value_field(e.as_deref(), CGEventField::MouseEventClickState, n);
            post(e.as_deref());
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    Ok(())
}

fn post(e: Option<&CGEvent>) {
    CGEvent::set_integer_value_field(e, CGEventField::EventSourceUserData, OURS);
    CGEvent::post(CGEventTapLocation::HIDEventTap, e);
}

fn key(code: u16, letters: &[u16], flags: CGEventFlags) {
    for down in [true, false] {
        let e = CGEvent::new_keyboard_event(None, code, down);
        CGEvent::set_flags(e.as_deref(), flags);
        if !letters.is_empty() {
            // SAFETY: `letters` is a live slice of as many letters as is said, copied by the call.
            unsafe {
                CGEvent::keyboard_set_unicode_string(
                    e.as_deref(),
                    letters.len() as _,
                    letters.as_ptr(),
                );
            }
        }
        post(e.as_deref());
    }
}

/// Type words, a few letters at a time; `still` says before each few whether to go on.
fn letters(text: &str, still: &mut dyn FnMut() -> Result<(), String>) -> Result<(), String> {
    let none = CGEventFlags::empty();
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            still()?;
            key(36, &[], none);
            std::thread::sleep(Duration::from_millis(30));
        }
        let all: Vec<char> = line.chars().collect();
        for few in all.chunks(8) {
            still()?;
            let few: String = few.iter().collect();
            key(0, &few.encode_utf16().collect::<Vec<_>>(), none);
            std::thread::sleep(Duration::from_millis(12));
        }
    }
    Ok(())
}

/// Where each key is on a keyboard. The letter goes along with it, so another layout presses the same one.
fn code(k: &str) -> Option<u16> {
    const LETTERS: &str = "asdfhgzxcv\u{0}bqweryt123465=97-80]ou[ip\u{0}lj'k;\\,/nm.\u{0}\u{0}`";
    Some(match k {
        "return" => 36,
        "tab" => 48,
        "space" => 49,
        "delete" => 51,
        "escape" => 53,
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        "home" => 115,
        "end" => 119,
        "pageup" => 116,
        "pagedown" => 121,
        "forwarddelete" => 117,
        k => {
            let mut c = k.chars();
            let (c, None) = (c.next()?, c.next()) else {
                return None;
            };
            u16::try_from(LETTERS.chars().position(|l| l == c && l != '\0')?).ok()?
        }
    })
}

fn keys(said: &str) -> Result<(), String> {
    let mut flags = CGEventFlags::empty();
    let mut last = "";
    for p in said.split('+') {
        match p {
            "cmd" => flags |= CGEventFlags::MaskCommand,
            "ctrl" => flags |= CGEventFlags::MaskControl,
            "alt" => flags |= CGEventFlags::MaskAlternate,
            "shift" => flags |= CGEventFlags::MaskShift,
            p => last = p,
        }
    }
    let code = code(last).ok_or_else(|| format!("There is no key {last}."))?;
    if last == "escape" {
        OUR_ESC.store(millis(), Ordering::Release);
    }
    let letter: Vec<u16> = if last.chars().count() == 1 {
        last.encode_utf16().collect()
    } else {
        Vec::new()
    };
    key(code, &letter, flags);
    Ok(())
}

static OUR_ESC: AtomicU64 = AtomicU64::new(0);

fn millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(0))
}

/// While something uses the computer, Esc stops it, whatever app is in front.
pub(crate) fn watch_esc() {
    let watch = || {
        while crate::turn::taken() {
            // (not the one a step pressed itself)
            let ours = millis().saturating_sub(OUR_ESC.load(Ordering::Acquire)) < 400;
            if !ours && CGEventSource::key_state(CGEventSourceStateID::HIDSystemState, 53) {
                crate::turn::stop();
            }
            std::thread::sleep(Duration::from_millis(12));
        }
    };
    // (without it, Stop in Fusion still works)
    let _ = std::thread::Builder::new().name("esc".into()).spawn(watch);
}

/// The apps there are, by the names people see, and where each is.
fn installed() -> Vec<(String, PathBuf)> {
    let mut dirs = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/Applications/Utilities"),
        PathBuf::from("/System/Applications"),
        PathBuf::from("/System/Applications/Utilities"),
        PathBuf::from("/System/Library/CoreServices/Applications"),
    ];
    if let Some(h) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(h).join("Applications"));
    }
    let mut out = vec![(
        "Finder".to_string(),
        PathBuf::from("/System/Library/CoreServices/Finder.app"),
    )];
    for d in dirs {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "app") {
                let shown = objc2_foundation::NSFileManager::defaultManager()
                    .displayNameAtPath(&NSString::from_str(&p.to_string_lossy()))
                    .to_string();
                let n = shown.strip_suffix(".app").unwrap_or(&shown).to_string();
                out.push((n, p));
            }
        }
    }
    out
}

fn open(app: &str) -> Result<(), String> {
    let all = installed();
    let want = plain(app);
    let file = |p: &PathBuf| p.file_stem().map(|s| plain(&s.to_string_lossy()));
    let found = all
        .iter()
        .find(|(n, p)| plain(n) == want || file(p).as_deref() == Some(&want))
        .or_else(|| {
            // "settings", "chrome": part of one app's name only
            let mut part = all.iter().filter(|(n, _)| plain(n).contains(&want));
            part.next()
                .filter(|_| part.next().is_none() && want.chars().count() > 3)
        });
    let Some((shown, path)) = found else {
        return Err(format!("There is no app called {}.", tidy(app, 60)));
    };
    let done = std::process::Command::new("/usr/bin/open")
        .arg("-a")
        .arg(path)
        .status();
    if !done.is_ok_and(|s| s.success()) {
        return Err(format!("{shown} didn't open."));
    }
    let until = Instant::now() + Duration::from_secs(15);
    while Instant::now() < until {
        let there = front()
            .ok()
            .and_then(|f| running(f.pid))
            .and_then(|r| r.bundleURL())
            .and_then(|u| u.path())
            .is_some_and(|p| {
                let p = PathBuf::from(p.to_string());
                p == *path || p.file_name() == path.file_name()
            });
        if there {
            return Ok(());
        }
        if crate::turn::stopping() {
            return Err("Stopped.".into());
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Err(format!("{shown} didn't come to the front."))
}

/// The size and place of the window in front, for a picture of it.
pub fn window() -> Option<Frame> {
    front().ok()?.app.one("AXFocusedWindow")?.frame()
}
