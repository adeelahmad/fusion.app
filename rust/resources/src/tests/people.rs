//! Who wrote in a chat, linked to the people Fusion knows (ADR-207), on a copy of the HTTP fixture's catalogue.

use fusion_config::Result;
use fusion_reads::db;

use super::{get, int, list, s};
use crate::model::{self, Kind, NewResource, Origin};
use crate::people;

#[test]
fn who_wrote_in_a_chat_is_somebody_known_or_nobody() -> Result<()> {
    let h = super::fixture("chat-people")?;
    let st = h.store()?;
    let mut d = NewResource::new(Kind::Document, Origin::Found);
    d.path = Some("/chats/2026-12-01 Garden.json".into());
    let chat = model::add(&st, &d)?.0;
    people::person(&st, "Asha Rahim")?;
    let bob = people::person(&st, "Bob Noor")?;
    people::person(&st, "Cleo")?;
    // (fusion-mail's table: an address linked to Bob, and one the user said is nobody's)
    db::exec(
        &st,
        "CREATE TABLE IF NOT EXISTS mail_addresses(address TEXT PRIMARY KEY, voice_id INTEGER, how TEXT)",
        &[],
    )?;
    db::exec(
        &st,
        "INSERT INTO mail_addresses(address, voice_id, how) VALUES ('bob@example.com', ?, 'linked'), ('cleo@example.com', NULL, 'unlinked')",
        &[int(bob)],
    )?;
    let who = |n: &str, a: Option<&str>| (n.to_string(), a.map(str::to_string));
    let found = people::wrote(
        &st,
        chat,
        &[
            who("asha rahim", None),
            who("bobby", Some("Bob@Example.com")),
            who("Cleo", Some("cleo@example.com")),
            who("Dan Unknown", None),
        ],
    )?;
    assert_eq!(found, ["Asha Rahim", "Bob Noor"]);
    let how = |name: &str| -> Result<Vec<String>> {
        let v = people::of_person(&st, name, None, 50)?;
        Ok(list(&v, "items")
            .iter()
            .map(|i| get(i, "how").to_str())
            .collect())
    };
    assert_eq!(how("Bob Noor")?, ["in the chat"]);
    assert!(how("Cleo")?.is_empty());
    // read again without Bob: he's off it; nobody new was made
    assert_eq!(
        people::wrote(&st, chat, &[who("Asha Rahim", None)])?,
        ["Asha Rahim"]
    );
    assert!(how("Bob Noor")?.is_empty());
    let made = db::one(
        &st,
        "SELECT 1 FROM voices WHERE name = ?",
        &[s("Dan Unknown")],
    )?;
    assert!(made.is_none());
    Ok(())
}
