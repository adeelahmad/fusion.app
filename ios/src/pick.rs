//! A sheet to pick one of what Fusion has: whose voice it is, where a thing belongs. A new one can be typed where that
//! makes sense.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use fusion_phone::client::Problem;
use fusion_phone::page::{Among, Choice};
use fusion_phone::review;
use objc2::MainThreadOnly;
use objc2::rc::Weak;
use objc2_ui_kit::{
    UIBarButtonItem, UIBarButtonSystemItem, UINavigationController, UIViewController,
};
use serde_json::Value;

use crate::draw::doing;
use crate::list::{Item, List, Screen, Section};
use crate::platform::{background, ns, with_fusion};

/// What there is to pick from; None: not here yet.
type Asked = Option<Result<Vec<Choice>, Problem>>;

struct Choosing {
    among: Among,
    new: bool,
    all: Rc<RefCell<Asked>>,
    words: RefCell<String>,
    asked: Cell<bool>,
    then: Box<dyn Fn(Value, bool)>,
}

impl Choosing {
    /// What's typed is nobody's name yet: a new one.
    fn fresh(&self, all: &[Choice]) -> Option<String> {
        let words = self.words.borrow().trim().to_string();
        let known = all
            .iter()
            .any(|c| c.label.to_lowercase() == words.to_lowercase());
        (self.new && !words.is_empty() && !known).then_some(words)
    }

    fn shown<'a>(&self, all: &'a [Choice]) -> Vec<&'a Choice> {
        let words = self.words.borrow().trim().to_lowercase();
        all.iter()
            .filter(|c| c.label.to_lowercase().contains(&words))
            .collect()
    }
}

impl Screen for Choosing {
    fn title(&self) -> &'static str {
        ""
    }

    fn search_hint(&self) -> Option<&'static str> {
        Some(if self.new {
            "Find one, or type a new name"
        } else {
            "Find one"
        })
    }

    fn search(&self, words: &str, list: &List) {
        self.words.replace(words.into());
        list.reload();
    }

    fn sections(&self) -> Vec<Section> {
        let all = self.all.borrow();
        let all = match &*all {
            None => {
                return vec![Section {
                    footer: "Looking…".into(),
                    ..Section::default()
                }];
            }
            Some(Err(why)) => {
                return vec![Section {
                    footer: why.to_string(),
                    ..Section::default()
                }];
            }
            Some(Ok(all)) => all,
        };
        let mut out = Vec::new();
        out.push(Section {
            items: self
                .fresh(all)
                .map(|name| Item {
                    title: format!("New: {name}"),
                    icon: "plus",
                    tap: true,
                    ..Item::default()
                })
                .into_iter()
                .collect(),
            ..Section::default()
        });
        let shown = self.shown(all);
        out.push(Section {
            footer: match (shown.is_empty(), all.is_empty(), self.new) {
                (true, true, true) => "None yet. Type a new name above.".into(),
                (true, true, false) => "None yet. Make one first.".into(),
                (true, false, false) => "None by that name.".into(),
                _ => String::new(),
            },
            items: shown
                .into_iter()
                .map(|c| Item {
                    title: c.label.clone(),
                    detail: c.detail.clone(),
                    tap: true,
                    ..Item::default()
                })
                .collect(),
            ..Section::default()
        });
        out
    }

    fn tap(&self, section: usize, row: usize, list: &List) {
        let picked = {
            let all = self.all.borrow();
            let Some(Ok(all)) = &*all else { return };
            match section {
                0 => self.fresh(all).map(Value::String),
                _ => self.shown(all).get(row).map(|c| c.value.clone()),
            }
        };
        let Some(picked) = picked else { return };
        close(list);
        (self.then)(picked, section == 0);
    }

    fn appeared(&self, list: &List) {
        if self.asked.replace(true) {
            return;
        }
        let (to, all, among) = (Weak::new(list), self.all.clone(), self.among.clone());
        background(
            list.mtm(),
            move || with_fusion(|c, _| review::choices(c, &among)),
            move |r, _| {
                all.replace(Some(r));
                if let Some(l) = to.load() {
                    l.reload();
                }
            },
        );
    }
}

/// Away with the sheet, and with the search field over it, which would take the first dismissal for its own.
fn close(list: &List) {
    if let Some(s) = list.navigationItem().searchController() {
        s.setActive(false);
    }
    let sheet = list.navigationController();
    if let Some(from) = sheet.and_then(|n| n.presentingViewController()) {
        from.dismissViewControllerAnimated_completion(true, None);
    }
}

/// Ask for one of these.
pub fn pick(
    on: &UIViewController,
    title: &str,
    among: &Among,
    new: bool,
    then: impl Fn(Value, bool) + 'static,
) {
    let c = Choosing {
        among: among.clone(),
        new,
        all: Rc::default(),
        words: RefCell::default(),
        asked: Cell::new(false),
        then: Box::new(then),
    };
    show(on, title, c);
}

/// Ask for one of these names, which this device has, or a new one.
pub fn name(
    on: &UIViewController,
    title: &str,
    names: Vec<Choice>,
    then: impl Fn(String) + 'static,
) {
    let c = Choosing {
        among: Among::People,
        new: true,
        all: Rc::new(RefCell::new(Some(Ok(names)))),
        words: RefCell::default(),
        asked: Cell::new(true),
        then: Box::new(move |v, _| {
            if let Some(s) = v.as_str() {
                then(s.to_string());
            }
        }),
    };
    show(on, title, c);
}

fn show(on: &UIViewController, title: &str, c: Choosing) {
    let mtm = on.mtm();
    let list = List::new(Box::new(c), mtm);
    list.setTitle(Some(&ns(title)));
    let to = Weak::new(&*list);
    let cancel = UIBarButtonItem::initWithBarButtonSystemItem_primaryAction(
        UIBarButtonItem::alloc(mtm),
        UIBarButtonSystemItem::Cancel,
        Some(&doing(mtm, move || {
            if let Some(l) = to.load() {
                close(&l);
            }
        })),
    );
    list.navigationItem().setLeftBarButtonItem(Some(&cancel));
    let nav = UINavigationController::initWithRootViewController(
        UINavigationController::alloc(mtm),
        &list,
    );
    on.presentViewController_animated_completion(&nav, true, None);
}
