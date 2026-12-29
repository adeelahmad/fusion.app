//! The email nodes (plan §12, P14). Each reads the message's file (an `.eml` a watched account fetched, one dropped
//! in a watched folder, or an email attached to another), so they don't depend on each other.
//!
//! - `email.parse` (derive): the headers as the message's own facts (subject as title, sender as author, date),
//!   and its attachments as child resources, of the kinds its account takes, which then go on to their own flows.
//! - `email.text` (extract): the subject and the body, indexed for search.
//! - `out.email` (output): what a workflow made, emailed to the person's own address ([`crate::send`]).
//! - `email.people` (meta): its senders and recipients, linked to people (see [`crate::people`]).

use std::path::PathBuf;
use std::sync::Arc;

use fusion_flow::step::{
    Class, Inputs, NewFacts, NewResource, NewText, Step, StepCtx, StepOutputs, StepSpec,
};
use fusion_flow::{FactSource, Port, PortType, Predicate, Role, StepError};
use fusion_reads::db;
use fusion_steps::app_of;
use fusion_steps::meta::file_of;
use pycompat::Py;
use serde_json::{Value, json};

use crate::parse::{self, Email};
use crate::settings::{self, Account};

/// The email nodes.
pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Parse::new()),
        Arc::new(Text::new()),
        Arc::new(People::new()),
        Arc::new(Thread::new()),
        Arc::new(Split::new()),
        Arc::new(ToYourself::new()),
    ]
}

fn emails() -> Predicate {
    Predicate::Kind {
        any: vec!["email".into()],
    }
}

/// The message, read off its file.
async fn read(ctx: &StepCtx<'_>) -> Result<Email, StepError> {
    // (an archived one may be locked, and needs no readable copy to be read here)
    let own = ctx.resource.path.as_deref().filter(|p| !p.is_empty());
    let path: PathBuf = own
        .map(PathBuf::from)
        .or_else(|| file_of(ctx))
        .ok_or_else(|| {
            StepError::permanent("this email has no file to read").with_kind("no file")
        })?;
    let task = tokio::task::spawn_blocking(move || {
        let raw = fusion_crypt::door::read(&path).map_err(|e| {
            StepError::transient(format!("can't read {}: {e}", path.display()))
                .with_kind("unreadable")
        })?;
        parse::parse(&raw).map_err(|e| StepError::permanent(e.to_string()).with_kind("not email"))
    });
    tokio::select! {
        () = ctx.cancel.cancelled() => Err(StepError::cancelled()),
        done = task => match done {
            Ok(r) => r,
            Err(e) => Err(StepError::crash(format!("the step's work stopped: {e}"))),
        },
    }
}

/// The watched account a resource (or the email it's attached to, up the chain) came from.
fn account_of(ctx: &StepCtx<'_>) -> Option<Account> {
    let app = app_of(ctx.env)?;
    let st = app.api.store().ok()?;
    let home = fusion_reads::api::home(&app.api);
    let mut id = Some(ctx.resource.id);
    for _ in 0..8 {
        let row = db::one(
            &st,
            "SELECT watch_path, parent_id FROM resources WHERE id = ?",
            &[Py::Int(id?.into())],
        )
        .ok()??;
        if let Py::Str(w) = db::at(&row, "watch_path")
            && w.starts_with("imap:")
        {
            return settings::account_of(&home, w);
        }
        id = db::i(db::at(&row, "parent_id"));
    }
    None
}

fn names(list: &[parse::Who]) -> Value {
    json!(list.iter().map(parse::Who::display).collect::<Vec<_>>())
}

/// The message's facts, as `email.parse` keeps them.
pub fn facts_of(e: &Email, taken: &[String], left_out: &[Value]) -> Value {
    let mut email = serde_json::Map::new();
    let mut put = |k: &str, v: Value| {
        let empty = match &v {
            Value::Null => true,
            Value::Array(a) => a.is_empty(),
            Value::String(s) => s.is_empty(),
            _ => false,
        };
        if !empty {
            email.insert(k.into(), v);
        }
    };
    put("subject", json!(e.subject));
    put("from", names(&e.from));
    put("to", names(&e.to));
    put("cc", names(&e.cc));
    put("bcc", names(&e.bcc));
    put("reply_to", names(&e.reply_to));
    put("date", json!(e.date_text));
    put("message_id", json!(e.message_id));
    put("in_reply_to", json!(e.in_reply_to));
    put("references", json!(e.references));
    put("list_id", json!(e.list_id));
    put("attachments", json!(taken));
    put("left_out", json!(left_out));
    if e.dropped > 0 {
        email.insert("dropped".into(), json!(e.dropped));
    }
    let mut out = serde_json::Map::new();
    if let Some(s) = &e.subject {
        out.insert("title".into(), json!(s));
    }
    if let Some(f) = e.from.first() {
        out.insert(
            "author".into(),
            json!(f.name.clone().unwrap_or_else(|| f.address.clone())),
        );
    }
    if let Some(d) = e.date {
        out.insert("dated".into(), json!(d as f64));
    }
    out.insert("email".into(), Value::Object(email));
    Value::Object(out)
}

// ------------------------------------------------------------------------------------------------ email.parse

/// What the rows `email.parse` makes say made them.
pub const PARSE_PRODUCER: &str = "email.parse@1";

/// `email.parse`.
pub struct Parse {
    spec: StepSpec,
}

impl Parse {
    pub fn new() -> Parse {
        Parse {
            spec: StepSpec::new("email.parse", 1, Class::Cpu)
                .title("Read the email")
                .doc(
                    "Reads an email: who sent it, to whom, when, its subject and the thread it's in become its facts, \
                     and each attachment becomes a resource of its own (a recording, a picture, a document, another \
                     email) that goes on to its own flows. An account set to take only some kinds of file (Settings › \
                     Email) leaves the other attachments out, and says which.",
                )
                .group("take-in/email")
                .role(Role::Derive)
                .output(Port::new("facts", PortType::Facts).doc("the headers: from, to, cc, date, subject, message id"))
                .output(Port::new("attachments", PortType::Json).doc("the attachments taken: [{name, kind, mime, size}]"))
                .accepts(emails()),
        }
    }
}

impl Default for Parse {
    fn default() -> Parse {
        Parse::new()
    }
}

#[async_trait::async_trait]
impl Step for Parse {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    /// Which kinds the account takes is part of what this node gives back.
    fn memo_extra(
        &self,
        _params: &Value,
        resource: &fusion_flow::ResourceView,
        _inputs: &fusion_flow::step::Values,
        env: &fusion_flow::step::StepEnv,
    ) -> Option<Value> {
        let app = app_of(env)?;
        let st = app.api.store().ok()?;
        let home = fusion_reads::api::home(&app.api);
        let row = db::one(
            &st,
            "SELECT COALESCE(r.watch_path, p.watch_path) AS w FROM resources r LEFT JOIN resources p \
             ON p.id = r.parent_id WHERE r.id = ?",
            &[Py::Int(resource.id.into())],
        )
        .ok()??;
        let w = db::at(&row, "w").to_str();
        settings::account_of(&home, &w).map(|a| json!({"kinds": a.kinds}))
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let e = read(&ctx).await?;
        let account = account_of(&ctx);
        let mut children = Vec::new();
        let mut taken = Vec::new();
        let mut listed = Vec::new();
        let mut left_out = Vec::new();
        for (i, a) in e.attachments.iter().enumerate() {
            let n = i + 1;
            let kind = fusion_resources::model::kind_of_file(&a.name, Some(&a.mime));
            if let Some(acc) = &account
                && !acc.takes_kind(kind.as_str())
            {
                left_out.push(json!({"name": a.name, "kind": kind.as_str(),
                    "why": format!("{} takes no {} files", acc.label(), kind.as_str())}));
                continue;
            }
            let dir = ctx.work_dir.join(format!("att-{n:03}"));
            let path = dir.join(&a.name);
            std::fs::create_dir_all(&dir)
                .and_then(|()| std::fs::write(&path, &a.data))
                .map_err(|err| {
                    StepError::transient(format!("can't write the attachment {}: {err}", a.name))
                })?;
            taken.push(a.name.clone());
            listed.push(json!({"name": a.name, "kind": kind.as_str(), "mime": a.mime, "size": a.data.len()}));
            let mut facts = serde_json::Map::new();
            facts.insert("title".into(), json!(a.name));
            let mut from = serde_json::Map::new();
            if let Some(id) = &e.message_id {
                from.insert("message_id".into(), json!(id));
            }
            if let Some(d) = &a.declared
                && d != &a.name
            {
                from.insert("declared_name".into(), json!(d));
            }
            if !from.is_empty() {
                facts.insert("attached_to".into(), Value::Object(from));
            }
            if let Some(d) = e.date {
                facts.insert("dated".into(), json!(d as f64));
            }
            children.push(NewResource {
                kind: kind.as_str().to_string(),
                part: Some(format!("att:{n}")),
                path: Some(path),
                name: Some(a.name.clone()),
                mime: Some(a.mime.clone()),
                facts: Some(Value::Object(facts)),
            });
        }
        let facts = facts_of(&e, &taken, &left_out);
        Ok(StepOutputs {
            facts: vec![NewFacts {
                source: FactSource::Embedded,
                data: facts.clone(),
                confidence: None,
            }],
            children,
            ..StepOutputs::default()
        }
        .value("facts", facts)
        .value("attachments", json!(listed)))
    }
}

// ------------------------------------------------------------------------------------------------ email.text

/// `email.text`.
pub struct Text {
    spec: StepSpec,
}

impl Text {
    pub fn new() -> Text {
        Text {
            spec: StepSpec::new("email.text", 1, Class::Cpu)
                .title("Email text")
                .doc(
                    "The subject and the body of an email (an HTML body as plain text), kept for search by words; \
                     Index text by meaning (text.embed, next in the email flow) makes it searchable by meaning.",
                )
                .group("take-in/email")
                .role(Role::Extract)
                .output(Port::new("text", PortType::Text).doc("the subject, a blank line, the body"))
                .accepts(emails()),
        }
    }
}

impl Default for Text {
    fn default() -> Text {
        Text::new()
    }
}

#[async_trait::async_trait]
impl Step for Text {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let e = read(&ctx).await?;
        let mut texts = Vec::new();
        if let Some(s) = &e.subject {
            texts.push(NewText {
                kind: "subject".into(),
                text: s.clone(),
                ..NewText::default()
            });
        }
        if !e.body.is_empty() {
            texts.push(NewText {
                kind: "body".into(),
                text: e.body.clone(),
                ..NewText::default()
            });
        }
        let whole = match &e.subject {
            Some(s) if !e.body.is_empty() => format!("{s}\n\n{}", e.body),
            Some(s) => s.clone(),
            None => e.body.clone(),
        };
        Ok(StepOutputs {
            texts,
            ..StepOutputs::default()
        }
        .value("text", json!(whole)))
    }
}

// ------------------------------------------------------------------------------------------------ email.people

/// `email.people`.
pub struct People {
    spec: StepSpec,
}

impl People {
    pub fn new() -> People {
        People {
            spec: StepSpec::new("email.people", 1, Class::Io)
                .title("People in the email")
                .doc(
                    "Links an email's sender and recipients to people: an address you've linked to someone (Settings › \
                     Email › People), or whose name is exactly the name of someone Fusion knows (from their voice or \
                     face), is them. Their names become the email's `people` fact, so it's found by who was in it.",
                )
                .group("take-in/people")
                .role(Role::Meta)
                .output(Port::new("entities", PortType::Entities).doc("[{address, name, person, role}]"))
                .output(Port::new("facts", PortType::Facts).doc("people: the people's names"))
                .memo(false)
                .accepts(emails()),
        }
    }
}

impl Default for People {
    fn default() -> People {
        People::new()
    }
}

#[async_trait::async_trait]
impl Step for People {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let e = read(&ctx).await?;
        let app = app_of(ctx.env)
            .ok_or_else(|| StepError::permanent("email.people runs only in the app"))?;
        let st = app
            .api
            .store()
            .map_err(|err| StepError::transient(format!("the catalogue: {}", err.message)))?;
        let id = ctx.resource.id;
        let task = tokio::task::spawn_blocking(move || crate::people::record(&st, id, &e));
        let found = match task.await {
            Ok(Ok(v)) => v,
            Ok(Err(err)) => {
                return Err(StepError::transient(format!(
                    "the catalogue: {}",
                    err.message
                )));
            }
            Err(err) => return Err(StepError::crash(format!("the step's work stopped: {err}"))),
        };
        let mut people: Vec<String> = found
            .iter()
            .filter_map(|w| w.get("person").and_then(Value::as_str).map(str::to_string))
            .collect();
        people.sort();
        people.dedup();
        let facts = json!({"people": people});
        let mut out = StepOutputs::default();
        if !people.is_empty() {
            out.facts.push(NewFacts {
                source: FactSource::Derived,
                data: facts.clone(),
                confidence: None,
            });
        }
        Ok(out.value("entities", json!(found)).value("facts", facts))
    }
}

// ------------------------------------------------------------------------------------------------ email.thread

/// `email.thread`.
pub struct Thread {
    spec: StepSpec,
}

impl Thread {
    pub fn new() -> Thread {
        Thread {
            spec: StepSpec::new("email.thread", 1, Class::Io)
                .title("The whole conversation")
                .doc(
                    "The conversation an email is in, oldest message first, held-back ones too: who wrote what and \
                     when, each without the older messages it quotes. As text it goes to an AI node (summarise it, \
                     draft an answer); as a list, one entry a message.",
                )
                .group("take-in/email")
                .role(Role::Extract)
                .output(Port::new("text", PortType::Text).doc("the messages in order, each under its sender and date"))
                .output(Port::new("messages", PortType::Json).doc("[{from, to, dated, subject, body, ref}]"))
                .output(Port::new("count", PortType::Json).doc("how many messages"))
                .memo(false)
                .accepts(emails()),
        }
    }
}

impl Default for Thread {
    fn default() -> Thread {
        Thread::new()
    }
}

/// A conversation as text.
pub fn thread_text(t: &Value) -> String {
    let mut out = String::new();
    for m in t["messages"].as_array().into_iter().flatten() {
        let who = m["from"]["name"]
            .as_str()
            .or_else(|| m["from"]["address"].as_str())
            .unwrap_or("Unknown sender");
        let when = m["dated"]
            .as_f64()
            .and_then(|d| mail_parser::DateTime::from_timestamp(d as i64).into())
            .map(|d: mail_parser::DateTime| {
                format!(
                    "{:04}-{:02}-{:02} {:02}:{:02}",
                    d.year, d.month, d.day, d.hour, d.minute
                )
            })
            .unwrap_or_default();
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        let subject = m["subject"].as_str().unwrap_or("(no subject)");
        out.push_str(&format!("{who}, {when}: {subject}\n"));
        out.push_str(m["body"].as_str().unwrap_or("(its file can't be read)"));
    }
    out
}

#[async_trait::async_trait]
impl Step for Thread {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env)
            .ok_or_else(|| StepError::permanent("email.thread runs only in the app"))?;
        let st = app
            .api
            .store()
            .map_err(|err| StepError::transient(format!("the catalogue: {}", err.message)))?;
        let id = ctx.resource.id;
        let task = tokio::task::spawn_blocking(move || {
            crate::inbox::backfill(&st, 5000)?;
            match crate::inbox::row_of(&st, id)? {
                Some(row) => crate::inbox::thread(&st, row).map(Some),
                None => Ok(None),
            }
        });
        let found = match task.await {
            Ok(Ok(Some(v))) => v,
            Ok(Ok(None)) => {
                return Err(StepError::permanent(
                    "this email isn't in the Inbox (one attached to another email has no conversation of its own)",
                )
                .with_kind("no thread"));
            }
            Ok(Err(err)) => {
                return Err(StepError::transient(format!(
                    "the catalogue: {}",
                    err.message
                )));
            }
            Err(err) => return Err(StepError::crash(format!("the step's work stopped: {err}"))),
        };
        let messages: Vec<Value> = found["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| {
                json!({"from": m["from"], "to": m["to"], "dated": m["dated"], "subject": m["subject"],
                       "body": m["body"], "ref": m["ref"]})
            })
            .collect();
        Ok(StepOutputs::default()
            .value("text", json!(thread_text(&found)))
            .value("count", json!(messages.len()))
            .value("messages", json!(messages)))
    }
}

// ------------------------------------------------------------------------------------------------ email.split

/// `email.split`.
pub struct Split {
    spec: StepSpec,
}

impl Split {
    pub fn new() -> Split {
        Split {
            spec: StepSpec::new("email.split", 1, Class::Io)
                .title("Take the emails out of a mailbox")
                .doc(
                    "Reads a mailbox file (.mbox: Gmail's Takeout, a Thunderbird or Apple Mail export) and puts each \
                     email in the Inbox, as a watched account does: the ones worth keeping become emails of their own \
                     in your library, the rest are held back there to read. Spam and binned mail is left out, and so \
                     is anything already here, so the same file can be run again after it grew.",
                )
                .group("take-in/email")
                .role(Role::Derive)
                .params(json!({"type": "object", "properties": {
                    "take": {"type": "string", "enum": ["relevant", "all"], "default": "relevant",
                             "title": "Which become part of the library",
                             "description": "relevant: only email with something in it worth keeping, by the Inbox's \
                                             rules; all: every one"}
                }}))
                .output(Port::new("facts", PortType::Facts).doc("mailbox: how many messages, taken, held back, here already"))
                .memo(false)
                .accepts(Predicate::Kind {
                    any: vec!["mailbox".into()],
                }),
        }
    }
}

impl Default for Split {
    fn default() -> Split {
        Split::new()
    }
}

#[async_trait::async_trait]
impl Step for Split {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let path: PathBuf = file_of(&ctx).ok_or_else(|| {
            StepError::permanent("this mailbox has no file to read").with_kind("no file")
        })?;
        let api = app_of(ctx.env)
            .ok_or_else(|| StepError::permanent("email.split runs only in the app"))?
            .api
            .clone();
        let all = ctx.params.get("take").and_then(Value::as_str) == Some("all");
        let size = std::fs::metadata(&path).map_or(0, |m| m.len()).max(1);
        let after = ctx
            .checkpoint
            .load()
            .and_then(|v| v["done"].as_u64())
            .unwrap_or(0);
        let id = ctx.resource.id;
        let cancel = ctx.cancel.clone();
        let (tell, mut told) = tokio::sync::watch::channel((after, 0u64));
        let mut task = tokio::task::spawn_blocking(move || {
            crate::mbox::take(
                &path,
                &crate::mbox::Take {
                    api: &api,
                    resource_id: id,
                    all,
                    after,
                    going: &|n, at| {
                        let _ = tell.send((n, at));
                        !cancel.is_cancelled()
                    },
                },
            )
        });
        let done = loop {
            tokio::select! {
                r = &mut task => break r,
                Ok(()) = told.changed() => {
                    let (n, at) = *told.borrow_and_update();
                    (ctx.progress)((at as f64 / size as f64).min(1.0));
                    if n % 200 == 0 {
                        ctx.checkpoint.save(&json!({"done": n}))?;
                    }
                }
            }
        };
        let report = match done {
            Ok(Ok(r)) => r,
            Ok(Err(_)) if ctx.cancel.is_cancelled() => return Err(StepError::cancelled()),
            Ok(Err(e)) if e.starts_with("this isn't a mailbox") => {
                return Err(StepError::permanent(e).with_kind("not a mailbox"));
            }
            Ok(Err(e)) => return Err(StepError::transient(e)),
            Err(e) => return Err(StepError::crash(format!("the step's work stopped: {e}"))),
        };
        let facts = json!({"mailbox": report.json()});
        Ok(StepOutputs {
            facts: vec![NewFacts {
                source: FactSource::Derived,
                data: facts.clone(),
                confidence: None,
            }],
            ..StepOutputs::default()
        }
        .value("facts", facts))
    }
}

// -------------------------------------------------------------------------------------------------- out.email

/// `out.email`.
pub struct ToYourself {
    spec: StepSpec,
}

impl ToYourself {
    pub fn new() -> ToYourself {
        ToYourself {
            spec: StepSpec::new("out.email", 1, Class::Remote)
                .title("Email it to me")
                .doc(
                    "Emails what comes in to your own address, from one of the accounts in Settings › Email accounts. \
                     It can't write to anyone else. The subject and the words around it are templates: {input}, \
                     {resource.title}, {resource.name}.",
                )
                .group("outputs")
                .role(Role::Output)
                .input(
                    Port::new("input", PortType::Any)
                        .optional()
                        .doc("what the email says ({input} in the message)"),
                )
                .output(Port::new("sent", PortType::Json).doc("{to, subject}"))
                .remote("email")
                .memo(false)
                .params(json!({"type": "object", "properties": {
                    "account": {"type": "string", "default": "", "title": "Account",
                                "description": "Its id in Settings › Email accounts. Empty: the first one that's on."},
                    "subject": {"type": "string", "default": "{resource.title}", "title": "Subject"},
                    "message": {"type": "string", "default": "{input}", "title": "Message"},
                    "attach": {"type": "boolean", "default": false, "title": "Attach the file",
                               "description": "The file the workflow runs on, up to 18 MB."}
                }})),
        }
    }
}

impl Default for ToYourself {
    fn default() -> ToYourself {
        ToYourself::new()
    }
}

#[async_trait::async_trait]
impl Step for ToYourself {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(|| StepError::permanent("no app"))?;
        let home = fusion_reads::api::home(&app.api);
        let input = match inputs.get("input") {
            Some(Value::Object(o)) if o.get("text").is_some_and(Value::is_string) => {
                o["text"].clone()
            }
            Some(v) => v.clone(),
            None => Value::Null,
        };
        let values =
            json!({"input": input, "resource": fusion_steps::http::resource_values(ctx.resource)});
        let words = |k: &str| {
            fusion_steps::http::fill(ctx.params[k].as_str().unwrap_or(""), &values, false)
                .map_err(|e| StepError::permanent(e).with_kind("template"))
        };
        let (subject, text) = (words("subject")?, words("message")?);
        let files = if ctx.params["attach"].as_bool() == Some(true) {
            let path = file_of(&ctx).ok_or_else(|| {
                StepError::permanent("there's no file to attach").with_kind("no file")
            })?;
            let size = std::fs::metadata(&path)
                .map_err(|e| StepError::transient(format!("{}: {e}", path.display())))?
                .len();
            if size > crate::send::MOST_BYTES as u64 {
                return Err(StepError::permanent(format!(
                    "{} is too big to email ({} MB): turn off Attach the file.",
                    path.display(),
                    size >> 20
                )));
            }
            vec![crate::send::Enclosed {
                name: path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                mime: "application/octet-stream".into(),
                bytes: fusion_crypt::door::read(&path)
                    .map_err(|e| StepError::transient(format!("{}: {e}", path.display())))?,
            }]
        } else {
            Vec::new()
        };
        let account = ctx.params["account"].as_str().map(str::to_string);
        let letter = crate::send::Letter {
            subject: if subject.trim().is_empty() {
                "From Fusion".into()
            } else {
                subject
            },
            text,
            files,
            id: Some(ctx.idempotency_key()),
        };
        let said = letter.subject.clone();
        let done = tokio::task::spawn_blocking(move || {
            let a = crate::send::account(&home, account.as_deref())?;
            crate::send::to_yourself(&home, &a, &letter)
        })
        .await
        .map_err(|e| StepError::crash(format!("the step's work stopped: {e}")))?;
        let to = done.map_err(|e| StepError::transient(e).with_kind("email"))?;
        Ok(StepOutputs::default().value("sent", json!({"to": to, "subject": said})))
    }
}
