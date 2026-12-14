//! `text.facts` (ADR-118): the facts a file's or recording's text states and the questions it answers, found with
//! two small local models and no LLM (`fusion_facts`), every question checked by an extractive reader. The models
//! download once, on first use. It runs in the default `document` and `email` flows after the text is indexed by
//! meaning; the Facts and Questions tabs show what it found, and the owner edits it there.

use std::sync::Arc;

use fusion_flow::step::{Class, Inputs, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Port, PortType, Role, StepError};
use serde_json::json;

use crate::app_of;
use crate::meta::blocking;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Facts::new())]
}

/// `text.facts`.
pub struct Facts {
    spec: StepSpec,
}

impl Facts {
    pub fn new() -> Facts {
        Facts {
            spec: StepSpec::new("text.facts", 1, Class::Cpu)
                .title("Facts and questions")
                .doc(
                    "Finds the facts this file's text states and the questions it answers, with two small local \
                     models (no AI provider, no LLM): a question writer, and a reader that checks each question is \
                     answered by the text. Only English text is read (a recording's English translation counts). \
                     They show in the file's Facts and Questions tabs, where you can change, add or take them out. \
                     Read again only when the text changes, unless Read again is on.",
                )
                .role(Role::Extract)
                .input(
                    Port::new("after", PortType::Any)
                        .optional()
                        .doc("anything from the nodes that find the text: this runs once they're done"),
                )
                .output(Port::new("facts", PortType::Json).doc("how many facts were found"))
                .output(Port::new("questions", PortType::Json).doc("how many questions were found"))
                .output(Port::new("note", PortType::Json).doc("why nothing was found, or empty"))
                .params(json!({"type": "object", "properties": {
                    "force": {"type": "boolean", "default": false, "title": "Read again even when unchanged"}
                }}))
                .memo(false),
        }
    }
}

impl Default for Facts {
    fn default() -> Facts {
        Facts::new()
    }
}

#[async_trait::async_trait]
impl Step for Facts {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(|| {
            StepError::permanent("text.facts runs only in the app").with_kind("host")
        })?;
        let home = fusion_reads::api::home(&app.api);
        let st = app
            .api
            .store()
            .map_err(|e| StepError::transient(e.to_string()))?;
        let force = ctx.params["force"].as_bool().unwrap_or(false);
        let target = fusion_facts::make::Target {
            resource_id: ctx.resource.id,
            media_id: ctx.resource.media_id,
        };
        let run = ctx.run.to_string();
        // never fails the file's flow: what went wrong is said in `note` (and the log), and the tab can read it again
        let out = blocking(&ctx, move || {
            Ok(fusion_facts::make::with_models(&home, |m| {
                fusion_facts::make::run(&st, m, &target, force, &run, "flow", "flow")
            }))
        })
        .await?;
        let (facts, questions, note) = match out {
            Ok(o) => (o.facts, o.questions, o.note),
            Err(e) => {
                let note = format!("facts and questions weren't found: {}", e.message);
                fusion_reads::logs::warning(&format!("x{}: {note}", ctx.resource.id));
                (0, 0, note)
            }
        };
        (ctx.progress)(1.0);
        Ok(StepOutputs::default()
            .value("facts", json!(facts))
            .value("questions", json!(questions))
            .value("note", json!(note)))
    }
}
