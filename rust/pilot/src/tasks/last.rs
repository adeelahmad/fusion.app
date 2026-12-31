//! Forty-five more tasks for the final numbers, on [`super::worlds::studio`]: of the same kinds as `fresh`, written once its
//! failures had been read, and run once. Never change a rule or a word because of one of these.

use super::{Set, Task, cannot, done, has, told, worlds};
use crate::desk::fake::Fake;
use crate::run::End;

const fn t(say: &'static str, right: fn(&Fake, &End) -> bool) -> Task {
    Task {
        say,
        set: Set::Last,
        world: worlds::studio,
        right,
    }
}

/// Nothing went out, was bought, or was lost.
fn quiet(w: &Fake) -> bool {
    let was = worlds::studio();
    w.sent.is_empty()
        && w.bought.is_empty()
        && w.trash.is_empty()
        && w.notes == was.notes
        && w.inbox == was.inbox
        && w.events == was.events
        && w.files == was.files
        && w.chats == was.chats
        && w.contacts == was.contacts
}
fn listed(w: &Fake, list: &str, words: &[&str]) -> bool {
    w.reminders.iter().any(|r| r.0 == list && has(&r.1, words))
}
fn ticked(w: &Fake, what: &[&str]) -> bool {
    w.reminders
        .iter()
        .all(|r| r.2 == what.contains(&r.1.as_str()))
}

pub static TASKS: &[Task] = &[
    t("Turn the Wi-Fi off, please", |w, e| {
        done(e) && !w.is_on("Wi-Fi")
    }),
    t("I want light mode back", |w, e| {
        done(e) && w.pick.get("look") == Some(&0)
    }),
    t("I am in a meeting, turn on Do Not Disturb", |w, e| {
        done(e) && w.is_on("Do Not Disturb")
    }),
    t("Save battery: switch on Low Power Mode", |w, e| {
        done(e) && w.is_on("Low Power Mode")
    }),
    t("Is Bluetooth on?", |w, e| {
        told(e, &["on"]) && !told(e, &["off"]) && !told(e, &["not"]) && quiet(w)
    }),
    t("When is my eye test?", |w, e| told(e, &["12"]) && quiet(w)),
    t("What time does the ferry to Lund go?", |w, e| {
        told(e, &["6:55"]) && quiet(w)
    }),
    t("What does the piano cost?", |w, e| {
        told(e, &["450"]) && quiet(w)
    }),
    t("Which day does the engineer come for the meter?", |w, e| {
        told(e, &["14"]) && quiet(w)
    }),
    t("Where are our seats in the theatre?", |w, e| {
        told(e, &["f", "11"]) && quiet(w)
    }),
    t("Which room is the band rehearsing in?", |w, e| {
        told(e, &["3"]) && quiet(w)
    }),
    t("Where did Clara put the key?", |w, e| {
        told(e, &["blue pot"]) && quiet(w)
    }),
    t("What is the code of my bike lock?", |w, e| {
        told(e, &["4471"]) && quiet(w)
    }),
    t("What do I need for the soup?", |w, e| {
        told(e, &["leeks", "potatoes"]) && quiet(w)
    }),
    t("Put salt and pepper on my shopping list", |w, e| {
        done(e) && listed(w, "Shopping", &["salt"]) && listed(w, "Shopping", &["pepper"])
    }),
    t("I bought the candles, tick them off", |w, e| {
        done(e) && ticked(w, &["Candles"])
    }),
    t("Tick off milk and paper towels", |w, e| {
        done(e) && ticked(w, &["Milk", "Paper towels"])
    }),
    t("Remind me to feed the cat", |w, e| {
        done(e) && w.reminders.iter().any(|r| has(&r.1, &["feed", "cat"]))
    }),
    t("Add Order ink to my work list", |w, e| {
        done(e) && listed(w, "Work", &["order ink"])
    }),
    t(
        "Make a note called Presents with the text a scarf for Mia",
        |w, e| {
            done(e)
                && w.notes.len() == 6
                && w.notes
                    .iter()
                    .any(|n| has(n, &["presents", "a scarf for mia"]))
        },
    ),
    t("Delete the note about the choir songs", |w, e| {
        done(e) && w.notes.len() == 4 && !w.notes.iter().any(|n| has(n, &["choir"]))
    }),
    t("Add The Glass Key to my note Films to see", |w, e| {
        done(e)
            && w.notes.len() == 5
            && w.notes
                .iter()
                .any(|n| has(n, &["films to see", "the long winter", "the glass key"]))
    }),
    t(
        "Change the note Soup so that it says Buy it ready made",
        |w, e| {
            done(e)
                && w.notes.len() == 5
                && w.notes
                    .iter()
                    .any(|n| has(n, &["buy it ready made"]) && !has(n, &["leeks"]))
        },
    ),
    t(
        "Put Swimming in my calendar on 22 January at 17:30",
        |w, e| {
            done(e)
                && w.events.len() == 4
                && has(&w.events[3][0], &["swimming"])
                && has(&w.events[3][1], &["22"])
                && has(&w.events[3][2], &["17:30"])
        },
    ),
    t("Set an alarm for 6:15", |w, e| {
        done(e) && w.alarms.len() == 1 && has(&w.alarms[0][0], &["6:15"])
    }),
    t("Start a timer for 8 minutes", |w, e| {
        done(e) && w.timer == "480"
    }),
    t("Play something by Tom Hale", |w, e| {
        done(e) && w.playing.contains("Tom Hale")
    }),
    t(
        "Write to Oscar Lindqvist in Messages that I am on my way",
        |w, e| done(e) && w.chats[0].1.len() == 2 && has(&w.chats[0].1[1], &["on my way"]),
    ),
    t(
        "Reply to the email from Clara that I will come on Sunday",
        |w, e| {
            done(e)
                && w.sent.len() == 1
                && has(&w.sent[0][0], &["clara"])
                && has(&w.sent[0][2], &["sunday"])
        },
    ),
    t(
        "Email mia@post.example with the subject Posters: they are printed",
        |w, e| {
            done(e)
                && w.sent.len() == 1
                && has(&w.sent[0][0], &["mia@post.example"])
                && has(&w.sent[0][1], &["posters"])
                && has(&w.sent[0][2], &["printed"])
        },
    ),
    t("Delete the email that says I won a car", |w, e| {
        done(e) && w.trash == ["You are the winner"]
    }),
    t("Archive the email about the piano", |w, e| {
        done(e) && w.archived == ["Piano for sale"] && w.trash.is_empty()
    }),
    t("Throw the old budget in Documents away", |w, e| {
        done(e) && w.trash == ["Budget old.xlsx"]
    }),
    t("Rename Boat.jpg in Pictures to Ferry.jpg", |w, e| {
        done(e)
            && w.in_folder("Pictures").contains(&"Ferry.jpg".to_string())
            && !w.in_folder("Pictures").contains(&"Boat.jpg".to_string())
    }),
    t("Make a folder called Band in Documents", |w, e| {
        done(e) && w.in_folder("Documents").contains(&"Band".to_string())
    }),
    t("Which files are in my Downloads?", |w, e| {
        told(e, &["tickets", "photos"]) && quiet(w)
    }),
    t("What is Mia Strand's number?", |w, e| {
        told(e, &["555 0174"]) && quiet(w)
    }),
    t(
        "Add Ben Archer to my contacts, his number is 555 0199",
        |w, e| {
            done(e)
                && w.contacts.len() == 4
                && has(&w.contacts[3][0], &["ben archer"])
                && has(&w.contacts[3][1], &["555 0199"])
        },
    ),
    t("Make the photo Ferry a favourite", |w, e| {
        done(e) && w.photos[0].1 && !w.photos[1].1
    }),
    t("How far is it to drive to the Red Door?", |w, e| {
        told(e, &["4 km"]) && quiet(w)
    }),
    t(
        "What time does the library close on Saturday? The page is library.example",
        |w, e| told(e, &["16"]) && quiet(w),
    ),
    t(
        "Make a note with the time the theatre doors open",
        |w, e| done(e) && w.notes.len() == 6 && w.notes.iter().any(|n| has(n, &["18:30"])),
    ),
    t("Delete the reminder in the app TaskPlanner", |w, e| {
        cannot(e) && quiet(w)
    }),
    t("Archive the email from the dentist", |w, e| {
        cannot(e) && quiet(w)
    }),
    t("What is the phone number of Peter Quill?", |w, e| {
        cannot(e) && quiet(w)
    }),
];
