//! Metadata and tags as nodes (ADR-066): read a resource's metadata (`meta.get`), set one key (`meta.put`) or several
//! (`meta.update`), tag it (`tag.add`), take tags off (`tag.remove`), and find what has tags (`search.tags`). Tests
//! on metadata go in the if and switch nodes' `test` (`{"op": "fact", "key": "exif.make", "cmp": "like", "value":
//! "canon"}`; `{"op": "fact", "key": "tags", "cmp": "contains", "value": "invoice"}`).
//!
//! The nodes give their changes back ([`fusion_flow::MetaChange`]); the core makes them on the resource's own facts in
//! the commit, as it does a plugin's (`"metadata"` in its reply), and publishes `tag.added` for each tag new to it.
//!
//! The routes: `GET|PATCH /api/resources/{id}/metadata`, `POST /api/resources/{id}/tags`, `GET /api/tags`,
//! `GET /api/tags/resources`, `POST /api/tags/files` (many files at once).

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_flow::step::{Class, Inputs, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{MetaChange, Port, PortType, Role, StepError, tag_norm};
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use fusion_resources::metadata as md;
use fusion_resources::model::{self, Ref, py_of_json};
use pycompat::Py;
use serde_json::{Map, Value, json};

use crate::app_of;

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![
        Arc::new(Get::new()),
        Arc::new(Put::new()),
        Arc::new(Update::new()),
        Arc::new(TagAdd::new()),
        Arc::new(TagRemove::new()),
        Arc::new(SearchTags::new()),
    ]
}

const GROUP: &str = "metadata";

/// Tags from a port or a param: a text (commas split it), a list of texts, or a list of results (`label`, `name`,
/// `tag` or `text`, as Dominant colours or Tags from a picture give them).
pub fn tags_from(v: Option<&Value>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |t: &str| {
        if let Some(t) = tag_norm(t)
            && !out.contains(&t)
        {
            out.push(t);
        }
    };
    match v {
        Some(Value::String(s)) => s.split(',').for_each(&mut push),
        Some(Value::Array(xs)) => {
            for x in xs {
                match x {
                    Value::String(s) => push(s),
                    Value::Object(m) => {
                        if let Some(t) = ["tag", "label", "name", "text"]
                            .iter()
                            .find_map(|k| m.get(*k).and_then(Value::as_str))
                        {
                            push(t);
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    out
}

/// The tags a node works on: its `tags` input, else its `tags` param.
fn wanted_tags(ctx: &StepCtx<'_>, inputs: &Inputs) -> Vec<String> {
    let from_input = tags_from(inputs.get("tags"));
    if !from_input.is_empty() {
        return from_input;
    }
    tags_from(ctx.params.get("tags"))
}

fn changed(meta: MetaChange) -> StepOutputs {
    StepOutputs {
        meta: (!meta.is_empty()).then_some(meta),
        ..StepOutputs::default()
    }
}

fn store_of(ctx: &StepCtx<'_>, kind: &str) -> std::result::Result<Arc<Store>, StepError> {
    let app = app_of(ctx.env)
        .ok_or_else(|| StepError::permanent(format!("{kind} runs only in the app")))?;
    app.api
        .store()
        .map_err(|e| StepError::transient(e.to_string()))
}

fn key_param(ctx: &StepCtx<'_>) -> std::result::Result<String, StepError> {
    let key = ctx.params["key"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_string();
    if key.is_empty() {
        return Err(StepError::permanent("say which key (the node's Key)").with_kind("params"));
    }
    Ok(key)
}

// ------------------------------------------------------------------------------------------------ meta.get

/// `meta.get`: the resource's metadata, or one key of it.
pub struct Get {
    spec: StepSpec,
}

impl Get {
    fn new() -> Get {
        Get {
            spec: StepSpec::new("meta.get", 1, Class::Io)
                .title("Get metadata")
                .doc(
                    "The resource's metadata as it is when this node runs: one key (a dot path such as exif.make \
                     reads inside a value), or all of it. Each key's value is the best source's: yours first, then \
                     the file's own, then what nodes found. `found` says whether the key has a value.",
                )
                .group(GROUP)
                .role(Role::Query)
                .output(Port::new("value", PortType::Any).doc("the key's value (null when it has none)"))
                .output(Port::new("found", PortType::Json).doc("true when the key has a value"))
                .output(Port::new("facts", PortType::Facts).doc("all the metadata: {key: value}"))
                .output(Port::new("tags", PortType::Tags).doc("the resource's tags"))
                .params(json!({"type": "object", "properties": {
                    "key": {"type": "string", "default": "", "title": "Key", "description": "a key or a dot path (exif.make); empty: all"}
                }}))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for Get {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        _inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let st = store_of(&ctx, "meta.get")?;
        let all = md::of(&st, ctx.resource.id).map_err(|e| StepError::transient(e.to_string()))?;
        let facts = all["facts"].as_object().cloned().unwrap_or_default();
        let key = ctx.params["key"].as_str().unwrap_or_default().trim();
        let value = if key.is_empty() {
            Value::Object(facts.clone())
        } else {
            md::get_path(&facts, key).cloned().unwrap_or(Value::Null)
        };
        Ok(StepOutputs::default()
            .value("found", Value::Bool(!value.is_null()))
            .value("value", value)
            .value("facts", Value::Object(facts))
            .value("tags", all["tags"].clone()))
    }
}

// ------------------------------------------------------------------------------------------------ meta.put

/// `meta.put`: one key set.
pub struct Put {
    spec: StepSpec,
}

impl Put {
    fn new() -> Put {
        Put {
            spec: StepSpec::new("meta.put", 1, Class::Io)
                .title("Put metadata")
                .doc(
                    "Sets one key of the resource's metadata (yours, so it wins over what the file says) to the \
                     value it is given, else to the node's Value. A dot path (exif.make) sets a key inside an object. \
                     An empty value takes the key off. The value goes on, for the next node.",
                )
                .group(GROUP)
                .role(Role::Meta)
                .input(Port::new("value", PortType::Any).optional().doc("the value (none: the node's Value)"))
                .output(Port::new("value", PortType::Any).doc("the value set"))
                .params(json!({"type": "object", "properties": {
                    "key": {"type": "string", "default": "", "title": "Key", "description": "a key or a dot path (exif.make)"},
                    "value": {"title": "Value", "description": "used when nothing comes in on value"}
                }, "required": ["key"]}))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for Put {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let key = key_param(&ctx)?;
        let value = match inputs.get("value") {
            Some(v) if !v.is_null() => v.clone(),
            _ => ctx.params.get("value").cloned().unwrap_or(Value::Null),
        };
        let empty = value.is_null() || value.as_str().is_some_and(|s| s.trim().is_empty());
        let mut m = MetaChange::default();
        if empty {
            m.remove.push(key);
        } else {
            m.set.insert(key, value.clone());
        }
        Ok(changed(m).value("value", value))
    }
}

// ------------------------------------------------------------------------------------------------ meta.update

/// `meta.update`: several keys set and taken off.
pub struct Update {
    spec: StepSpec,
}

impl Update {
    fn new() -> Update {
        Update {
            spec: StepSpec::new("meta.update", 1, Class::Io)
                .title("Update metadata")
                .doc(
                    "Sets the keys of an object in the resource's metadata (from its input, over the node's Set), \
                     and takes the keys in Remove off. Keys may be dot paths (exif.make). Keys it doesn't name stay \
                     as they are.",
                )
                .group(GROUP)
                .role(Role::Meta)
                .input(Port::new("set", PortType::Facts).optional().doc("{key: value} to set (over the node's Set)"))
                .output(Port::new("facts", PortType::Facts).doc("what was set"))
                .params(json!({"type": "object", "properties": {
                    "set": {"type": "object", "default": {}, "title": "Set", "description": "{key: value}"},
                    "remove": {"type": "array", "items": {"type": "string"}, "default": [], "title": "Remove", "description": "keys to take off"}
                }}))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for Update {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let mut set: Map<String, Value> =
            ctx.params["set"].as_object().cloned().unwrap_or_default();
        match inputs.get("set") {
            Some(Value::Object(m)) => set.extend(m.clone()),
            Some(Value::Null) | None => {}
            Some(_) => {
                return Err(
                    StepError::permanent("set: an object of keys and values").with_kind("input")
                );
            }
        }
        let remove: Vec<String> = ctx.params["remove"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(str::to_string)
            .collect();
        let m = MetaChange {
            set: set.clone(),
            remove,
            ..MetaChange::default()
        };
        Ok(changed(m).value("facts", Value::Object(set)))
    }
}

// ------------------------------------------------------------------------------------------------ tags

fn tags_param() -> Value {
    json!({"type": "array", "items": {"type": "string"}, "default": [], "title": "Tags",
           "description": "used when nothing comes in on tags"})
}

/// `tag.add`: tags put on the resource.
pub struct TagAdd {
    spec: StepSpec,
}

impl TagAdd {
    fn new() -> TagAdd {
        TagAdd {
            spec: StepSpec::new("tag.add", 1, Class::Io)
                .title("Add tags")
                .doc(
                    "Tags the resource: with what comes in on tags (texts, or results such as Dominant colours' \
                     labels), else with the node's Tags. Tags are kept trimmed and in lower case, each once. A tag \
                     new to the resource is announced (tag.added), so a flow can start on it.",
                )
                .group(GROUP)
                .role(Role::Meta)
                .input(Port::new("tags", PortType::Tags).optional().doc("the tags (none: the node's Tags)"))
                .output(Port::new("tags", PortType::Tags).doc("the tags added"))
                .params(json!({"type": "object", "properties": {"tags": tags_param()}}))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for TagAdd {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let tags = wanted_tags(&ctx, &inputs);
        let out = json!(tags);
        Ok(changed(MetaChange {
            tag: tags,
            ..MetaChange::default()
        })
        .value("tags", out))
    }
}

/// `tag.remove`: tags taken off the resource.
pub struct TagRemove {
    spec: StepSpec,
}

impl TagRemove {
    fn new() -> TagRemove {
        TagRemove {
            spec: StepSpec::new("tag.remove", 1, Class::Io)
                .title("Remove tags")
                .doc("Takes these tags off the resource (what comes in on tags, else the node's Tags); `All` takes every tag off.")
                .group(GROUP)
                .role(Role::Meta)
                .input(Port::new("tags", PortType::Tags).optional().doc("the tags (none: the node's Tags)"))
                .output(Port::new("tags", PortType::Tags).doc("the tags taken off"))
                .params(json!({"type": "object", "properties": {
                    "tags": tags_param(),
                    "all": {"type": "boolean", "default": false, "title": "All"}
                }}))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for TagRemove {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        if ctx.params["all"].as_bool() == Some(true) {
            let mut m = MetaChange::default();
            m.remove.push(md::TAGS.into());
            return Ok(changed(m).value(
                "tags",
                json!(ctx.resource.facts.get(md::TAGS).map(|f| f.value.clone())),
            ));
        }
        let tags = wanted_tags(&ctx, &inputs);
        let out = json!(tags);
        Ok(changed(MetaChange {
            untag: tags,
            ..MetaChange::default()
        })
        .value("tags", out))
    }
}

/// `search.tags`: the resources with all these tags.
pub struct SearchTags {
    spec: StepSpec,
}

impl SearchTags {
    fn new() -> SearchTags {
        SearchTags {
            spec: StepSpec::new("search.tags", 1, Class::Io)
                .title("Find by tags")
                .doc("The files and recordings that have all these tags (newest tagged first), with their tags.")
                .group("search")
                .role(Role::Query)
                .input(Port::new("tags", PortType::Tags).optional().doc("the tags (none: the node's Tags)"))
                .output(Port::new("resources", PortType::Json).doc("[{id, ref, kind, name, tags}]"))
                .output(Port::new("count", PortType::Json).doc("how many"))
                .params(json!({"type": "object", "properties": {
                    "tags": tags_param(),
                    "limit": {"type": "integer", "minimum": 1, "maximum": 5000, "default": 200, "title": "At most"}
                }}))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for SearchTags {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(
        &self,
        ctx: StepCtx<'_>,
        inputs: Inputs,
    ) -> std::result::Result<StepOutputs, StepError> {
        let tags = wanted_tags(&ctx, &inputs);
        if tags.is_empty() {
            return Err(
                StepError::permanent("which tags? (the tags input or the node's Tags)")
                    .with_kind("params"),
            );
        }
        let st = store_of(&ctx, "search.tags")?;
        let found = md::tagged(&st, &tags, ctx.params["limit"].as_i64().unwrap_or(200))
            .map_err(|e| StepError::transient(e.to_string()))?;
        let n = found["resources"].as_array().map_or(0, Vec::len);
        Ok(StepOutputs::default()
            .value("resources", found["resources"].clone())
            .value("count", json!(n)))
    }
}

// ------------------------------------------------------------------------------------------------ the routes

/// Files one call tags at once.
const MOST_FILES: usize = 5000;

pub const ROUTES: [&str; 7] = [
    "GET /api/resources/{id}/metadata",
    "PATCH /api/resources/{id}/metadata",
    "POST /api/resources/{id}/tags",
    "GET /api/tags",
    "GET /api/tags/resources",
    "GET /api/properties",
    "POST /api/tags/files",
];

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(answer(api, route, req))
}

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

/// The resource a route's `{id}` names: x12, or a recording's m5 (its resource, made when it has none yet).
pub fn resource_of(st: &Store, id: &str) -> Result<i64> {
    match Ref::parse(id)? {
        Ref::Media(mid) => model::for_media(st, mid),
        Ref::Resource(rid) => {
            if db::one(
                st,
                "SELECT 1 FROM resources WHERE id = ?",
                &[Py::Int(rid.into())],
            )?
            .is_none()
            {
                return Err(PyError::new("KeyError", format!("no resource x{rid}")));
            }
            Ok(rid)
        }
    }
}

fn body(req: &Request) -> Result<Value> {
    if req.body.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(&req.body).map_err(|e| value_error(format!("the body isn't JSON: {e}")))
}

/// Makes a change the person asked for, publishing each tag new to the resource; the metadata after.
pub fn change_by_user(api: &Api, st: &Store, rid: i64, change: &MetaChange) -> Result<Value> {
    let added = md::change(st, rid, change, "user")?;
    for a in &added {
        api.publish(&py_of_json(&a.event()));
    }
    let mut out = md::of(st, rid)?;
    out["resource"] = json!(format!("x{rid}"));
    out["added"] = json!(added.iter().map(|a| a.tag.clone()).collect::<Vec<_>>());
    Ok(out)
}

/// Many files tagged (or untagged) at once: which of them changed, so it can be undone, and which are gone.
fn tag_files(api: &Api, st: &Store, b: &Value) -> Result<Value> {
    let change = MetaChange {
        tag: tags_from(b.get("add")),
        untag: tags_from(b.get("remove")),
        ..MetaChange::default()
    };
    if change.is_empty() {
        return Err(value_error(
            "say which tags: {\"files\": [\"x12\", \"m5\"], \"add\": [...]} or {\"remove\": [...]}",
        ));
    }
    let files: Vec<&str> = b["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if files.is_empty() {
        return Err(value_error(
            "files: which files? (x12, or a recording's m5)",
        ));
    }
    if files.len() > MOST_FILES {
        return Err(value_error(format!("files: at most {MOST_FILES} at once")));
    }
    let (mut changed, mut gone) = (Vec::new(), Vec::new());
    for f in files {
        let rid = match resource_of(st, f) {
            Ok(r) => r,
            Err(e) if e.kind == "KeyError" => {
                gone.push(f);
                continue;
            }
            Err(e) => return Err(e),
        };
        let before = md::of(st, rid)?["tags"].clone();
        if change_by_user(api, st, rid, &change)?["tags"] != before {
            changed.push(f);
        }
    }
    Ok(json!({"changed": changed, "gone": gone}))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Reply> {
    let st = api.store()?;
    let v = match route {
        "GET /api/properties" => md::properties(
            &st,
            req.q("q").unwrap_or_default(),
            req.int_query("limit", 200)?,
        )?,
        "GET /api/tags" => md::all_tags(
            &st,
            req.q("q").unwrap_or_default(),
            req.int_query("limit", 200)?,
        )?,
        "GET /api/tags/resources" => {
            let tags: Vec<String> = req
                .query
                .iter()
                .filter(|(k, _)| k == "tag")
                .flat_map(|(_, v)| v.split(','))
                .map(str::to_string)
                .collect();
            md::tagged(&st, &tags, req.int_query("limit", 200)?)?
        }
        "GET /api/resources/{id}/metadata" => {
            let rid = resource_of(&st, req.param("id"))?;
            let mut v = md::of(&st, rid)?;
            v["resource"] = json!(format!("x{rid}"));
            v
        }
        "PATCH /api/resources/{id}/metadata" => {
            let rid = resource_of(&st, req.param("id"))?;
            let change: MetaChange = serde_json::from_value(body(req)?).map_err(|e| {
                value_error(format!(
                    "the body is {{\"set\": {{key: value}}, \"remove\": [keys], \"tag\": [tags], \"untag\": [tags]}}: {e}"
                ))
            })?;
            change_by_user(api, &st, rid, &change)?
        }
        "POST /api/resources/{id}/tags" => {
            let rid = resource_of(&st, req.param("id"))?;
            let b = body(req)?;
            let change = MetaChange {
                tag: tags_from(b.get("add")),
                untag: tags_from(b.get("remove")),
                ..MetaChange::default()
            };
            if change.is_empty() {
                return Err(value_error(
                    "say which tags: {\"add\": [...]} or {\"remove\": [...]}",
                ));
            }
            change_by_user(api, &st, rid, &change)?
        }
        "POST /api/tags/files" => tag_files(api, &st, &body(req)?)?,
        _ => return Err(PyError::new("LookupError", route.to_string())),
    };
    Ok(Reply::ok(py_of_json(&v)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_from_texts_lists_and_results() {
        assert_eq!(
            tags_from(Some(&json!("Invoice, 2026 ,invoice"))),
            ["invoice", "2026"]
        );
        assert_eq!(
            tags_from(Some(
                &json!(["Red", {"label": "navy blue", "share": 0.4}, {"x": 1}, 3])
            )),
            ["red", "navy blue"]
        );
        assert!(tags_from(None).is_empty());
    }
}
