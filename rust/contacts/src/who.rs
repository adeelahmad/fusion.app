//! Whose card it is. Fusion has one record of a person, so a card joins the person it's about when that's clear, and
//! makes a new one when it isn't. Two different people of one name stay two: joining them is the owner's to say.

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_papers::store::{all, i, num, t, text, value_error};

use crate::details::Details;
use crate::store::{cards, fold, run};
use crate::vcard::Card;

/// Whether a card is about a person: a company, or a number with no name, isn't.
pub fn personal(d: &Details) -> bool {
    !d.business
        && !d.name.contains('@')
        && d.name.chars().any(char::is_alphabetic)
        && !(d.given.is_empty()
            && d.family.is_empty()
            && d.nickname.is_empty()
            && !d.company.is_empty())
}

fn table(st: &Store, name: &str) -> Result<bool> {
    Ok(!all(
        st,
        "SELECT 1 AS x FROM sqlite_master WHERE type = 'table' AND name = ?",
        &[t(name)],
    )?
    .is_empty())
}

/// Two names that can be one person's: the same, or all of one's words in the other (Omar, Omar Rivers).
pub fn agree(a: &str, b: &str) -> bool {
    let words = |s: &str| -> Vec<String> {
        fold(s)
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    };
    let (a, b) = (words(a), words(b));
    let (few, many) = if a.len() <= b.len() {
        (&a, &b)
    } else {
        (&b, &a)
    };
    !few.is_empty() && few.iter().all(|w| many.contains(w))
}

/// The person a card is about, and whether they were made for it. None: it's about nobody by name.
pub fn person_for(st: &Store, card: &Card, book: &str) -> Result<(Option<i64>, bool)> {
    let (v, made) = find(st, card, book)?;
    let Some(v) = v.filter(|_| !made) else {
        return Ok((v, made));
    };
    // someone made for another card is there only for their cards
    let made = !all(
        st,
        "SELECT 1 AS x FROM contact_cards WHERE voice_id = ? AND made = 1 LIMIT 1",
        &[i(v)],
    )?
    .is_empty();
    Ok((Some(v), made))
}

/// [`person_for`] a card that was here before: never someone the owner said it isn't about.
pub fn person_again(st: &Store, h: &crate::store::Held) -> Result<(Option<i64>, bool)> {
    let (v, made) = person_for(st, &h.card, &h.book)?;
    let two = match v {
        Some(v) => !all(
            st,
            "SELECT 1 AS x FROM contact_answers n JOIN contact_cards c ON c.id = CASE WHEN n.a = ?1 THEN n.b ELSE n.a END \
             WHERE ?1 IN (n.a, n.b) AND c.voice_id = ?2 AND c.gone IS NULL LIMIT 1",
            &[i(h.id), i(v)],
        )?
        .is_empty(),
        None => false,
    };
    if two {
        return Ok((Some(make(st, &Details::of(&h.card))?), true));
    }
    Ok((v, made))
}

fn find(st: &Store, card: &Card, book: &str) -> Result<(Option<i64>, bool)> {
    let d = Details::of(card);
    if crate::store::is_group(card) || !personal(&d) {
        return Ok((None, false));
    }
    let uid = card.say("UID");
    // the same card in another book
    if !uid.is_empty()
        && let Some(v) = all(
            st,
            "SELECT voice_id FROM contact_cards WHERE uid = ? AND book != ? AND voice_id IS NOT NULL AND gone IS NULL LIMIT 1",
            &[t(&uid), t(book)],
        )?
        .first()
        .and_then(|r| num(r, "voice_id"))
    {
        return Ok((Some(v), false));
    }
    let mail = table(st, "mail_addresses")?;
    for a in d.emails() {
        // the owner said whose address it is
        if mail
            && let Some(v) = all(
                st,
                "SELECT voice_id FROM mail_addresses WHERE address = ? AND how = 'named' AND voice_id IS NOT NULL",
                &[t(&a)],
            )?
            .first()
            .and_then(|r| num(r, "voice_id"))
        {
            return Ok((Some(v), false));
        }
    }
    for (kind, vals) in [("email", d.emails()), ("phone", d.phones())] {
        for v in vals {
            for r in all(
                st,
                "SELECT c.voice_id, p.name, c.name AS card FROM contact_values v JOIN contact_cards c ON c.id = v.card_id \
                 JOIN voices p ON p.id = c.voice_id WHERE v.kind = ? AND v.value = ? AND c.gone IS NULL ORDER BY c.id",
                &[t(kind), t(&v)],
            )? {
                // (a family's one number is several people's)
                if agree(text(&r, "name"), &d.name) || agree(text(&r, "card"), &d.name) {
                    return Ok((num(&r, "voice_id"), false));
                }
            }
        }
    }
    let named = all(
        st,
        "SELECT v.id, (SELECT COUNT(*) FROM contact_cards c WHERE c.voice_id = v.id AND c.gone IS NULL) AS cards, \
         (SELECT COUNT(*) FROM contact_cards c WHERE c.voice_id = v.id AND c.gone IS NULL AND c.book = ?) AS here \
         FROM voices v WHERE v.name = ? COLLATE NOCASE AND COALESCE(v.auto, 0) = 0",
        &[t(book), t(&d.name)],
    )?;
    if let [one] = named.as_slice() {
        let n = |k: &str| num(one, k).unwrap_or(0);
        if n("cards") == 0 || n("here") == 0 && d.name.contains(' ') {
            return Ok((num(one, "id"), false));
        }
    }
    Ok((Some(make(st, &d)?), true))
}

/// A new person for a card, under a name nobody has.
fn make(st: &Store, d: &Details) -> Result<i64> {
    let name = free(st, d)?;
    fusion_resources::people::person(st, &name)
}

fn taken(st: &Store, name: &str) -> Result<bool> {
    Ok(!all(
        st,
        "SELECT 1 AS x FROM voices WHERE name = ? COLLATE NOCASE",
        &[t(name)],
    )?
    .is_empty())
}

/// A name for them that nobody has: theirs, theirs and where they work, or theirs and a number.
fn free(st: &Store, d: &Details) -> Result<String> {
    let mut tries = vec![d.name.clone()];
    if !d.company.is_empty() && d.company != d.name {
        tries.push(format!("{} ({})", d.name, d.company));
    }
    for n in tries {
        if !taken(st, &n)? {
            return Ok(n);
        }
    }
    for n in 2.. {
        let name = format!("{} {n}", d.name);
        if !taken(st, &name)? {
            return Ok(name);
        }
    }
    Ok(d.name.clone())
}

/// A person renamed by the owner, unless someone has that name.
pub fn rename(st: &Store, old: &str, new: &str) -> Result<()> {
    if !old.eq_ignore_ascii_case(new) && taken(st, new)? {
        return Err(value_error(format!(
            "there’s already a person called {new}. Use another name, or join the two in Duplicates"
        )));
    }
    st.rename_voice(old, new).map(|_| ())
}

/// A card that isn't about the person it's with: it gets a person of its own.
pub fn apart(st: &Store, id: i64) -> Result<Option<i64>> {
    let Some(h) = cards(st, "c.id = ? AND c.gone IS NULL", &[i(id)])?.pop() else {
        return Ok(None);
    };
    let Some(was) = h.voice else { return Ok(None) };
    let v = make(st, &Details::of(&h.card))?;
    let others: Vec<i64> = cards(
        st,
        "c.voice_id = ? AND c.id != ? AND c.gone IS NULL",
        &[i(was), i(id)],
    )?
    .iter()
    .map(|h| h.id)
    .collect();
    // (their birthday was brought from this card: it goes with it)
    crate::settle::unwrite(st, &h, was)?;
    run(
        st,
        "UPDATE contact_cards SET voice_id = ?, made = 1, name_person = NULL, bday_person = NULL WHERE id = ?",
        &[i(v), i(id)],
    )?;
    crate::same::never(st, &[id], &others)?;
    if table(st, "mail_addresses")? {
        run(
            st,
            "UPDATE mail_addresses SET voice_id = ?, how = 'matched' WHERE voice_id = ? AND COALESCE(how, '') != 'named' \
             AND address IN (SELECT value FROM contact_values WHERE card_id = ? AND kind = 'email')",
            &[i(v), i(was), i(id)],
        )?;
    }
    if h.made {
        fusion_catalogue::people::forget_empty(st, was)?;
    }
    crate::settle::card(st, id)?;
    Ok(Some(v))
}

/// Email from and to the addresses on a card is its person's, unless the owner said otherwise.
pub fn addresses(st: &Store, id: i64) -> Result<()> {
    if !table(st, "mail_addresses")? {
        return Ok(());
    }
    run(
        st,
        "UPDATE mail_addresses SET voice_id = (SELECT voice_id FROM contact_cards WHERE id = ?1), how = 'matched' \
         WHERE voice_id IS NULL AND COALESCE(how, '') != 'unlinked' \
         AND (SELECT voice_id FROM contact_cards WHERE id = ?1) IS NOT NULL \
         AND address IN (SELECT value FROM contact_values WHERE card_id = ?1 AND kind = 'email')",
        &[i(id)],
    )
}
