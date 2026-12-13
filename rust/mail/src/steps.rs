//! The email nodes (plan §12, P14). Each reads the message's file (an `.eml` a watched account fetched, one dropped
//! in a watched folder, or an email attached to another), so they don't depend on each other.
//!
//! - `email.parse` (derive): the headers as the message's own facts (subject as title, sender as author, date),
//!   and its attachments as child resources, of the kinds its account takes, which then go on to their own flows.
//! - `email.text` (extract): the subject and the body, indexed for search.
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
    ]
}

fn emails() -> Predicate {
    Predicate::Kind {
        any: vec!["email".into()],
    }
}

/// The message, read off its file.
async fn read(ctx: &StepCtx<'_>) -> Result<Email, StepError> {
    let path: PathBuf = file_of(ctx).ok_or_else(|| {
        StepError::permanent("this email has no file to read").with_kind("no file")
    })?;
    let task = tokio::task::spawn_blocking(move || {
        let raw = std::fs::read(&path).map_err(|e| {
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
