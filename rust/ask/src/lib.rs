//! Ask, rebuilt (ADR-014, ADR-016): questions over the recordings, the web and folders on this computer
//! that the person allowed, with a model chosen per question, quick answers or deep research, budgets,
//! retries that back off, and runs that can be stopped and continued from their last step. The chat's
//! upgrade: the recordings searched by their words, their meaning or the knowledge graph (the model's
//! choice), earlier conversations as a source when allowed, each conversation's own settings over the
//! defaults, and a conversation kept to its collection or recording when it has one.

#![forbid(unsafe_code)]

pub mod agent;
pub mod answer;
pub mod assist;
pub mod bring;
pub mod calls;
pub mod chats;
pub mod conversations;
pub mod doing;
pub mod export;
pub mod finding;
pub mod fixing;
pub mod folders;
pub mod gate;
pub mod kept;
pub mod llm;
pub mod meaning;
pub mod outside;
pub mod recordings;
pub mod research;
pub mod retry;
pub mod reword;
pub mod sandbox;
pub mod service;
pub mod settings;
pub mod shell;
pub mod store;
pub mod tools;
pub mod versions;
pub mod web;
pub mod webresults;

pub use service::{Ask, Refused};
