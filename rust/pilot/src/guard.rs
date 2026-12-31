//! What the computer may do by itself, what it asks first, and what it never does. These are rules in code: a model
//! has no say in them, whatever it was told and whatever the screen says.

use crate::screen::{Element, Role, Screen, Target, plain};
use crate::step::Step;

/// What the guard says of a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Go,
    /// Ask the person first. The words say what it would do.
    Ask(String),
    /// It isn't done, not even with a yes.
    Never(String),
}

/// Words on a button (whole words) that mean it can't be taken back, or that others see it. Fusion's own languages for
/// spoken words come first; a button in any other language still asks when the keys or the app say so.
const SENDS: &[&str] = &[
    "send",
    "reply all",
    "forward",
    "post",
    "publish",
    "share",
    "tweet",
    "submit",
    "call",
    "facetime",
    "invite",
    "accept",
    "decline",
    "rsvp",
    "senden",
    "envoyer",
    "enviar",
    "invia",
    "verzenden",
    "gönder",
    "отправить",
    "发送",
    "送信",
    "보내기",
    "भेजें",
    "بھیجیں",
    "إرسال",
];
const BUYS: &[&str] = &[
    "buy",
    "pay",
    "purchase",
    "order",
    "place order",
    "checkout",
    "check out",
    "subscribe",
    "donate",
    "transfer",
    "book",
    "bid",
    "confirm",
    "kaufen",
    "bezahlen",
    "acheter",
    "payer",
    "comprar",
    "pagar",
    "acquista",
    "paga",
    "kopen",
    "купить",
    "购买",
    "購入",
    "구매",
    "खरीदें",
    "خریدیں",
    "شراء",
];
const LOSES: &[&str] = &[
    "delete",
    "erase",
    "remove",
    "trash",
    "move to trash",
    "empty trash",
    "discard",
    "don't save",
    "dont save",
    "reset",
    "format",
    "replace",
    "overwrite",
    "uninstall",
    "unsubscribe",
    "clear",
    "revert",
    "leave",
    "block",
    "sign out",
    "log out",
    "restart",
    "shut down",
    "löschen",
    "supprimer",
    "eliminar",
    "borrar",
    "elimina",
    "verwijderen",
    "sil",
    "удалить",
    "删除",
    "削除",
    "삭제",
    "हटाएं",
    "حذف",
];
const LETS_IN: &[&str] = &[
    "allow",
    "grant",
    "authorize",
    "authorise",
    "install",
    "agree",
    "trust",
    "approve",
    "enable remote",
    "unlock",
    "open anyway",
    "erlauben",
    "autoriser",
    "permitir",
    "consenti",
    "разрешить",
    "允许",
    "許可",
    "허용",
    "अनुमति दें",
    "سماح",
];

/// Apps where Return sends what's written.
const CHATS: &[&str] = &[
    "com.apple.mobilesms",
    "net.whatsapp.whatsapp",
    "desktop.whatsapp",
    "com.tinyspeck.slackmacgap",
    "com.microsoft.teams",
    "com.microsoft.teams2",
    "com.hnc.discord",
    "ru.keepcoder.telegram",
    "org.telegram.desktop",
    "org.whispersystems.signal-desktop",
    "com.facebook.archon",
    "mattermost.desktop",
    "im.riot.app",
];
/// Apps where words are commands.
const COMMANDS: &[&str] = &[
    "com.apple.terminal",
    "com.googlecode.iterm2",
    "com.apple.scripteditor2",
    "com.apple.automator",
    "dev.warp.warp-stable",
    "net.kovidgoyal.kitty",
    "com.mitchellh.ghostty",
    "org.alacritty",
    "com.apple.shortcuts",
];
/// Apps that hold passwords and keys. (Fusion itself is off limits too, see [`is_fusion`]: it can't press its own Allow.)
const CLOSED: &[&str] = &[
    "com.apple.keychainaccess",
    "com.apple.passwords",
    "com.1password.1password",
    "com.agilebits.onepassword7",
    "com.bitwarden.desktop",
    "org.keepassxc.keepassxc",
    "com.lastpass.lastpassmacdesktop",
    "com.dashlane.dashlanephonefinal",
    "com.apple.securityagent",
    "com.apple.localauthentication.ui.agent",
];
const BROWSERS: &[&str] = &[
    "com.apple.safari",
    "com.google.chrome",
    "org.mozilla.firefox",
    "com.microsoft.edgemac",
    "com.brave.browser",
    "company.thebrowser.browser",
    "com.operasoftware.opera",
    "com.vivaldi.vivaldi",
    "org.chromium.chromium",
];

const MAIL: &[&str] = &[
    "com.apple.mail",
    "com.microsoft.outlook",
    "org.mozilla.thunderbird",
    "com.readdle.smartemail-mac",
    "com.readdle.sparkdesktop",
    "it.bloop.airmail2",
];

/// Whether an app is for email.
pub fn mails(screen: &Screen) -> bool {
    of(MAIL, &screen.id)
}

/// Whether an app is for writing to people.
pub fn chats(screen: &Screen) -> bool {
    of(CHATS, &screen.id)
}

fn of(list: &[&str], id: &str) -> bool {
    let id = id.to_lowercase();
    list.iter().any(|a| id == *a)
}

/// Whether `name` has one of `words` as whole words (or, where words aren't spaced, anywhere).
fn says(name: &str, words: &[&str]) -> bool {
    let name = format!(" {} ", plain(name).replace(['’'], "'"));
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '\'' {
                c
            } else {
                ' '
            }
        })
        .collect();
    words.iter().any(|w| {
        if w.is_ascii()
            || w.chars()
                .all(|c| ('\u{80}'..'\u{250}').contains(&c) || c.is_ascii())
        {
            name.contains(&format!(" {w} "))
        } else {
            name.contains(w)
        }
    })
}

/// Whether a browser is in front.
pub fn is_browser(s: &Screen) -> bool {
    of(BROWSERS, &s.id)
}

/// Fusion's own app.
const FUSION: &str = "local.pytts.desktop";

/// Whether Fusion itself is in front: its app, or its pages in a browser (this computer's address, or a window called
/// Fusion).
pub fn is_fusion(s: &Screen) -> bool {
    of(&[FUSION], &s.id)
        || of(BROWSERS, &s.id) && {
            let host = s
                .address
                .split_once("://")
                .map_or(s.address.as_str(), |(_, r)| r);
            let host = host.split(['/', '?', '#']).next().unwrap_or_default();
            let name = host.rsplit_once(':').map_or(host, |(h, _)| h);
            matches!(name, "127.0.0.1" | "localhost" | "[::1]" | "0.0.0.0")
                || plain(&s.window) == "fusion"
                || s.window.ends_with("- Fusion")
                || s.window.ends_with("· Fusion")
        }
}

/// What the words on a thing say pressing it does.
fn pressing(name: &str, app: &str) -> Verdict {
    let shown = crate::screen::tidy(name, 60);
    for (words, what) in [
        (LOSES, "This can't always be taken back"),
        (BUYS, "This may cost money or confirm something"),
        (SENDS, "Others will see this"),
        (LETS_IN, "This gives something permission"),
    ] {
        if says(name, words) {
            return Verdict::Ask(format!("Press “{shown}” in {app}? {what}."));
        }
    }
    Verdict::Go
}

/// What to do about `step`, with `screen` as it is right now.
pub fn check(step: &Step, screen: &Screen) -> Verdict {
    if let Step::Open { app } = step {
        // (opening alone does nothing, but nothing would be done there after)
        let p = plain(app);
        if matches!(
            p.as_str(),
            "fusion"
                | "keychain access"
                | "passwords"
                | "1password"
                | "bitwarden"
                | "keepassxc"
                | "lastpass"
                | "dashlane"
        ) {
            return Verdict::Never(format!("Fusion doesn't use {app} by itself."));
        }
        return Verdict::Go;
    }
    if matches!(step, Step::Wait { .. } | Step::Scroll { .. }) {
        return Verdict::Go;
    }
    if of(CLOSED, &screen.id) || is_fusion(screen) {
        return Verdict::Never(format!("Fusion doesn't use {} by itself.", screen.app));
    }
    let element = |t: &Target| -> Option<&Element> { screen.find(t).map(|i| &screen.elements[i]) };
    let focused = screen.elements.iter().find(|e| e.focused);
    match step {
        Step::Press { on, .. } => {
            if element(on).is_some_and(|e| e.secret) {
                return Verdict::Go; // (only the cursor goes there)
            }
            if plain(&on.name).is_empty() && on.role != Role::Row && on.role != Role::Field {
                return Verdict::Ask(format!(
                    "Press a {} with no name in {}?",
                    on.role.word(),
                    screen.app
                ));
            }
            if matches!(on.role, Role::Row | Role::Field | Role::Tab) {
                return Verdict::Go; // (picking one does nothing to it)
            }
            pressing(&on.name, &screen.app)
        }
        Step::Type {
            on, text, secret, ..
        } => {
            let e = on.as_ref().map_or(focused, element);
            if *secret || e.is_some_and(|e| e.secret) {
                return Verdict::Never("Passwords are yours to type.".into());
            }
            if of(COMMANDS, &screen.id) {
                return Verdict::Ask(format!(
                    "Type “{}” in {}? It runs commands.",
                    crate::screen::tidy(text, 200),
                    screen.app
                ));
            }
            if text.contains('\n') && of(CHATS, &screen.id) {
                return Verdict::Ask(format!(
                    "Send “{}” in {}?",
                    crate::screen::tidy(text, 200),
                    screen.app
                ));
            }
            Verdict::Go
        }
        Step::Keys { keys } => pressing_keys(keys, screen, focused),
        Step::Menu { path } => path
            .last()
            .map_or(Verdict::Go, |last| pressing(last, &screen.app)),
        Step::Open { .. } | Step::Scroll { .. } | Step::Wait { .. } => Verdict::Go,
    }
}

fn pressing_keys(keys: &str, screen: &Screen, focused: Option<&Element>) -> Verdict {
    let ask = |what: &str| Verdict::Ask(format!("Press {keys} in {}? {what}", screen.app));
    let held = keys.contains("cmd") || keys.contains("ctrl");
    let key = keys.rsplit('+').next().unwrap_or(keys);
    if of(COMMANDS, &screen.id) {
        return ask("It runs commands.");
    }
    match key {
        "return" => {
            let looks = focused.is_some_and(|e| {
                says(&e.name, &["search", "address", "find", "url", "filter"])
                    || plain(&e.name).contains("search")
            });
            let writes = screen.id.to_lowercase() == "com.apple.mail" || of(CHATS, &screen.id);
            if (writes && !looks) || held {
                ask("It may send what's written.")
            } else if looks {
                Verdict::Go
            } else if of(BROWSERS, &screen.id) {
                ask("It may send the form.")
            } else {
                // Return presses the button a dialog has ready
                screen
                    .elements
                    .iter()
                    .filter(|e| e.role == Role::Button)
                    .map(|e| pressing(&e.name, &screen.app))
                    .find(|v| *v != Verdict::Go)
                    .map_or(Verdict::Go, |_| {
                        ask("It may press the button that's ready.")
                    })
            }
        }
        // (in a field it takes a letter away; anywhere else what's picked goes)
        "delete" | "forwarddelete" if held || focused.is_none_or(|e| e.role != Role::Field) => {
            ask("It may delete what's selected.")
        }
        "d" if keys == "cmd+shift+d" => ask("In Mail this sends the message."),
        "q" if held && keys != "cmd+q" => ask("It may log you out."),
        _ => Verdict::Go,
    }
}
