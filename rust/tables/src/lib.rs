//! Tables to look through (ADR-189).
//!
//! A [`Source`] is a set of tables: the library ([`Source::library`]), a SQLite file ([`Source::file`]), or what a
//! spreadsheet or a CSV holds ([`Source::sheets`]). Whatever it is, it's looked through the same way: [`Source::page`]
//! for a table's rows, [`Source::query`] for SQL, and [`export`] for a file to take away.
//!
//! Nothing here can change a source. The files are opened to be read only, and SQL a person or an AI model wrote runs
//! under a guard ([`source`]) that lets it read, and of the library only what [`library`] shows.

pub mod browse;
pub mod export;
pub mod github;
pub mod library;
mod source;
#[cfg(test)]
mod tests;

pub use browse::{Ask, Facet, Filter, Page, Test};
pub use source::{Column, PATIENCE, Sheet, Source, Table};

/// What went wrong, in words for the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Error {
        use rusqlite::ErrorCode as C;
        match e.sqlite_error_code() {
            Some(C::OperationInterrupted) => Error(
                "This took too long, so Fusion stopped it. Ask for less: add a filter, or a LIMIT."
                    .into(),
            ),
            Some(C::AuthorizationForStatementDenied) => {
                Error("Queries here can only read, and only the tables in the list.".into())
            }
            Some(C::NotADatabase) => Error(
                "This isn't a SQLite database, or it's locked with a password Fusion doesn't have."
                    .into(),
            ),
            _ => match e {
                rusqlite::Error::SqlInputError { msg, .. }
                    if msg.contains("because it is a view") =>
                {
                    Error("Queries here can only read, and only the tables in the list.".into())
                }
                rusqlite::Error::SqlInputError { msg, .. } => Error(msg),
                rusqlite::Error::SqliteFailure(_, Some(m)) => Error(m),
                rusqlite::Error::MultipleStatement => Error("Write one query at a time.".into()),
                e => Error(e.to_string()),
            },
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Error {
        Error(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// A name as SQL writes it.
pub fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}
