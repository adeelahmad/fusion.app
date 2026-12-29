//! How Ask asks a small model that wasn't taught its calls: the nearest action when it's clear, else the model's pick by
//! number, then its parts. What a taught model is measured against.

use fusion_actions::Risk;
use fusion_ask::assist::Choice;
use fusion_ask::doing;
use serde_json::{Value, json};

use crate::held_out::Did;

/// A model writing a reply: to these messages, at most so many tokens.
pub type Write<'a, E> = dyn FnMut(&[Value], usize) -> Result<String, E> + 'a;

/// What comes of a request. `write`: the model's reply to messages, at most so many tokens long; `near`: the request's
/// row of [`crate::meaning::near`]; `days`: what day it is.
pub fn done<E>(write: &mut Write<'_, E>, near: &[f32], days: &str, asked: &str) -> Result<Did, E> {
    let reads = fusion_actions::asks(asked);
    let meant = fusion_actions::meant(asked, near, 5, reads);
    if meant.question {
        return Ok(Did::Nothing);
    }
    let list: Vec<Choice> = meant
        .near
        .iter()
        .map(|f| Choice {
            name: f.action.name.into(),
            about: f.action.short(),
            args: None,
            reads: f.action.risk == Risk::Read,
        })
        .collect();
    let Some(first) = list.first() else {
        return Ok(Did::Nothing);
    };
    let picked = if meant.clear {
        first.clone()
    } else {
        let reply = write(&doing::pick(&list, asked, false), 4)?;
        match doing::picked(&reply, &list) {
            Some(p) if p == first => p.clone(),
            p if first.reads && p.is_none_or(|p| p.reads) => p.unwrap_or(first).clone(),
            _ => return Ok(Did::Asked(first.name.clone())),
        }
    };
    let Some(a) = fusion_actions::action(&picked.name) else {
        return Ok(Did::Nothing);
    };
    if a.path_params().is_empty() && a.params.is_empty() {
        return Ok(Did::Calls(vec![(picked.name, json!({}))]));
    }
    let spec = a.spec();
    let reply = write(&doing::fill(&spec, days, asked), 200)?;
    Ok(match doing::arguments(&spec, &reply, asked) {
        Ok(v) => Did::Calls(vec![(picked.name, v)]),
        Err(_) => Did::Asked(picked.name),
    })
}
