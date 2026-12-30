//! A person's name and birthday are kept on the person, and on each of their cards. When one side changes, the other
//! follows; what each said when they were last looked at tells which side it was. The first look changes no card, so
//! connecting an address book never rewrites it.

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_papers::days;
use fusion_papers::store::{all, i, num, opt_t, t, text};

use crate::details::{self, Details};
use crate::store::{Held, cards, person, run, write};

const DATE: &str = "CASE WHEN d.year IS NULL THEN printf('--%02d-%02d', d.month, d.day) \
     ELSE printf('%04d-%02d-%02d', d.year, d.month, d.day) END";

struct Day {
    id: i64,
    date: String,
    by: String,
    note: bool,
}

fn birthday(st: &Store, voice: i64) -> Result<Option<Day>> {
    Ok(all(
        st,
        &format!(
            "SELECT d.id, {DATE} AS date, d.by, d.note FROM person_dates d WHERE d.voice_id = ? AND d.kind = 'birthday'"
        ),
        &[i(voice)],
    )?
    .first()
    .map(|r| Day {
        id: num(r, "id").unwrap_or(0),
        date: text(r, "date").into(),
        by: text(r, "by").into(),
        note: !text(r, "note").is_empty(),
    }))
}

/// A person's birthday as their card says it.
fn keep(st: &Store, who: &str, date: &str) -> Result<()> {
    let id = days::save(
        st,
        None,
        &days::Put {
            person: Some(who.into()),
            date: Some(date.into()),
            ..days::Put::default()
        },
    );
    match id {
        Ok(id) => run(
            st,
            "UPDATE person_dates SET by = 'contact' WHERE id = ? AND by = 'you' AND created = updated",
            &[i(id)],
        ),
        Err(e) if e.kind == "ValueError" => {
            // (a birthday next year, a 30 February: it stays on the card)
            fusion_reads::logs::info(&format!(
                "contacts: a birthday stays on its card: {}",
                e.message
            ));
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// One card and its person brought to say the same.
pub fn card(st: &Store, id: i64) -> Result<()> {
    let Some(mut h) = cards(st, "c.id = ? AND c.gone IS NULL", &[i(id)])?.pop() else {
        return Ok(());
    };
    let Some(voice) = h.voice else { return Ok(()) };
    let Some(mut who) = person(st, voice)? else {
        return Ok(());
    };
    let writable = !all(
        st,
        "SELECT 1 AS x FROM contact_books WHERE id = ? AND writable = 1",
        &[opt_t(Some(&h.book))],
    )?
    .is_empty();
    let first = h.name_person.is_none();
    let mut d = Details::of(&h.card);
    let mut changed = false;

    let step = h.name_person == h.name_card;
    if !first && step && h.name_person.as_deref() != Some(&who) {
        if writable && d.name != who {
            let was = d.clone();
            let mut to = d.clone();
            to.name.clone_from(&who);
            (to.given, to.middle, to.family) = (String::new(), String::new(), String::new());
            if let Ok(to) = to.tidy() {
                details::apply(&mut h.card, &was, &to, true);
                changed = true;
                d = to;
            }
        }
    } else if !first && step && h.name_card.as_deref() != Some(&d.name) && crate::who::personal(&d)
    {
        // (someone else has that name: this one keeps theirs, and Duplicates shows the two)
        if crate::who::rename(st, &who, &d.name).is_ok() {
            who.clone_from(&d.name);
        }
    }

    let day = birthday(st, voice)?;
    let theirs = day.as_ref().map(|d| d.date.clone()).unwrap_or_default();
    let on_card = d.birthday.clone();
    if theirs != on_card {
        let last = |v: &Option<String>| v.clone().unwrap_or_default();
        let (was_person, was_card) = (last(&h.bday_person), last(&h.bday_card));
        let less = |a: &str, b: &str| a.starts_with("--") && b.ends_with(&a[1..]);
        if first {
            if theirs.is_empty() || less(&theirs, &on_card) {
                keep(st, &who, &on_card)?;
            }
        } else if theirs != was_person {
            if writable {
                details::set_birthday(&mut h.card, &theirs);
                changed = true;
            }
        } else if on_card != was_card {
            if !on_card.is_empty() {
                keep(st, &who, &on_card)?;
            } else if was_card == was_person
                && let Some(day) = &day
            {
                days::drop(st, day.id)?;
            }
        }
    }
    if changed {
        write(st, id, &h.card, true)?;
    }
    let theirs = birthday(st, voice)?.map(|d| d.date).unwrap_or_default();
    let d = Details::of(&h.card);
    run(
        st,
        "UPDATE contact_cards SET name_card = ?, name_person = ?, bday_card = ?, bday_person = ? WHERE id = ?",
        &[t(&d.name), t(&who), t(&d.birthday), t(&theirs), i(id)],
    )
}

/// Every card whose person changed since: how many.
pub fn every(st: &Store) -> Result<usize> {
    if !crate::schema::here(st)? {
        return Ok(0);
    }
    let ids: Vec<i64> = all(
        st,
        &format!(
            "SELECT c.id FROM contact_cards c JOIN voices v ON v.id = c.voice_id \
             LEFT JOIN person_dates d ON d.voice_id = v.id AND d.kind = 'birthday' \
             WHERE c.gone IS NULL AND (c.name_person IS NULL OR c.name_person != v.name OR c.name_card != c.name \
             OR COALESCE(c.bday_person, '') != COALESCE(CASE WHEN d.id IS NOT NULL THEN {DATE} END, ''))"
        ),
        &[],
    )?
    .iter()
    .filter_map(|r| num(r, "id"))
    .collect();
    for id in &ids {
        card(st, *id)?;
    }
    Ok(ids.len())
}

/// Before a card leaves its person: a birthday that came from it, and that nobody touched since, goes with it.
pub fn unwrite(st: &Store, h: &Held, voice: i64) -> Result<()> {
    let Some(day) = birthday(st, voice)? else {
        return Ok(());
    };
    let elsewhere = cards(
        st,
        "c.voice_id = ? AND c.id != ? AND c.gone IS NULL",
        &[i(voice), i(h.id)],
    )?
    .iter()
    .any(|o| Details::of(&o.card).birthday == day.date);
    if day.by == "contact" && !day.note && !elsewhere && Details::of(&h.card).birthday == day.date {
        days::drop(st, day.id)?;
    }
    Ok(())
}
