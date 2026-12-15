//! The assistant's hook (ADR-129): when a conversation is the assistant's, the app adds its actions (every app
//! action as a tool) and decides, before each tool call, whether it may run now or must ask the person first
//! (the permission modes). Ask keeps its loop, its tools and its storage; the app brings what only it can do.

use futures_util::future::BoxFuture;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

/// The run a tool call is part of.
pub struct Turn<'a> {
    /// The conversation (permissions given "for this conversation" are kept by it).
    pub chat: Option<i64>,
    /// Tells the person (the run's events: a question for them, a step they can undo).
    pub note: &'a (dyn Fn(Value) + Send + Sync),
    /// The run being stopped: a question waiting for an answer gives up.
    pub cancel: &'a CancellationToken,
}

/// What the app adds to an assistant conversation.
pub trait Assist: Send + Sync {
    /// Its tools (OpenAI's function shape), besides Ask's own.
    fn specs(&self) -> Vec<Value>;
    /// The opening instructions of an assistant conversation.
    fn instructions(&self) -> String;
    /// Whether a tool is one of its own.
    fn owns(&self, name: &str) -> bool;
    /// Whether this call may run: at once, or after asking the person (waits for the answer); Err: why not (said
    /// to the model, which carries on without it).
    fn permit<'a>(
        &'a self,
        turn: &'a Turn<'a>,
        name: &'a str,
        args: &'a Value,
    ) -> BoxFuture<'a, Result<(), String>>;
    /// Runs one of its own tools: text for the model.
    fn call<'a>(
        &'a self,
        turn: &'a Turn<'a>,
        name: &'a str,
        args: &'a Value,
    ) -> BoxFuture<'a, Result<String, String>>;
}
