//! fusion-files: the person's own folders, as they are on disk (ADR-194). Nothing is copied into a store of Fusion's:
//! a folder on the Files page is a folder on the computer, and what's done here is done to it.
//!
//! - [`roots`]: which folders those are (`<home>/added`, called "My files", and each watched folder here), and whether a
//!   path is inside one.
//! - [`list`]: what's in a folder, with what Fusion knows of each file.
//! - [`change`]: new folder, rename, move. A file keeps its tags, people, notes and transcript, as its rows go with it.
//! - [`star`], [`trash`], [`versions`]: stars; the trash, which keeps files for [`trash::DAYS`] days in a hidden folder
//!   beside them; and what a file was before it was replaced.
//! - [`download`]: files as they are, folders as a zip.
//! - [`links`]: addresses that open one file or folder for anyone who has them, until a day or until they're stopped.
//! - [`api`]: the routes.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::todo,
        clippy::unimplemented
    )
)]

pub mod api;
pub mod change;
pub mod download;
pub mod links;
pub mod list;
pub mod roots;
pub mod schema;
pub mod star;
pub mod trash;
pub mod versions;

#[cfg(test)]
mod tests;

/// The catalogue extension, known to salvage (once, as the app starts).
pub fn register() {
    fusion_catalogue::extend::register(schema::EXTENSION);
}

/// What a stop left half done is undone, then the trash is looked through once an hour.
pub fn start(api: &std::sync::Arc<fusion_reads::api::Api>) {
    let api = api.clone();
    let started = std::thread::Builder::new()
        .name("files".into())
        .spawn(move || {
            let undone = api.store().and_then(|st| change::finish(&st));
            if let Err(e) = undone {
                eprintln!("fusion: files: {}", e.message);
            }
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3600));
                match api.store().and_then(|st| trash::sweep(&st)) {
                    Ok(0) => {}
                    Ok(_) => api::tell(&api),
                    Err(e) => eprintln!("fusion: the trash: {}", e.message),
                }
            }
        });
    if let Err(e) = started {
        eprintln!("fusion: files: {e}");
    }
}
