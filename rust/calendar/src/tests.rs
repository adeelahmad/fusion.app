use chrono::NaiveDate;
use serde_json::json;

use crate::invites::{Invite, take};
use crate::own::Own;
use crate::read::{Time, read};
use crate::zone::{self, Tz};
use crate::{own, store};

const Z: Tz = Tz::Australia__Melbourne;

fn d(s: &str) -> NaiveDate {
    zone::day(s).unwrap()
}

fn cal(events: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nX-WR-CALNAME:Work\r\n{}END:VCALENDAR\r\n",
        events.replace('\n', "\r\n")
    )
}

fn said(t: &Time) -> String {
    let w = |s| zone::local(Z, s).format("%Y-%m-%d %H:%M").to_string();
    if t.all_day {
        format!("{} {}..{}", t.what.title, t.first, t.last)
    } else {
        format!("{} {}..{}", t.what.title, w(t.start), w(t.end))
    }
}

fn on(raw: &str, from: &str, to: &str) -> Vec<String> {
    read(raw, Z)
        .unwrap()
        .between(d(from), d(to))
        .map(said)
        .collect()
}

struct Home(std::path::PathBuf);
impl Home {
    fn new(name: &str) -> Home {
        let p = std::env::temp_dir().join(format!("fusion-calendar-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Home(p)
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn an_event_in_another_time_zone_is_at_its_time_here() {
    let raw = cal(
        "BEGIN:VEVENT\nUID:a\nSUMMARY:Call\\, with Tom\nDTSTART;TZID=Europe/London:20270104T090000\n\
         DTEND;TZID=Europe/London:20270104T093000\nLOCATION:https://us02web.zoom.us/j/123?pwd=x.\n\
         ATTENDEE;CN=Tom Baker;PARTSTAT=ACCEPTED:mailto:Tom@Example.com\nEND:VEVENT\n\
         BEGIN:VEVENT\nUID:b\nSUMMARY:In UTC\nDTSTART:20270104T000000Z\nDURATION:PT45M\nEND:VEVENT\n\
         BEGIN:VEVENT\nUID:c\nSUMMARY:Outlook\nDTSTART;TZID=AUS Eastern Standard Time:20270104T080000\nEND:VEVENT\n",
    );
    let b = read(&raw, Z).unwrap();
    assert_eq!(b.name, "Work");
    assert_eq!(
        b.times.iter().map(said).collect::<Vec<_>>(),
        [
            "Outlook 2027-01-04 08:00..2027-01-04 08:00",
            "In UTC 2027-01-04 11:00..2027-01-04 11:45",
            "Call, with Tom 2027-01-04 20:00..2027-01-04 20:30",
        ]
    );
    let w = &b.times[2].what;
    assert_eq!(
        w.link.as_deref(),
        Some("https://us02web.zoom.us/j/123?pwd=x")
    );
    assert_eq!(w.guests[0].email, "tom@example.com");
    assert_eq!(w.guests[0].said, "accepted");
}

#[test]
fn days_have_no_time_and_end_the_day_before() {
    let raw = cal(
        "BEGIN:VEVENT\nUID:a\nSUMMARY:Camping\nDTSTART;VALUE=DATE:20270108\nDTEND;VALUE=DATE:20270111\nEND:VEVENT\n\
         BEGIN:VEVENT\nUID:b\nSUMMARY:Holiday\nDTSTART;VALUE=DATE:20270126\nEND:VEVENT\n",
    );
    assert_eq!(
        on(&raw, "2027-01-10", "2027-01-10"),
        ["Camping 2027-01-08..2027-01-10"]
    );
    assert!(on(&raw, "2027-01-11", "2027-01-25").is_empty());
    assert_eq!(
        on(&raw, "2027-01-26", "2027-01-26"),
        ["Holiday 2027-01-26..2027-01-26"]
    );
}

#[test]
fn a_repeat_keeps_its_clock_time_when_the_clocks_change() {
    // Melbourne's clocks go back on 4 April 2027
    let raw = cal(
        "BEGIN:VEVENT\nUID:s\nSUMMARY:Standup\nDTSTART;TZID=Australia/Melbourne:20150302T091500\n\
         DTEND;TZID=Australia/Melbourne:20150302T093000\nRRULE:FREQ=WEEKLY;BYDAY=MO,TH\n\
         EXDATE;TZID=Australia/Melbourne:20270405T091500\nEND:VEVENT\n",
    );
    assert_eq!(
        on(&raw, "2027-04-01", "2027-04-12"),
        [
            "Standup 2027-04-01 09:15..2027-04-01 09:30",
            "Standup 2027-04-08 09:15..2027-04-08 09:30",
            "Standup 2027-04-12 09:15..2027-04-12 09:30",
        ]
    );
}

#[test]
fn a_time_that_was_moved_or_called_off_is_not_shown_twice() {
    // as Google writes them: the count of changes raised for that time alone
    let raw = cal(
        "BEGIN:VEVENT\nUID:s\nSUMMARY:Piano\nSEQUENCE:0\nDTSTART;TZID=Australia/Melbourne:20270105T160000\n\
         DTEND;TZID=Australia/Melbourne:20270105T163000\nRRULE:FREQ=WEEKLY\nEND:VEVENT\n\
         BEGIN:VEVENT\nUID:s\nSUMMARY:Piano (moved)\nSEQUENCE:3\nRECURRENCE-ID;TZID=Australia/Melbourne:20270112T160000\n\
         DTSTART;TZID=Australia/Melbourne:20270113T170000\nDTEND;TZID=Australia/Melbourne:20270113T173000\nEND:VEVENT\n\
         BEGIN:VEVENT\nUID:s\nSUMMARY:Piano\nSTATUS:CANCELLED\nSEQUENCE:1\nRECURRENCE-ID:20270119T050000Z\n\
         DTSTART;TZID=Australia/Melbourne:20270119T160000\nEND:VEVENT\n",
    );
    assert_eq!(
        on(&raw, "2027-01-04", "2027-01-27"),
        [
            "Piano 2027-01-05 16:00..2027-01-05 16:30",
            "Piano (moved) 2027-01-13 17:00..2027-01-13 17:30",
            "Piano 2027-01-26 16:00..2027-01-26 16:30",
        ]
    );
}

#[test]
fn a_rule_with_no_end_stops_and_an_old_one_reaches_today() {
    let raw = cal(
        "BEGIN:VEVENT\nUID:b\nSUMMARY:Birthday\nDTSTART;VALUE=DATE:19540612\nRRULE:FREQ=YEARLY\nEND:VEVENT\n\
         BEGIN:VEVENT\nUID:p\nSUMMARY:Pills\nDTSTART:20000101T080000\nDTEND:20000101T080500\nRRULE:FREQ=DAILY\nEND:VEVENT\n\
         BEGIN:VEVENT\nUID:x\nSUMMARY:Silly\nDTSTART:20000101T080000\nRRULE:FREQ=SECONDLY\nEND:VEVENT\n",
    );
    let t = std::time::Instant::now();
    assert_eq!(
        on(&raw, "2027-06-12", "2027-06-12"),
        [
            "Birthday 2027-06-12..2027-06-12",
            "Pills 2027-06-12 08:00..2027-06-12 08:05"
        ]
    );
    assert!(t.elapsed().as_secs() < 10);
}

#[test]
fn what_is_not_a_calendar_says_so() {
    assert!(read("<!DOCTYPE html><title>Sign in</title>", Z).is_none());
    assert!(read("", Z).is_none());
    // cut off, or nonsense inside: what can be read is
    let raw = cal(
        "BEGIN:VEVENT\nUID:a\nSUMMARY:No start\nEND:VEVENT\nBEGIN:VEVENT\nUID:b\nDTSTART:2027\nRRULE:FREQ=NEVER\nEND:VEVENT\n",
    );
    assert!(read(&raw, Z).unwrap().times.is_empty());
    assert!(
        read("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:x", Z).is_none_or(|b| b.times.is_empty())
    );
}

#[test]
fn my_own_events_come_back_as_they_were_written() {
    let one = Own::default()
        .with(
            &json!({"title": "Dentist; bring the X-ray, and the form", "start": "2027-03-02T14:30",
                      "place": "12 High Street", "notes": "Ask about\nthe crown"}),
        )
        .unwrap();
    assert_eq!(one.end, "2027-03-02T15:30");
    let moved = one
        .clone()
        .with(&json!({"start": "2027-03-03T10:00"}))
        .unwrap();
    assert_eq!(moved.end, "2027-03-03T11:00");
    let mut run = Own::default()
        .with(
            &json!({"title": "Run", "start": "2027-03-29T06:30", "end": "2027-03-29T07:10",
                      "repeats": "weekdays", "until": "2027-04-06"}),
        )
        .unwrap();
    run.id = "r".into();
    run.skip.push("2027-04-01".into());
    let trip = Own::default()
        .with(&json!({"title": "Trip", "start": "2027-04-02", "end": "2027-04-04"}))
        .unwrap();
    let raw = own::ics(&[one, run, trip], Z);
    assert!(raw.lines().all(|l| l.len() <= 76));
    let b = read(&raw, Z).unwrap();
    assert_eq!(
        b.times[0].what.title,
        "Dentist; bring the X-ray, and the form"
    );
    assert_eq!(b.times[0].what.notes, "Ask about\nthe crown");
    assert_eq!(
        on(&raw, "2027-03-31", "2027-04-20"),
        [
            "Run 2027-03-31 06:30..2027-03-31 07:10",
            "Trip 2027-04-02..2027-04-04",
            "Run 2027-04-02 06:30..2027-04-02 07:10",
            "Run 2027-04-05 06:30..2027-04-05 07:10",
            "Run 2027-04-06 06:30..2027-04-06 07:10",
        ]
    );
    for bad in [
        json!({"start": "2027-03-02"}),
        json!({"title": "x", "start": "tomorrow"}),
        json!({"title": "x", "start": "2027-03-02T10:00", "end": "2027-03-02T09:00"}),
        json!({"title": "x", "start": "2027-03-02", "repeats": "hourly"}),
        json!({"title": "x", "start": "2027-03-02", "link": "javascript:alert(1)"}),
    ] {
        assert!(Own::default().with(&bad).is_err(), "{bad}");
    }
}

fn letter(method: &str, event: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nMETHOD:{method}\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\n{}END:VEVENT\r\nEND:VCALENDAR\r\n",
        event.replace('\n', "\r\n")
    )
}

fn times(all: &[Invite]) -> Vec<String> {
    let v: Vec<_> = all
        .iter()
        .filter(|v| v.state == "kept" && !v.off)
        .map(|v| v.ics.as_str())
        .collect();
    read(&v.join("\r\n"), Z).map_or(vec![], |b| b.times.iter().take(4).map(said).collect())
}

#[test]
fn letters_invite_change_and_call_off() {
    let mut all = Vec::new();
    let first = letter(
        "REQUEST",
        "UID:m\nSEQUENCE:0\nDTSTAMP:20270101T000000Z\nSUMMARY:Budget\nDTSTART:20270201T000000Z\nDTEND:20270201T010000Z\n",
    );
    let moved = letter(
        "REQUEST",
        "UID:m\nSEQUENCE:1\nDTSTAMP:20270102T000000Z\nSUMMARY:Budget\nDTSTART:20270202T000000Z\nDTEND:20270202T010000Z\n",
    );
    take(&mut all, &first, true, 1, "Tom Baker");
    take(&mut all, &moved, true, 2, "Tom Baker");
    assert_eq!(times(&all), ["Budget 2027-02-02 11:00..2027-02-02 12:00"]);
    // an older letter read late changes nothing; an answer isn't an invitation
    take(&mut all, &first, true, 3, "Tom Baker");
    take(
        &mut all,
        &first.replace("REQUEST", "REPLY"),
        true,
        4,
        "Tom Baker",
    );
    assert_eq!(times(&all), ["Budget 2027-02-02 11:00..2027-02-02 12:00"]);
    take(
        &mut all,
        &letter(
            "CANCEL",
            "UID:m\nSEQUENCE:2\nDTSTAMP:20270103T000000Z\nSUMMARY:Budget\nDTSTART:20270202T000000Z\n",
        ),
        true,
        5,
        "Tom Baker",
    );
    assert!(times(&all).is_empty());
    assert_eq!(all.len(), 1);
    // from someone nobody knows, it waits
    take(
        &mut all,
        &first.replace("UID:m", "UID:n"),
        false,
        6,
        "win@prizes.example",
    );
    assert_eq!((all[1].state.as_str(), times(&all).len()), ("found", 0));
}

#[test]
fn one_time_of_a_series_is_called_off_in_a_letter() {
    let mut all = Vec::new();
    take(
        &mut all,
        &letter(
            "REQUEST",
            "UID:w\nSEQUENCE:0\nDTSTAMP:20270101T000000Z\nSUMMARY:Choir\nDTSTART;TZID=Australia/Melbourne:20270201T190000\n\
             DTEND;TZID=Australia/Melbourne:20270201T200000\nRRULE:FREQ=WEEKLY;COUNT=3\n",
        ),
        true,
        1,
        "Ann",
    );
    take(
        &mut all,
        &letter(
            "CANCEL",
            "UID:w\nSEQUENCE:1\nDTSTAMP:20270102T000000Z\nSUMMARY:Choir\nRECURRENCE-ID;TZID=Australia/Melbourne:20270208T190000\n\
             DTSTART;TZID=Australia/Melbourne:20270208T190000\n",
        ),
        true,
        2,
        "Ann",
    );
    assert_eq!(
        times(&all),
        [
            "Choir 2027-02-01 19:00..2027-02-01 20:00",
            "Choir 2027-02-15 19:00..2027-02-15 20:00"
        ]
    );
}

#[test]
fn calendars_are_kept_and_an_event_in_two_is_shown_once() {
    // (as in a locked library: every file here is locked, and read back)
    fusion_crypt::door::use_key([3; 32], true);
    let h = Home::new("two");
    let p = &h.0;
    assert_eq!(store::list(p).unwrap().len(), 2);
    let e = "BEGIN:VEVENT\nUID:a\nSUMMARY:Lunch\nDTSTART:20270201T010000Z\nDTEND:20270201T020000Z\n\
             ATTENDEE;PARTSTAT=DECLINED:mailto:me@example.com\nEND:VEVENT\n";
    for id in ["one", "two"] {
        store::keep(p, id, &cal(e)).unwrap();
        store::change(p, |all| {
            let colour = store::colour(all);
            all.push(store::Calendar {
                id: id.into(),
                name: id.into(),
                colour,
                kind: "file".into(),
                on: true,
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
    }
    let on = |me: &[String]| {
        store::on(p, Z, d("2027-02-01"), d("2027-02-01"), me)
            .unwrap()
            .iter()
            .map(|e| e.time.what.title.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(on(&[]), ["Lunch"]);
    // the owner said no to it
    assert!(on(&["Me@example.com".into()]).is_empty());
    let mine = store::put_own(
        p,
        None,
        &json!({"title": "Swim", "start": "2027-02-01T07:00", "repeats": "daily"}),
    )
    .unwrap();
    assert_eq!(on(&[]), ["Swim", "Lunch"]);
    let files: Vec<_> = std::fs::read_dir(store::folder(p))
        .unwrap()
        .map(|f| f.unwrap().path())
        .collect();
    assert!(files.len() > 2, "{files:?}");
    assert!(files.iter().all(|f| fusion_crypt::door::looks_locked(f)));
    store::drop_own(p, &mine.id, Some("2027-02-01")).unwrap();
    assert_eq!(on(&[]), ["Lunch"]);
    store::forget(p, "one").unwrap();
    store::forget(p, "two").unwrap();
    assert!(on(&[]).is_empty());
    assert!(store::forget(p, store::MINE).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(store::folder(p)).unwrap();
        assert_eq!(m.permissions().mode() & 0o777, 0o700);
    }
}

#[test]
fn an_invitation_in_spam_or_the_bin_is_left_there() {
    let h = Home::new("spam");
    let st = fusion_catalogue::Store::new(h.0.join("pytts.db").to_str().unwrap())
        .unwrap()
        .open()
        .unwrap();
    let run = |q: &str| fusion_reads::db::exec(&st, q, &[]).map(|_| ()).unwrap();
    run(
        "CREATE TABLE mail_inbox (id INTEGER PRIMARY KEY, path TEXT, relevant INTEGER, from_name TEXT, from_address TEXT, attachments TEXT)",
    );
    run("CREATE TABLE mail_folders (account TEXT, name TEXT, role TEXT)");
    run("CREATE TABLE mail_places (account TEXT, folder TEXT, inbox_id INTEGER)");
    let soon = (chrono::Utc::now() + chrono::Days::new(3)).format("%Y%m%dT%H%M%SZ");
    for (id, role) in [(1, "inbox"), (2, "junk"), (3, "trash"), (4, "sent")] {
        let f = h.0.join(format!("{id}.eml"));
        let event = format!("UID:e{id}\nSUMMARY:Party {id}\nDTSTART:{soon}\n");
        std::fs::write(&f, letter("REQUEST", &event)).unwrap();
        run(&format!(
            "INSERT INTO mail_inbox VALUES ({id}, '{}', 0, 'Rose', 'rose@example.com', 'invite.ics')",
            f.display()
        ));
        run(&format!(
            "INSERT INTO mail_folders VALUES ('a', '{role}', '{role}')"
        ));
        run(&format!(
            "INSERT INTO mail_places VALUES ('a', '{role}', {id})"
        ));
    }
    let whole = |raw: &[u8]| {
        vec![(
            "text/calendar".to_string(),
            "invite.ics".to_string(),
            raw.to_vec(),
        )]
    };
    assert_eq!(crate::invites::look(&st, &h.0, &whole).unwrap(), (1, false));
    let left = crate::invites::waiting(&h.0, Z).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0]["event"]["title"], "Party 1", "{left:?}");
}
