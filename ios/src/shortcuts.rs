//! What an iPad's own keyboard does: hold Command to see the list, and on newer iPads it's in the menu bar too.

use fusion_phone::page::{Go, Who};
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2::{MainThreadMarker, sel};
use objc2_foundation::{NSArray, NSString};
use objc2_ui_kit::{
    UICommand, UIKeyCommand, UIKeyModifierFlags, UIMenu, UIMenuBuilder, UIMenuElement, UIMenuSystem,
};

use crate::platform::ns;

/// What one does: a screen to show, with the search box ready to type in a recording begun, or a talk.
pub enum Does {
    Show(Go),
    Find,
    Record,
    Talk,
}

const SHIFT: UIKeyModifierFlags = UIKeyModifierFlags::Shift;

fn all() -> [(&'static str, &'static str, bool, Does); 9] {
    [
        ("Search or ask", "f", false, Does::Find),
        ("Home", "1", false, Does::Show(Go::Home)),
        ("Library", "2", false, Does::Show(Go::library("all"))),
        ("Capture", "3", false, Does::Show(Go::Capture)),
        (
            "People",
            "4",
            false,
            Does::Show(Go::people(Who::Everyone, "")),
        ),
        ("More", "5", false, Does::Show(Go::More)),
        ("To review", "r", true, Does::Show(Go::Review)),
        ("Record", "n", true, Does::Record),
        ("Talk with Fusion", "t", true, Does::Talk),
    ]
}

/// The one with this name.
pub fn named(name: &str) -> Option<Does> {
    all().into_iter().find(|s| s.0 == name).map(|s| s.3)
}

/// Put them in the app's own menus. The app's `fusionShortcut:` is called with the one pressed.
pub fn add(builder: &ProtocolObject<dyn UIMenuBuilder>, mtm: MainThreadMarker) {
    if !builder
        .system()
        .isEqual(Some(&UIMenuSystem::mainSystem(mtm)))
    {
        return;
    }
    let items: Vec<Retained<UIMenuElement>> = all()
        .into_iter()
        .map(|(name, key, shift, _)| {
            let mut with = UIKeyModifierFlags::Command;
            if shift {
                with |= SHIFT;
            }
            // SAFETY: the app answers this selector (app.rs), and is asked when nothing nearer does; a property list may
            // be a string. (It has to be there: a menu with two commands of one action and one property list is refused
            // with an exception, and the app stops as it opens.)
            let c = unsafe {
                UIKeyCommand::commandWithTitle_image_action_input_modifierFlags_propertyList(
                    &ns(name),
                    None,
                    sel!(fusionShortcut:),
                    &ns(key),
                    with,
                    Some(&*ns(name)),
                    mtm,
                )
            };
            c.into_super().into_super()
        })
        .collect();
    let menu =
        UIMenu::menuWithTitle_children(&ns("Go"), &NSArray::from_retained_slice(&items), mtm);
    // (iOS's own Find has ⌘F too, and iOS leaves out a whole menu when one of its keys is taken; nothing here uses it)
    builder.removeMenuForIdentifier(&NSString::from_str("com.apple.menu.find"));
    // (the constant holds its own name)
    builder.insertSiblingMenu_afterMenuForIdentifier(
        &menu,
        &NSString::from_str("com.apple.menu.view"),
    );
}

/// The name on the one pressed.
pub fn name_of(c: &UICommand) -> String {
    c.title().to_string()
}
