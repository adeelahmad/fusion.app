//! fusion-gallery: the Photos page (ADR-195).
//!
//! - [`index`]: every photo and video by the day it was taken, kept in memory and read again when something changed.
//! - [`when`]: the day a picture says it was taken in its name, for those that say it nowhere else.
//! - [`small`]: small copies, made once and kept in the cache.
//! - [`edit`]: how a picture is shown (turned, cropped, lighter), as a few numbers. The file itself is never changed.
//! - [`schema`]: the `fusion_gallery` catalogue extension: what's put away, and those numbers.
//! - [`api`]: the routes, `/api/gallery…`.
//!
//! Albums are collections, favourites and the trash are the Files page's (ADR-194), and people are the ones Fusion
//! already knows: nothing here keeps a second list of any of them.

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
pub mod edit;
pub mod index;
pub mod schema;
pub mod small;
pub mod when;

#[cfg(test)]
mod tests;

/// The catalogue extension, known to salvage (once, as the app starts).
pub fn register() {
    fusion_catalogue::extend::register(schema::EXTENSION);
}
