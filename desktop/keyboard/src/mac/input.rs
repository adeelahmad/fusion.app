//! The input method itself. macOS makes one [`Controller`] for each text field's app and sends it the keys; what's
//! typed so far is shown underlined in the app (its "marked text") until it's typed for good.

use super::{data, list::List, ID};
use fusion_dictionary::typing::{Did, Key, Typing};
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, Bool};
use objc2::{define_class, msg_send, sel, AnyThread, ClassType, DefinedClass, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSEventType};
use objc2_core_graphics::{CGEvent, CGEventField};
use objc2_foundation::{NSDictionary, NSNotFound, NSObjectProtocol, NSPoint, NSRange, NSRect, NSSize, NSString};
use objc2_input_method_kit::{IMKInputController, IMKServer};
use std::cell::{OnceCell, RefCell};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Typing stops this long before the archive is searched.
const PAUSE: Duration = Duration::from_millis(150);

/// Which search is the newest: an older one isn't sent.
static SEARCHES: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static WORDS: RefCell<data::Words> = RefCell::default();
    static LIST: OnceCell<List> = const { OnceCell::new() };
    /// The one with the keys now, and the app it types into.
    static NOW: RefCell<Option<(Weak<Controller>, Retained<AnyObject>)>> = const { RefCell::new(None) };
}

pub fn run() -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("not the main thread")?;
    let _ = Controller::class(); // registered before macOS looks it up by the name in Info.plist
    let app = NSApplication::sharedApplication(mtm);
    let name = NSString::from_str(&format!("{ID}_Connection"));
    // SAFETY: the connection's name (as in Info.plist) and this bundle's id; kept until the program ends.
    let server = unsafe { IMKServer::initWithName_bundleIdentifier(IMKServer::alloc(), Some(&name), Some(&NSString::from_str(ID))) };
    if server.is_none() {
        return Err("macOS didn't open the keyboard's connection. Is it running already?".into());
    }
    app.run();
    drop(server);
    Ok(())
}

pub struct State {
    typing: RefCell<Typing>,
    /// Something is shown underlined in the app.
    marked: std::cell::Cell<bool>,
}

define_class!(
    // SAFETY: IMKInputController is made to be subclassed; its initializer is called below; there's no Drop.
    #[unsafe(super(IMKInputController))]
    #[name = "FusionInputController"]
    #[ivars = State]
    pub struct Controller;

    // SAFETY: NSObjectProtocol has no rules of its own.
    unsafe impl NSObjectProtocol for Controller {}

    impl Controller {
        #[unsafe(method_id(initWithServer:delegate:client:))]
        fn init(
            this: objc2::rc::Allocated<Self>,
            server: Option<&IMKServer>,
            delegate: Option<&AnyObject>,
            client: Option<&AnyObject>,
        ) -> Option<Retained<Self>> {
            let this = this.set_ivars(State { typing: RefCell::default(), marked: std::cell::Cell::new(false) });
            // SAFETY: the designated initializer, given what macOS gave this one.
            unsafe { msg_send![super(this), initWithServer: server, delegate: delegate, client: client] }
        }

        #[unsafe(method(handleEvent:client:))]
        fn handle(&self, event: Option<&NSEvent>, client: Option<&AnyObject>) -> Bool {
            let (Some(event), Some(client)) = (event, client) else { return Bool::NO };
            if event.r#type() != NSEventType::KeyDown {
                return Bool::NO;
            }
            self.is_now(client);
            if by_fusion(event) {
                // Quick Search types what you picked: not a word to suggest for
                self.finish(Some(client));
                return Bool::NO;
            }
            Bool::new(self.keys(event, client))
        }

        #[unsafe(method(activateServer:))]
        fn activate(&self, client: Option<&AnyObject>) {
            if let Some(c) = client {
                self.is_now(c);
            }
        }

        #[unsafe(method(deactivateServer:))]
        fn deactivate(&self, client: Option<&AnyObject>) {
            self.finish(client);
            NOW.with_borrow_mut(|n| {
                if n.as_ref().is_some_and(|(c, _)| c.load().is_none_or(|c| std::ptr::eq(&*c, self))) {
                    *n = None;
                }
            });
        }

        #[unsafe(method(commitComposition:))]
        fn commit(&self, client: Option<&AnyObject>) {
            self.finish(client);
        }
    }
);

fn by_fusion(event: &NSEvent) -> bool {
    let event = event.CGEvent();
    event.is_some_and(|e| CGEvent::integer_value_field(Some(&e), CGEventField::EventSourceUserData) == desktop_core::fusion::TYPED)
}

/// What a key means here.
fn key(event: &NSEvent) -> Vec<Key> {
    let flags = event.modifierFlags();
    if flags.intersects(NSEventModifierFlags::Command | NSEventModifierFlags::Control) {
        return vec![Key::Other];
    }
    match event.keyCode() {
        51 => return vec![Key::Backspace],
        36 | 76 => return vec![Key::Enter],
        48 => return vec![Key::Tab],
        53 => return vec![Key::Escape],
        126 => return vec![Key::Up],
        125 => return vec![Key::Down],
        _ => {}
    }
    let typed = event.characters().map(|c| c.to_string()).unwrap_or_default();
    typed
        .chars()
        // the function keys come as private characters (NSUpArrowFunctionKey and the like)
        .map(|c| if c.is_control() || ('\u{f700}'..='\u{f8ff}').contains(&c) { Key::Other } else { Key::Char(c) })
        .collect()
}

impl Controller {
    fn is_now(&self, client: &AnyObject) {
        use objc2::Message;
        NOW.set(Some((Weak::from_retained(&self.retain()), client.retain())));
    }

    /// True: the key is done with.
    fn keys(&self, event: &NSEvent, client: &AnyObject) -> bool {
        // none: the first half of an accent (Option-E); the app puts the two together
        let keys = key(event);
        let index = WORDS.with_borrow_mut(data::Words::index);
        let several = keys.len() > 1;
        let mut handled = false;
        for k in keys {
            let did = self.ivars().typing.borrow_mut().key(k, &index);
            handled = did.handled;
            self.apply(did, client);
            if let (true, false, Key::Char(c)) = (several, handled, k) {
                // one key that types several letters: what isn't held is typed here, in order
                insert(client, &c.to_string());
                handled = true;
            }
        }
        handled
    }

    /// Types what's to be typed, shows what's held and the list, and starts a search.
    fn apply(&self, did: Did, client: &AnyObject) {
        if let Some(text) = &did.commit {
            insert(client, text);
            self.ivars().marked.set(false);
        }
        let (held, picks, at) = {
            let t = self.ivars().typing.borrow();
            let (p, at) = t.picks();
            (t.held().to_string(), p.to_vec(), at)
        };
        if !held.is_empty() || self.ivars().marked.get() {
            mark(client, &held);
            self.ivars().marked.set(!held.is_empty());
        }
        if picks.is_empty() {
            hide();
        } else if let Some(mtm) = MainThreadMarker::new() {
            LIST.with(|l| l.get_or_init(|| List::new(mtm)).show(&picks, at, line(client)));
        }
        if let Some(pick) = did.picked {
            data::used(pick);
        }
        if let Some(q) = did.search {
            search(q);
        }
    }

    /// The app lost the keys, or another keyboard was chosen: what's held is typed as it is.
    fn finish(&self, client: Option<&AnyObject>) {
        let left = self.ivars().typing.borrow_mut().end();
        if let (Some(text), Some(client)) = (left, client) {
            insert(client, &text);
        }
        self.ivars().marked.set(false);
        hide();
    }
}

fn hide() {
    LIST.with(|l| {
        if let Some(l) = l.get() {
            l.hide();
        }
    });
}

fn now() -> Option<(Retained<Controller>, Retained<AnyObject>)> {
    NOW.with_borrow(|n| n.as_ref().and_then(|(c, client)| Some((c.load()?, client.clone()))))
}

/// Suggestion `n` was clicked.
pub fn clicked(n: usize) {
    if let Some((c, client)) = now() {
        let did = c.ivars().typing.borrow_mut().pick(n);
        c.apply(did, &client);
    }
}

/// Searches when the typing stops for a moment, away from the keys; what's found is shown if it's still wanted.
fn search(q: String) {
    let mine = SEARCHES.fetch_add(1, Ordering::Relaxed) + 1;
    std::thread::spawn(move || {
        std::thread::sleep(PAUSE);
        if SEARCHES.load(Ordering::Relaxed) != mine {
            return;
        }
        let picks = data::search(&q);
        dispatch2::DispatchQueue::main().exec_async(move || {
            if let Some((c, client)) = now() {
                let wanted = c.ivars().typing.borrow_mut().found(&q, picks);
                if wanted {
                    c.apply(Did::default(), &client);
                }
            }
        });
    });
}

/// "Where the marked text is, or the cursor."
fn here() -> NSRange {
    NSRange::new(NSNotFound as usize, NSNotFound as usize)
}

fn answers(client: &AnyObject, what: objc2::runtime::Sel) -> bool {
    // SAFETY: every client is an NSObject.
    unsafe { msg_send![client, respondsToSelector: what] }
}

fn insert(client: &AnyObject, text: &str) {
    if answers(client, sel!(insertText:replacementRange:)) {
        // SAFETY: IMKTextInput's method, with the text and a range as it says.
        unsafe { msg_send![client, insertText: &*NSString::from_str(text), replacementRange: here()] }
    }
}

fn mark(client: &AnyObject, text: &str) {
    if answers(client, sel!(setMarkedText:selectionRange:replacementRange:)) {
        let end = NSRange::new(text.encode_utf16().count(), 0);
        let text = NSString::from_str(text);
        // SAFETY: IMKTextInput's method; the cursor is at the text's end.
        unsafe { msg_send![client, setMarkedText: &*text, selectionRange: end, replacementRange: here()] }
    }
}

/// Where the text is on the screen.
fn line(client: &AnyObject) -> NSRect {
    let mut rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0));
    if answers(client, sel!(attributesForCharacterIndex:lineHeightRectangle:)) {
        // SAFETY: IMKTextInput's method; it writes the rectangle, alive for the call.
        let _: Option<Retained<NSDictionary>> =
            unsafe { msg_send![client, attributesForCharacterIndex: 0usize, lineHeightRectangle: &mut rect] };
    }
    rect
}

#[cfg(test)]
mod tests {
    //! The real input method, given key events as macOS gives them, typing into a stand-in for an app's text field.

    use super::*;
    use desktop_core::fusion as P;
    use fusion_dictionary::{Entry, Kind, Store, FILE};
    use objc2::rc::Allocated;
    use objc2_foundation::NSObject;

    #[derive(Default)]
    pub struct Shown {
        text: RefCell<String>,
        marked: RefCell<String>,
    }

    define_class!(
        // SAFETY: NSObject has no rules for subclasses; there's no Drop.
        #[unsafe(super(NSObject))]
        #[name = "FusionTestField"]
        #[ivars = Shown]
        struct Field;

        impl Field {
            #[unsafe(method_id(init))]
            fn init(this: Allocated<Self>) -> Option<Retained<Self>> {
                let this = this.set_ivars(Shown::default());
                // SAFETY: NSObject's initializer.
                unsafe { msg_send![super(this), init] }
            }

            #[unsafe(method(insertText:replacementRange:))]
            fn insert(&self, text: &NSString, _at: NSRange) {
                self.ivars().text.borrow_mut().push_str(&text.to_string());
                self.ivars().marked.borrow_mut().clear();
            }

            #[unsafe(method(setMarkedText:selectionRange:replacementRange:))]
            fn mark(&self, text: &NSString, _selected: NSRange, _at: NSRange) {
                *self.ivars().marked.borrow_mut() = text.to_string();
            }
        }
    );

    fn press(c: char) -> Retained<NSEvent> {
        let (code, text) = match c {
            '⌫' => (51, "\u{7f}".to_string()),
            '⏎' => (36, "\r".to_string()),
            '⇥' => (48, "\t".to_string()),
            '⎋' => (53, "\u{1b}".to_string()),
            '↓' => (125, "\u{f701}".to_string()),
            c => (0, c.to_string()),
        };
        let text = NSString::from_str(&text);
        NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown, NSPoint::new(0.0, 0.0), NSEventModifierFlags::empty(), 0.0, 0, None, &text, &text, false, code,
        )
        .unwrap()
    }

    /// Types `keys`; what the keyboard leaves to the app, the app types.
    fn typed(c: &Controller, field: &Field, keys: &str) {
        for k in keys.chars() {
            // SAFETY: the method above, with an event and an object.
            let took: bool = unsafe { msg_send![c, handleEvent: &*press(k), client: field] };
            if !took {
                let mut text = field.ivars().text.borrow_mut();
                match k {
                    '⌫' => drop(text.pop()),
                    '⏎' => text.push('\n'),
                    '⇥' => text.push('\t'),
                    '⎋' | '↓' => {}
                    k => text.push(k),
                }
            }
        }
    }

    #[test]
    fn keys_become_words_from_the_dictionary_in_the_app() {
        // a home of the test's own; the only test here that reads the dictionary
        let home = std::env::temp_dir().join(format!("fusion-keyboard-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("FUSION_HOME", &home);
        let snippet = Entry { shortcut: ";addr".into(), ..Entry::new("a", Kind::Snippet, "12 Example Street", 1) };
        let mut store = Store::open(&P::space_home(&home).join(FILE)).unwrap();
        for e in [Entry::new("w", Kind::Word, "Postgres", 1), snippet] {
            store.add(e).unwrap();
        }

        // SAFETY: its own plain initializer.
        let field: Retained<Field> = unsafe { msg_send![Field::alloc(), init] };
        let none: Option<&AnyObject> = None;
        // SAFETY: the designated initializer; no server, and no client: it takes only macOS's own kind and raises for
        // any other. Each call below names the field, as macOS names the app.
        let c: Retained<Controller> =
            unsafe { msg_send![Controller::alloc(), initWithServer: None::<&IMKServer>, delegate: none, client: none] };
        let shown = field.ivars();

        typed(&c, &field, "I use pos");
        assert_eq!((shown.text.borrow().as_str(), shown.marked.borrow().as_str()), ("I use ", "pos"));
        typed(&c, &field, "⇥, at ;addr.");
        assert_eq!(shown.text.borrow().as_str(), "I use Postgres, at 12 Example Street.");
        typed(&c, &field, "⏎plain words⌫");
        assert_eq!(shown.text.borrow().as_str(), "I use Postgres, at 12 Example Street.\nplain word");

        // the app loses the keys: what's held stays as it was typed
        typed(&c, &field, " pos");
        // SAFETY: as macOS calls it.
        unsafe { msg_send![&c, deactivateServer: &*field] }
        assert!(shown.text.borrow().ends_with("word pos"));
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn what_quick_search_types_isnt_taken_for_your_typing() {
        let event = CGEvent::new_keyboard_event(None, 0, true).unwrap();
        assert!(!by_fusion(&NSEvent::eventWithCGEvent(&event).unwrap()));
        CGEvent::set_integer_value_field(Some(&event), CGEventField::EventSourceUserData, desktop_core::fusion::TYPED);
        assert!(by_fusion(&NSEvent::eventWithCGEvent(&event).unwrap()));
    }
}
