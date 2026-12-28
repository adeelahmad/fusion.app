//! `people.papers` (ADR-148): what a document is and whose, by rules on this computer (`fusion_papers`), kept as a
//! suggestion that waits for the owner. The last node of the built-in `document`, `email` and `pictures` flows.

use std::sync::Arc;

use fusion_flow::step::{Class, Inputs, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{Port, PortType, Role, StepError};
use serde_json::json;

use crate::app_of;
use crate::meta::blocking;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Papers::new())]
}

/// `people.papers`.
pub struct Papers {
    spec: StepSpec,
}

impl Papers {
    pub fn new() -> Papers {
        Papers {
            spec: StepSpec::new("people.papers", 1, Class::Cpu)
                .title("Suggest whose document it is")
                .doc(
                    "Says what a document is (a passport, a school report, a lease), reads its number and dates, and \
                     whose it is, by its words. It then waits on Review: nothing is filed under anyone until you \
                     accept it. Rules on this computer read it: no AI model, nothing to pay, nothing sent anywhere.",
                )
                .role(Role::Extract)
                .input(
                    Port::new("after", PortType::Any)
                        .optional()
                        .doc("anything from the nodes that write its text: this runs once they're done"),
                )
                .output(
                    Port::new("waiting", PortType::Json)
                        .doc("whether a suggestion waits for you"),
                )
                .memo(false),
        }
    }
}

impl Default for Papers {
    fn default() -> Papers {
        Papers::new()
    }
}

#[async_trait::async_trait]
impl Step for Papers {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let app = app_of(ctx.env).ok_or_else(|| {
            StepError::permanent("people.papers runs only in the app").with_kind("host")
        })?;
        let id = ctx.resource.id;
        let api = Arc::clone(&app.api);
        let waiting = blocking(&ctx, move || {
            Ok((|| {
                let st = api.store()?;
                let me = fusion_papers::api::me(&api, &st)?;
                let waiting = fusion_papers::look::look(&st, id, &me)?;
                if waiting {
                    fusion_papers::api::told(&api, "papers");
                }
                Ok::<bool, fusion_config::PyError>(waiting)
            })())
        })
        .await?
        .map_err(|e| StepError::transient(e.message))?;
        (ctx.progress)(1.0);
        Ok(StepOutputs::default().value("waiting", json!(waiting)))
    }
}
