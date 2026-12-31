use chrono::NaiveDate;
use serde_json::json;

use crate::change::{self, Op};
use crate::invites::{Invite, take};
use crate::items::{self, Scope};
use crate::own::Own;
use crate::read::{Time, read};
use crate::zone::{self, Tz};
use crate::{index, own, remind, store, sync};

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
fn only_whoever_runs_an_event_changes_it() {
    let mut all = Vec::new();
    let first = letter(
        "REQUEST",
        "UID:m\nSEQUENCE:0\nDTSTAMP:20270101T000000Z\nSUMMARY:Budget\nDTSTART:20270201T000000Z\nDTEND:20270201T010000Z\nORGANIZER;CN=Tom:mailto:Tom@example.com\n",
    );
    let off = letter(
        "CANCEL",
        "UID:m\nSEQUENCE:9\nDTSTAMP:20270103T000000Z\nSUMMARY:Budget\nDTSTART:20270201T000000Z\nORGANIZER:mailto:mallory@example.com\n",
    );
    take(&mut all, &first, true, 1, ("Tom", "calendar@example.net"));
    assert_eq!(
        take(&mut all, &off, true, 2, ("M", "mallory@example.com")),
        0
    );
    assert_eq!(times(&all).len(), 1);
    // whoever runs it, and the address that asked first, may
    assert_eq!(take(&mut all, &off, true, 3, ("Tom", "tom@example.com")), 1);
    assert!(times(&all).is_empty());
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
    take(&mut all, &first, true, 1, ("Tom Baker", "tom@example.com"));
    take(&mut all, &moved, true, 2, ("Tom Baker", "tom@example.com"));
    assert_eq!(times(&all), ["Budget 2027-02-02 11:00..2027-02-02 12:00"]);
    // an older letter read late changes nothing; an answer isn't an invitation
    take(&mut all, &first, true, 3, ("Tom Baker", "tom@example.com"));
    take(
        &mut all,
        &first.replace("REQUEST", "REPLY"),
        true,
        4,
        ("Tom Baker", "tom@example.com"),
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
        ("Tom Baker", "tom@example.com"),
    );
    assert!(times(&all).is_empty());
    assert_eq!(all.len(), 1);
    // from someone nobody knows, it waits
    take(
        &mut all,
        &first.replace("UID:m", "UID:n"),
        false,
        6,
        ("win@prizes.example", "win@prizes.example"),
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
        ("Ann", "tom@example.com"),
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
        ("Ann", "tom@example.com"),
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
    fusion_crypt::door::use_key(&[3; 32], true);
    let h = Home::new("two");
    let p = &h.0;
    assert_eq!(store::list(p).unwrap().len(), 4);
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
    let mine = items::create(
        p,
        &json!({"title": "Swim", "start": "2027-02-01T07:00", "repeats": "daily"}),
        Z,
    )
    .unwrap();
    assert_eq!(on(&[]), ["Swim", "Lunch"]);
    let files: Vec<_> = std::fs::read_dir(store::folder(p))
        .unwrap()
        .map(|f| f.unwrap().path())
        .collect();
    assert!(files.len() > 2, "{files:?}");
    assert!(files.iter().all(|f| fusion_crypt::door::looks_locked(f)));
    let day = Scope::One(at("2027-02-01T07:00"));
    items::remove(p, &store::short(&mine.uid), None, day, Z).unwrap();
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
    let got = crate::invites::look(&st, &h.0, &whole, &[]).unwrap();
    assert_eq!((got.found, got.more), (1, false));
    let left = crate::invites::waiting(&h.0, Z).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0]["event"]["title"], "Party 1", "{left:?}");
}

fn at(s: &str) -> i64 {
    zone::moment(
        Z,
        chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M").unwrap(),
    )
}

/// As another program writes one: things Fusion doesn't know, its own way of folding, and a zone that isn't here.
const THEIRS: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Other//EN\r\nBEGIN:VEVENT\r\nUID:s@other\r\nSEQUENCE:4\r\n\
    DTSTART;TZID=Europe/London:20270105T090000\r\nDTEND;TZID=Europe/London:20270105T093000\r\nRRULE:FREQ=WEEKLY;BYDAY=TU\r\n\
    SUMMARY:Stand\r\n up\r\nX-THEIRS;X-A=\"b:c\":keep\\, this\r\nORGANIZER;CN=Ruth:mailto:ruth@example.com\r\n\
    ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:Ada@example.com\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\n\
    X-MORE:1\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

fn set(at: Option<i64>, body: serde_json::Value) -> Op {
    Op::Set { at, body }
}

#[test]
fn a_change_leaves_the_rest_as_it_was() {
    let got = change::apply(
        THEIRS,
        &set(
            None,
            json!({"title": "Daily, all of us", "place": "Room 2"}),
        ),
        Z,
    )
    .unwrap();
    for kept in [
        "X-THEIRS;X-A=\"b:c\":keep\\, this",
        "X-MORE:1",
        "TRIGGER:-PT10M",
        "DTSTART;TZID=Europe/London:20270105T090000",
        "RRULE:FREQ=WEEKLY;BYDAY=TU",
        "SUMMARY:Daily\\, all of us",
        "LOCATION:Room 2",
        "SEQUENCE:5",
        "BEGIN:VTIMEZONE",
        "TZID:Europe/London",
    ] {
        assert!(got.contains(kept), "{kept}\n{got}");
    }
    let b = read(&got, Z).unwrap();
    assert_eq!(b.times[0].what.remind, [10]);
    assert_eq!(
        said(&b.times[0]),
        "Daily, all of us 2027-01-05 20:00..2027-01-05 20:30"
    );
    // British summer time, by the zone that was written
    let summer = b.between(d("2027-06-01"), d("2027-06-01")).next().unwrap();
    assert_eq!(
        said(summer),
        "Daily, all of us 2027-06-01 18:00..2027-06-01 18:30"
    );
    let f = change::fields(&got, None, Z).unwrap();
    assert_eq!(
        (f.repeats.as_str(), f.start.as_str()),
        ("weekly", "2027-01-05T20:00")
    );
}

#[test]
fn one_time_of_many_is_changed_and_taken_off() {
    let (second, third) = (at("2027-01-12T20:00"), at("2027-01-19T20:00"));
    let one = change::apply(
        THEIRS,
        &set(
            Some(second),
            json!({"start": "2027-01-13T21:00", "title": "Moved"}),
        ),
        Z,
    )
    .unwrap();
    let two = change::apply(&one, &Op::Skip { at: third }, Z).unwrap();
    let shown = |raw: &str| on(raw, "2027-01-04", "2027-01-27");
    assert_eq!(
        shown(&two),
        [
            "Standup 2027-01-05 20:00..2027-01-05 20:30",
            "Moved 2027-01-13 21:00..2027-01-13 21:30",
            "Standup 2027-01-26 20:00..2027-01-26 20:30",
        ]
    );
    let b = read(&two, Z).unwrap();
    assert_eq!(b.times[1].at, second);
    // the same time, changed again, is still that one
    let again = change::apply(&two, &set(Some(second), json!({"title": "Again"})), Z).unwrap();
    assert_eq!(shown(&again)[1], "Again 2027-01-13 21:00..2027-01-13 21:30");
    let f = change::fields(&again, Some(second), Z).unwrap();
    assert_eq!(
        (f.title.as_str(), f.start.as_str(), f.repeats.as_str()),
        ("Again", "2027-01-13T21:00", "weekly")
    );
    // and back to how it was, all of it
    assert_eq!(
        change::apply(&again, &Op::Whole { ics: THEIRS.into() }, Z).unwrap(),
        THEIRS
    );
}

#[test]
fn the_whole_series_moves_with_the_time_that_was_dragged() {
    let two = change::apply(
        THEIRS,
        &Op::Skip {
            at: at("2027-01-19T20:00"),
        },
        Z,
    )
    .unwrap();
    // (the one on the 26th, dragged to the day after, two hours later)
    let got = change::apply(
        &two,
        &set(None, json!({"from": "2027-01-26T20:00", "start": "2027-01-27T22:00", "end": "2027-01-27T23:00"})),
        Z,
    )
    .unwrap();
    assert!(got.contains("BYDAY=WE"), "{got}");
    assert_eq!(
        on(&got, "2027-01-04", "2027-01-27"),
        [
            "Standup 2027-01-06 22:00..2027-01-06 23:00",
            "Standup 2027-01-13 22:00..2027-01-13 23:00",
            "Standup 2027-01-27 22:00..2027-01-27 23:00",
        ]
    );
}

#[test]
fn this_one_and_every_one_after() {
    let from = at("2027-01-19T20:00");
    let counted = THEIRS.replace("BYDAY=TU", "BYDAY=TU;COUNT=4");
    let next = change::after(
        &counted,
        "new",
        from,
        &json!({"title": "Later", "start": "2027-01-19T21:00"}),
        Z,
    )
    .unwrap();
    let was = change::apply(&counted, &Op::End { at: from }, Z).unwrap();
    assert_eq!(
        on(&was, "2027-01-01", "2027-03-01"),
        [
            "Standup 2027-01-05 20:00..2027-01-05 20:30",
            "Standup 2027-01-12 20:00..2027-01-12 20:30",
        ]
    );
    assert_eq!(
        on(&next, "2027-01-01", "2027-03-01"),
        [
            "Later 2027-01-19 21:00..2027-01-19 21:30",
            "Later 2027-01-26 21:00..2027-01-26 21:30",
        ]
    );
    assert_eq!(change::uid(&next).as_deref(), Some("new"));
    assert!(change::happens(&was, Z));
    let none = change::apply(
        &counted,
        &Op::End {
            at: at("2027-01-05T20:00"),
        },
        Z,
    )
    .unwrap();
    assert!(!change::happens(&none, Z));
}

#[test]
fn a_new_event_and_its_repeats() {
    let new = |b: serde_json::Value| change::fresh("u", &b, Z);
    let raw = new(json!({"title": "Swim", "start": "2027-03-29T06:30", "end": "2027-03-29T07:10", "repeats": "custom",
        "rule": "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,TH", "until": "2027-04-15", "remind": [30, 0], "free": true}))
    .unwrap();
    // (the clocks change on 4 April: still at half past six)
    assert_eq!(
        on(&raw, "2027-03-01", "2027-05-01"),
        [
            "Swim 2027-03-29 06:30..2027-03-29 07:10",
            "Swim 2027-04-01 06:30..2027-04-01 07:10",
            "Swim 2027-04-12 06:30..2027-04-12 07:10",
            "Swim 2027-04-15 06:30..2027-04-15 07:10",
        ]
    );
    let f = change::fields(&raw, None, Z).unwrap();
    assert_eq!(
        (
            f.repeats.as_str(),
            f.until.as_str(),
            f.remind.as_slice(),
            f.free
        ),
        ("custom", "2027-04-15", &[0, 30][..], true)
    );
    let trip = new(json!({"title": "Trip", "start": "2027-04-02", "end": "2027-04-04"})).unwrap();
    assert_eq!(
        on(&trip, "2027-04-04", "2027-04-04"),
        ["Trip 2027-04-02..2027-04-04"]
    );
    // days become times, and times days
    let timed = change::apply(
        &trip,
        &set(
            None,
            json!({"start": "2027-04-02T09:00", "end": "2027-04-02T10:00"}),
        ),
        Z,
    )
    .unwrap();
    assert_eq!(
        on(&timed, "2027-04-01", "2027-04-09"),
        ["Trip 2027-04-02 09:00..2027-04-02 10:00"]
    );
    let back = change::apply(
        &timed,
        &set(None, json!({"start": "2027-04-03", "end": "2027-04-03"})),
        Z,
    )
    .unwrap();
    assert_eq!(
        on(&back, "2027-04-01", "2027-04-09"),
        ["Trip 2027-04-03..2027-04-03"]
    );
    for r in own::REPEATS {
        let raw = new(json!({"title": "x", "start": "2027-04-02T09:00", "repeats": r})).unwrap();
        assert_eq!(change::fields(&raw, None, Z).unwrap().repeats, r);
    }
    for bad in [
        "",
        "INTERVAL=2",
        "FREQ=SECONDLY",
        "FREQ=DAILY;X=1",
        "FREQ=WEEKLY;BYDAY=XX",
    ] {
        assert!(
            new(json!({"title": "x", "start": "2027-04-02", "repeats": "custom", "rule": bad}))
                .is_err(),
            "{bad}"
        );
    }
    let once = change::apply(&raw, &set(None, json!({"repeats": ""})), Z).unwrap();
    assert_eq!(on(&once, "2027-03-01", "2027-05-01").len(), 1);
}

#[test]
fn an_answer_is_only_the_owners_own() {
    let yes = Op::Answer {
        at: None,
        said: "accepted".into(),
        me: vec!["ada@example.com".into()],
    };
    let got = change::apply(THEIRS, &yes, Z).unwrap();
    assert!(
        got.contains("PARTSTAT=ACCEPTED") && got.contains("SEQUENCE:4"),
        "{got}"
    );
    assert_eq!(
        read(&got, Z).unwrap().times[0].what.guests[0].said,
        "accepted"
    );
    let other = Op::Answer {
        at: None,
        said: "accepted".into(),
        me: vec!["tom@example.com".into()],
    };
    assert!(change::apply(THEIRS, &other, Z).is_err());
}

#[test]
fn a_zone_with_a_name_of_its_own() {
    // as Exchange writes one
    let raw = cal(
        "BEGIN:VTIMEZONE\nTZID:Our office\nX-LIC-LOCATION:Europe/London\nBEGIN:STANDARD\nDTSTART:16010101T020000\nTZOFFSETFROM:+0100\nTZOFFSETTO:+0000\nRRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10\nEND:STANDARD\nBEGIN:DAYLIGHT\nDTSTART:16010101T010000\nTZOFFSETFROM:+0000\nTZOFFSETTO:+0100\nRRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=3\nEND:DAYLIGHT\nEND:VTIMEZONE\n\
         BEGIN:VEVENT\nUID:o\nSUMMARY:Office\nDTSTART;TZID=Our office:20270105T090000\nDTEND;TZID=Our office:20270105T100000\nEND:VEVENT\n",
    );
    let was = on(&raw, "2027-01-05", "2027-01-05");
    let f = change::fields(&raw, None, Z).unwrap();
    assert_eq!(
        was,
        [format!(
            "Office {}..{}",
            f.start.replace('T', " "),
            f.end.replace('T', " ")
        )]
    );
}

fn week(home: &std::path::Path) -> Vec<String> {
    store::on(home, Z, d("2027-01-04"), d("2027-01-31"), &[])
        .unwrap()
        .iter()
        .map(|e| said(&e.time))
        .collect()
}

#[test]
fn events_are_moved_undone_and_the_old_file_still_counts() {
    let h = Home::new("own");
    let p = &h.0;
    std::fs::create_dir_all(store::folder(p)).unwrap();
    // as ADR-201 kept them
    std::fs::write(
        store::folder(p).join("own.json"),
        r#"[{"id":"abc","title":"Choir","start":"2027-01-05T19:00","end":"2027-01-05T20:00","place":"","notes":"","link":"","repeats":"weekly","until":"","skip":["2027-01-12"],"changed":1.0}]"#,
    )
    .unwrap();
    let was = [
        "Choir 2027-01-05 19:00..2027-01-05 20:00",
        "Choir 2027-01-19 19:00..2027-01-19 20:00",
        "Choir 2027-01-26 19:00..2027-01-26 20:00",
    ];
    assert_eq!(week(p), was);
    let id = store::short("abc@fusion");
    let after = Scope::After(at("2027-01-19T19:00"));
    let done = items::set(p, &id, None, after, &json!({"title": "Band"}), Z).unwrap();
    assert_eq!(week(p)[1], "Band 2027-01-19 19:00..2027-01-19 20:00");
    items::back(p, &done.was, Z).unwrap();
    assert_eq!(week(p), was);
    let other = store::make(p, "Music", None).unwrap();
    let moved = items::set(p, &id, None, Scope::All, &json!({"calendar": other.id}), Z).unwrap();
    assert_eq!(
        (moved.calendar.as_str(), week(p).len()),
        (other.id.as_str(), 3)
    );
    items::back(p, &moved.was, Z).unwrap();
    let all = store::on(p, Z, d("2027-01-05"), d("2027-01-05"), &[]).unwrap();
    assert_eq!((all.len(), all[0].calendar.as_str()), (1, store::MINE));
    let gone = items::remove(p, &id, None, Scope::All, Z).unwrap();
    assert!(week(p).is_empty());
    items::back(p, &gone.was, Z).unwrap();
    assert_eq!(week(p), was);
    let f = items::fields(p, &id, None, Some(at("2027-01-19T19:00")), Z).unwrap();
    assert_eq!(
        (f["start"].as_str(), f["repeats"].as_str()),
        (Some("2027-01-19T19:00"), Some("weekly"))
    );
    // out to a file, and in again somewhere else
    let file = items::export(p, store::MINE, Z).unwrap();
    assert_eq!(items::import(p, &other.id, &file, Z).unwrap(), 1);
    assert_eq!(items::import(p, &other.id, &file, Z).unwrap(), 1);
    assert!(items::import(p, &other.id, "hello", Z).is_err());
    store::choose(p, &other.id).unwrap();
    let new = items::create(p, &json!({"title": "x", "start": "2027-01-08"}), Z).unwrap();
    assert_eq!(new.calendar, other.id);
    assert!(items::set(p, "nope", None, Scope::All, &json!({}), Z).is_err());
}

#[test]
fn a_colour_is_the_nearest_there_is() {
    for (hex, is) in [
        ("#ff2968", "red"),
        ("#e84393", "pink"),
        ("#34c759", "green"),
        ("#1badf8", "blue"),
        ("#ff9500", "orange"),
        ("#cc73e1", "purple"),
        ("#d50000", "red"),
        ("#616161", "grey"),
    ] {
        assert_eq!(sync::colour(hex), Some(is), "{hex}");
    }
    assert_eq!(sync::colour(""), None);
}

/// Two computers and a real server between them: `rust/tools/dav_servers.py`.
#[test]
fn two_computers_and_a_real_server() {
    use fusion_dav::accounts::{self, Ask};
    use fusion_dav::{Put, Service};
    let Ok(real) = std::env::var("FUSION_DAV_REAL") else {
        return;
    };
    let w: Vec<&str> = real.split_whitespace().collect();
    let homes = [Home::new("dav-one"), Home::new("dav-two")];
    let [one, two] = [&homes[0].0, &homes[1].0];
    let mut ids = Vec::new();
    for h in [one, two] {
        let ask = Ask {
            kind: "other".into(),
            url: w[0].into(),
            user: w[1].into(),
            password: w[2].into(),
            ..Ask::default()
        };
        let (a, f) = accounts::connect(h, &ask, Service::Calendars).unwrap();
        assert!(!sync::calendars(h, &a, &f.collections).unwrap().is_empty());
        ids.push(a.id);
    }
    let go = |n: usize| sync::run([one, two][n], &ids[n]).unwrap();
    let cal = store::first(one).unwrap();
    assert_ne!(
        cal,
        store::MINE,
        "a new event goes to the calendar that was connected"
    );
    // made here, there after a look; nothing more to do after that
    let made = items::create(one, &json!({"title": "Choir", "start": "2027-01-05T19:00", "repeats": "weekly", "notes": "Bring the\nmusic; & tea"}), Z).unwrap();
    let id = store::short(&made.uid);
    assert!(sync::waits(one, &ids[0]));
    assert_eq!(go(0).sent, 1);
    assert!(!sync::waits(one, &ids[0]));
    assert_eq!(go(1).read, 1);
    assert_eq!(week(two), week(one));
    assert_eq!(
        (go(0), go(1)),
        (sync::Report::default(), sync::Report::default())
    );
    // both change it, each something else, before either looks: neither is lost
    items::set(
        one,
        &id,
        None,
        Scope::All,
        &json!({"title": "Big choir"}),
        Z,
    )
    .unwrap();
    items::set(
        two,
        &id,
        None,
        Scope::One(at("2027-01-12T19:00")),
        &json!({"start": "2027-01-13T18:00"}),
        Z,
    )
    .unwrap();
    go(0);
    go(1);
    go(0);
    let both = [
        "Big choir 2027-01-05 19:00..2027-01-05 20:00",
        "Big choir 2027-01-13 18:00..2027-01-13 19:00",
        "Big choir 2027-01-19 19:00..2027-01-19 20:00",
        "Big choir 2027-01-26 19:00..2027-01-26 20:00",
    ];
    assert_eq!(week(one), both);
    assert_eq!(week(two), both);
    // this and after, undone on the other computer's word
    let split = items::set(
        two,
        &id,
        None,
        Scope::After(at("2027-01-19T19:00")),
        &json!({"title": "Band"}),
        Z,
    )
    .unwrap();
    go(1);
    go(0);
    assert_eq!(week(one)[2], "Band 2027-01-19 19:00..2027-01-19 20:00");
    items::back(two, &split.was, Z).unwrap();
    go(1);
    go(0);
    assert_eq!(week(one), both);
    // deleted there while it's changed here: gone, and said
    items::remove(one, &id, None, Scope::All, Z).unwrap();
    items::set(two, &id, None, Scope::All, &json!({"place": "Hall"}), Z).unwrap();
    go(0);
    let r = go(1);
    assert_eq!(r.told.len(), 1, "{r:?}");
    assert!(week(two).is_empty() && !sync::waits(two, &ids[1]));
    // changed there while it's deleted here: still deleted
    let made = items::create(
        one,
        &json!({"title": "Tea", "start": "2027-01-08", "repeats": "daily", "count": 2}),
        Z,
    )
    .unwrap();
    let id = store::short(&made.uid);
    go(0);
    go(1);
    assert_eq!(week(two).len(), 2);
    items::set(one, &id, None, Scope::All, &json!({"title": "Coffee"}), Z).unwrap();
    items::remove(two, &id, None, Scope::All, Z).unwrap();
    go(0);
    go(1);
    go(0);
    assert!(week(one).is_empty() && week(two).is_empty());
    // put back after it was deleted there
    items::back(
        one,
        &[items::Was {
            calendar: made.calendar.clone(),
            linked: Vec::new(),
            uid: made.uid.clone(),
            ics: Some(
                change::fresh(
                    &made.uid,
                    &json!({"title": "Tea", "start": "2027-01-08"}),
                    Z,
                )
                .unwrap(),
            ),
        }],
        Z,
    )
    .unwrap();
    go(0);
    go(1);
    assert_eq!(week(two), ["Tea 2027-01-08..2027-01-08"]);
    // an answer that was lost: it's there, and this computer doesn't know
    let made = items::create(one, &json!({"title": "Lost", "start": "2027-01-09"}), Z).unwrap();
    let a = accounts::get(one, &ids[0]).unwrap();
    let c = accounts::client(one, &a, Service::Calendars).unwrap();
    let url = store::list(one)
        .unwrap()
        .iter()
        .find(|c| c.id == made.calendar)
        .unwrap()
        .url
        .clone();
    let path = c.path(&url, &format!("{}.ics", made.uid)).unwrap();
    let text = change::fresh(
        &made.uid,
        &json!({"title": "Lost", "start": "2027-01-09"}),
        Z,
    )
    .unwrap();
    c.put(Service::Calendars, &path, &text, Put::New).unwrap();
    items::set(
        one,
        &store::short(&made.uid),
        None,
        Scope::All,
        &json!({"title": "Found"}),
        Z,
    )
    .unwrap();
    go(0);
    go(1);
    assert_eq!(
        week(two),
        ["Tea 2027-01-08..2027-01-08", "Found 2027-01-09..2027-01-09"]
    );
    // a wrong password is said, and nothing is lost
    items::create(two, &json!({"title": "Offline", "start": "2027-01-10"}), Z).unwrap();
    let away = accounts::get(two, &ids[1]).unwrap();
    assert_eq!(sync::forget(two, &away.id).unwrap(), 1);
    assert!(week(two).is_empty() && accounts::list(two).is_empty());
    assert_eq!(week(one).len(), 2);
}

#[test]
fn a_reminder_comes_once_and_only_while_it_matters() {
    let h = Home::new("remind");
    let p = &h.0;
    let b = json!({"title": "Dentist", "start": "2027-01-05T09:30", "remind": [10, 1440], "place": "High St"});
    items::create(p, &b, Z).unwrap();
    let due = |a: &str, b: &str| {
        let got = remind::due(p, Z, at(a), at(b), &[]).unwrap();
        got.iter()
            .map(|v| v["body"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        due("2027-01-04T09:29", "2027-01-04T09:30"),
        ["Tomorrow at 09:30 · High St"]
    );
    assert!(due("2027-01-04T09:30", "2027-01-05T09:19").is_empty());
    assert_eq!(
        due("2027-01-05T09:19", "2027-01-05T09:20"),
        ["In 10 minutes, at 09:30 · High St"]
    );
    // the computer was asleep: once, and not when it's over
    assert_eq!(
        due("2027-01-04T08:00", "2027-01-05T09:40"),
        ["Started at 09:30 · High St"]
    );
    assert!(due("2027-01-04T08:00", "2027-01-05T11:00").is_empty());
    store::change(p, |all| {
        all[0].remind = Some(false);
        Ok(())
    })
    .unwrap();
    assert!(due("2027-01-05T09:19", "2027-01-05T09:20").is_empty());
}

#[test]
fn every_event_is_in_the_catalogue_once() {
    let h = Home::new("index");
    let p = &h.0;
    let st = fusion_catalogue::Store::new(p.join("pytts.db").to_str().unwrap())
        .unwrap()
        .open()
        .unwrap();
    assert_eq!(index::refresh(p, &st).unwrap(), 0);
    let done = items::create(
        p,
        &json!({"title": "Choir", "start": "2027-01-05T19:00", "repeats": "daily"}),
        Z,
    )
    .unwrap();
    assert_eq!(index::refresh(p, &st).unwrap(), 1);
    assert_eq!(index::refresh(p, &st).unwrap(), 0);
    let id = store::short(&done.uid);
    items::set(p, &id, None, Scope::All, &json!({"title": "Band"}), Z).unwrap();
    assert_eq!(index::refresh(p, &st).unwrap(), 1);
    let r = fusion_reads::db::all(&st, "SELECT id, title FROM calendar_events", &[]).unwrap();
    assert_eq!(
        (
            r.len(),
            fusion_reads::db::at(&r[0], "title").to_str().as_str()
        ),
        (1, "Band")
    );
    items::back(p, &done.was, Z).unwrap();
    assert_eq!(index::refresh(p, &st).unwrap(), 1);
}

#[test]
fn a_link_in_the_notes_stays_in_fusion() {
    let h = Home::new("linked");
    let p = &h.0;
    let notes = "Ask [@Anna](/graph/node/v5) for [@Tea](/file/2). [@ and (that)";
    let done = items::create(
        p,
        &json!({"title": "Tea", "start": "2027-01-05T19:00", "notes": notes}),
        Z,
    )
    .unwrap();
    let id = store::short(&done.uid);
    let shown = || {
        store::on(p, Z, d("2027-01-05"), d("2027-01-05"), &[]).unwrap()[0]
            .time
            .what
            .notes
            .clone()
    };
    assert_eq!(shown(), notes);
    assert_eq!(
        items::fields(p, &id, None, None, Z).unwrap()["notes"],
        notes
    );
    let out = items::export(p, store::MINE, Z).unwrap();
    assert!(
        out.contains("Ask @Anna for @Tea. [@ and (that)") && !out.contains("/graph/"),
        "{out}"
    );
    let next = items::set(
        p,
        &id,
        None,
        Scope::All,
        &json!({"notes": "Just [@Anna](/graph/node/v5)"}),
        Z,
    )
    .unwrap();
    assert_eq!(shown(), "Just [@Anna](/graph/node/v5)");
    items::back(p, &next.was, Z).unwrap();
    assert_eq!(shown(), notes);
    let gone = items::remove(p, &id, None, Scope::All, Z).unwrap();
    items::back(p, &gone.was, Z).unwrap();
    assert_eq!(shown(), notes);
}

const ME: &str = "Ada Park <ada@example.com>";

fn asks(body: serde_json::Value) -> serde_json::Value {
    let mut b = json!({"title": "Dinner", "start": "2027-01-08T19:00", "end": "2027-01-08T21:00", "organizer": ME});
    for (k, v) in body.as_object().unwrap() {
        b[k] = v.clone();
    }
    b
}

/// Each letter in a line: what it is, to whom, and what it's about.
fn sent(before: Option<&str>, after: Option<&str>) -> Vec<String> {
    crate::guests::letters(before, after, Z)
        .iter()
        .map(|l| format!("{:?} {} {}: {}", l.kind, l.method, l.to.join(" "), l.when))
        .collect()
}

#[test]
fn people_are_typed_with_or_without_a_name() {
    use crate::guests::{parse, said};
    let p = |s: &str| parse(s).map(|(n, a)| said(&n, &a));
    assert_eq!(p("Ann@Example.com").unwrap(), "ann@example.com");
    assert_eq!(
        p("Ann Lee <ann@example.com>").unwrap(),
        "Ann Lee <ann@example.com>"
    );
    assert_eq!(
        p("\"Lee, Ann\" <ann@example.com>").unwrap(),
        "\"Lee, Ann\" <ann@example.com>"
    );
    for bad in [
        "Ann",
        "ann@",
        "@example.com",
        "a b@example.com",
        "a@b@c",
        "ann@example.com\r\nX:1",
        "a;b@example.com",
    ] {
        assert!(parse(bad).is_none(), "{bad}");
    }
}

#[test]
fn guests_are_sent_only_what_is_different_for_them() {
    let ann = "Ann Lee <ann@example.com>";
    let ics = change::fresh(
        "d@fusion",
        &asks(json!({"guests": [ann, "tom@example.com"], "remind": [10]})),
        Z,
    )
    .unwrap();
    assert!(
        ics.contains("ORGANIZER;CN=\"Ada Park\":mailto:ada@example.com"),
        "{ics}"
    );
    let day = "Friday 8 January 2027, 19:00 to 21:00 (Australia/Melbourne)";
    assert_eq!(
        sent(None, Some(&ics)),
        [format!(
            "Invited REQUEST ann@example.com tom@example.com: {day}"
        )]
    );
    let l = &crate::guests::letters(None, Some(&ics), Z)[0];
    assert!(l.ics.contains("METHOD:REQUEST") && l.ics.contains("BEGIN:VTIMEZONE"));
    assert!(!l.ics.contains("VALARM"), "the owner's reminders stay here");

    // a reminder is the owner's own; a new time is everyone's, and they're asked again
    let yes = change::apply(
        &ics,
        &Op::Answer {
            at: None,
            said: "accepted".into(),
            me: vec!["ann@example.com".into()],
        },
        Z,
    )
    .unwrap();
    let quiet = change::apply(
        &yes,
        &set(None, json!({"remind": [30], "organizer": ME})),
        Z,
    )
    .unwrap();
    assert!(sent(Some(&yes), Some(&quiet)).is_empty());
    assert!(quiet.contains("PARTSTAT=ACCEPTED"));
    let later = change::apply(
        &yes,
        &set(None, json!({"start": "2027-01-09T19:00", "organizer": ME})),
        Z,
    )
    .unwrap();
    assert_eq!(
        sent(Some(&yes), Some(&later)),
        [
            "Changed REQUEST ann@example.com tom@example.com: Saturday 9 January 2027, 19:00 to 21:00 (Australia/Melbourne)"
        ]
    );
    assert!(!later.contains("ACCEPTED"));

    // one leaves and one comes; Tom hears nothing, and what Ann said is kept for the others
    let other = change::apply(
        &yes,
        &set(
            None,
            json!({"guests": [ann, "zoe@example.com"], "organizer": ME}),
        ),
        Z,
    )
    .unwrap();
    assert_eq!(
        sent(Some(&yes), Some(&other)),
        [
            format!("Invited REQUEST zoe@example.com: {day}"),
            format!("Off CANCEL tom@example.com: {day}")
        ]
    );
    assert!(other.contains("PARTSTAT=ACCEPTED"));
    let none = change::apply(&yes, &set(None, json!({"guests": [], "organizer": ME})), Z).unwrap();
    assert!(!none.contains("ORGANIZER") && !none.contains("ATTENDEE"));

    // deleted: it's off, as something newer than what they have
    assert_eq!(
        sent(Some(&later), None),
        [
            "Off CANCEL ann@example.com tom@example.com: Saturday 9 January 2027, 19:00 to 21:00 (Australia/Melbourne)"
        ]
    );
    let off = &crate::guests::letters(Some(&later), None, Z)[0];
    assert!(
        off.ics.contains("SEQUENCE:2") && off.ics.contains("STATUS:CANCELLED"),
        "{}",
        off.ics
    );

    let e = change::fresh(
        "x@fusion",
        &json!({"title": "A", "start": "2027-01-08", "guests": ["ann@example.com"]}),
        Z,
    )
    .unwrap_err();
    assert!(e.contains("email address of yours"), "{e}");
}

#[test]
fn one_time_of_many_is_told_by_itself() {
    let ics = change::fresh(
        "w@fusion",
        &asks(json!({"repeats": "weekly", "guests": ["ann@example.com"]})),
        Z,
    )
    .unwrap();
    let t = at("2027-01-15T19:00");
    let off = change::apply(&ics, &Op::Skip { at: t }, Z).unwrap();
    assert_eq!(
        sent(Some(&ics), Some(&off)),
        [
            "Off CANCEL ann@example.com: Friday 15 January 2027, 19:00 to 21:00 (Australia/Melbourne)"
        ]
    );
    assert!(
        crate::guests::letters(Some(&ics), Some(&off), Z)[0]
            .ics
            .contains("RECURRENCE-ID")
    );
    // (put back)
    assert_eq!(
        sent(Some(&off), Some(&ics)),
        [
            "Changed REQUEST ann@example.com: Friday 15 January 2027, 19:00 to 21:00 (Australia/Melbourne)"
        ]
    );
    let moved = change::apply(
        &ics,
        &set(
            Some(t),
            json!({"start": "2027-01-16T19:00", "organizer": ME}),
        ),
        Z,
    )
    .unwrap();
    assert_eq!(
        sent(Some(&ics), Some(&moved)),
        [
            "Changed REQUEST ann@example.com: Saturday 16 January 2027, 19:00 to 21:00 (Australia/Melbourne)"
        ]
    );
    let two = change::apply(
        &ics,
        &set(
            Some(t),
            json!({"guests": ["ann@example.com", "tom@example.com"], "organizer": ME}),
        ),
        Z,
    )
    .unwrap();
    assert_eq!(
        sent(Some(&ics), Some(&two)),
        [
            "Invited REQUEST tom@example.com: Friday 15 January 2027, 19:00 to 21:00 (Australia/Melbourne)"
        ]
    );
    let end = change::apply(&ics, &Op::End { at: t }, Z).unwrap();
    assert_eq!(sent(Some(&ics), Some(&end)).len(), 1);
}

#[test]
fn a_guest_answers_only_for_themselves() {
    use crate::guests::answers;
    let reply = letter(
        "REPLY",
        "UID:d@fusion\nDTSTAMP:20270101T000000Z\nORGANIZER:mailto:ada@example.com\nATTENDEE;PARTSTAT=ACCEPTED:mailto:Ann@example.com\n",
    );
    assert_eq!(answers(&reply, "ann@example.com", Z)[0].said, "accepted");
    assert!(answers(&reply, "eve@example.com", Z).is_empty());

    let h = Home::new("answered");
    let form = asks(json!({"guests": ["Ann Lee <ann@example.com>"]}));
    let me = vec!["ada@example.com".to_string()];
    let made = items::create(&h.0, &form, Z).unwrap();
    let told = items::told(&h.0, &made.was, &me, Z).unwrap();
    assert_eq!(told[0].to, ["ann@example.com"]);
    let mut a = answers(&reply, "ann@example.com", Z).remove(0);
    a.uid.clone_from(&made.uid);
    let t = items::answered(&h.0, &a, &me, Z).unwrap().unwrap();
    assert_eq!(t.what.guests[0].said, "accepted");
    assert!(
        items::answered(&h.0, &a, &me, Z).unwrap().is_none(),
        "said once"
    );
    a.who = "eve@example.com".into();
    assert!(
        items::answered(&h.0, &a, &me, Z).unwrap().is_none(),
        "not asked"
    );
    // taken back: Ann hears it's off, and Undo of a deletion is newer than that
    let id = crate::store::short(&made.uid);
    let gone = items::remove(&h.0, &id, None, items::Scope::All, Z).unwrap();
    assert_eq!(
        items::told(&h.0, &gone.was, &me, Z).unwrap()[0].method,
        "CANCEL"
    );
    items::back(&h.0, &gone.was, Z).unwrap();
    let again = items::told(&h.0, &made.was, &me, Z).unwrap();
    assert!(again[0].ics.contains("SEQUENCE:2"), "{}", again[0].ics);
    // moved to another of the owner's calendars: nothing is different for her
    let c = crate::store::make(&h.0, "Family", None).unwrap();
    let moved = items::set(
        &h.0,
        &id,
        None,
        items::Scope::All,
        &json!({"calendar": c.id, "organizer": ME}),
        Z,
    )
    .unwrap();
    assert!(items::told(&h.0, &moved.was, &me, Z).unwrap().is_empty());
}

#[test]
fn an_invitation_from_email_is_answered_by_email() {
    let h = Home::new("answer-email");
    let mut all = Vec::new();
    let raw = letter(
        "REQUEST",
        "UID:p@other\nDTSTAMP:20270101T000000Z\nDTSTART:20270108T080000Z\nDTEND:20270108T090000Z\nSUMMARY:Party\nORGANIZER;CN=Grace:mailto:grace@example.com\nATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:ada@example.com\nATTENDEE:mailto:tom@example.com\n",
    );
    take(&mut all, &raw, true, 1, ("Grace", "grace@example.com"));
    crate::store::save(
        &h.0,
        crate::invites::FILE,
        &json!({"after": 1, "invites": all}),
    )
    .unwrap();
    let me = vec!["ada@example.com".to_string()];
    let l = crate::invites::answer(&h.0, &all[0].id, None, "accepted", &me, Z).unwrap();
    assert_eq!(
        (l.to[0].as_str(), l.method, l.from.as_str()),
        ("grace@example.com", "REPLY", "ada@example.com")
    );
    assert!(
        l.ics.contains("PARTSTAT=ACCEPTED") && !l.ics.contains("tom@"),
        "{}",
        l.ics
    );
}

#[test]
fn one_reminder_may_be_said_as_a_number() {
    let at = |r: serde_json::Value| {
        let b = json!({"title": "Dentist", "start": "2027-01-05T09:30", "remind": r});
        Own::default().with(&b).map(|o| o.remind)
    };
    assert_eq!(at(json!(10)), Ok(vec![10]));
    assert_eq!(at(json!([30, 10])), Ok(vec![10, 30]));
    assert_eq!(at(json!([])), Ok(vec![]));
    assert!(at(json!("ten minutes")).is_err());
}
