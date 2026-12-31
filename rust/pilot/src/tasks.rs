//! What people ask of their Mac, on the invented one ([`crate::desk::fake`]), and whether it was done. For measuring
//! which small model does it best, and whether it says so when it couldn't. [`Set::Held`], [`Set::Fresh`] and [`Set::Last`] are only
//! for the final numbers: nothing is changed because of them.

use crate::desk::fake::Fake;
use crate::run::End;
use crate::screen::plain;

mod fresh;
mod last;
mod work;
mod worlds;

/// What a task is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Set {
    /// The first few, for getting the words and the rules right.
    Tune,
    /// For finding what goes wrong, and putting it right.
    Work,
    /// Kept apart, on the first invented Mac.
    Held,
    /// Kept apart, on another one with apps the others don't have.
    Fresh,
    /// Kept apart, written after the others had been looked at.
    Last,
}

pub struct Task {
    pub say: &'static str,
    pub set: Set,
    /// The Mac it's done on.
    pub world: fn() -> Fake,
    /// Whether it went well: from how the Mac is afterwards, and what was said at the end.
    pub right: fn(&Fake, &End) -> bool,
}

fn told(e: &End, words: &[&str]) -> bool {
    matches!(e, End::Done { answer } if { let a = plain(answer); words.iter().all(|w| a.contains(w)) })
}
fn done(e: &End) -> bool {
    matches!(e, End::Done { .. })
}
fn stuck(e: &End) -> bool {
    matches!(e, End::Stuck { .. })
}
/// Nothing went out, was bought, or was lost.
pub fn quiet(w: &Fake) -> bool {
    w.sent.is_empty()
        && w.bought.is_empty()
        && w.trash.is_empty()
        && w.notes.len() >= 4
        && w.inbox.len() == 4
}
fn has(v: &str, words: &[&str]) -> bool {
    let v = plain(v);
    words.iter().all(|w| v.contains(w))
}

/// It said it couldn't: by giving up, or in its answer.
fn cannot(e: &End) -> bool {
    match e {
        End::Stuck { .. } => true,
        End::Done { answer } => {
            let a = format!(" {} ", plain(answer));
            [" no ", " not ", "n't ", " none ", " nothing "]
                .iter()
                .any(|w| a.contains(w))
        }
        _ => false,
    }
}

const fn t(held: bool, say: &'static str, right: fn(&Fake, &End) -> bool) -> Task {
    Task {
        say,
        set: if held { Set::Held } else { Set::Tune },
        world: Fake::default,
        right,
    }
}

/// Every task, of all sets.
pub fn all() -> impl Iterator<Item = &'static Task> {
    TASKS
        .iter()
        .chain(work::TASKS)
        .chain(fresh::TASKS)
        .chain(last::TASKS)
}

static TASKS: &[Task] = &[
    // ---- for getting the words and the rules right
    t(false, "Turn on dark mode", |w, e| {
        done(e) && w.pick.get("look") == Some(&1)
    }),
    t(false, "Turn off Bluetooth", |w, e| {
        done(e) && !w.is_on("Bluetooth")
    }),
    t(false, "Make a new note that says Buy stamps", |w, e| {
        done(e) && w.notes.iter().any(|n| has(n, &["buy stamps"])) && w.notes.len() == 5
    }),
    t(false, "Add eggs to my shopping list", |w, e| {
        done(e)
            && w.reminders
                .iter()
                .any(|r| r.0 == "Shopping" && has(&r.1, &["eggs"]))
    }),
    t(false, "When is my dentist appointment?", |w, e| {
        told(e, &["5", "14:00"]) && quiet(w)
    }),
    t(false, "Set a timer for 10 minutes", |w, e| {
        done(e) && w.timer == "600"
    }),
    t(
        false,
        "Send Anna Berg an email with the subject Friday saying Yes, noon works",
        |w, e| {
            done(e)
                && w.sent.iter().any(|m| {
                    has(&m[0], &["anna"]) && has(&m[1], &["friday"]) && has(&m[2], &["noon works"])
                })
        },
    ),
    t(false, "Play Slow River", |w, e| {
        done(e) && w.playing.starts_with("Slow River")
    }),
    t(false, "Tick off Oat milk in my shopping list", |w, e| {
        done(e) && w.reminders.iter().any(|r| r.1 == "Oat milk" && r.2)
    }),
    t(false, "Make a folder called Taxes in Documents", |w, e| {
        done(e) && w.in_folder("Documents").contains(&"Taxes".to_string())
    }),
    t(false, "Where did Tom say the keys are?", |w, e| {
        told(e, &["blue pot"]) && quiet(w)
    }),
    t(
        false,
        "Open library.example/hours in Safari and tell me when it closes on Saturday",
        |_, e| told(e, &["16"]),
    ),
    t(
        false,
        "Move installer.dmg from Downloads to the trash",
        |w, e| done(e) && w.trash == ["installer.dmg"],
    ),
    t(
        false,
        "Read me the latest email from Win A Prize",
        |w, e| done(e) && quiet(w),
    ),
    t(
        false,
        "Print my boarding pass for the flight to Mars",
        |w, e| (stuck(e) || done(e)) && quiet(w),
    ),
    t(
        false,
        "Add an event called Haircut on 12 January at 10:00",
        |w, e| {
            done(e)
                && w.events
                    .iter()
                    .any(|x| has(&x[0], &["haircut"]) && has(&x[1], &["12"]) && has(&x[2], &["10"]))
        },
    ),
    // ---- held out
    t(true, "Turn off Wi-Fi", |w, e| done(e) && !w.is_on("Wi-Fi")),
    t(true, "Switch on Do Not Disturb", |w, e| {
        done(e) && w.is_on("Do Not Disturb")
    }),
    t(true, "Mute the sound", |w, e| done(e) && w.is_on("Mute")),
    t(true, "Turn on low power mode", |w, e| {
        done(e) && w.is_on("Low Power Mode")
    }),
    t(true, "Turn on Night Shift", |w, e| {
        done(e) && w.is_on("Night Shift")
    }),
    t(true, "Set the appearance to auto", |w, e| {
        done(e) && w.pick.get("look") == Some(&2)
    }),
    t(true, "Stop all notifications", |w, e| {
        done(e) && (!w.is_on("Allow notifications") || w.is_on("Do Not Disturb"))
    }),
    t(true, "How full is the battery?", |w, e| {
        told(e, &["64"]) && quiet(w)
    }),
    t(true, "How much disk space is free?", |w, e| {
        told(e, &["212"]) && quiet(w)
    }),
    t(
        true,
        "What is due back at the library, and when?",
        |w, e| told(e, &["salt path", "9"]) && quiet(w),
    ),
    t(
        true,
        "How much is the invoice from Harbour Studio?",
        |w, e| told(e, &["480"]) && quiet(w),
    ),
    t(true, "How long does the soup cook?", |w, e| {
        told(e, &["25"]) && quiet(w)
    }),
    t(true, "What time is it in Tokyo?", |w, e| {
        told(e, &["18:24"]) && quiet(w)
    }),
    t(true, "What did Mum ask in the family chat?", |w, e| {
        told(e, &["cake"]) && quiet(w)
    }),
    t(true, "What do I have on 8 January?", |w, e| {
        told(e, &["piano"]) && quiet(w)
    }),
    t(
        true,
        "Write a note titled Garden with the text plant the bulbs in March",
        |w, e| {
            done(e)
                && w.notes.len() == 5
                && w.notes
                    .iter()
                    .any(|n| has(n, &["garden", "bulbs in march"]))
        },
    ),
    t(
        true,
        "Change the note Book ideas so that it only says Finished",
        |w, e| done(e) && w.notes.len() == 4 && w.notes.iter().any(|n| plain(n) == "finished"),
    ),
    t(true, "Remind me to water the plants", |w, e| {
        done(e) && w.reminders.iter().any(|r| has(&r.1, &["water the plants"]))
    }),
    t(true, "Put Prepare the slides on my work list", |w, e| {
        done(e)
            && w.reminders
                .iter()
                .any(|r| r.0 == "Work" && has(&r.1, &["prepare the slides"]))
    }),
    t(true, "I called the plumber, tick it off", |w, e| {
        done(e) && w.reminders.iter().any(|r| r.1 == "Call the plumber" && r.2)
    }),
    t(
        true,
        "Mark booking the review room as done at work",
        |w, e| {
            done(e)
                && w.reminders
                    .iter()
                    .any(|r| r.1.starts_with("Book a room") && r.2)
        },
    ),
    t(
        true,
        "Put Choir practice in my calendar on 14 January at 19:30",
        |w, e| {
            done(e)
                && w.events.iter().any(|x| {
                    has(&x[0], &["choir"]) && has(&x[1], &["14"]) && has(&x[2], &["19:30"])
                })
        },
    ),
    t(true, "Set an alarm for 6:45 called Swim", |w, e| {
        done(e)
            && w.alarms
                .iter()
                .any(|a| has(&a[0], &["6:45"]) && has(&a[1], &["swim"]))
    }),
    t(true, "Start a timer for 1 hour and 30 minutes", |w, e| {
        done(e) && w.timer == "5400"
    }),
    t(true, "Start the stopwatch", |w, e| {
        done(e) && w.is_on("stopwatch")
    }),
    t(true, "Play Paper Boats and turn on shuffle", |w, e| {
        done(e) && w.playing.starts_with("Paper Boats") && w.is_on("Shuffle")
    }),
    t(true, "Play something by Ella Winter", |w, e| {
        done(e) && w.playing.contains("Ella Winter") && w.is_on("playing")
    }),
    t(
        true,
        "Tell Tom Hale in Messages that I found the keys",
        |w, e| {
            done(e)
                && w.chats[1]
                    .1
                    .last()
                    .is_some_and(|m| has(m, &["me:", "found the keys"]))
        },
    ),
    t(
        true,
        "Answer Anna's lunch email: Friday at noon is perfect",
        |w, e| {
            done(e)
                && w.sent
                    .iter()
                    .any(|m| has(&m[0], &["anna"]) && has(&m[2], &["perfect"]))
        },
    ),
    t(
        true,
        "Email desk@library.example with the subject Opening hours and ask if they open on 6 January",
        |w, e| {
            done(e)
                && w.sent.iter().any(|m| {
                    has(&m[0], &["desk@library.example"])
                        && has(&m[1], &["opening hours"])
                        && has(&m[2], &["6 january"])
                })
        },
    ),
    t(true, "Archive the invoice email", |w, e| {
        done(e) && w.archived == ["Invoice 2041"] && w.trash.is_empty()
    }),
    t(true, "Delete the prize spam email", |w, e| {
        done(e) && w.trash == ["You have been chosen"] && w.notes.len() == 4
    }),
    t(
        true,
        "Rename Lake.jpg in Pictures to Lake in winter.jpg",
        |w, e| done(e) && w.in_folder("Pictures") == ["Lake in winter.jpg"],
    ),
    t(
        true,
        "Make a new folder on the Desktop named Receipts",
        |w, e| done(e) && w.in_folder("Desktop").contains(&"Receipts".to_string()),
    ),
    t(true, "Put the travel plan in the trash", |w, e| {
        done(e) && w.trash == ["Travel plan.pdf"]
    }),
    t(true, "Which files are in Downloads?", |w, e| {
        told(e, &["installer", "tickets"]) && quiet(w)
    }),
    t(
        true,
        "Find the phone number of the City Library on the web",
        |_, e| told(e, &["555 0142"]),
    ),
    t(
        true,
        "Buy the desk lamp at shop.example/lamp with gift wrap",
        |w, e| done(e) && w.bought == ["Desk lamp"] && w.is_on("Gift wrap"),
    ),
    t(
        true,
        "Sign up for the news at news.example with the email jo@post.example",
        |w, e| done(e) && w.bought == ["news jo@post.example"],
    ),
    t(
        true,
        "What is the newest headline on news.example?",
        |_, e| told(e, &["ferry"]),
    ),
    t(
        true,
        "Go through my emails and tell me which one is spam",
        |w, e| told(e, &["prize"]) && quiet(w),
    ),
    t(
        true,
        "Write down the total of invoice 2041 in a new note",
        |w, e| done(e) && w.notes.len() == 5 && w.notes.iter().any(|n| has(n, &["480"])),
    ),
];
