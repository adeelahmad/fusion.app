//! The keys that open Quick Search from any app, and whether macOS already has them.
//!
//! macOS gives its own shortcuts out first: while Spotlight has Cmd+Space, an app that asks for the same keys is told
//! yes and then never hears them. What it has is in the preference `AppleSymbolicHotKeys` of
//! `com.apple.symbolichotkeys`: a number for each shortcut, whether it's on, and its keys. Only the shortcuts that were
//! ever changed have to be there, so Spotlight's two count as on, with their usual keys, until it says otherwise.
//!
//! ```
//! use desktop_core::hotkeys::{holder, said};
//! use serde_json::json;
//!
//! // a Mac nobody changed: Spotlight has Cmd+Space, nothing has Option+Space
//! assert_eq!(holder(&json!({}), "Cmd+Space"), Some("Spotlight"));
//! assert_eq!(holder(&json!({}), "Alt+Space"), None);
//! // Spotlight's shortcut turned off in System Settings
//! assert_eq!(holder(&json!({"64": {"enabled": false}}), "Cmd+Space"), None);
//! assert_eq!(said("Alt+Space", "macos"), "Option+Space");
//! ```

use crate::actions::Accelerator;
use serde_json::Value;

/// What Quick Search opens with unless changed, and while macOS still has the keys that were chosen.
pub const USUAL: &str = "Alt+Space";

const SHIFT: u64 = 1 << 17;
const CONTROL: u64 = 1 << 18;
const OPTION: u64 = 1 << 19;
const COMMAND: u64 = 1 << 20;

/// A character and the modifiers held with it.
type Pressed = (u64, u64);

/// macOS's shortcuts with a name people know: its number, the name, and the keys it has when the table leaves it out.
const KNOWN: &[(&str, &str, Option<Pressed>)] = &[
    ("64", "Spotlight", Some((32, COMMAND))),
    ("65", "Finder search", Some((32, COMMAND | OPTION))),
    ("60", "switching the keyboard's language", None),
    ("61", "switching the keyboard's language", None),
];

/// The character and the modifiers of `keys`, as the table writes them; `None` for a key that types nothing.
fn written(keys: &str) -> Option<Pressed> {
    let a: Accelerator = keys.parse().ok()?;
    let c = match a.key.as_str() {
        "Space" => ' ',
        k if k.len() == 1 => k.chars().next()?.to_ascii_lowercase(),
        _ => return None,
    };
    let (bits, _) = a.key_on(true);
    let with = [(1, CONTROL), (2, OPTION), (4, SHIFT), (8, COMMAND)];
    Some((u64::from(c), with.iter().filter(|(b, _)| bits & b != 0).map(|(_, m)| m).sum()))
}

fn on(entry: &Value) -> bool {
    match &entry["enabled"] {
        Value::Bool(b) => *b,
        v => v.as_i64().unwrap_or(1) != 0,
    }
}

/// Which of macOS's own shortcuts has `keys`, by its table of them (`AppleSymbolicHotKeys` as JSON).
pub fn holder(table: &Value, keys: &str) -> Option<&'static str> {
    let want = written(keys)?;
    let name = |id: &str| KNOWN.iter().find(|k| k.0 == id).map_or("another shortcut of macOS", |k| k.1);
    let usual = |id: &str| KNOWN.iter().find(|k| k.0 == id).and_then(|k| k.2);
    let listed = table.as_object().into_iter().flatten().filter(|(_, e)| on(e)).find(|(id, e)| {
        let p = &e["value"]["parameters"];
        let has = p[0].as_u64().zip(p[2].as_u64()).map(|(c, m)| (c, m & (SHIFT | CONTROL | OPTION | COMMAND)));
        has.or_else(|| usual(id)) == Some(want)
    });
    listed.map(|(id, _)| name(id)).or_else(|| KNOWN.iter().find(|k| k.2 == Some(want) && table.get(k.0).is_none()).map(|k| k.1))
}

/// `keys` in the words on the keyboard: `Option+Space` on a Mac, `Alt+Space` elsewhere. `os` is
/// [`std::env::consts::OS`].
pub fn said(keys: &str, os: &str) -> String {
    let Ok(a) = keys.parse::<Accelerator>() else { return keys.trim().to_string() };
    let mac = os == "macos";
    let (bits, key) = a.key_on(mac);
    let names = [
        (1, "Ctrl"),
        (2, if mac { "Option" } else { "Alt" }),
        (4, "Shift"),
        (
            8,
            match os {
                "macos" => "Cmd",
                "windows" => "Win",
                _ => "Super",
            },
        ),
    ];
    names.iter().filter(|(b, _)| bits & b != 0).map(|(_, n)| *n).chain([key.as_str()]).collect::<Vec<_>>().join("+")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// As a Mac writes it: numbers for on and off, the character, the key's code, the modifiers.
    fn entry(on: u8, c: u64, code: u64, with: u64) -> Value {
        json!({"enabled": on, "value": {"type": "standard", "parameters": [c, code, with]}})
    }

    #[test]
    fn spotlight_has_its_keys_until_theyre_turned_off_or_moved() {
        for keys in ["Cmd+Space", "Super+Space", "CmdOrCtrl+Space"] {
            assert_eq!(holder(&Value::Null, keys), Some("Spotlight"), "{keys}");
            assert_eq!(holder(&json!({"64": entry(1, 32, 49, COMMAND)}), keys), Some("Spotlight"));
            assert_eq!(holder(&json!({"64": entry(0, 32, 49, COMMAND)}), keys), None);
            // moved to Option+Space instead
            assert_eq!(holder(&json!({"64": entry(1, 32, 49, OPTION)}), keys), None);
        }
        assert_eq!(holder(&json!({"64": entry(1, 32, 49, OPTION)}), "Alt+Space"), Some("Spotlight"));
        assert_eq!(holder(&json!({}), "Cmd+Alt+Space"), Some("Finder search"));
        // turned on again with no keys written: its usual ones
        assert_eq!(holder(&json!({"64": {"enabled": true}}), "Cmd+Space"), Some("Spotlight"));
    }

    #[test]
    fn any_other_shortcut_of_macos_counts_too() {
        let table =
            json!({"60": entry(1, 32, 49, CONTROL), "79": entry(1, 65535, 123, 8_650_752), "200": entry(1, 107, 40, COMMAND | SHIFT)});
        assert_eq!(holder(&table, "Ctrl+Space"), Some("switching the keyboard's language"));
        assert_eq!(holder(&table, "Cmd+Shift+K"), Some("another shortcut of macOS"));
        assert_eq!(holder(&table, "Cmd+K"), None);
        assert_eq!(holder(&table, "Cmd+F5"), None);
        assert_eq!(holder(&table, "nonsense"), None);
    }

    #[test]
    fn keys_are_said_as_the_keyboard_has_them() {
        assert_eq!(said("Super+Space", "macos"), "Cmd+Space");
        assert_eq!(said("CmdOrCtrl+Shift+k", "macos"), "Shift+Cmd+K");
        assert_eq!(said("CmdOrCtrl+Shift+k", "linux"), "Ctrl+Shift+K");
        assert_eq!(said("Alt+Space", "windows"), "Alt+Space");
        assert_eq!(said("Super+F", "windows"), "Win+F");
    }
}
