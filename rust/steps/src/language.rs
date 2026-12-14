//! Documents as first-class as recordings (ADR-121):
//!
//! - `lang.detect`: a file's language found here, from its text (or the text an edge brings), kept as its
//!   `language` (a BCP-47 tag such as `en`, `ur` or `ur-Latn`). The file's own metadata still wins over it.
//! - `text.names`: the names a document, an email or a web page says (people, places, organisations, things the graph
//!   knows), read into the graph as a recording's are, so its page shows who and what it mentions and the person and
//!   topic pages list it.
//!
//! Both run in the default `document` flow; the app's backfill covers files read before (and mail and web pages).

use std::sync::Arc;

use fusion_flow::step::{Class, Inputs, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Port, PortType, Role, StepError};
use serde_json::{Value, json};

use crate::app_of;
use crate::meta::blocking;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Detect::new()), Arc::new(Names::new())]
}

fn store(ctx: &StepCtx<'_>, step: &str) -> Result<Arc<fusion_catalogue::Store>, StepError> {
    let app = app_of(ctx.env).ok_or_else(|| {
        StepError::permanent(format!("{step} runs only in the app")).with_kind("host")
    })?;
    app.api
        .store()
        .map_err(|e| StepError::transient(e.to_string()))
}

/// `lang.detect`.
pub struct Detect {
    spec: StepSpec,
}

impl Detect {
    pub fn new() -> Detect {
        Detect {
            spec: StepSpec::new("lang.detect", 1, Class::Cpu)
                .title("Find the language")
                .doc(
                    "Finds the language of this file's text on this computer (nothing is sent anywhere, nothing \
                     downloads) and keeps it as the file's language, a tag such as en, ur or ur-Latn (Urdu in Latin \
                     letters). The file's own metadata, when it names a language, still wins. Put it after the nodes \
                     that find the text (connect any of their outputs to After), or connect a text to Text.",
                )
                .role(Role::Extract)
                .input(
                    Port::new("after", PortType::Any)
                        .optional()
                        .doc("anything from the nodes that find the text: this runs once they're done"),
                )
                .input(
                    Port::new("text", PortType::Text)
                        .optional()
                        .doc("the text to read instead of the file's"),
                )
                .output(Port::new("language", PortType::Text).doc("the tag found (empty: too little text to tell)"))
                .output(Port::new("name", PortType::Text).doc("the language's name, such as Urdu (Latin script)"))
                .output(Port::new("confidence", PortType::Json).doc("0 to 1"))
                .memo(false),
        }
    }
}

impl Default for Detect {
    fn default() -> Detect {
        Detect::new()
    }
}

#[async_trait::async_trait]
impl Step for Detect {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let st = store(&ctx, "lang.detect")?;
        let given = match inputs.get("text") {
            Some(Value::String(t)) if !t.trim().is_empty() => Some(t.clone()),
            _ => None,
        };
        let rid = ctx.resource.id;
        let found = blocking(&ctx, move || {
            let out = match given {
                Some(t) => {
                    fusion_resources::language::keep(&st, rid, fusion_reads::lang::detect(&t))
                }
                None => fusion_resources::language::detect_one(&st, rid),
            };
            out.map_err(|e| StepError::transient(format!("the language: {}", e.message)))
        })
        .await?;
        (ctx.progress)(1.0);
        let (tag, conf) = found.map_or((String::new(), 0.0), |d| (d.tag, d.confidence));
        let name = if tag.is_empty() {
            String::new()
        } else {
            fusion_reads::lang::name(&tag)
        };
        Ok(StepOutputs::default()
            .value("language", json!(tag))
            .value("name", json!(name))
            .value("confidence", json!(conf)))
    }
}

/// `text.names`.
pub struct Names {
    spec: StepSpec,
}

impl Names {
    pub fn new() -> Names {
        Names {
            spec: StepSpec::new("text.names", 1, Class::Cpu)
                .title("Find names (people, places)")
                .doc(
                    "Reads the names this document, email or web page says (your people, places, organisations and \
                     what the graph already knows, and capitalised names) into the graph, as a recording's are: its \
                     page marks them in the text, and the person and topic pages list it. Put it after the nodes \
                     that find the text (connect any of their outputs to After).",
                )
                .role(Role::Extract)
                .input(
                    Port::new("after", PortType::Any)
                        .optional()
                        .doc("anything from the nodes that find the text: this runs once they're done"),
                )
                .output(Port::new("names", PortType::Json).doc("how many times a name was found"))
                .output(Port::new("people", PortType::Json).doc("how many of those are people"))
                .memo(false),
        }
    }
}

impl Default for Names {
    fn default() -> Names {
        Names::new()
    }
}

#[async_trait::async_trait]
impl Step for Names {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let st = store(&ctx, "text.names")?;
        let rid = ctx.resource.id;
        let (names, people) = blocking(&ctx, move || {
            let graph = fusion_reads::graph_build::context(&st, None)
                .map_err(|e| StepError::transient(format!("the graph: {}", e.message)))?;
            fusion_resources::reader::graph_one(&st, rid, &graph)
                .map_err(|e| StepError::transient(format!("names: {}", e.message)))
        })
        .await?;
        (ctx.progress)(1.0);
        Ok(StepOutputs::default()
            .value("names", json!(names))
            .value("people", json!(people)))
    }
}
