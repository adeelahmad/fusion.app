//! A screen that is a list: every screen of the app but the editor. A [`Screen`] says what's on it and what a tap
//! does; [`List`] is the UITableViewController that shows it.

use std::cell::{OnceCell, RefCell};

use fusion_phone::client::{Clip, Found, Problem};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSIndexPath, NSInteger, NSObjectProtocol, NSString};
use objc2_ui_kit::{
    NSIndexPathUIKitAdditions, UIAlertAction, UIAlertActionStyle, UIAlertController,
    UIAlertControllerStyle, UIBarButtonItem, UIBarButtonSystemItem, UIContentSizeCategoryAdjusting,
    UIImage, UIPopoverArrowDirection, UIScrollViewDelegate, UISearchController,
    UISearchResultsUpdating, UITableView, UITableViewCell, UITableViewCellAccessoryType,
    UITableViewCellEditingStyle, UITableViewCellSelectionStyle, UITableViewCellStyle,
    UITableViewController, UITableViewDataSource, UITableViewDelegate, UITableViewStyle,
    UIViewController,
};

use crate::page::{line_up, margins};
use crate::platform::ns;
use crate::theme;

#[derive(Clone, Default)]
pub struct Item {
    pub title: String,
    pub detail: String,
    /// An SF Symbol's name; "": none.
    pub icon: &'static str,
    /// A tap does something.
    pub tap: bool,
    pub delete: bool,
}

#[derive(Clone, Default)]
pub struct Section {
    pub header: String,
    pub footer: String,
    pub items: Vec<Item>,
}

/// What Fusion found: the archive's passages and the clips, or why it couldn't.
pub type Answered = Result<(Vec<Found>, Vec<Clip>), Problem>;

/// What a list shows. All of it runs on the main thread.
pub trait Screen {
    fn title(&self) -> &'static str;
    fn sections(&self) -> Vec<Section>;
    fn tap(&self, section: usize, row: usize, list: &List);
    fn delete(&self, _section: usize, _row: usize, _list: &List) {}
    /// The search field's hint; None: no search field.
    fn search_hint(&self) -> Option<&'static str> {
        None
    }
    fn search(&self, _words: &str, _list: &List) {}
    /// The + button; false: none.
    fn adds(&self) -> bool {
        false
    }
    fn add(&self, _list: &List) {}
    /// A search's answer came.
    fn answered(&self, _words: &str, _answer: Answered) {}
    /// The screen came into view.
    fn appeared(&self, _list: &List) {}
}

#[derive(Default)]
pub struct State {
    screen: OnceCell<Box<dyn Screen>>,
    sections: RefCell<Vec<Section>>,
}

define_class!(
    // SAFETY: UITableViewController may be subclassed; its overridden methods call super; List has no Drop.
    #[unsafe(super(UITableViewController))]
    #[thread_kind = MainThreadOnly]
    #[name = "FusionList"]
    #[ivars = State]
    pub struct List;

    unsafe impl NSObjectProtocol for List {}

    impl List {
        #[unsafe(method(viewWillLayoutSubviews))]
        fn will_lay_out(&self) {
            // SAFETY: the superclass's own method
            let () = unsafe { msg_send![super(self), viewWillLayoutSubviews] };
            let side = line_up(self);
            if let Some(t) = self.tableView() {
                margins(&t, side);
            }
        }

        #[unsafe(method(viewWillAppear:))]
        fn view_will_appear(&self, animated: bool) {
            // SAFETY: the superclass's own method, with its argument
            let () = unsafe { msg_send![super(self), viewWillAppear: animated] };
            if let Some(s) = self.ivars().screen.get() {
                s.appeared(self);
            }
            self.reload();
        }

        #[unsafe(method(addPressed:))]
        fn add_pressed(&self, _sender: Option<&AnyObject>) {
            if let Some(s) = self.ivars().screen.get() {
                s.add(self);
            }
        }
    }

    unsafe impl UITableViewDataSource for List {
        #[unsafe(method(numberOfSectionsInTableView:))]
        fn count_sections(&self, _table: &UITableView) -> NSInteger {
            self.ivars().sections.borrow().len() as NSInteger
        }

        #[unsafe(method(tableView:numberOfRowsInSection:))]
        fn count_rows(&self, _table: &UITableView, section: NSInteger) -> NSInteger {
            self.section(section).map_or(0, |s| s.items.len() as NSInteger)
        }

        #[unsafe(method_id(tableView:titleForHeaderInSection:))]
        fn header(&self, _table: &UITableView, section: NSInteger) -> Option<Retained<NSString>> {
            self.section(section).filter(|s| !s.header.is_empty()).map(|s| ns(&s.header))
        }

        #[unsafe(method_id(tableView:titleForFooterInSection:))]
        fn footer(&self, _table: &UITableView, section: NSInteger) -> Option<Retained<NSString>> {
            self.section(section).filter(|s| !s.footer.is_empty()).map(|s| ns(&s.footer))
        }

        #[unsafe(method_id(tableView:cellForRowAtIndexPath:))]
        fn cell(&self, table: &UITableView, at: &NSIndexPath) -> Retained<UITableViewCell> {
            let cell = cell_for(table, self.mtm());
            if let Some(i) = self.item(at) {
                fill(&cell, &i);
            }
            cell
        }

        #[unsafe(method(tableView:canEditRowAtIndexPath:))]
        fn can_edit(&self, _table: &UITableView, at: &NSIndexPath) -> bool {
            self.item(at).is_some_and(|i| i.delete)
        }

        #[unsafe(method(tableView:commitEditingStyle:forRowAtIndexPath:))]
        fn commit(&self, _table: &UITableView, style: UITableViewCellEditingStyle, at: &NSIndexPath) {
            if style == UITableViewCellEditingStyle::Delete
                && let (Some(s), Some((section, row))) = (self.ivars().screen.get(), place(at))
            {
                s.delete(section, row, self);
            }
        }
    }

    unsafe impl UIScrollViewDelegate for List {}

    unsafe impl UITableViewDelegate for List {
        #[unsafe(method(tableView:didSelectRowAtIndexPath:))]
        fn selected(&self, table: &UITableView, at: &NSIndexPath) {
            table.deselectRowAtIndexPath_animated(at, true);
            if self.item(at).is_some_and(|i| i.tap)
                && let (Some(s), Some((section, row))) = (self.ivars().screen.get(), place(at))
            {
                s.tap(section, row, self);
            }
        }
    }

    unsafe impl UISearchResultsUpdating for List {
        #[unsafe(method(updateSearchResultsForSearchController:))]
        fn search_changed(&self, c: &UISearchController) {
            let words = c.searchBar().text().map(|t| t.to_string()).unwrap_or_default();
            if let Some(s) = self.ivars().screen.get() {
                s.search(words.trim(), self);
            }
        }
    }
);

fn place(at: &NSIndexPath) -> Option<(usize, usize)> {
    Some((
        usize::try_from(at.section()).ok()?,
        usize::try_from(at.row()).ok()?,
    ))
}

/// A cell of the kind every list here uses, one the table is done with when there is one.
pub fn cell_for(table: &UITableView, mtm: MainThreadMarker) -> Retained<UITableViewCell> {
    let id = ns("item");
    table
        .dequeueReusableCellWithIdentifier(&id)
        .unwrap_or_else(|| {
            UITableViewCell::initWithStyle_reuseIdentifier(
                UITableViewCell::alloc(mtm),
                UITableViewCellStyle::Subtitle,
                Some(&id),
            )
        })
}

#[expect(
    deprecated,
    reason = "textLabel and detailTextLabel still work, and are all these cells need"
)]
pub fn fill(cell: &UITableViewCell, i: &Item) {
    if let Some(l) = cell.textLabel() {
        l.setText(Some(&ns(&i.title)));
        l.setNumberOfLines(3);
        l.setAdjustsFontForContentSizeCategory(true);
    }
    if let Some(l) = cell.detailTextLabel() {
        l.setText(Some(&ns(&i.detail)));
        l.setNumberOfLines(2);
        // SAFETY: a label may have a color
        unsafe { l.setTextColor(Some(&theme::quiet())) };
        l.setAdjustsFontForContentSizeCategory(true);
    }
    if let Some(v) = cell.imageView() {
        let image = (!i.icon.is_empty())
            .then(|| UIImage::systemImageNamed(&ns(i.icon)))
            .flatten();
        v.setImage(image.as_deref());
    }
    cell.setBackgroundColor(Some(&theme::surface()));
    cell.setAccessoryType(if i.tap {
        UITableViewCellAccessoryType::DisclosureIndicator
    } else {
        UITableViewCellAccessoryType::None
    });
    cell.setSelectionStyle(if i.tap {
        UITableViewCellSelectionStyle::Default
    } else {
        UITableViewCellSelectionStyle::None
    });
}

impl List {
    pub fn new(screen: Box<dyn Screen>, mtm: MainThreadMarker) -> Retained<List> {
        let this = List::alloc(mtm).set_ivars(State::default());
        // SAFETY: UITableViewController's own initializer, with its argument
        let this: Retained<List> =
            unsafe { msg_send![super(this), initWithStyle: UITableViewStyle::InsetGrouped] };
        this.setTitle(Some(&ns(screen.title())));
        if let Some(t) = this.tableView() {
            t.setBackgroundColor(Some(&theme::page()));
        }
        if let Some(hint) = screen.search_hint() {
            let c = UISearchController::initWithSearchResultsController(
                UISearchController::alloc(mtm),
                None,
            );
            c.setSearchResultsUpdater(Some(ProtocolObject::from_ref(&*this)));
            c.setObscuresBackgroundDuringPresentation(false);
            c.searchBar().setPlaceholder(Some(&ns(hint)));
            let nav = this.navigationItem();
            nav.setSearchController(Some(&c));
            nav.setHidesSearchBarWhenScrolling(false);
        }
        if screen.adds() {
            // SAFETY: List has addPressed:, which takes the sender
            let b = unsafe {
                UIBarButtonItem::initWithBarButtonSystemItem_target_action(
                    UIBarButtonItem::alloc(mtm),
                    UIBarButtonSystemItem::Add,
                    Some(&this),
                    Some(sel!(addPressed:)),
                )
            };
            this.navigationItem().setRightBarButtonItem(Some(&b));
        }
        let _ = this.ivars().screen.set(screen);
        this
    }

    fn section(&self, n: NSInteger) -> Option<Section> {
        self.ivars()
            .sections
            .borrow()
            .get(usize::try_from(n).ok()?)
            .cloned()
    }

    fn item(&self, at: &NSIndexPath) -> Option<Item> {
        let (section, row) = place(at)?;
        self.ivars()
            .sections
            .borrow()
            .get(section)?
            .items
            .get(row)
            .cloned()
    }

    /// Ask the screen again, and show what it says.
    pub fn reload(&self) {
        let Some(s) = self.ivars().screen.get() else {
            return;
        };
        let sections = s.sections();
        self.ivars().sections.replace(sections);
        if let Some(t) = self.tableView() {
            t.reloadData();
        }
    }

    /// A search's answer came: the screen takes it, if it still wants it.
    pub fn answered(&self, words: &str, answer: Answered) {
        if let Some(s) = self.ivars().screen.get() {
            s.answered(words, answer);
        }
        self.reload();
    }

    /// Open another screen after this one.
    pub fn push(&self, next: &UIViewController) {
        if let Some(n) = self.navigationController() {
            n.pushViewController_animated(next, true);
        }
    }
}

/// A button on a message, and what it does.
pub type Choice = (&'static str, UIAlertActionStyle, Box<dyn Fn()>);
/// The same, with words that aren't known until it's asked.
pub type Pick = (String, UIAlertActionStyle, Box<dyn Fn()>);

/// A message over `on`, with an OK or Cancel button after `choices`.
pub fn ask(on: &UIViewController, title: &str, message: &str, choices: Vec<Choice>) {
    let last = if choices.is_empty() { "OK" } else { "Cancel" };
    ask_or(on, title, message, choices, last, Box::new(|| {}));
}

/// The same, with the last button's own words and what it does.
pub fn ask_or(
    on: &UIViewController,
    title: &str,
    message: &str,
    choices: Vec<Choice>,
    last: &str,
    not: Box<dyn Fn()>,
) {
    let choices = choices
        .into_iter()
        .map(|(label, style, act)| (label.to_string(), style, act))
        .collect();
    choose(
        on,
        (title, message),
        choices,
        (last, not),
        UIAlertControllerStyle::Alert,
    );
}

/// A question over `on`, with `last` as the way out.
pub fn choose(
    on: &UIViewController,
    (title, message): (&str, &str),
    choices: Vec<Pick>,
    (last, not): (&str, Box<dyn Fn()>),
    style: UIAlertControllerStyle,
) {
    let mtm = on.mtm();
    let a = UIAlertController::alertControllerWithTitle_message_preferredStyle(
        (!title.is_empty()).then(|| ns(title)).as_deref(),
        (!message.is_empty()).then(|| ns(message)).as_deref(),
        style,
        mtm,
    );
    for (label, style, act) in choices {
        let block = block2::RcBlock::new(move |_: std::ptr::NonNull<UIAlertAction>| act());
        a.addAction(&UIAlertAction::actionWithTitle_style_handler(
            Some(&ns(&label)),
            style,
            Some(&block),
            mtm,
        ));
    }
    a.addAction(&UIAlertAction::actionWithTitle_style_handler(
        Some(&ns(last)),
        UIAlertActionStyle::Cancel,
        Some(&block2::RcBlock::new(
            move |_: std::ptr::NonNull<UIAlertAction>| not(),
        )),
        mtm,
    ));
    in_the_middle(&a, on);
    on.presentViewController_animated_completion(&a, true, None);
}

/// On an iPad a sheet of choices points at something: here, the middle of the screen.
pub fn in_the_middle(sheet: &UIViewController, on: &UIViewController) {
    if let (Some(p), Some(v)) = (sheet.popoverPresentationController(), on.view()) {
        let b = v.bounds();
        p.setSourceView(Some(&v));
        p.setSourceRect(CGRect::new(
            CGPoint::new(b.size.width / 2.0, b.size.height / 2.0),
            CGSize::new(1.0, 1.0),
        ));
        p.setPermittedArrowDirections(UIPopoverArrowDirection::empty());
    }
}
