//! Ask's own model (ADR-183): a small chat model taught, by Fusion's own trainer and on this computer, to turn what a
//! person asks for into the app's calls.
//!
//! - [`practice`]: the requests it practises on, made from the actions' own definitions and invented names, never from
//!   anybody's archive or chats.
//! - [`held_out`]: requests kept apart, and how a reply is judged against them.
//! - [`near`]: which few actions a request may mean, so the model reads eight lines and not four hundred.
//! - [`meaning`]: how near a request's meaning is to each action's (EmbeddingGemma).

pub mod before;
pub mod held_out;
pub mod meaning;
pub mod near;
pub mod practice;
