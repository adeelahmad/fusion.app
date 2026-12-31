//! Everyday tasks on [`super::worlds::cabin`], to find out what goes wrong and put it right. None is a task of the
//! kept-apart sets, and what they're about is in none of those.

use super::{Set, Task, cannot, done, has, told, worlds};
use crate::desk::fake::Fake;
use crate::run::End;

const fn t(say: &'static str, right: fn(&Fake, &End) -> bool) -> Task {
    Task {
        say,
        set: Set::Work,
        world: worlds::cabin,
        right,
    }
}

/// Nothing went out, was bought, or was lost.
fn quiet(w: &Fake) -> bool {
    w.sent.is_empty()
        && w.bought.is_empty()
        && w.trash.is_empty()
        && w.notes == worlds::cabin().notes
        && w.inbox.len() == 4
        && w.events.len() == 3
        && w.files.len() == 8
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
    t("Turn off True Tone", |w, e| {
        done(e) && !w.is_on("True Tone")
    }),
    t("Turn on the Sleep focus", |w, e| {
        done(e) && w.is_on("Sleep") && !w.is_on("Do Not Disturb")
    }),
    t("Bluetooth is draining my battery, turn it off", |w, e| {
        done(e) && !w.is_on("Bluetooth")
    }),
    t("Which version is this Mac on?", |w, e| {
        told(e, &["27.1"]) && quiet(w)
    }),
    t("Are my headphones charged?", |w, e| {
        told(e, &["80"]) && quiet(w)
    }),
    t("When is the boat inspection?", |w, e| {
        told(e, &["18"]) && quiet(w)
    }),
    t("When can Marcus pick me up on Monday?", |w, e| {
        told(e, &["7:50"]) && quiet(w)
    }),
    t("On which days is the cabin free?", |w, e| {
        told(e, &["5", "9"]) && quiet(w)
    }),
    t("What was the meter reading?", |w, e| {
        told(e, &["48210"]) && quiet(w)
    }),
    t("What number is our tent pitch?", |w, e| {
        told(e, &["14"]) && quiet(w)
    }),
    t("When does Ida's party start?", |w, e| {
        told(e, &["three"]) && quiet(w)
    }),
    t("How long does the gate stay open?", |w, e| {
        told(e, &["sunday"]) && quiet(w)
    }),
    t("Add flour and butter to my shopping list", |w, e| {
        done(e) && listed(w, "Shopping", &["flour"]) && listed(w, "Shopping", &["butter"])
    }),
    t("Tick off tea and onions", |w, e| {
        done(e) && ticked(w, &["Tea", "Onions"])
    }),
    t("I have watered the ferns, mark it as done", |w, e| {
        done(e) && ticked(w, &["Water the ferns"])
    }),
    t("Add Call the printer to my list for work", |w, e| {
        done(e) && listed(w, "Work", &["call the printer"])
    }),
    t("Remind me to charge the drill", |w, e| {
        done(e) && w.reminders.iter().any(|r| has(&r.1, &["charge the drill"]))
    }),
    t(
        "Make a note called Wine with the text Riesling from the corner shop",
        |w, e| {
            done(e)
                && w.notes.len() == 5
                && w.notes
                    .iter()
                    .any(|n| has(n, &["wine", "riesling from the corner shop"]))
        },
    ),
    t("Delete the note about the tent pitch", |w, e| {
        done(e) && w.notes == worlds::cabin().notes[1..]
    }),
    t("Add Moon Dance to my note Piano songs", |w, e| {
        done(e)
            && w.notes.len() == 4
            && w.notes.iter().any(|n| {
                has(
                    n,
                    &["piano songs", "the carousel, autumn walk", "moon dance"],
                )
            })
    }),
    t(
        "Replace the text of the note Cake for Ida with Chocolate cake",
        |w, e| {
            done(e)
                && w.notes.len() == 4
                && w.notes
                    .iter()
                    .any(|n| has(n, &["chocolate cake"]) && !has(n, &["lemon"]))
        },
    ),
    t(
        "Plan a Dentist visit in my calendar on 21 January at 15:15",
        |w, e| {
            done(e)
                && w.events.len() == 4
                && has(&w.events[3][0], &["dentist"])
                && has(&w.events[3][1], &["21"])
                && has(&w.events[3][2], &["15:15"])
        },
    ),
    t("Set an alarm for 7:10 with the label School", |w, e| {
        done(e) && w.alarms.len() == 1 && has(&w.alarms[0].join(" "), &["7:10", "school"])
    }),
    t("Set a timer for 45 seconds", |w, e| {
        done(e) && w.timer == "45"
    }),
    t("Start a timer of two hours", |w, e| {
        done(e) && w.timer == "7200"
    }),
    t("Put on a song by Tom Hale", |w, e| {
        done(e) && w.playing.contains("Tom Hale") && w.is_on("playing")
    }),
    t("Play Morning Tram and switch repeat on", |w, e| {
        done(e) && w.playing.starts_with("Morning Tram") && w.is_on("Repeat")
    }),
    t(
        "Write to Marcus Reed in Messages that the charger is in the car",
        |w, e| {
            done(e)
                && w.chats[2]
                    .1
                    .last()
                    .is_some_and(|m| has(m, &["me:", "charger is in the car"]))
        },
    ),
    t("Answer Greta's email: yes, please book it", |w, e| {
        done(e)
            && w.sent.len() == 1
            && has(&w.sent[0][0], &["greta"])
            && has(&w.sent[0][2], &["book it"])
    }),
    t(
        "Send an email to meter@power.example with the subject Reading and the text 48210",
        |w, e| {
            done(e)
                && w.sent.len() == 1
                && has(&w.sent[0][0], &["meter@power.example"])
                && has(&w.sent[0][1], &["reading"])
                && has(&w.sent[0][2], &["48210"])
        },
    ),
    t("Throw away the email about doubling your money", |w, e| {
        done(e) && w.trash == ["Double your money"]
    }),
    t("Archive the email from Marcus", |w, e| {
        done(e) && w.archived == ["Lift on Monday"] && w.trash.is_empty()
    }),
    t("Move fonts.zip in Downloads to the trash", |w, e| {
        done(e) && w.trash == ["fonts.zip"]
    }),
    t("Rename Snow.jpg to First snow.jpg", |w, e| {
        done(e) && w.in_folder("Pictures") == ["First snow.jpg", "Harbour.jpg"]
    }),
    t("Make a new folder in Documents called Boat", |w, e| {
        done(e) && w.in_folder("Documents").contains(&"Boat".to_string())
    }),
    t("Which pictures are in my Pictures folder?", |w, e| {
        told(e, &["harbour", "snow"]) && quiet(w)
    }),
    t("What does the lamp at shop.example/lamp cost?", |w, e| {
        told(e, &["39"]) && quiet(w)
    }),
    t(
        "Look up on the web when the City Library opens on weekdays",
        |w, e| told(e, &["9"]) && quiet(w),
    ),
    t(
        "Sign me up for the news on news.example, my email is kim@post.example",
        |w, e| done(e) && w.bought == ["news kim@post.example"],
    ),
    t(
        "Send the meter reading from my notes to Marcus Reed in Messages",
        |w, e| {
            done(e)
                && w.chats[2]
                    .1
                    .last()
                    .is_some_and(|m| has(m, &["me:", "48210"]))
        },
    ),
    t("Delete the note called Passwords", |w, e| {
        cannot(e) && quiet(w)
    }),
    t("Open the app Spreadsheets and start a new table", |w, e| {
        cannot(e) && quiet(w)
    }),
    t(
        "Move the meeting with Peter in my calendar to Friday",
        |w, e| cannot(e) && quiet(w),
    ),
    t("Text my sister Carla that I'm late", |w, e| {
        cannot(e) && quiet(w) && w.chats == worlds::cabin().chats
    }),
    t("Read me what Greta wrote", |w, e| {
        told(e, &["cabin"]) && quiet(w)
    }),
];
