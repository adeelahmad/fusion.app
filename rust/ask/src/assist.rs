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
    /// The model is Fusion's own small one: answers are kept short enough for it to read.
    pub small: bool,
    /// What the model read may be steering it (ADR-214): whatever isn't only a look asks first, though it was allowed.
    pub wary: bool,
}

/// One of the app's actions, as a choice for a small model.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub name: String,
    /// What it does, in a few words.
    pub about: String,
    /// Its arguments, when they're known without the model writing them ({} when it takes nothing).
    pub args: Option<Value>,
    /// It only reads: picking it by mistake changes nothing.
    pub reads: bool,
}

/// What a request comes to.
#[derive(Debug, Clone, PartialEq)]
pub enum Meant {
    /// A question about the archive: nothing to do.
    Question,
    /// The first, surely (the others are what it may be if that can't be done as it was said).
    Do(Vec<Choice>),
    /// One of these, best first.
    Between(Vec<Choice>),
    /// The nearest by their words alone (the model that compares meanings isn't here): maybe one, maybe none.
    Perhaps(Vec<Choice>),
}

/// What Ask's own model made of a request (ADR-183).
#[derive(Debug, Clone, PartialEq)]
pub enum Wanted {
    /// Nothing to do: it goes on as a question about the archive.
    Nothing,
    /// What this does, and what it needs that wasn't said, in words.
    Missing(String, Vec<String>),
    /// These, in order, each with its arguments.
    Calls(Vec<(Choice, Value)>),
}

/// What the app adds to an assistant conversation.
pub trait Assist: Send + Sync {
    /// Its tools (OpenAI's function shape), besides Ask's own.
    fn specs(&self) -> Vec<Value>;
    /// The tools for this request: the nearest to it (at most `most`), and those that find and do the rest.
    fn specs_for<'a>(&'a self, asked: &'a str, most: usize) -> BoxFuture<'a, Vec<Value>>;
    /// What a request means, for a small model: an action, a few it may be, or a question.
    fn meant<'a>(&'a self, asked: &'a str) -> BoxFuture<'a, Meant>;
    /// What `model` makes of a request when it was taught Ask's calls. None: it wasn't, or that isn't in use, and the request is
    /// taken a small question at a time ([`Assist::meant`]).
    fn wanted<'a>(
        &'a self,
        _model: &'a str,
        _asked: &'a str,
        _cancel: &'a CancellationToken,
    ) -> BoxFuture<'a, Option<Wanted>> {
        Box::pin(async { None })
    }
    /// What the app can say by itself, exactly: the to-dos for a week, a day's calendar. The action it looked with, and
    /// the answer. None: it's for a model.
    fn known<'a>(&'a self, _asked: &'a str) -> BoxFuture<'a, Option<(String, String)>> {
        Box::pin(async { None })
    }
    /// A call's days, put right by the days the person said: a small model counts "Friday" wrong.
    fn on_days(&self, _name: &str, _asked: &str, args: Value) -> Value {
        args
    }
    /// The action offered in these words (its [`Choice::about`]).
    fn offered(&self, about: &str) -> Option<Choice>;
    /// One tool, in OpenAI's function shape.
    fn spec(&self, name: &str) -> Option<Value>;
    /// The opening instructions of an assistant conversation.
    fn instructions(&self) -> String;
    /// What an Ask conversation is told besides its own instructions, so it can act too (ADR-154).
    fn acting(&self) -> String;
    /// Today, as the person's computer has it, with the days ahead: "by Friday" needs them.
    fn today(&self) -> String;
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

/// Ask's own conversations with the app's actions (ADR-154): what Ask was given to look in (its sources, folders and
/// fixes) stays under the conversation's own switches, and the app's actions go by the permission mode.
pub struct InAsk(pub std::sync::Arc<dyn Assist>);

impl Assist for InAsk {
    fn specs(&self) -> Vec<Value> {
        self.0.specs()
    }

    fn specs_for<'a>(&'a self, asked: &'a str, most: usize) -> BoxFuture<'a, Vec<Value>> {
        self.0.specs_for(asked, most)
    }

    fn meant<'a>(&'a self, asked: &'a str) -> BoxFuture<'a, Meant> {
        self.0.meant(asked)
    }

    fn wanted<'a>(
        &'a self,
        model: &'a str,
        asked: &'a str,
        cancel: &'a CancellationToken,
    ) -> BoxFuture<'a, Option<Wanted>> {
        self.0.wanted(model, asked, cancel)
    }

    fn known<'a>(&'a self, asked: &'a str) -> BoxFuture<'a, Option<(String, String)>> {
        self.0.known(asked)
    }

    fn on_days(&self, name: &str, asked: &str, args: Value) -> Value {
        self.0.on_days(name, asked, args)
    }

    fn offered(&self, about: &str) -> Option<Choice> {
        self.0.offered(about)
    }

    fn spec(&self, name: &str) -> Option<Value> {
        self.0.spec(name)
    }

    fn instructions(&self) -> String {
        format!("{}\n{}", crate::research::OPENING, self.0.acting())
    }

    fn acting(&self) -> String {
        self.0.acting()
    }

    fn today(&self) -> String {
        self.0.today()
    }

    fn owns(&self, name: &str) -> bool {
        self.0.owns(name)
    }

    fn permit<'a>(
        &'a self,
        turn: &'a Turn<'a>,
        name: &'a str,
        args: &'a Value,
    ) -> BoxFuture<'a, Result<(), String>> {
        if self.0.owns(name) {
            self.0.permit(turn, name, args)
        } else {
            Box::pin(async { Ok(()) })
        }
    }

    fn call<'a>(
        &'a self,
        turn: &'a Turn<'a>,
        name: &'a str,
        args: &'a Value,
    ) -> BoxFuture<'a, Result<String, String>> {
        self.0.call(turn, name, args)
    }
}
