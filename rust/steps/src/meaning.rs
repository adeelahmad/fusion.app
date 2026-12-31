//! `text.embed` (ADR-075): a file's text kept for search by meaning. The text the nodes before it found (a
//! document's pages, an email's subject and body, the text read from scans, pictures and keyframes, captions) is cut
//! into passages and embedded with the model Settings › Ask chooses for search by meaning, beside the recordings'
//! passages (`fusion_reads::rag_texts`). Ask's `search_meaning` (in the app and over MCP) then finds them.
//!
//! It runs in the default `document`, `email` and `video-frames` flows. Embeddings that cost nothing (the built-in
//! local model, Ollama, LM Studio) are made at once; an AI provider's are made only when the node's "Paid
//! embeddings too" is on, or when the owner builds the index in Settings › Ask.

use std::sync::Arc;

use fusion_flow::step::{Class, Inputs, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Port, PortType, Role, StepError};
use fusion_reads::rag::Embedder;
use fusion_reads::rag_texts;
use serde_json::json;

use crate::app_of;
use crate::meta::blocking;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Embed::new())]
}

/// `text.embed`.
pub struct Embed {
    spec: StepSpec,
}

impl Embed {
    pub fn new() -> Embed {
        Embed {
            spec: StepSpec::new("text.embed", 1, Class::Cpu)
                .title("Index text by meaning")
                .doc(
                    "Keeps the text found in this file (a document's pages, an email, text read from scans, pictures \
                     and video frames, captions) for search by meaning: cut into passages and embedded with the model \
                     Settings › Ask uses, so Ask and MCP's search_meaning find it whatever words it uses. Put it after \
                     the nodes that find the text (connect any of their outputs to After). The built-in local model \
                     costs nothing; an AI provider's embeddings are made only with Paid embeddings too on (or when you \
                     build the index in Settings › Ask).",
                )
                .group("search")
                .role(Role::Extract)
                // (a long report takes minutes: the next file's words, pages and names come first, and facts after it)
                .after_reading()
                .input(
                    Port::new("after", PortType::Any)
                        .optional()
                        .doc("anything from the nodes that find the text: this runs once they're done"),
                )
                .output(Port::new("passages", PortType::Json).doc("passages kept for this file (0: up to date, or skipped)"))
                .output(Port::new("skipped", PortType::Json).doc("why nothing was embedded, or empty"))
                .params(json!({"type": "object", "properties": {
                    "paid": {"type": "boolean", "default": false, "title": "Paid embeddings too",
                             "description": "Also when the embeddings come from an AI provider that may charge for them"},
                    "force": {"type": "boolean", "default": false, "title": "Embed again even when unchanged"}
                }}))
                .memo(false),
        }
    }
}

impl Default for Embed {
    fn default() -> Embed {
        Embed::new()
    }
}

#[async_trait::async_trait]
impl Step for Embed {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(|| {
            StepError::permanent("text.embed runs only in the app").with_kind("host")
        })?;
        let cfg = app
            .api
            .cfg()
            .map_err(|e| StepError::transient(e.message.clone()))?;
        let home = fusion_reads::api::home(&app.api);
        let st = app
            .api
            .store()
            .map_err(|e| StepError::transient(e.to_string()))?;
        let paid = ctx.params["paid"].as_bool().unwrap_or(false);
        let force = ctx.params["force"].as_bool().unwrap_or(false);
        let rid = ctx.resource.id;
        let stop = ctx.cancel.clone();
        let done = blocking(&ctx, move || {
            let emb = Embedder::new(&cfg, &home)
                .map_err(|e| StepError::permanent(e.message).with_kind("no model"))?;
            if !paid && !rag_texts::free(&emb.id) {
                return Ok((
                    0,
                    format!(
                        "the embeddings come from an AI provider ({}), which may charge: turn on Paid embeddings too, \
                         or build the index in Settings › Ask",
                        emb.id
                    ),
                ));
            }
            let mut go_on = |_: usize, _: usize| !stop.is_cancelled();
            match rag_texts::build_while(&st, &emb, rid, force, &mut go_on) {
                Ok(Some(o)) => Ok((o.passages, String::new())),
                // (what's kept so far is where it goes on from)
                Ok(None) => Err(StepError::cancelled()),
                Err(e) => Err(StepError::transient(format!(
                    "search by meaning: {}",
                    e.message
                ))),
            }
        })
        .await?;
        (ctx.progress)(1.0);
        Ok(StepOutputs::default()
            .value("passages", json!(done.0))
            .value("skipped", json!(done.1)))
    }
}
