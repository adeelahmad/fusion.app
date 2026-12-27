//! `people.catch_up` (ADR-144): what the people in a conversation said they'd do for each other and what's going on in
//! their lives, found by rules on this computer (`fusion_catchup`), for the Catch up page. The built-in `catch-up`
//! flow runs it over each recording as it's transcribed.

use std::sync::Arc;

use fusion_flow::step::{Class, Inputs, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Port, PortType, Role, StepError};
use serde_json::json;

use crate::app_of;
use crate::meta::blocking;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(CatchUp::new())]
}

/// `people.catch_up`.
pub struct CatchUp {
    spec: StepSpec,
}

impl CatchUp {
    pub fn new() -> CatchUp {
        CatchUp {
            spec: StepSpec::new("people.catch_up", 1, Class::Cpu)
                .title("Catch up")
                .doc(
                    "Finds what the people in a conversation said they would do for each other, and what is coming up \
                     in their lives (an exam, a trip, someone ill), with the words and the moment. Rules on this \
                     computer read it: no AI model, nothing to pay, nothing sent anywhere. The Catch up page shows \
                     it by person. Read again only when its lines change.",
                )
                .role(Role::Extract)
                .input(
                    Port::new("after", PortType::Any)
                        .optional()
                        .doc("anything from the nodes that write the transcript: this runs once they're done"),
                )
                .output(
                    Port::new("found", PortType::Json)
                        .doc("how many things were found; null when there was nothing new to read"),
                )
                .memo(false),
        }
    }
}

impl Default for CatchUp {
    fn default() -> CatchUp {
        CatchUp::new()
    }
}

#[async_trait::async_trait]
impl Step for CatchUp {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(|| {
            StepError::permanent("people.catch_up runs only in the app").with_kind("host")
        })?;
        let Some(media) = ctx.resource.media_id else {
            // a file with no transcript has no conversation in it
            return Ok(StepOutputs::default().value("found", json!(null)));
        };
        let st = app
            .api
            .store()
            .map_err(|e| StepError::transient(e.to_string()))?;
        let found = blocking(&ctx, move || Ok(fusion_catchup::read::one(&st, media)))
            .await?
            .map_err(|e| StepError::transient(e.message))?;
        (ctx.progress)(1.0);
        Ok(StepOutputs::default().value("found", json!(found)))
    }
}
