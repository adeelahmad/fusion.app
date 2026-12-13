//! `meta.sidecar` (P10, ADR-068): what other apps wrote about a photo or video: XMP inside the file, an XMP sidecar
//! beside it (Lightroom, darktable, digiKam) and Google Takeout's JSON. Title, description, keywords, rating, when
//! and where it was taken, and the people tagged in it become sidecar facts (so `meta.place` names the place from a
//! Takeout fix) and searchable words. Only what a person or their app wrote; nothing is inferred. The people tagged
//! are linked to their person records (ADR-069): the same person a named face or voice is, found by `search.face`.

use std::sync::Arc;

use fusion_flow::step::{Class, Inputs, NewFacts, NewText, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{FactSource, Port, PortType, Predicate, Role, StepError};
use fusion_images::sidecar;
use serde_json::json;

use crate::meta::{blocking, file_of};

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(Sidecar::new())]
}

/// `meta.sidecar`: what was written about a file, inside it and beside it.
pub struct Sidecar {
    spec: StepSpec,
}

impl Sidecar {
    fn new() -> Sidecar {
        Sidecar {
            spec: StepSpec::new("meta.sidecar", 1, Class::Io)
                .title("Written metadata (XMP, Takeout)")
                .doc(
                    "What you or your apps wrote about a photo or video: the XMP inside it and in a sidecar beside it \
                     (IMG_0001.xmp, from Lightroom, darktable or digiKam), and Google Takeout's JSON \
                     (IMG_0001.jpg.json). Its title, description, keywords, star rating, when and where it was taken \
                     and the people tagged in it become facts and searchable words. A sidecar wins over what is \
                     inside the file; Takeout fills what both leave out.",
                )
                .group("take-in/metadata")
                .role(Role::Extract)
                .input(Port::new("file", PortType::File).optional().doc("the resource's file"))
                .output(Port::new("facts", PortType::Facts))
                .accepts(Predicate::Kind {
                    any: vec!["image".into(), "video".into()],
                })
                // sidecars change beside a file that doesn't
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for Sidecar {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let path = file_of(&ctx).ok_or_else(|| {
            StepError::permanent("this resource has no file to read").with_kind("no file")
        })?;
        let state = ctx.env.host.file_state(&path);
        if state != fusion_flow::FileState::Ok {
            return Err(StepError::from_file(state));
        }
        let meta = blocking(&ctx, move || {
            sidecar::read(&path).map_err(|e| StepError::transient(e.message))
        })
        .await?;
        // the people tagged in it, linked to their person records (people are the hub); none takes old tags away
        if let Some(app) = crate::app_of(ctx.env) {
            let st = app
                .api
                .store()
                .map_err(|e| StepError::transient(e.to_string()))?;
            let people = meta.people.clone();
            let rid = ctx.resource.id;
            blocking(&ctx, move || {
                crate::faces::tag_people(&st, rid, &people, "sidecar")
                    .map_err(|e| StepError::transient(format!("tagged people: {e}")))
            })
            .await?;
        }
        if meta.is_empty() {
            return Ok(StepOutputs::default().value("facts", json!({})));
        }
        let facts = meta.facts();
        let mut out = StepOutputs::default();
        out.facts.push(NewFacts {
            source: FactSource::Sidecar,
            data: facts.clone(),
            confidence: None,
        });
        let words = meta.words();
        if !words.is_empty() {
            out.texts.push(NewText {
                kind: "sidecar".into(),
                text: words,
                ..NewText::default()
            });
        }
        Ok(out.value("facts", facts))
    }
}

#[cfg(test)]
impl Sidecar {
    /// The step on its own (tests).
    pub fn for_tests() -> Sidecar {
        Sidecar::new()
    }
}
