//! The Share window, and getting what was shared out of the app that shared it.

use std::cell::{OnceCell, RefCell};
use std::ffi::CStr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

use block2::{ManualBlockEncoding, RcBlock};
use fusion_send::{Choices, Sent, With};
use fusion_send_mac as F;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, sel, ClassType, DefinedClass, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibility, NSButton, NSColor, NSComboBox, NSControlTextEditingDelegate, NSFont, NSGridView, NSLayoutConstraint, NSLineBreakMode,
    NSStackView, NSTextField, NSTextFieldDelegate, NSTokenField, NSTokenFieldDelegate, NSUserInterfaceLayoutOrientation, NSView,
    NSViewController,
};
use objc2_foundation::{
    NSArray, NSCocoaErrorDomain, NSEdgeInsets, NSError, NSExtensionItem, NSInteger, NSItemProvider, NSSecureCoding, NSSize, NSString, NSURL,
};

/// One thing that was shared.
enum Piece {
    File(PathBuf),
    /// A copy made here, to be dropped once it's sent.
    Copy(PathBuf),
    Link(String),
    Text(String),
    /// It couldn't be read.
    No(String),
}

/// The pieces as they come (which one, and what it is), and how many there will be.
type Coming = (Receiver<(usize, Piece)>, usize);

#[derive(Default)]
struct Ivars {
    fields: OnceCell<Fields>,
    choices: OnceCell<Choices>,
    coming: RefCell<Option<Coming>>,
    title: RefCell<String>,
}

struct Fields {
    what: Retained<NSTextField>,
    note: Retained<NSTextField>,
    people: Retained<NSTokenField>,
    tags: Retained<NSTokenField>,
    collection: Retained<NSComboBox>,
    send: Retained<NSButton>,
}

define_class!(
    // SAFETY: NSViewController has no rules for subclasses that aren't kept (loadView sets the view); no Drop.
    #[unsafe(super(NSViewController))]
    #[thread_kind = MainThreadOnly]
    #[name = "FusionShareController"]
    #[ivars = Ivars]
    struct Share;

    unsafe impl NSObjectProtocol for Share {}
    unsafe impl NSControlTextEditingDelegate for Share {}
    unsafe impl NSTextFieldDelegate for Share {}

    unsafe impl NSTokenFieldDelegate for Share {
        /// The people or tags that start like what's typed.
        #[unsafe(method_id(tokenField:completionsForSubstring:indexOfToken:indexOfSelectedItem:))]
        fn complete(&self, field: &NSTokenField, typed: &NSString, _token: NSInteger, _selected: *mut NSInteger) -> Option<Retained<NSArray>> {
            self.starts(field, &typed.to_string())
        }
    }

    impl Share {
        #[unsafe(method_id(initWithNibName:bundle:))]
        fn init(this: objc2::rc::Allocated<Self>, nib: Option<&NSString>, bundle: Option<&AnyObject>) -> Retained<Self> {
            let this = this.set_ivars(Ivars::default());
            // SAFETY: the superclass's own init, with what it was given.
            unsafe { msg_send![super(this), initWithNibName: nib, bundle: bundle] }
        }

        #[unsafe(method(loadView))]
        fn load_view(&self) {
            self.draw();
            self.take();
        }

        #[unsafe(method(send:))]
        fn send(&self, _from: Option<&AnyObject>) {
            self.sends();
        }

        #[unsafe(method(cancel:))]
        fn cancel(&self, _from: Option<&AnyObject>) {
            self.stops();
        }
    }
);

fn words(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}

impl Share {
    fn starts(&self, field: &NSTokenField, typed: &str) -> Option<Retained<NSArray>> {
        let choices = self.ivars().choices.get()?;
        let people = self.ivars().fields.get().is_some_and(|f| std::ptr::eq(&*f.people, field));
        let typed = typed.to_lowercase();
        let names = if people { &choices.people } else { &choices.tags };
        let hits: Vec<_> = names.iter().filter(|n| n.to_lowercase().starts_with(&typed)).take(8).map(|n| NSString::from_str(n)).collect();
        // SAFETY: an array of strings is an array of objects.
        Some(unsafe { Retained::cast_unchecked(NSArray::from_retained_slice(&hits)) })
    }

    fn stops(&self) {
        if let Some(c) = self.extensionContext() {
            // SAFETY: Foundation's own constant.
            let domain = unsafe { NSCocoaErrorDomain };
            c.cancelRequestWithError(&NSError::new(3072, domain)); // (NSUserCancelledError)
        }
    }

    /// The window: what's sent, the four things that can go with it, Cancel and Send.
    fn draw(&self) {
        let mtm = self.mtm();
        let choices = F::outbox().choices();
        let head = NSTextField::labelWithString(&words("Send to Fusion"), mtm);
        head.setFont(Some(&NSFont::boldSystemFontOfSize(15.0)));
        let what = NSTextField::labelWithString(&words("Getting it ready…"), mtm);
        what.setTextColor(Some(&NSColor::secondaryLabelColor()));
        what.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
        let note = NSTextField::new(mtm);
        let (people, tags) = (NSTokenField::new(mtm), NSTokenField::new(mtm));
        for f in [&people, &tags] {
            // SAFETY: this controller outlives its fields (they're in its view), and does what the protocol asks.
            unsafe { f.setDelegate(Some(ProtocolObject::from_ref(self))) };
        }
        let collection = NSComboBox::new(mtm);
        collection.setCompletes(true);
        for c in &choices.collections {
            // SAFETY: a string, which is what a combo box lists.
            unsafe { collection.addItemWithObjectValue(&words(c)) };
        }
        let rows: [(&str, &NSView, &str); 4] = [
            ("Note", &note, "Optional"),
            ("People", &people, "Names, with commas between"),
            ("Tags", &tags, "Tags, with commas between"),
            ("Collection", &collection, "Optional"),
        ];
        let mut grid = Vec::new();
        for (label, field, _) in &rows {
            let l = NSTextField::labelWithString(&words(label), mtm);
            grid.push(NSArray::from_slice(&[&**l as &NSView, field]));
        }
        note.setPlaceholderString(Some(&words(rows[0].2)));
        people.setPlaceholderString(Some(&words(rows[1].2)));
        tags.setPlaceholderString(Some(&words(rows[2].2)));
        collection.setPlaceholderString(Some(&words(rows[3].2)));
        note.setAccessibilityLabel(Some(&words("Note")));
        people.setAccessibilityLabel(Some(&words("People")));
        tags.setAccessibilityLabel(Some(&words("Tags")));
        collection.setAccessibilityLabel(Some(&words("Collection")));
        let form = NSGridView::gridViewWithViews(&NSArray::from_retained_slice(&grid), mtm);
        form.setRowSpacing(8.0);
        form.setColumnSpacing(10.0);

        // SAFETY: both are methods of this class, which outlives its buttons.
        let (cancel, send) = unsafe {
            (
                NSButton::buttonWithTitle_target_action(&words("Cancel"), Some(self), Some(sel!(cancel:)), mtm),
                NSButton::buttonWithTitle_target_action(&words("Send"), Some(self), Some(sel!(send:)), mtm),
            )
        };
        cancel.setKeyEquivalent(&words("\u{1b}"));
        send.setKeyEquivalent(&words("\r"));
        let buttons = NSStackView::stackViewWithViews(&NSArray::from_slice(&[&**cancel as &NSView, &**send]), mtm);

        let all = NSStackView::stackViewWithViews(&NSArray::from_slice(&[&**head as &NSView, &**what, &**form, &**buttons]), mtm);
        all.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        all.setAlignment(objc2_app_kit::NSLayoutAttribute::Leading);
        all.setSpacing(12.0);
        all.setEdgeInsets(NSEdgeInsets { top: 18.0, left: 20.0, bottom: 18.0, right: 20.0 });
        NSLayoutConstraint::activateConstraints(&NSArray::from_retained_slice(&[
            all.widthAnchor().constraintEqualToConstant(440.0),
            note.widthAnchor().constraintGreaterThanOrEqualToConstant(300.0),
            what.widthAnchor().constraintLessThanOrEqualToConstant(400.0),
            buttons.trailingAnchor().constraintEqualToAnchor_constant(&all.trailingAnchor(), -20.0),
        ]));
        self.setView(&all);
        self.setPreferredContentSize(NSSize::new(440.0, 280.0));
        let _ = self.ivars().choices.set(choices);
        let _ = self.ivars().fields.set(Fields { what, note, people, tags, collection, send });
    }

    /// Asks the other app for what it shares; it comes on threads of its own.
    fn take(&self) {
        let Some(c) = self.extensionContext() else { return };
        let (tell, coming) = channel();
        let mut n = 0;
        for item in c.inputItems().iter().filter_map(|i| i.downcast::<NSExtensionItem>().ok()) {
            let title = item.attributedTitle().or_else(|| item.attributedContentText());
            if let Some(t) = title.filter(|_| self.ivars().title.borrow().is_empty()) {
                *self.ivars().title.borrow_mut() = t.string().to_string();
            }
            for p in item.attachments().iter().flat_map(|a| a.iter()) {
                ask(&p, n, &tell);
                n += 1;
            }
        }
        if n == 0 {
            // an app that only gave words
            let _ = tell.send((0, Piece::Text(self.ivars().title.take())));
            n = 1;
        }
        let title = self.ivars().title.borrow().lines().next().unwrap_or_default().trim().to_string();
        let label = match n {
            1 if !title.is_empty() => title,
            1 => "1 item".into(),
            n => format!("{n} items"),
        };
        if let Some(f) = self.ivars().fields.get() {
            f.what.setStringValue(&words(&label));
        }
        *self.ivars().coming.borrow_mut() = Some((coming, n));
    }

    /// Puts it in Fusion's folder, away from this thread, then closes the window.
    fn sends(&self) {
        let (Some(f), Some((coming, n))) = (self.ivars().fields.get(), self.ivars().coming.borrow_mut().take()) else { return };
        let names = |t: &NSTokenField| t.stringValue().to_string().split(',').map(String::from).collect();
        let with = With {
            note: f.note.stringValue().to_string(),
            people: names(&f.people),
            tags: names(&f.tags),
            collection: f.collection.stringValue().to_string(),
        };
        f.send.setEnabled(false);
        f.what.setStringValue(&words("Sending…"));
        let title = self.ivars().title.borrow().clone();
        let me = F::ToMain::new(objc2::Message::retain(self), self.mtm());
        std::thread::spawn(move || {
            let mut pieces: Vec<(usize, Piece)> = coming.iter().take(n).collect();
            pieces.sort_by_key(|(i, _)| *i);
            let sent = put(pieces.into_iter().map(|(_, p)| p).collect(), title, with);
            F::on_main(move |mtm| {
                let me = me.get(mtm);
                if let Err(why) = sent {
                    F::say(&why, mtm);
                    return me.stops();
                }
                if let Some(c) = me.extensionContext() {
                    // SAFETY: nothing goes back to the other app, and nothing is asked for when it's done.
                    unsafe { c.completeRequestReturningItems_completionHandler(None, None) };
                }
            });
        });
    }
}

/// Everything that was shared, as one thing sent. Links and words after the first go in as things of their own.
fn put(pieces: Vec<Piece>, title: String, with: With) -> Result<(), String> {
    let mut first = Sent { title, with: with.clone(), ..Sent::from("share") };
    let (mut files, mut copies, mut more, mut why) = (Vec::new(), Vec::new(), Vec::new(), None);
    for p in pieces {
        match p {
            Piece::File(f) => files.push(f),
            Piece::Copy(f) => {
                files.push(f.clone());
                copies.push(f);
            }
            Piece::Link(u) if first.url.is_empty() => first.url = u,
            Piece::Link(u) => more.push(Sent { url: u, with: with.clone(), ..Sent::from("share") }),
            Piece::Text(t) if first.text.is_empty() => first.text = t,
            Piece::Text(t) => first.text.push_str(&format!("\n\n{t}")),
            Piece::No(e) => why = Some(e),
        }
    }
    let nothing = files.is_empty() && first.url.is_empty() && first.text.trim().is_empty();
    if let Some(e) = why.filter(|_| nothing) {
        return Err(e);
    }
    let to = F::outbox();
    let sent = to.send(first, &files).and_then(|_| more.into_iter().try_for_each(|m| to.send(m, &[]).map(drop)));
    for c in copies {
        let _ = c.parent().map(std::fs::remove_dir_all);
    }
    sent
}

/// What macOS calls with something it loaded, said to take any object (it would turn it into another kind otherwise).
struct AnyItem;
// SAFETY: a block of two object pointers that returns nothing, on 64-bit Macs.
unsafe impl ManualBlockEncoding for AnyItem {
    type Arguments = (*mut ProtocolObject<dyn NSSecureCoding>, *mut NSError);
    type Return = ();
    const ENCODING_CSTR: &'static CStr = c"v24@?0@8@16";
}

/// Asks for one attachment: where the file is, else the link, else the words, else a copy of whatever it is.
fn ask(p: &NSItemProvider, i: usize, tell: &Sender<(usize, Piece)>) {
    let is = |t: &str| p.hasItemConformingToTypeIdentifier(&words(t));
    let load = |kind: &'static str| {
        let tell = tell.clone();
        let done = move |got: *mut ProtocolObject<dyn NSSecureCoding>, e: *mut NSError| {
            // SAFETY: an object that's valid during this call, or null.
            let got = unsafe { got.cast::<AnyObject>().as_ref() };
            let piece = got.and_then(|o| read(o, kind)).unwrap_or_else(|| Piece::No(why(e)));
            let _ = tell.send((i, piece));
        };
        let block = RcBlock::with_encoding::<_, _, _, AnyItem>(done);
        // SAFETY: a block that may be called on any thread, copied by the call; no options.
        unsafe { p.loadItemForTypeIdentifier_options_completionHandler(&words(kind), None, RcBlock::as_ptr(&block)) };
    };
    if is("public.file-url") {
        return load("public.file-url");
    }
    if is("public.url") {
        return load("public.url");
    }
    if is("public.plain-text") {
        return load("public.plain-text");
    }
    let Some(kind) = p.registeredTypeIdentifiers().firstObject() else {
        let _ = tell.send((i, Piece::No("The other app didn't say what it was sharing.".into())));
        return;
    };
    let named = p.suggestedName().map(|n| n.to_string());
    let tell = tell.clone();
    let block = RcBlock::new(move |url: *mut NSURL, e: *mut NSError| {
        // SAFETY: an address that's valid during this call, or null.
        let from = unsafe { url.as_ref() }.and_then(F::path_of);
        let piece = match from.map(|f| keep(&f, named.as_deref())) {
            Some(Ok(p)) => Piece::Copy(p),
            Some(Err(e)) => Piece::No(format!("It couldn't be copied: {e}.")),
            None => Piece::No(why(e)),
        };
        let _ = tell.send((i, piece));
    });
    // SAFETY: a block that may be called on any thread, copied by the call.
    unsafe { p.loadFileRepresentationForTypeIdentifier_completionHandler(&kind, &block) };
}

/// An object as what it is: an address, or words.
fn read(o: &AnyObject, kind: &str) -> Option<Piece> {
    let url = if let Some(u) = o.downcast_ref::<NSURL>() {
        objc2::Message::retain(u)
    } else {
        let text = match (o.downcast_ref::<NSString>(), o.downcast_ref::<objc2_foundation::NSData>()) {
            (Some(s), _) => s.to_string(),
            (_, Some(d)) => String::from_utf8(d.to_vec()).ok()?,
            _ => o.downcast_ref::<objc2_foundation::NSAttributedString>()?.string().to_string(),
        };
        if kind == "public.plain-text" {
            return Some(Piece::Text(text));
        }
        NSURL::URLWithString(&words(text.trim_end_matches('\0').trim()))?
    };
    Some(match F::path_of(&url) {
        Some(p) => {
            // SAFETY: access for as long as this program runs, which ends with the window.
            unsafe { url.startAccessingSecurityScopedResource() };
            Piece::File(p)
        }
        None => Piece::Link(url.absoluteString()?.to_string()),
    })
}

/// A copy of a file that's only lent, under the name the other app gave it, in a folder of its own.
fn keep(from: &Path, named: Option<&str>) -> std::io::Result<PathBuf> {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("fusion-share-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let own = from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let name = match (named.map(|n| n.replace(['/', ':'], "-")), from.extension()) {
        (Some(n), Some(e)) if !n.trim().is_empty() && Path::new(&n).extension().is_none() => format!("{n}.{}", e.to_string_lossy()),
        (Some(n), _) if !n.trim().is_empty() => n,
        _ => own,
    };
    let to = dir.join(name);
    std::fs::copy(from, &to)?;
    Ok(to)
}

fn why(e: *mut NSError) -> String {
    // SAFETY: an error that's valid during the call it came with, or null.
    match unsafe { e.as_ref() } {
        Some(e) => format!("The other app couldn't share it: {}", e.localizedDescription()),
        None => "The other app shared something Fusion can't read. Save it as a file, then send the file.".into(),
    }
}

pub fn main() -> std::process::ExitCode {
    let _ = Share::class();
    F::run()
}
