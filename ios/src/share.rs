//! Share to Fusion: what another app shares (files, photos, a web page, words) is kept in the folder the app sends
//! from, then sent at once when the owner's Fusion answers. The keyboard's rules hold here too: little memory, and no
//! framework only the app links.

use std::cell::{OnceCell, RefCell};
use std::path::Path;
use std::ptr::NonNull;
use std::sync::mpsc;

use block2::RcBlock;
use fusion_phone::quick::name_of;
use fusion_phone::sent::{self, Choices, Gone, Mine, With};
use fusion_phone::when::count;
use fusion_phone::{client::Problem, outbox};
use objc2::rc::{Retained, Weak};
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSExtensionContext, NSExtensionItem, NSItemProvider,
    NSObjectProtocol, NSString, NSTimer, NSURL,
};
use objc2_ui_kit::{
    NSLayoutConstraint, NSTextAlignment, UIButton, UILabel, UIStackViewAlignment, UIViewController,
};

use crate::draw::{button, label, stack};
use crate::list::ask;
use crate::pick;
use crate::platform::{NO_FOLDER, background, fetch_page, folder, new_id, ns, with_fusion};
use crate::theme;
use crate::words;

#[derive(Default)]
pub struct Shown {
    title: OnceCell<Retained<UILabel>>,
    says: OnceCell<Retained<UILabel>>,
    done: OnceCell<Retained<UIButton>>,
    closing: RefCell<Option<Retained<NSTimer>>>,
    /// The buttons for what may go with it.
    more: OnceCell<Vec<(More, Retained<UIButton>)>>,
    /// What's kept of this, and what of it Fusion has.
    ids: RefCell<Vec<String>>,
    gone: RefCell<Vec<Gone>>,
    with: RefCell<With>,
    choices: RefCell<Choices>,
}

/// What may go with what's shared, in the order it's the same everywhere in Fusion (ADR-152).
#[derive(Clone, Copy, PartialEq)]
enum More {
    Note,
    People,
    Tags,
    Collection,
}

impl More {
    fn name(self) -> &'static str {
        match self {
            More::Note => "Note",
            More::People => "People",
            More::Tags => "Tags",
            More::Collection => "Collection",
        }
    }

    /// What it has now, on its button.
    fn says(self, w: &With) -> String {
        let has = match self {
            More::Note => w.note.clone(),
            More::People => w.people.join(", "),
            More::Tags => w.tags.join(", "),
            More::Collection => w.collection.clone(),
        };
        if has.is_empty() {
            return format!("Add {}", self.name().to_lowercase());
        }
        let short: String = has.chars().take(40).collect();
        let cut = if short.len() < has.len() { "…" } else { "" };
        format!("{}: {short}{cut}", self.name())
    }
}

define_class!(
    // SAFETY: UIViewController may be subclassed; its overridden method calls super; FusionShare has no Drop.
    #[unsafe(super(UIViewController))]
    #[thread_kind = MainThreadOnly]
    #[name = "FusionShare"]
    #[ivars = Shown]
    pub struct FusionShare;

    unsafe impl NSObjectProtocol for FusionShare {}

    impl FusionShare {
        // (iOS makes it with this one)
        #[unsafe(method_id(initWithNibName:bundle:))]
        fn init(
            this: objc2::rc::Allocated<Self>,
            nib: Option<&NSString>,
            bundle: Option<&AnyObject>,
        ) -> Retained<Self> {
            let this = this.set_ivars(Shown::default());
            // SAFETY: UIViewController's own initializer, given what iOS gave
            unsafe { msg_send![super(this), initWithNibName: nib, bundle: bundle] }
        }

        #[unsafe(method(viewDidLoad))]
        fn view_did_load(&self) {
            // SAFETY: the superclass's own method
            let () = unsafe { msg_send![super(self), viewDidLoad] };
            self.build();
            self.take();
        }
    }
);

/// What was shared, as it comes from the other app.
pub enum Given {
    /// A file, kept already, by its id: iOS takes its own copy away.
    Kept(String),
    /// A page as Safari shows it: its address and its text (share/Page.js).
    Page(String, String),
    Web(String),
    Words(String),
    /// A file to look for, nothing of it kept.
    Is(Mine),
}

/// How it went: the title, what follows it, and whether the screen may close by itself.
type Told = (String, String, bool);

/// How long the screen stays when all went well: time to add a note, and none lost otherwise.
const STAYS: f64 = 4.0;

impl FusionShare {
    fn build(&self) {
        let mtm = self.mtm();
        let Some(view) = self.view() else { return };
        view.setBackgroundColor(Some(&theme::page()));
        let title = label(
            "Adding to Fusion",
            &theme::font(22.0, theme::HEAVY),
            &theme::ink(),
            mtm,
        );
        let says = label(
            "One moment",
            &theme::font(17.0, theme::REGULAR),
            &theme::quiet(),
            mtm,
        );
        title.setTextAlignment(NSTextAlignment::Center);
        says.setTextAlignment(NSTextAlignment::Center);
        let to = Weak::new(self);
        let done = button(
            "Done",
            Some(&theme::main()),
            &theme::white(),
            mtm,
            move || {
                if let Some(s) = to.load() {
                    s.finish();
                }
            },
        );
        // (not before what's shared is kept: closing would lose it)
        done.setHidden(true);
        let s = stack(true, 16.0, mtm);
        s.setAlignment(UIStackViewAlignment::Center);
        s.addArrangedSubview(&title);
        s.addArrangedSubview(&says);
        let mut more = Vec::new();
        for m in [More::Note, More::People, More::Tags, More::Collection] {
            let to = Weak::new(self);
            let b = button(
                &m.says(&With::default()),
                Some(&theme::chip()),
                &theme::ink(),
                mtm,
                move || {
                    if let Some(s) = to.load() {
                        s.give(m);
                    }
                },
            );
            b.setHidden(true);
            s.addArrangedSubview(&b);
            more.push((m, b));
        }
        s.addArrangedSubview(&done);
        view.addSubview(&s);
        let edge = 24.0;
        NSLayoutConstraint::activateConstraints(
            &NSArray::from_retained_slice(&[
                s.centerYAnchor()
                    .constraintEqualToAnchor(&view.centerYAnchor()),
                s.leadingAnchor()
                    .constraintEqualToAnchor_constant(&view.leadingAnchor(), edge),
                s.trailingAnchor()
                    .constraintEqualToAnchor_constant(&view.trailingAnchor(), -edge),
            ]),
            mtm,
        );
        let t = self.ivars();
        let _ = (t.title.set(title), t.says.set(says), t.done.set(done));
        let _ = t.more.set(more);
        if let Some(f) = folder() {
            t.choices.replace(sent::choices(&f));
        }
    }

    fn context(&self) -> Option<Retained<NSExtensionContext>> {
        // SAFETY: UIViewController's own property
        unsafe { msg_send![self, extensionContext] }
    }

    /// It's being used: it doesn't close by itself any more.
    fn stay(&self) {
        if let Some(t) = self.ivars().closing.take() {
            t.invalidate();
        }
    }

    /// Ask for one of what may go with it.
    fn give(&self, m: More) {
        self.stay();
        let state = self.ivars();
        let to = Weak::new(self);
        let then = move |said: String| {
            if let Some(s) = to.load() {
                s.given(m, said);
            }
        };
        let with = state.with.borrow().clone();
        let choices = state.choices.borrow();
        let (names, has) = match m {
            More::Note => {
                return words::write(self, "Note", "What it's about", &with.note, then);
            }
            More::People => (&choices.people, with.people),
            More::Tags => (&choices.tags, with.tags),
            More::Collection => (&choices.collections, vec![with.collection]),
        };
        // (one that's chosen already is there to be taken off, a new one too)
        let new = has.iter().filter(|h| !h.is_empty() && !names.contains(h));
        let all: Vec<String> = new.chain(names).cloned().collect();
        let mut all = sent::pickable(&all);
        for c in &mut all {
            if has.contains(&c.label) {
                c.detail = "Chosen. Tap to take it off".into();
            }
        }
        pick::name(self, m.name(), all, then);
    }

    fn given(&self, m: More, said: String) {
        let state = self.ivars();
        {
            let mut w = state.with.borrow_mut();
            let turn = |all: &mut Vec<String>| match all.iter().position(|x| *x == said) {
                Some(i) => {
                    all.remove(i);
                }
                None => all.push(said.clone()),
            };
            match m {
                More::Note => w.note = said,
                More::People => turn(&mut w.people),
                More::Tags => turn(&mut w.tags),
                More::Collection if w.collection == said => w.collection.clear(),
                More::Collection => w.collection = said,
            }
        }
        self.show_more();
        // (on the device at once: it goes with what waits, even if this is swiped away)
        self.keep_with();
    }

    fn show_more(&self) {
        let state = self.ivars();
        for (m, b) in state.more.get().into_iter().flatten() {
            b.setHidden(false);
            if let Some(c) = b.configuration() {
                c.setTitle(Some(&ns(&m.says(&state.with.borrow()))));
                b.setConfiguration(Some(&c));
            }
        }
    }

    fn keep_with(&self) {
        let state = self.ivars();
        let done = folder().ok_or(NO_FOLDER.to_string()).and_then(|f| {
            sent::put(
                &f,
                &state.ids.borrow(),
                &state.gone.borrow(),
                &state.with.borrow(),
            )
        });
        if let Err(why) = done {
            ask(self, "This wasn't kept", &why, Vec::new());
        }
    }

    /// Done: what was added after the file had left goes now.
    fn finish(&self) {
        self.stay();
        let state = self.ivars();
        if state.with.borrow().is_empty() || state.gone.borrow().is_empty() {
            return self.close();
        }
        self.say("Saving", "One moment");
        let to = Weak::new(self);
        background(
            self.mtm(),
            || send(0, None),
            move |_, _| {
                // (what didn't go is kept, and goes the next time the app opens)
                if let Some(s) = to.load() {
                    s.close();
                }
            },
        );
    }

    fn close(&self) {
        self.stay();
        if let Some(c) = self.context() {
            // SAFETY: nothing is given back, so nothing of a wrong type
            unsafe { c.completeRequestReturningItems_completionHandler(None, None) };
        }
    }

    fn say(&self, title: &str, says: &str) {
        let t = self.ivars();
        if let (Some(a), Some(b)) = (t.title.get(), t.says.get()) {
            a.setText(Some(&ns(title)));
            b.setText(Some(&ns(says)));
        }
    }

    /// Keep all that's shared, then send it.
    fn take(&self) {
        let (tx, rx) = mpsc::channel();
        let mut asked = 0;
        for p in self.context().iter().flat_map(|c| things(c)) {
            read(&p, tx.clone(), keep_file);
            asked += 1;
        }
        drop(tx);
        let to = Weak::new(self);
        background(
            self.mtm(),
            move || keep(&rx, asked),
            move |(ids, wrong), mtm| {
                let Some(s) = to.load() else { return };
                let kept = ids.len();
                s.ivars().ids.replace(ids);
                if let Some(d) = s.ivars().done.get() {
                    d.setHidden(false);
                }
                if kept == 0 {
                    return s.say("Nothing was added", &wrong.unwrap_or_default());
                }
                s.say("Kept", "Sending it to your computer. You can close this.");
                s.show_more();
                background(
                    mtm,
                    move || send(kept, wrong),
                    move |((title, says, over), gone, choices), _| {
                        if let Some(s) = to.load() {
                            s.say(&title, &says);
                            s.ivars().gone.replace(gone);
                            if let Some(c) = choices {
                                s.ivars().choices.replace(c);
                            }
                            let used = !s.ivars().with.borrow().is_empty();
                            if over && !used && s.presentedViewController().is_none() {
                                s.close_soon();
                            }
                        }
                    },
                );
            },
        );
    }

    fn close_soon(&self) {
        let to = Weak::new(self);
        let then = RcBlock::new(move |_: NonNull<NSTimer>| {
            if let Some(s) = to.load() {
                s.close();
            }
        });
        // SAFETY: the block runs on this thread's run loop, the main one
        let t =
            unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(STAYS, false, &then) };
        self.ivars().closing.replace(Some(t));
    }
}

/// How what share/Page.js says comes.
const PAGE: &str = "com.apple.property-list";

fn is(p: &NSItemProvider, kind: &str) -> bool {
    p.hasItemConformingToTypeIdentifier(&ns(kind))
}

/// All that the other app gave.
pub fn things(c: &NSExtensionContext) -> Vec<Retained<NSItemProvider>> {
    c.inputItems()
        .iter()
        .filter_map(|i| i.downcast::<NSExtensionItem>().ok()?.attachments())
        .flat_map(|a| {
            // (Safari gives the page's address next to the page: one thing, not two)
            let page = a.iter().find(|p| is(p, PAGE));
            page.map_or_else(|| a.to_vec(), |p| vec![p])
        })
        .collect()
}

fn load(
    p: &NSItemProvider,
    kind: &str,
    done: &block2::DynBlock<dyn Fn(*mut AnyObject, *mut NSError)>,
) {
    // SAFETY: no options; the block may run on any thread, and holds only a channel's end
    unsafe {
        let () = msg_send![p, loadItemForTypeIdentifier: &*ns(kind),
            options: None::<&AnyObject>, completionHandler: done];
    }
}

/// What share/Page.js said.
fn page_of(v: &AnyObject) -> Option<Given> {
    let said = v
        .downcast_ref::<NSDictionary>()?
        .objectForKey(&ns("NSExtensionJavaScriptPreprocessingResultsKey"))?
        .downcast::<NSDictionary>()
        .ok()?;
    let word = |k: &str| {
        Some(
            said.objectForKey(&ns(k))?
                .downcast::<NSString>()
                .ok()?
                .to_string(),
        )
    };
    Some(Given::Page(word("address")?, word("html")?))
}

/// Ask for one shared thing, as what it is: a file before a link to it, and a link before its words. `file`: what a
/// file is made of while iOS lends it.
pub fn read(
    p: &NSItemProvider,
    tx: mpsc::Sender<Result<Given, String>>,
    file: fn(&Path) -> Result<Given, String>,
) {
    let has = |t: &str| is(p, t);
    if has(PAGE) {
        let done = RcBlock::new(move |v: *mut AnyObject, _: *mut NSError| {
            // SAFETY: a valid object or null, for the length of this call
            let given = unsafe { v.as_ref() }.and_then(page_of).ok_or_else(|| {
                "Safari didn't give this page. Try again once it has loaded.".into()
            });
            let _ = tx.send(given);
        });
        return load(p, PAGE, &done);
    }
    let web = has("public.url") && !has("public.file-url");
    let words = has("public.plain-text") && !has("public.file-url");
    if web || (words && p.suggestedName().is_none()) {
        let done = RcBlock::new(move |v: *mut AnyObject, _: *mut NSError| {
            // SAFETY: a valid object or null, for the length of this call
            let v = unsafe { v.as_ref() };
            let given = v
                .and_then(|v| {
                    v.downcast_ref::<NSURL>()
                        .and_then(NSURL::absoluteString)
                        .map(|u| Given::Web(u.to_string()))
                        .or_else(|| {
                            let t = v.downcast_ref::<NSString>()?.to_string();
                            Some(if web { Given::Web(t) } else { Given::Words(t) })
                        })
                })
                .ok_or_else(|| "The other app gave nothing to keep.".to_string());
            let _ = tx.send(given);
        });
        load(
            p,
            if web {
                "public.url"
            } else {
                "public.plain-text"
            },
            &done,
        );
        return;
    }
    // (its own kind, the first that's a file's contents; else whatever it is)
    let kind = p
        .registeredTypeIdentifiers()
        .iter()
        .find(|t| !["public.file-url", "public.url"].contains(&&*t.to_string()))
        .unwrap_or_else(|| ns("public.data"));
    let done = RcBlock::new(move |url: *mut NSURL, why: *mut NSError| {
        // SAFETY: valid objects or null, for the length of this call
        let (url, why) = unsafe { (url.as_ref(), why.as_ref()) };
        // (iOS takes its copy away when this returns)
        let given = url
            .and_then(NSURL::path)
            .ok_or_else(|| match why {
                Some(e) => e.localizedDescription().to_string(),
                None => "The other app gave no file.".into(),
            })
            .and_then(|p| file(Path::new(&p.to_string())));
        let _ = tx.send(given);
    });
    // SAFETY: the block may run on any thread, and holds only a channel's end
    unsafe { p.loadFileRepresentationForTypeIdentifier_completionHandler(&kind, &done) };
}

fn keep_file(from: &Path) -> Result<Given, String> {
    let name = from
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let id = new_id();
    outbox::copy(&folder().ok_or(NO_FOLDER)?, &id, &name, from)?;
    Ok(Given::Kept(id))
}

/// The ids of those kept, and why another wasn't. Blocking.
fn keep(rx: &mpsc::Receiver<Result<Given, String>>, asked: usize) -> (Vec<String>, Option<String>) {
    let (mut kept, mut wrong) = (Vec::new(), None);
    for given in rx.iter().take(asked) {
        let done = given.and_then(|g| match g {
            Given::Kept(id) => Ok(id),
            Given::Page(at, html) => write(outbox::web_page(&at, &html)),
            // (what this device sees; where it can't be fetched, its address is still worth keeping)
            Given::Web(at) => match fetch_page(&at) {
                Ok((at, html)) => write(outbox::web_page(&at, &html)),
                Err(_) => write((name_of(&at), at)),
            },
            Given::Words(t) => write((name_of(&t), t)),
            // (never asked for here)
            Given::Is(m) => Err(format!("{} wasn't kept.", m.name)),
        });
        match done {
            Ok(id) => kept.push(id),
            Err(why) => wrong = Some(why),
        }
    }
    if asked == 0 {
        wrong = Some("The other app gave nothing to keep.".into());
    }
    (kept, wrong)
}

fn write((name, text): (String, String)) -> Result<String, String> {
    let id = new_id();
    let at = outbox::place(&folder().ok_or(NO_FOLDER)?, &id, &name)?;
    std::fs::write(&at, text).map_err(|e| format!("There's no room for it on this device: {e}"))?;
    outbox::keep(&at)?;
    Ok(id)
}

/// Send all that waits; what Fusion has now, and the names there are to choose from. Blocking.
fn send(kept: usize, wrong: Option<String>) -> (Told, Vec<Gone>, Option<Choices>) {
    let (mut choices, mut gone) = (None, Vec::new());
    let sent = folder()
        .ok_or_else(|| Problem::Said(NO_FOLDER.into()))
        .and_then(|f| {
            with_fusion(|c, _| {
                // (what it took counts even where another thing was refused: a note may still follow it)
                outbox::send_into(&f, c, &|_, _| {}, &mut gone)?;
                // (an older Fusion has none to give: the ones there were stay)
                choices = sent::refresh(&f, c).ok();
                Ok(())
            })
        });
    let some = wrong.map(|w| format!(" Some weren't added: {w}"));
    let told = match sent {
        Ok(_) => (
            "In your library".into(),
            format!(
                "{} added.{}",
                count(kept as u64, "thing"),
                some.as_deref().unwrap_or_default()
            ),
            some.is_none(),
        ),
        Err(why) => (
            "Kept on this device".into(),
            format!(
                "{why} It's sent the next time you open Fusion.{}",
                some.unwrap_or_default()
            ),
            false,
        ),
    };
    (told, gone, choices)
}
