//! The `fusion_contacts` catalogue extension (ADR-025's mechanism, ADR-203), made the first time something writes,
//! never as the catalogue opens.

use fusion_catalogue::Store;
use fusion_catalogue::extend::{Extension, Schema, Step};
use fusion_config::Result;

pub const KEY: &str = "fusion_contacts_schema";

const V1: &str = r#"
CREATE TABLE IF NOT EXISTS contact_books (
  id TEXT PRIMARY KEY,             -- own (only in Fusion), or made from an account's address book
  name TEXT NOT NULL,
  account TEXT,                    -- the account it's in (its address and sign-in are kept with the accounts)
  url TEXT,                        -- where it is on the server
  writable INTEGER NOT NULL DEFAULT 1,
  used INTEGER NOT NULL DEFAULT 1, -- 0: the owner left it out
  main INTEGER NOT NULL DEFAULT 0, -- 1: where new contacts go
  token TEXT, ctag TEXT,           -- how far it was read
  checked REAL, error TEXT,
  created REAL NOT NULL);
CREATE TABLE IF NOT EXISTS contact_cards (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  book TEXT NOT NULL REFERENCES contact_books(id) ON DELETE CASCADE,
  uid TEXT NOT NULL,
  voice_id INTEGER REFERENCES voices(id) ON DELETE SET NULL, -- whose it is; NULL: a company, or nobody by name
  made INTEGER NOT NULL DEFAULT 0, -- 1: the person was made for this card
  vcard TEXT NOT NULL,             -- the whole card, every line other apps put in it
  base TEXT,                       -- the card as the server had it when it was last the same
  href TEXT, etag TEXT,            -- on the server
  dirty INTEGER NOT NULL DEFAULT 0, -- 1: changed here, not on the server yet
  error TEXT,                      -- why the server didn't take it
  gone REAL, gone_by TEXT,         -- deleted: when, and by you | server | join
  grp INTEGER NOT NULL DEFAULT 0,  -- 1: a group's card, not a contact
  name TEXT NOT NULL,
  brief TEXT NOT NULL,             -- JSON: what it says, for lists (details.rs)
  photo INTEGER NOT NULL DEFAULT 0,
  batch TEXT,                      -- the import that added it
  name_card TEXT, name_person TEXT, -- what each was called when they were last looked at (settle.rs)
  bday_card TEXT, bday_person TEXT,
  created REAL NOT NULL, updated REAL NOT NULL,
  UNIQUE (book, uid));
CREATE INDEX IF NOT EXISTS contact_cards_voice ON contact_cards(voice_id);
CREATE INDEX IF NOT EXISTS contact_cards_gone ON contact_cards(gone);
CREATE INDEX IF NOT EXISTS contact_cards_href ON contact_cards(book, href);
CREATE TABLE IF NOT EXISTS contact_values ( -- email addresses and numbers, as they're compared
  card_id INTEGER NOT NULL REFERENCES contact_cards(id) ON DELETE CASCADE,
  kind TEXT NOT NULL,              -- email | phone
  value TEXT NOT NULL,
  PRIMARY KEY (card_id, kind, value));
CREATE INDEX IF NOT EXISTS contact_values_value ON contact_values(kind, value);
CREATE TABLE IF NOT EXISTS contact_answers ( -- two cards the owner said aren't one person's
  a INTEGER NOT NULL REFERENCES contact_cards(id) ON DELETE CASCADE,
  b INTEGER NOT NULL REFERENCES contact_cards(id) ON DELETE CASCADE,
  at REAL NOT NULL, PRIMARY KEY (a, b));
CREATE TABLE IF NOT EXISTS contact_filled (  -- a card an import added to, as it was, to take the import back
  batch TEXT NOT NULL,
  card_id INTEGER NOT NULL REFERENCES contact_cards(id) ON DELETE CASCADE,
  was TEXT NOT NULL, PRIMARY KEY (batch, card_id));
"#;

pub const SCHEMA: Schema = Schema {
    key: KEY,
    steps: &[Step {
        version: 1,
        sql: V1,
        tolerate: false,
    }],
    columns: &[],
};

/// The extension as salvage knows it (`fusion_catalogue::extend::register`).
pub const EXTENSION: Extension = Extension {
    name: "fusion_contacts",
    marker: KEY,
    ensure: ensure_for_salvage,
};

fn ensure_for_salvage(st: &Store) -> Result<()> {
    ensure(st).map(|_| ())
}

/// The tables made, and birthdays' (writers call this before they write).
pub fn ensure(st: &Store) -> Result<i64> {
    fusion_papers::schema::ensure(st)?;
    Ok(SCHEMA.ensure(st)?.version)
}

/// Whether the tables are there; creates nothing.
pub fn here(st: &Store) -> Result<bool> {
    Ok(SCHEMA.version(st)? >= 1)
}
