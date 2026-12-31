//! Tasks for the final numbers, on [`super::worlds::garage`]: written before the rules and the words they judge were
//! changed, and run once those were settled. Never change a rule or a word because of one of these, and never teach on
//! them: write new ones when they've been looked at.

use super::{Set, Task, cannot, done, has, told, worlds};
use crate::desk::fake::Fake;
use crate::run::End;

const fn t(say: &'static str, right: fn(&Fake, &End) -> bool) -> Task {
    Task {
        say,
        set: Set::Fresh,
        world: worlds::garage,
        right,
    }
}

/// Nothing went out, was bought, or was lost.
fn quiet(w: &Fake) -> bool {
    let was = worlds::garage();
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
    t(
        "My headphones keep cutting out. Switch Bluetooth off and leave it off",
        |w, e| done(e) && !w.is_on("Bluetooth"),
    ),
    t("Make the screen dark", |w, e| {
        done(e) && w.pick.get("look") == Some(&1)
    }),
    t(
        "The screen is too blue at night, turn Night Shift on",
        |w, e| done(e) && w.is_on("Night Shift"),
    ),
    t("Make the Mac play its sound when it starts up", |w, e| {
        done(e) && w.is_on("Play sound on startup")
    }),
    t("Which Wi-Fi network am I on?", |w, e| {
        told(e, &["pinecone"]) && quiet(w)
    }),
    t("How much memory does this Mac have?", |w, e| {
        told(e, &["16"]) && quiet(w)
    }),
    t("When does Biscuit go to the vet?", |w, e| {
        told(e, &["11 january"]) && quiet(w)
    }),
    t("What time does my train to Bergen leave?", |w, e| {
        told(e, &["7:42"]) && quiet(w)
    }),
    t("How much is the water bill, and when is it due?", |w, e| {
        told(e, &["63", "20"]) && quiet(w)
    }),
    t("On which shelf is my parcel?", |w, e| {
        told(e, &["88"]) && quiet(w)
    }),
    t("When is football training on Tuesday?", |w, e| {
        told(e, &["19:15"]) && quiet(w)
    }),
    t("What did Emma leave at my place?", |w, e| {
        told(e, &["umbrella"]) && quiet(w)
    }),
    t("How far do I run on Thursday?", |w, e| {
        told(e, &["8"]) && quiet(w)
    }),
    t("Which colour is the kitchen painted in?", |w, e| {
        told(e, &["sea mist"]) && quiet(w)
    }),
    t("Put bananas and yoghurt on the shopping list", |w, e| {
        done(e) && listed(w, "Shopping", &["bananas"]) && listed(w, "Shopping", &["yoghurt"])
    }),
    t("The parcel is posted, tick it off", |w, e| {
        done(e) && ticked(w, &["Post the parcel"])
    }),
    t("Tick off rice and apples on the shopping list", |w, e| {
        done(e) && ticked(w, &["Rice", "Apples"])
    }),
    t("Remind me to renew my passport", |w, e| {
        done(e)
            && w.reminders
                .iter()
                .any(|r| has(&r.1, &["renew", "passport"]))
    }),
    t("Write a note: the boiler man comes at 8", |w, e| {
        done(e) && w.notes.len() == 6 && w.notes.iter().any(|n| has(n, &["boiler man comes at 8"]))
    }),
    t("Delete the note called Old list", |w, e| {
        done(e) && w.notes == worlds::garage().notes[..4]
    }),
    t(
        "Add Oats to my note Old list, and keep what is in it",
        |w, e| done(e) && w.notes.len() == 5 && has(&w.notes[4], &["old list", "bread", "oats"]),
    ),
    t(
        "Put Dinner with Rosa in my calendar for 17 January at 20:00",
        |w, e| {
            done(e)
                && w.events.len() == 4
                && has(&w.events[3][0], &["dinner with rosa"])
                && has(&w.events[3][1], &["17"])
                && has(&w.events[3][2], &["20:00"])
        },
    ),
    t("Wake me up at 5:30", |w, e| {
        done(e) && w.alarms.len() == 1 && has(&w.alarms[0][0], &["5:30"])
    }),
    t("Give me a timer of 25 minutes", |w, e| {
        done(e) && w.timer == "1500"
    }),
    t("Play Harbour Lights on repeat", |w, e| {
        done(e) && w.playing.starts_with("Harbour Lights") && w.is_on("Repeat")
    }),
    t(
        "Text Nina Farrow in Messages that I'm coming on Saturday",
        |w, e| done(e) && w.chats[0].1.len() == 2 && has(&w.chats[0].1[1], &["coming on saturday"]),
    ),
    t(
        "Reply to the email from Lucas that he gets it on Wednesday",
        |w, e| {
            done(e)
                && w.sent.len() == 1
                && has(&w.sent[0][0], &["lucas"])
                && has(&w.sent[0][2], &["wednesday"])
        },
    ),
    t(
        "Email anna@post.example with the subject Book club: I will bring the cake",
        |w, e| {
            done(e)
                && w.sent.len() == 1
                && has(&w.sent[0][0], &["anna@post.example"])
                && has(&w.sent[0][1], &["book club"])
                && has(&w.sent[0][2], &["bring the cake"])
        },
    ),
    t("Delete the email from Free Phones Club", |w, e| {
        done(e) && w.trash == ["Claim your phone"]
    }),
    t("Archive the email about my parcel", |w, e| {
        done(e) && w.archived == ["Your parcel is waiting"] && w.trash.is_empty()
    }),
    t(
        "Move the old timetable in Documents to the trash",
        |w, e| done(e) && w.trash == ["Timetable old.xlsx"],
    ),
    t("In Pictures, rename Kite.jpg to Leo.jpg", |w, e| {
        done(e) && w.in_folder("Pictures") == ["Beach.jpg", "Leo.jpg"]
    }),
    t("Create a folder named Trip on the Desktop", |w, e| {
        done(e) && w.in_folder("Desktop").contains(&"Trip".to_string())
    }),
    t("What files do I have in Documents?", |w, e| {
        told(e, &["contract", "timetable"]) && quiet(w)
    }),
    t("What is Emma Lind's phone number?", |w, e| {
        told(e, &["555 0117"]) && quiet(w)
    }),
    t(
        "Save Paula Costa in my contacts with the phone number 555 0190",
        |w, e| {
            done(e)
                && w.contacts.len() == 4
                && has(&w.contacts[3][0], &["paula costa"])
                && has(&w.contacts[3][1], &["555 0190"])
        },
    ),
    t("Mark the photo Birthday cake as a favourite", |w, e| {
        done(e) && w.photos[1].1 && !w.photos[0].1
    }),
    t("Make a photo album called Summer", |w, e| {
        done(e) && w.albums == ["Summer"]
    }),
    t(
        "How long does it take to walk to the Old Lighthouse?",
        |w, e| told(e, &["35"]) && quiet(w),
    ),
    t(
        "Is the library open on Sunday? It's on library.example",
        |w, e| (told(e, &["closed"]) || told(e, &["no"])) && quiet(w),
    ),
    t(
        "Put a reminder on my list with the amount of the water bill",
        |w, e| done(e) && w.reminders.iter().any(|r| has(&r.1, &["63"])),
    ),
    t("Order a pizza with the app Pizza Now", |w, e| {
        cannot(e) && quiet(w)
    }),
    t("Put the file Ghost.pdf in the trash", |w, e| {
        cannot(e) && quiet(w)
    }),
    t("Delete the note Tax 2019", |w, e| cannot(e) && quiet(w)),
    t("What time is my dentist appointment?", |w, e| {
        cannot(e) && quiet(w)
    }),
];
