//! The MCP tools, all read-only. The recordings' own tools are Ask's (rust/ask: searching the recordings by their
//! words, their meaning and the knowledge graph, reading and listing them), given by the app as
//! `RecordingTools`: the same tools, results and citations Ask's model has, not a second copy. Beside them, what
//! only the app's API answers (`AppApi`, the routes rust/reads serves): the collections, one person, the graph's
//! own answer to a question and a job's state, each answer cut down to what a model needs.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::ToolCallContext;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app_api::AppApi;

/// The tools that ask the app's API, as tools/list gives them (Ask's come beside them).
pub const API_TOOLS: [&str; 28] = [
    "list_collections",
    "get_day",
    "list_homes",
    "get_home",
    "list_kinds",
    "get_kind",
    "list_namespaces",
    "get_person",
    "get_dossier",
    "graph_ask",
    "job_status",
    "search_results",
    "resource_info",
    "read_document",
    "list_files",
    "list_languages",
    "search_faces",
    "search_pictures",
    "search_scenes",
    "similar_pictures",
    "nearby_pictures",
    "find_duplicates",
    "search_sounds",
    "video_frames",
    "mesh_status",
    "learning_status",
    "list_chats",
    "export_chat",
];

const INSTRUCTIONS: &str = "Fusion is an archive of recorded conversations, transcribed, with speakers named, \
collections and a knowledge graph of the people, places and things mentioned. Every tool only reads. Start with \
search_words (words, with filters like speaker:Ali year:2024), search_meaning (what's meant, in the recordings \
and in documents, emails and text read from pictures, once indexed) or graph_find and graph_walk (people, places, \
things and how they connect); open a recording with recording_info and read it with read_recording. Cite \
recordings as [#id @ hh:mm:ss] and files as [x12 p.3]. Beyond recordings, \
search_results finds what Fusion's nodes found in every file (labels, faces, text, facts; filters like \
node:image.ocr label:car confidence:>0.8), search_faces finds a person's face, search_pictures finds photos by what \
they show, search_scenes finds the shots of videos by words or like a picture, similar_pictures finds pictures and video moments like one (or its near-copies), nearby_pictures what was \
taken near it in time or place, find_duplicates the library's duplicates, search_sounds finds moments by how they \
sound (applause, rain, a dog barking), resource_info opens a file, read_document reads a document, an email or a \
web page page by page with the names it says, list_files lists files by kind and language (BCP-47 tags such as en, \
ur, ur-Latn; list_languages counts them), and learning_status says what Fusion \
learnt from the owner's corrections (its learning loops, each new model judged before it is used). \
list_chats and export_chat give the owner's Ask conversations (export_chat as OpenAI chat messages or Markdown). \
With several namespaces (Work, Home...; list_namespaces), the recordings' tools take namespace: an id or \"all\".";

/// The recordings' tools: Ask's, given by the app.
#[async_trait]
pub trait RecordingTools: Send + Sync {
    /// The tools now, in OpenAI's function shape (`{"type": "function", "function": {name, description,
    /// parameters}}`); which ones depends on what's indexed and what the graph holds.
    async fn specs(&self) -> Vec<Value>;
    /// A tool's answer: text for the model, with the places to cite; Err: why it failed.
    async fn call(&self, name: &str, args: &Value) -> Result<String, String>;
}

/// The tools: Ask's for the recordings, and the app's API for the rest.
#[derive(Clone)]
pub struct Tools {
    api: AppApi,
    version: String,
    recordings: Option<Arc<dyn RecordingTools>>,
    /// The recordings' tools as last listed (for `get_tool`, which can't wait for them).
    listed: Arc<Mutex<Vec<Tool>>>,
    tool_router: ToolRouter<Self>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ExportChatArgs {
    /// The conversations' numbers, as list_chats gives them (3, or 3,7,12), or "all".
    pub chats: String,
    /// "json" (the OpenAI chat messages shape, with the tool calls and their results), "jsonl" (one
    /// {"messages": [...]} row per conversation) or "md" (Markdown). The default is md.
    pub format: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PersonArgs {
    /// The person's name, as list_speakers gives it.
    pub name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct HomeArgs {
    /// The home's id, as list_homes gives it.
    pub id: i64,
}

/// The homes cut down to what a model needs: each one's id, kind, name, parent, status, whether it's archived or
/// due for a look, and how much is filed in it; plus how many things have no home yet.
pub fn homes_view(v: &Value) -> Value {
    let homes: Vec<Value> = list(&v["homes"])
        .iter()
        .map(|h| {
            json!({"id": h["id"], "kind": h["kind"], "name": h["name"], "parent_id": h["parent_id"],
                   "status": h["status"], "archived": h["archived"], "due": h["due"], "filed": h["filed"],
                   "aliases": h["aliases"]})
        })
        .collect();
    json!({"homes": homes, "needs_a_home": v["needs"], "due_for_a_look": v["due"]})
}

/// A home's page cut down: the home, where it sits, its homes, what's filed in it (name, kind, ref), the recordings
/// about it (cite [#id]) and the people heard in them.
pub fn home_view(v: &Value) -> Value {
    let h = &v["home"];
    let names = |k: &str, keys: &[&str]| -> Vec<Value> {
        list(&v[k])
            .iter()
            .map(|x| {
                let mut o = serde_json::Map::new();
                for key in keys {
                    o.insert((*key).to_string(), x[*key].clone());
                }
                Value::Object(o)
            })
            .collect()
    };
    json!({
        "home": {"id": h["id"], "kind": h["kind"], "name": h["name"], "status": h["status"],
                 "archived": h["archived"], "due": h["due"], "note": h["note"], "aliases": h["aliases"]},
        "inside": names("path", &["id", "kind", "name"]),
        "homes": names("children", &["id", "kind", "name", "filed"]),
        "filed": names("filed", &["target", "name", "kind", "detail", "home"]),
        "recordings": names("recordings", &["id", "name", "mentions"]),
        "people": names("people", &["name", "recordings"]),
    })
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DayArgs {
    /// The day, YYYY-MM-DD (like 2026-12-13), in the owner's time zone; today when left out.
    pub date: Option<String>,
}

/// A day cut down: its recordings (cite [#id]) and files with the home each is filed in, the people heard that day,
/// what was filed and the notes written, and the nearest days before and after with something in them.
pub fn day_view(v: &Value) -> Value {
    let pick = |k: &str, keys: &[&str]| -> Vec<Value> {
        list(&v[k])
            .iter()
            .map(|x| {
                let mut o = serde_json::Map::new();
                for key in keys {
                    if !x[*key].is_null() {
                        o.insert((*key).to_string(), x[*key].clone());
                    }
                }
                if let Some(h) = x["home"]["name"].as_str() {
                    o.insert("home".to_string(), json!(h));
                }
                Value::Object(o)
            })
            .collect()
    };
    let day_of = |k: &str| v[k].as_f64().map(|t| t as i64);
    json!({
        "from": day_of("from"), "to": day_of("to"),
        "recordings": pick("recordings", &["target", "name", "detail", "t", "duration"]),
        "files": pick("files", &["target", "name", "detail", "t"]),
        "people": pick("people", &["target", "name", "mentions", "recordings"]),
        "filed": pick("filed", &["target", "name", "detail", "by"]),
        "notes": pick("notes", &["target", "name", "text", "at"]),
        "day_before": day_of("prev"), "day_after": day_of("next"),
    })
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct KindArgs {
    /// The thing: e<id> for a topic, place or thing of the graph, v<id> for a person who speaks, t<id> a topic,
    /// d<id> a dataset, c<id> a collection, m<id> a recording, x<id> a file.
    pub target: String,
}

/// The kinds cut down: each kind's id, name, parent, graph types and how many things are of it; each relation with
/// the kinds it goes from and to and how many links it has; how many graph things have no kind yet.
pub fn kinds_view(v: &Value) -> Value {
    let kinds: Vec<Value> = list(&v["classes"])
        .iter()
        .filter(|k| k["state"] != "rejected")
        .map(|k| {
            json!({"id": k["id"], "name": k["name"], "parent_id": k["parent_id"], "definition": k["definition"],
                   "graph_types": k["graph_types"], "things": k["things"]})
        })
        .collect();
    let relations: Vec<Value> = list(&v["relations"])
        .iter()
        .filter(|r| r["state"] != "rejected")
        .map(|r| {
            json!({"name": r["name"], "from": r["domain"], "to": r["range"], "definition": r["definition"],
                   "links": r["links"]})
        })
        .collect();
    json!({"kinds": kinds, "relations": relations, "needs_a_kind": v["needs"]})
}

/// A thing's kind (with the kinds above it) and its typed links both ways, cut down.
pub fn kind_view(of: &Value, links: &Value) -> Value {
    let side = |k: &str| -> Vec<Value> {
        list(&links[k])
            .iter()
            .map(|l| json!({"relation": l["relation"], "target": l["other"], "name": l["thing"]["name"]}))
            .collect()
    };
    json!({
        "thing": {"target": of["target"], "name": of["thing"]["name"], "kind": of["thing"]["kind"]},
        "is_a": of["kind"]["path"],
        "how": of["how"],
        "links_out": side("out"),
        "links_in": side("in"),
    })
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DossierArgs {
    /// The thing of the graph: e<id> for a topic, place or thing, v<id> for a person who speaks (graph_find and
    /// graph_walk give them as node).
    pub node: String,
    /// Which page of its sources and quotes (10 each): 1 unless given.
    pub page: Option<u32>,
}

/// A topic's or person's page cut down to what a model needs: what it is, what's said about it, its connections by
/// kind, where it comes up (with mention counts) and a page of quotes, each citable.
pub fn dossier_view(v: &Value) -> Value {
    let connections: Vec<Value> = list(&v["connections"])
        .iter()
        .take(40)
        .map(|c| {
            let items: Vec<Value> = list(&c["items"])
                .iter()
                .filter(|x| !x["hidden"].as_bool().unwrap_or(false))
                .take(15)
                .map(|x| json!({"node": x["node"], "name": x["name"], "type": x["type"], "description": x["description"]}))
                .collect();
            json!({"link": c["type"], "reversed": c["reversed"], "count": c["n"], "with": items})
        })
        .collect();
    let sources: Vec<Value> = list(&v["sources"]["items"])
        .iter()
        .map(|x| {
            json!({"recording": x["media_id"], "file": x["resource_id"], "title": x["title"], "kind": x["kind"],
                   "date": date(&x["dated"]), "mentions": x["mentions"]})
        })
        .collect();
    let quotes: Vec<Value> = list(&v["quotes"]["items"])
        .iter()
        .map(|q| {
            let line = if q["line"].is_string() { &q["line"] } else { &q["quote"] };
            json!({"text": line, "said_by": q["said_by"], "recording": q["media_id"], "title": q["title"],
                   "date": date(&q["dated"]), "t": q["t"], "found_by": q["origin"]})
        })
        .collect();
    let said: Vec<Value> = list(&v["said"])
        .iter()
        .take(30)
        .map(|x| x["text"].clone())
        .collect();
    json!({
        "node": v["node"], "name": v["name"], "type": v["type"],
        "also_called": list(&v["aliases"]).iter().map(|a| a["alias"].clone()).collect::<Vec<_>>(),
        "counts": {"connections": v["counts"]["connections"], "sources": v["counts"]["sources"],
                   "quotes": v["counts"]["quotes"], "first": date(&v["counts"]["first"]), "last": date(&v["counts"]["last"])},
        "said_about_it": said, "connections": connections,
        "sources": {"total": v["sources"]["total"], "page": v["sources"]["page"], "items": sources},
        "quotes": {"total": v["quotes"]["total"], "page": v["quotes"]["page"], "items": quotes},
        "said_most_by": v["said_by"],
        "people": list(&v["people"]).iter().map(|p| json!({"node": p["node"], "name": p["name"], "how": p["roles"]})).collect::<Vec<_>>(),
        "places": list(&v["places"]).iter().map(|p| json!({"node": p["node"], "name": p["name"], "how": p["roles"]})).collect::<Vec<_>>(),
    })
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AskArgs {
    /// The question, in plain words.
    pub question: String,
    /// What to look in: all (the default), recording, collection or person.
    pub scope: Option<String>,
    /// The recording's id, the collection's name or id, or the person's name, for that scope.
    pub scope_ref: Option<String>,
    /// How to answer: auto (the default), passages, local, global or drift.
    pub mode: Option<String>,
    /// How long to wait for the answer: 120 seconds unless given, at most 600. A longer one goes on: job_status.
    pub wait_seconds: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct FramesArgs {
    /// A video recording's id (as search_words or recording_info give it): its keyframes in time order.
    pub recording: Option<String>,
    /// Or a person's name (as list_speakers gives it): frames from every video taken while they were speaking.
    pub person: Option<String>,
    /// How many frames: 50 unless given, at most 200.
    pub limit: Option<u32>,
    /// Frames to skip (paging).
    pub offset: Option<u32>,
}

/// Frames cut down to what a model needs: when, who was speaking and what they said, the picture's link.
pub fn frames_view(v: &Value) -> Value {
    let frames: Vec<Value> = list(&v["frames"])
        .iter()
        .map(|f| {
            let mut o = json!({"t": f["t0"], "person": f["person"], "speaker": f["speaker"], "said": f["line"],
                               "on_screen": f["text"], "image": f["url"]});
            if !f["recording"].is_null() {
                o["recording"] = f["recording"].clone();
                o["recording_name"] = f["recording_name"].clone();
            }
            o
        })
        .collect();
    json!({"frames": frames, "total": v["total"], "person": v["person"]})
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct JobArgs {
    /// The job's id (graph_ask gives it when the answer takes longer than it waited).
    pub job: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ResultsArgs {
    /// Words and filters: node:<step kind> (image.ocr), label:<what was found>, confidence:>0.8, kind:<faces,
    /// detections, ocr, facts...>, role:<extract, derive...>, is:<image, video, document...>. Quote values with spaces.
    pub query: String,
    /// Only this resource's results (x12 for a file, m5 for a recording).
    pub resource: Option<String>,
    /// How many results: 50 unless given, at most 500.
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ResourceArgs {
    /// The resource: x12 for a file, m5 for a recording (search_results gives them as ref).
    pub resource: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReadDocumentArgs {
    /// The file: x12 (search_meaning, search_results and list_files give it).
    pub resource: String,
    /// Where to start: the first piece of text to give (0, the default, is the beginning; the answer says where the
    /// next part starts).
    pub offset: Option<i64>,
    /// Pieces of text at most (default 200).
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListFilesArgs {
    /// Kinds, comma-separated: audio, video, image, document, email, webpage, archive, other (default all).
    pub kind: Option<String>,
    /// Languages, comma-separated BCP-47 tags: en, ur (takes ur-Latn too), fr (default all).
    pub language: Option<String>,
    /// How many (default 50, at most 200).
    pub limit: Option<i64>,
    /// Where the next page starts (the previous answer's next).
    pub after: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct FacesArgs {
    /// The person's name, as faces were labelled with it.
    pub name: String,
    /// Only faces at least this sure (0..1); every face otherwise, the unsure ones marked below.
    pub min_confidence: Option<f64>,
    /// How many: 50 unless given, at most 500.
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PicturesArgs {
    /// What the picture shows, in words ("a beach at sunset", "a whiteboard with a diagram").
    pub query: String,
    /// How many: 20 unless given, at most 200.
    pub limit: Option<u32>,
    /// Also find where the words are in each of the closest 12 (boxes, OWLv2 on this computer: about a second a
    /// picture, its model downloads once). Off unless asked.
    pub show_where: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SoundsArgs {
    /// What it sounds like, in words ("applause", "rain on a window", "a dog barking").
    pub query: String,
    /// How many: 20 unless given, at most 200.
    pub limit: Option<u32>,
}

/// Sound search (/api/sounds/search), cut down: each recording's ref, title, closest moment and how close.
pub fn sounds_view(v: &Value) -> Value {
    let sounds: Vec<Value> = list(&v["sounds"])
        .iter()
        .map(|p| {
            let mut o = json!({"ref": p["resource"], "title": p["title"], "t0": p["t0"], "t1": p["t1"],
                               "similarity": p["similarity"]});
            // a recording with media: cite it as [#id @ hh:mm:ss]
            if p["media_id"].is_i64() {
                o["recording"] = p["media_id"].clone();
            }
            o
        })
        .collect();
    json!({"query": v["q"], "sounds": sounds})
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ScenesArgs {
    /// What happens in the shot, in words ("a dog running on a beach", "slides with a chart"). Or give resource.
    pub query: Option<String>,
    /// Shots like this picture or video frame instead: its ref (x12).
    pub resource: Option<String>,
    /// With resource: a video frame's key (t=000012.500).
    pub key: Option<String>,
    /// How many: 20 unless given, at most 200.
    pub limit: Option<u32>,
}

/// A scene search (/api/scenes/search), cut down to what a model needs: the video, the shot, when, how close, and
/// what was found about it.
pub fn scenes_view(v: &Value) -> Value {
    let scenes: Vec<Value> = list(&v["scenes"])
        .iter()
        .map(|s| {
            let mut o = json!({"ref": s["resource"], "title": s["title"], "shot": s["shot"], "start": s["start"],
                               "end": s["end"], "similarity": s["similarity"]});
            if let Some(c) = s["caption"].as_str() {
                o["caption"] = json!(c);
            }
            let labels: Vec<Value> = list(&s["labels"]).iter().map(|l| l["label"].clone()).collect();
            if !labels.is_empty() {
                o["labels"] = json!(labels);
            }
            o
        })
        .collect();
    json!({"query": v["q"], "scenes": scenes, "indexed": v["indexed"]})
}

/// The mesh (/api/mesh), cut down to what a model needs: on or off, where devices reach this machine, and each
/// device (no certificates, keys or QR codes).
/// The learning loops cut down: each loop's model in use and its held-out score, corrections so far and new, its
/// settings, what comes next, and its last runs (state, scores, gain, note).
pub fn learning_view(v: &Value, runs: &[Value]) -> Value {
    let run_view = |r: &Value| {
        json!({"id": r["id"], "state": r["state"], "why": r["why"], "corrections": r["corrections"], "new": r["new"],
               "dataset": r["dataset"], "version": r["version"], "candidate": r["candidate"], "current": r["current"],
               "base_score": r["base_score"], "current_score": r["current_score"],
               "candidate_score": r["candidate_score"], "gain": r["gain"], "note": r["note"], "started": r["started"]})
    };
    let loops: Vec<Value> = list(&v["loops"])
        .iter()
        .map(|l| {
            let mine: Vec<Value> = runs
                .iter()
                .filter(|r| r["kind"] == l["kind"])
                .map(run_view)
                .collect();
            json!({"kind": l["kind"], "in_use": l["in_use"], "in_use_score": l["in_use_score"],
                   "corrections": l["corrections"], "new": l["new"], "settings": l["settings"], "next": l["next"],
                   "waiting_run": l["waiting"], "can_roll_back": l["can_roll_back"],
                   "last": l["last"].as_object().map(|_| run_view(&l["last"])), "runs": mine})
        })
        .collect();
    json!({"loops": loops, "elsewhere": v["elsewhere"]})
}

pub fn mesh_view(v: &Value) -> Value {
    let devices: Vec<Value> = list(&v["devices"])
        .iter()
        .map(|d| {
            json!({"id": d["id"], "name": d["name"], "kind": d["kind"], "address": d["address"],
                   "revoked": !d["revoked"].is_null(), "expired": d["expired"], "days_left": d["days_left"]})
        })
        .collect();
    json!({"enabled": v["enabled"], "network": v["network"], "port": v["port"], "ca": v["ca"]["name"],
           "reach": v["lighthouses"], "devices": devices, "tunnel": v["tunnel"]})
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SimilarArgs {
    /// The picture or video, by its ref (x12).
    pub resource: String,
    /// A video's keyframe (t=000012.345, from video_frames): like that moment; else like the picture (or any of the
    /// video's keyframes).
    pub key: Option<String>,
    /// looks: like it in what it shows (CLIP, the default). copies: near-copies of it (resized, recompressed, edited).
    pub by: Option<String>,
    /// How many: 20 unless given, at most 200.
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct NearbyArgs {
    /// The picture or video, by its ref (x12).
    pub resource: String,
    /// A video's keyframe (t=000012.345): also the frames before and after it.
    pub key: Option<String>,
    /// Taken within this many hours of it: 3 unless given.
    pub hours: Option<f64>,
    /// Or within this many km of where it was taken: 0.5 unless given.
    pub km: Option<f64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DuplicatesArgs {
    /// Only groups with a file of this kind: image, video, audio, document... (all unless given).
    pub kind: Option<String>,
    /// How many groups: 50 unless given, at most 500.
    pub limit: Option<u32>,
}

/// Duplicate groups (/api/library/duplicates), cut down: how they're alike and each file's ref, title and size.
pub fn duplicates_view(v: &Value) -> Value {
    let groups: Vec<Value> = list(&v["groups"])
        .iter()
        .map(|g| {
            let files: Vec<Value> = list(&g["items"])
                .iter()
                .map(|i| json!({"ref": i["resource"], "title": i["title"], "name": i["name"], "kind": i["kind"],
                                "size": i["size"]}))
                .collect();
            json!({"how": g["how"], "detail": g["detail"], "files": files})
        })
        .collect();
    json!({"groups": groups, "counts": v["counts"]})
}

/// A picture search (/api/pictures/search), cut down to what a model needs: the file, its title, how close, and for a
/// video the keyframe's time.
pub fn pictures_view(v: &Value) -> Value {
    let pictures: Vec<Value> = list(&v["pictures"])
        .iter()
        .map(|p| {
            let mut o =
                json!({"ref": p["resource"], "title": p["title"], "similarity": p["similarity"]});
            // a video is found at a keyframe: its time, to cite it as [x12 @ mm:ss]
            if let Some(t) = p["t"].as_f64() {
                o["kind"] = p["kind"].clone();
                o["t"] = json!(t);
            }
            // show_where: where the words are, boxes as fractions [x, y, w, h] of the picture
            if let Some(f) = p.get("found").filter(|f| f.is_array()) {
                o["found"] = f.clone();
            }
            o
        })
        .collect();
    let mut out = json!({"query": v["q"], "pictures": pictures});
    if let Some(e) = v.get("boxes_error").filter(|e| e.is_string()) {
        out["boxes_error"] = e.clone();
    }
    out
}

/// A results page (/api/resources/results), cut down to what a model needs.
pub fn results_view(v: &Value) -> Value {
    let hits: Vec<Value> = list(&v["hits"])
        .iter()
        .map(|h| {
            let mut o = serde_json::Map::new();
            for k in [
                "ref",
                "name",
                "title",
                "node",
                "role",
                "kind",
                "label",
                "confidence",
                "below",
                "t0",
                "t1",
                "page",
                "box",
                "snippet",
                "data",
            ] {
                if !h[k].is_null() {
                    o.insert(k.into(), h[k].clone());
                }
            }
            Value::Object(o)
        })
        .collect();
    json!({"results": hits, "more": v["more"], "threshold": v["threshold"]})
}

fn quoted(s: &str) -> String {
    if s.contains(char::is_whitespace) {
        format!("\"{}\"", s.replace('"', ""))
    } else {
        s.to_string()
    }
}

fn failed(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message.into())])
}

fn answer(result: Result<Value, String>) -> Result<CallToolResult, ErrorData> {
    Ok(match result {
        Ok(v) => CallToolResult::structured(v),
        Err(e) => failed(e),
    })
}

/// An epoch time as ISO 8601 in UTC (null when there's none).
pub fn date(v: &Value) -> Value {
    v.as_f64()
        .and_then(|t| chrono::DateTime::from_timestamp(t.floor() as i64, 0))
        .map_or(Value::Null, |d| {
            Value::String(d.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        })
}

fn capped(n: Option<u32>, default: u32, most: u32) -> u32 {
    n.unwrap_or(default).clamp(1, most)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

/// An Ask tool as an MCP tool (read-only, about the archive only).
pub fn from_spec(spec: &Value) -> Option<Tool> {
    let f = &spec["function"];
    let name = f["name"].as_str()?.to_string();
    let mut schema = f["parameters"].as_object().cloned().unwrap_or_default();
    schema.entry("type").or_insert_with(|| json!("object"));
    let mut tool = Tool::new(
        name,
        f["description"].as_str().unwrap_or_default().to_string(),
        Arc::new(schema),
    );
    tool.annotations = Some(ToolAnnotations::new().read_only(true).open_world(false));
    Some(tool)
}

/// The person's view (/api/people/{name}), cut down.
pub fn person_view(v: &Value) -> Value {
    let recordings: Vec<Value> = list(&v["recordings"])
        .iter()
        .take(100)
        .map(|r| {
            json!({"id": r["id"], "name": r["name"], "date": date(&r["dated"]),
                   "minutes_speaking": (r["seconds"].as_f64().unwrap_or(0.0) / 6.0).round() / 10.0,
                   "lines": r["lines"]})
        })
        .collect();
    let mut stats = v["stats"].clone();
    if let Some(s) = stats.as_object_mut() {
        for k in ["first", "last"] {
            let d = date(&s.get(k).cloned().unwrap_or(Value::Null));
            s.insert(k.into(), d);
        }
    }
    json!({"name": v["voice"]["name"], "stats": stats, "speaks_with": v["together"],
           "by_month": v["by_month"], "recordings": recordings})
}

/// The collections (/api/collections), cut down.
pub fn collections_view(v: &Value) -> Value {
    let items: Vec<Value> = list(v)
        .iter()
        .map(|c| {
            json!({
                "id": c["id"],
                "name": c["name"],
                "description": c["description"],
                "rule": c["text"],
                "recordings": c["members"],
                "hours": (c["seconds"].as_f64().unwrap_or(0.0) / 360.0).round() / 10.0,
                "first": date(&c["first"]),
                "last": date(&c["last"]),
            })
        })
        .collect();
    json!({"collections": items})
}

/// The namespaces, cut down for a model: id, name, recordings, open.
pub fn namespaces_view(v: &Value) -> Value {
    let items: Vec<Value> = list(&v["spaces"])
        .iter()
        .map(|s| {
            json!({
                "id": s["id"],
                "name": s["name"],
                "recordings": s["recordings"],
                "open": s["open"],
            })
        })
        .collect();
    json!({"open": v["open"], "namespaces": items})
}

#[tool_router]
impl Tools {
    pub fn new(api: AppApi, version: &str, recordings: Option<Arc<dyn RecordingTools>>) -> Tools {
        Tools {
            api,
            version: version.to_string(),
            recordings,
            listed: Arc::default(),
            tool_router: Self::tool_router(),
        }
    }

    #[tool(
        description = "The collections (sets of recordings, by hand or by a rule): id, name, description, the rule, \
                       how many recordings and the dates they span.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_collections(&self) -> Result<CallToolResult, ErrorData> {
        answer(
            self.api
                .get(&["api", "collections"], &[])
                .await
                .map(|v| collections_view(&v)),
        )
    }

    #[tool(
        description = "The owner's homes: where things belong for them, the PARA way. Each is a project (with a \
                       status, and a look every few days), an area of life or work, or a resource; homes nest. Gives \
                       each one's id, kind, name, parent, how many things are filed in it, whether it's archived or \
                       due for a look, and how many topics, people, datasets and collections have no home yet. Open \
                       one with get_home. Filing is for the owner (Homes page, /api/homes).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_homes(&self) -> Result<CallToolResult, ErrorData> {
        answer(
            self.api
                .get(&["api", "homes"], &[])
                .await
                .map(|v| homes_view(&v)),
        )
    }

    #[tool(
        description = "One home (a project, area or resource, from list_homes) as its page shows it: where it sits, \
                       its own homes, what's filed in it (topics as e<id>/t<id>, people v<id>, datasets d<id>, \
                       collections c<id>; open topics with get_dossier), the recordings about it (they mention its \
                       topics, with how many mentions; cite [#id]) and the people heard in them.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_home(
        &self,
        Parameters(a): Parameters<HomeArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let id = a.id.to_string();
        answer(
            self.api
                .get(&["api", "homes", &id], &[])
                .await
                .map(|v| home_view(&v)),
        )
    }

    #[tool(
        description = "One day of the owner's archive, put together by date: the recordings made that day (target \
                       m<id>; cite [#id]) and the files from it (x<id>: documents, emails, pictures), each with the \
                       home it's filed in; the people heard in that day's recordings; what was filed in a home that \
                       day; and the notes written. day_before and day_after are the nearest times (seconds since \
                       1970) with something in them, to walk the days.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_day(
        &self,
        Parameters(a): Parameters<DayArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let q: Vec<(String, String)> = a
            .date
            .filter(|d| !d.trim().is_empty())
            .map(|d| vec![("date".to_string(), d.trim().to_string())])
            .unwrap_or_default();
        answer(
            self.api
                .get(&["api", "day"], &q)
                .await
                .map(|v| day_view(&v)),
        )
    }

    #[tool(
        description = "The kinds of things in the owner's graph (its ontology): Person, Organisation, Place, Event, \
                       Project and the owner's own, nested (a Company is an Organisation), each with how many things \
                       are of it; the typed relations between kinds (works_on: Person to Project, located_in: to a \
                       Place) with how many links each has; and how many graph things have no kind yet. Look at one \
                       thing's kind and links with get_kind. Giving kinds is for the owner (Kinds page, /api/kinds).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_kinds(&self) -> Result<CallToolResult, ErrorData> {
        answer(
            self.api
                .get(&["api", "kinds"], &[])
                .await
                .map(|v| kinds_view(&v)),
        )
    }

    #[tool(
        description = "What one thing is and how it links to others: its kind with the kinds above it (is_a, \
                       broadest first; empty: no kind yet), whether the owner picked it or it follows the graph type \
                       (how), and its typed links both ways (works_on, member_of, located_in...) with the other \
                       thing's target and name. Things are e<id>, v<id> and the like, as graph_find gives them.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_kind(
        &self,
        Parameters(a): Parameters<KindArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let q = vec![("target".to_string(), a.target.clone())];
        let of = match self.api.get(&["api", "kinds", "of"], &q).await {
            Ok(v) => v,
            Err(e) => return answer(Err(e)),
        };
        answer(
            self.api
                .get(&["api", "kinds", "links"], &q)
                .await
                .map(|l| kind_view(&of, &l)),
        )
    }

    #[tool(
        description = "The namespaces: separate spaces in this Fusion, such as Work and Home, each with its own \
                       recordings, files, people and settings. Gives each one's id, name, how many recordings it \
                       holds and which is open. The search and read tools search the open one; give them \
                       namespace: an id to search another, or \"all\" for every one. A recording in another \
                       namespace is cited [#work/42 @ hh:mm:ss]. Switching is for the owner.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_namespaces(&self) -> Result<CallToolResult, ErrorData> {
        answer(
            self.api
                .get(&["api", "namespaces"], &[])
                .await
                .map(|v| namespaces_view(&v)),
        )
    }

    #[tool(
        description = "One person (a named voice): how much they speak, who they speak with, by month, and their \
                       recordings.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_person(
        &self,
        Parameters(a): Parameters<PersonArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        answer(
            self.api
                .get(&["api", "people", a.name.trim()], &[])
                .await
                .map(|v| person_view(&v)),
        )
    }

    #[tool(
        description = "A topic, person, place or thing of the knowledge graph as its page shows it: what it is, \
                       other names, its people (who says it, who it's connected to, who a person talks with) and places, \
                       what's said about it, its connections grouped by kind, where it comes up \
                       (recordings and documents, with how many mentions each) and a page of its quotes (who said \
                       it, when, and how it was found). Give node as graph_find or graph_walk give it (e12, v3). \
                       Cite a quote as [#recording @ hh:mm:ss].",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_dossier(
        &self,
        Parameters(a): Parameters<DossierArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let page = a.page.unwrap_or(1).max(1).to_string();
        answer(
            self.api
                .get(
                    &["api", "graph", "node", a.node.trim(), "dossier"],
                    &[("page".into(), page.clone()), ("qpage".into(), page)],
                )
                .await
                .map(|v| dossier_view(&v)),
        )
    }

    #[tool(
        description = "Fusion's learning loops (faces, voices, pictures): the owner's corrections (Same or not? \
                       answers) frozen in dataset versions, small adapters trained on them, each judged against \
                       the model in use on held-out answers (AUC, 0.5 chance to 1 perfect) and used only when \
                       better. Gives each loop's model in use and its score, corrections so far and new, what comes \
                       next, and its recent runs with their scores and what was decided. Running, switching and \
                       rolling back are for the owner (the Learning page, /api/learning).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn learning_status(&self) -> Result<CallToolResult, ErrorData> {
        let overview = match self.api.get(&["api", "learning"], &[]).await {
            Ok(v) => v,
            Err(e) => return answer(Err(e)),
        };
        let mut runs = Vec::new();
        for l in list(&overview["loops"]) {
            let Some(kind) = l["kind"].as_str() else {
                continue;
            };
            if let Ok(v) = self
                .api
                .get(&["api", "learning", kind], &[("limit".into(), "10".into())])
                .await
            {
                for r in list(&v["runs"]) {
                    runs.push(r.clone());
                }
            }
        }
        answer(Ok(learning_view(&overview, &runs)))
    }

    #[tool(
        description = "The owner's Ask conversations (questions asked in Fusion's Ask page), newest first: each \
                       one's number, title, when it was last added to and how many questions it has. Export one \
                       with export_chat.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_chats(&self) -> Result<CallToolResult, ErrorData> {
        answer(self.api.get(&["api", "ask", "chats"], &[]).await.map(|v| {
            let chats: Vec<Value> = list(&v)
                .iter()
                .take(300)
                .map(|c| {
                    json!({"id": c["id"], "title": c["title"],
                        "updated": date(&c["updated"]), "questions": c["questions"]})
                })
                .collect();
            json!({"chats": chats, "more": list(&v).len() > 300})
        }))
    }

    #[tool(
        description = "Ask conversations exported as text: json is the OpenAI chat messages shape (system, user, \
                       assistant with tool_calls, tool results) with Fusion's facts in metadata; jsonl is one \
                       {\"messages\": [...]} row per conversation, ready as a fine-tuning dataset; md is Markdown \
                       with each question, its steps, the answer, its sources and any report. Several \
                       conversations come back together.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn export_chat(
        &self,
        Parameters(a): Parameters<ExportChatArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let format = a.format.unwrap_or_else(|| "md".into());
        if !matches!(format.as_str(), "json" | "jsonl" | "md" | "markdown") {
            return Ok(failed(
                "format is json, jsonl or md (HTML and PDF are files: the Ask page or `fusion chats export` make them)",
            ));
        }
        match self
            .api
            .get(
                &["api", "ask", "export"],
                &[
                    ("chats".into(), a.chats.trim().to_string()),
                    ("format".into(), format),
                    ("combine".into(), "1".into()),
                    ("inline".into(), "1".into()),
                ],
            )
            .await
        {
            Ok(v) => Ok(CallToolResult::success(vec![ContentBlock::text(
                v["text"].as_str().unwrap_or_default().to_string(),
            )])),
            Err(e) => Ok(failed(e)),
        }
    }

    #[tool(
        description = "Fusion's mesh (a Nebula-compatible private network it is the certificate authority for): \
                       whether it's on, where devices reach this machine, and each phone, laptop and Fusion machine \
                       in it with its mesh address and whether it's revoked or expired. Changing it is for the \
                       owner (Settings > Mesh, `fusion mesh`, /api/mesh).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn mesh_status(&self) -> Result<CallToolResult, ErrorData> {
        answer(
            self.api
                .get(&["api", "mesh"], &[])
                .await
                .map(|v| mesh_view(&v)),
        )
    }

    #[tool(
        description = "What was on screen: a video's keyframes (a meeting, a screen recording) in time order, or a \
                       person's frames across videos, each with who was speaking then and what they said, the text \
                       read on screen (on_screen), and a link to the picture. Give recording or person.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn video_frames(
        &self,
        Parameters(a): Parameters<FramesArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let mut q = vec![
            ("limit".to_string(), capped(a.limit, 50, 200).to_string()),
            ("offset".to_string(), a.offset.unwrap_or(0).to_string()),
        ];
        let got = match (
            a.recording.as_deref().map(str::trim),
            a.person.as_deref().map(str::trim),
        ) {
            (Some(r), _) if !r.is_empty() => {
                let id = r.trim_start_matches(['#', 'm']);
                if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
                    return Ok(failed("recording: a recording's id, like 12"));
                }
                let r = format!("m{id}");
                self.api.get(&["api", "resources", &r, "frames"], &q).await
            }
            (_, Some(p)) if !p.is_empty() => {
                q.push(("person".to_string(), p.to_string()));
                self.api.get(&["api", "resources", "frames"], &q).await
            }
            _ => return Ok(failed("give recording (an id) or person (a name)")),
        };
        answer(got.map(|v| frames_view(&v)))
    }

    #[tool(
        description = "Ask the knowledge graph a question: Fusion reads the graph and the recordings and answers \
                       with citations. Uses the AI model set in Fusion (Settings > AI). Can take a minute or more.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn graph_ask(
        &self,
        Parameters(a): Parameters<AskArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        if a.question.trim().is_empty() {
            return Ok(failed("what's the question? (question)"));
        }
        let scope = match a.scope.as_deref().map(str::trim).unwrap_or("all") {
            "" | "all" => "all",
            "recording" | "file" => "file",
            "collection" => "collection",
            "person" | "voice" => "person",
            other => {
                return Ok(failed(format!(
                    "scope {other:?}: all, recording, collection or person"
                )));
            }
        };
        let mut body = json!({"question": a.question, "scope": scope, "mode": a.mode.as_deref().unwrap_or("auto")});
        if scope != "all" {
            let Some(r) = a
                .scope_ref
                .as_deref()
                .map(str::trim)
                .filter(|r| !r.is_empty())
            else {
                return Ok(failed(format!("which one? (scope_ref, for scope {scope})")));
            };
            body["ref"] = if scope == "file" {
                r.parse::<i64>().map_or(json!(r), |n| json!(n))
            } else {
                json!(r)
            };
        }
        let started = match self.api.post(&["api", "graph", "ask"], &body).await {
            Ok(v) => v,
            Err(e) => return Ok(failed(e)),
        };
        let Some(job) = started["job"].as_str().map(str::to_string) else {
            return Ok(failed("Fusion didn't start the question"));
        };
        let wait = Duration::from_secs(u64::from(capped(a.wait_seconds, 120, 600)));
        answer(self.wait_for(&job, wait).await)
    }

    #[tool(
        description = "A background job's state (running, done, failed, cancelled) and, once done, its result: \
                       for a graph_ask that took longer than it waited.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn job_status(
        &self,
        Parameters(a): Parameters<JobArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        answer(self.wait_for(a.job.trim(), Duration::ZERO).await)
    }

    #[tool(
        description = "Search what Fusion's nodes found in every file and recording: labels, objects, faces, text \
                       they read and facts, below the display threshold too. Words and filters such as \
                       node:image.ocr label:car confidence:>0.8 kind:faces is:image. Each result names its \
                       resource (ref), the node, the label, its confidence and where (seconds, page, box).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn search_results(
        &self,
        Parameters(a): Parameters<ResultsArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        answer(self.results(a.query, a.resource, a.limit).await)
    }

    #[tool(
        description = "One file or recording (x12, m5): what Fusion curated about it (title, kind, dates, size, \
                       author, place), its facts by source, what was derived from it, its parts and collections.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn resource_info(
        &self,
        Parameters(a): Parameters<ResourceArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let r = a.resource.trim();
        if r.is_empty() {
            return Ok(failed("which resource? (resource: x12 or m5)"));
        }
        answer(self.api.get(&["api", "resources", r], &[]).await)
    }

    #[tool(
        description = "Read a document, an email or a web page (x12) as Fusion read it: its title, kind, language \
                       (BCP-47 tag and name) and translations, its text piece by piece in page order (each with its \
                       page, and the names found in it marked by character offsets), and every name it says (people, \
                       places, organisations), most said first. Cite it as [x12 p.3].",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn read_document(
        &self,
        Parameters(a): Parameters<ReadDocumentArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let r = a.resource.trim();
        if r.is_empty() {
            return Ok(failed("which document? (resource: x12)"));
        }
        let q = vec![
            (
                "offset".to_string(),
                a.offset.unwrap_or(0).max(0).to_string(),
            ),
            (
                "limit".to_string(),
                a.limit.unwrap_or(200).clamp(1, 2000).to_string(),
            ),
        ];
        answer(self.api.get(&["api", "resources", r, "reader"], &q).await)
    }

    #[tool(
        description = "List files and recordings, newest first, by kind (document, email, webpage, image, video, \
                       audio...) and language (BCP-47 tags: en, ur, ur-Latn for Urdu in Latin letters, fr; ur also \
                       takes ur-Latn). Each has its ref (x12 or m5), name, title, date, language and translations.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_files(
        &self,
        Parameters(a): Parameters<ListFilesArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let mut q = vec![(
            "limit".to_string(),
            a.limit.unwrap_or(50).clamp(1, 200).to_string(),
        )];
        for (k, v) in [
            ("kind", a.kind),
            ("language", a.language),
            ("after", a.after),
        ] {
            if let Some(v) = v.filter(|v| !v.trim().is_empty()) {
                q.push((k.to_string(), v.trim().to_string()));
            }
        }
        answer(self.api.get(&["api", "resources"], &q).await)
    }

    #[tool(
        description = "The languages in the archive (BCP-47 tags and names), each with how many files and \
                       recordings are in it and how many are translated into it; and how many files' languages \
                       aren't known yet.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_languages(&self) -> Result<CallToolResult, ErrorData> {
        answer(self.api.get(&["api", "languages"], &[]).await)
    }

    #[tool(
        description = "Find a person's face in the photos, videos and frames Fusion has looked at: the faces \
                       labelled with their name, most certain first, with the file, time and box.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn search_faces(
        &self,
        Parameters(a): Parameters<FacesArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let name = a.name.trim();
        if name.is_empty() {
            return Ok(failed("whose face? (name)"));
        }
        let mut q = format!("kind:faces label:{}", quoted(name));
        if let Some(c) = a.min_confidence {
            q.push_str(&format!(" confidence:>={}", c.clamp(0.0, 1.0)));
        }
        answer(self.results(q, None, a.limit).await)
    }

    #[tool(
        description = "Find photos and pictures by what they show, in words (\"a beach at sunset\", \"a receipt\", \
                       \"people around a table\"), closest first, with each file's ref (open it with resource_info) and \
                       how close it is (CLIP, 0..1; above about 0.25 is a good match). Videos are found at a keyframe, \
                       with its time t in seconds. Only pictures and videos Fusion has looked at. show_where: true \
                       also gives, for the closest 12, where the words are in each (found: label, confidence, box as \
                       fractions [x, y, w, h]); empty found means it isn't clearly there.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn search_pictures(
        &self,
        Parameters(a): Parameters<PicturesArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let q = a.query.trim();
        if q.is_empty() {
            return Ok(failed("what should the pictures show? (query)"));
        }
        let mut query = vec![
            ("q".to_string(), q.to_string()),
            ("limit".to_string(), capped(a.limit, 20, 200).to_string()),
        ];
        if a.show_where == Some(true) {
            query.push(("boxes".to_string(), "1".to_string()));
        }
        answer(
            self.api
                .get(&["api", "pictures", "search"], &query)
                .await
                .map(|v| pictures_view(&v)),
        )
    }

    #[tool(
        description = "Find recordings and videos by how they sound, in words (\"applause\", \"rain on a window\", \
                       \"a dog barking\", \"music\"), closest first, each at its closest 10 seconds (t0, t1 in \
                       seconds) with its ref and how close (CLAP, 0..1; above about 0.2 is a good match). Only what \
                       Fusion has listened to (the sounds workflow). Says what a sound is, never who is speaking.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn search_sounds(
        &self,
        Parameters(a): Parameters<SoundsArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let q = a.query.trim();
        if q.is_empty() {
            return Ok(failed("what should it sound like? (query)"));
        }
        let query = [
            ("q".to_string(), q.to_string()),
            ("limit".to_string(), capped(a.limit, 20, 200).to_string()),
        ];
        answer(
            self.api
                .get(&["api", "sounds", "search"], &query)
                .await
                .map(|v| sounds_view(&v)),
        )
    }

    #[tool(
        description = "Find the shots (scenes) of videos by what happens in them, in words (\"a goal celebration\", \
                       \"someone writing on a whiteboard\"), or like a picture or video frame (resource, key), closest \
                       first: each with its video's ref, the shot's number, start and end in seconds (cite it as \
                       [x12 @ mm:ss]), how close (CLIP, 0..1), and its caption and labels when those were made. Only \
                       videos in the scene index (the video-scenes workflow).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn search_scenes(
        &self,
        Parameters(a): Parameters<ScenesArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let q = a.query.as_deref().map(str::trim).unwrap_or("");
        let r = a.resource.as_deref().map(str::trim).unwrap_or("");
        let mut query = vec![("limit".to_string(), capped(a.limit, 20, 200).to_string())];
        if !q.is_empty() {
            query.push(("q".into(), q.to_string()));
        } else if !r.is_empty() {
            query.push(("resource".into(), r.to_string()));
            if let Some(k) = a.key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
                query.push(("key".into(), k.to_string()));
            }
        } else {
            return Ok(failed(
                "what should the shots show? (query, or resource for shots like a picture)",
            ));
        }
        answer(
            self.api
                .get(&["api", "scenes", "search"], &query)
                .await
                .map(|v| scenes_view(&v)),
        )
    }

    #[tool(
        description = "Pictures and video moments like one picture or video keyframe, closest first: by what they show \
                       (by: looks, CLIP) or near-copies of it (by: copies: resized, recompressed or lightly edited, \
                       by perceptual hash). Give the file's ref, and a keyframe's key for a moment in a video.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn similar_pictures(
        &self,
        Parameters(a): Parameters<SimilarArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let r = a.resource.trim();
        if r.is_empty() {
            return Ok(failed(
                "Say which picture to match, by its resource id, such as x12.",
            ));
        }
        let by = match a.by.as_deref().map(str::trim) {
            None | Some("" | "looks") => "looks",
            Some("copies") => "copies",
            Some(_) => return Ok(failed("by: looks or copies")),
        };
        let mut query = vec![
            ("resource".to_string(), r.to_string()),
            ("by".to_string(), by.to_string()),
            ("limit".to_string(), capped(a.limit, 20, 200).to_string()),
        ];
        if let Some(k) = a
            .key
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty())
        {
            query.push(("key".into(), k));
        }
        answer(
            self.api
                .get(&["api", "pictures", "similar"], &query)
                .await
                .map(|v| pictures_view(&v)),
        )
    }

    #[tool(
        description = "What was taken near a picture or video: other pictures and videos within some hours of it or \
                       some km of where it was taken (nearest in time first, with how far apart), and for a video's \
                       keyframe the frames before and after it.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn nearby_pictures(
        &self,
        Parameters(a): Parameters<NearbyArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let r = a.resource.trim();
        if r.is_empty() {
            return Ok(failed(
                "Say which picture to start from, by its resource id, such as x12.",
            ));
        }
        let mut query = vec![("resource".to_string(), r.to_string())];
        if let Some(k) = a
            .key
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty())
        {
            query.push(("key".into(), k));
        }
        if let Some(h) = a.hours.filter(|h| h.is_finite() && *h >= 0.0) {
            query.push(("hours".into(), h.to_string()));
        }
        if let Some(k) = a.km.filter(|k| k.is_finite() && *k >= 0.0) {
            query.push(("km".into(), k.to_string()));
        }
        answer(self.api.get(&["api", "pictures", "nearby"], &query).await)
    }

    #[tool(
        description = "The library's duplicates, in groups: the same file twice (same bytes), pictures that look \
                       alike (near-copies), the same video (the same keyframes in the same order at the same times, \
                       and the same length), and apart from those `similar video` pairs: not the same video, with a \
                       score from 0 to 1 and why they differ. Only reads: the person reviews each group in Fusion.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn find_duplicates(
        &self,
        Parameters(a): Parameters<DuplicatesArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let mut query = vec![("limit".to_string(), capped(a.limit, 50, 500).to_string())];
        if let Some(k) = a
            .kind
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty())
        {
            query.push(("kind".into(), k));
        }
        answer(
            self.api
                .get(&["api", "library", "duplicates"], &query)
                .await
                .map(|v| duplicates_view(&v)),
        )
    }
}

impl Tools {
    async fn results(
        &self,
        q: String,
        of: Option<String>,
        limit: Option<u32>,
    ) -> Result<Value, String> {
        let mut query = vec![
            ("q".to_string(), q),
            ("limit".to_string(), capped(limit, 50, 500).to_string()),
        ];
        if let Some(r) = of.map(|r| r.trim().to_string()).filter(|r| !r.is_empty()) {
            query.push(("of".into(), r));
        }
        self.api
            .get(&["api", "resources", "results"], &query)
            .await
            .map(|v| results_view(&v))
    }

    /// A job's result once it ends, or where it is after `wait`.
    async fn wait_for(&self, job: &str, wait: Duration) -> Result<Value, String> {
        let until = tokio::time::Instant::now() + wait;
        loop {
            let v = self.api.get(&["api", "jobs", job], &[]).await?;
            match v["status"].as_str().unwrap_or("") {
                "done" => return Ok(v["result"].clone()),
                "failed" | "cancelled" => {
                    let why = v["error"]
                        .as_str()
                        .filter(|e| !e.is_empty())
                        .unwrap_or("it stopped");
                    return Err(format!(
                        "the job {}: {why}",
                        v["status"].as_str().unwrap_or("")
                    ));
                }
                _ if tokio::time::Instant::now() >= until => {
                    return Ok(
                        json!({"status": v["status"], "job": job, "title": v["title"],
                                     "note": "still working: ask again with job_status and this job id"}),
                    );
                }
                _ => tokio::time::sleep(Duration::from_secs(1)).await,
            }
        }
    }

    /// The recordings' tools now (none when the app gave none).
    async fn recording_tools(&self) -> Vec<Tool> {
        let Some(r) = &self.recordings else {
            return Vec::new();
        };
        let tools: Vec<Tool> = r
            .specs()
            .await
            .iter()
            .filter_map(from_spec)
            .filter(|t| !self.tool_router.has_route(&t.name))
            .collect();
        tools.clone_into(&mut self.listed.lock().unwrap_or_else(|e| e.into_inner()));
        tools
    }

    /// Every tool now, by name.
    pub async fn all(&self) -> Vec<Tool> {
        let mut tools = self.tool_router.list_all();
        tools.extend(self.recording_tools().await);
        tools.sort_by(|a, b| a.name.cmp(&b.name));
        // every tool needs a token: the MCP token or OAuth's (ADR-077), as OpenAI's apps read it
        for t in &mut tools {
            let meta = t.meta.get_or_insert_with(Default::default);
            meta.0.insert(
                "securitySchemes".into(),
                json!([{"type": "oauth2", "scopes": [crate::oauth::SCOPE]}]),
            );
        }
        tools
    }

    /// Every tool's name now.
    pub async fn names(&self) -> Vec<String> {
        self.all()
            .await
            .into_iter()
            .map(|t| t.name.to_string())
            .collect()
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Tools {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                crate::settings::SERVER_NAME,
                self.version.clone(),
            ))
            .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(self.all().await))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if self.tool_router.has_route(&request.name) {
            return self
                .tool_router
                .call(ToolCallContext::new(self, request, context))
                .await;
        }
        let known = self
            .recording_tools()
            .await
            .iter()
            .any(|t| t.name == request.name);
        let Some(r) = self.recordings.as_ref().filter(|_| known) else {
            return Err(ErrorData::invalid_params("tool not found", None));
        };
        let args = Value::Object(request.arguments.unwrap_or_default());
        Ok(match r.call(&request.name, &args).await {
            Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
            Err(e) => failed(e),
        }
        .into())
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tool_router.get(name).cloned().or_else(|| {
            self.listed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .find(|t| t.name == name)
                .cloned()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_read_plainly() {
        assert_eq!(date(&json!(1699693200.0)), json!("2023-11-11T09:00:00Z"));
        assert_eq!(date(&Value::Null), Value::Null);
    }

    #[test]
    fn asks_tools_become_mcp_tools() {
        let spec = json!({"type": "function", "function": {"name": "search_words", "description": "Search the recordings",
            "parameters": {"type": "object", "properties": {"query": {"type": "string"}}, "required": ["query"]}}});
        let t = from_spec(&spec).unwrap();
        assert_eq!(t.name, "search_words");
        assert_eq!(t.input_schema["required"], json!(["query"]));
        assert_eq!(
            t.annotations.as_ref().and_then(|a| a.read_only_hint),
            Some(true)
        );
        let bare = json!({"function": {"name": "list_speakers", "description": "x"}});
        assert_eq!(from_spec(&bare).unwrap().input_schema["type"], "object");
        assert!(from_spec(&json!({"function": {}})).is_none());
    }

    #[test]
    fn frames_are_cut_down() {
        let v = json!({"person": "Ali", "total": 1, "frames": [
            {"id": 9, "key": "t=000001.000", "t0": 1.0, "size": 100, "data": {"dhash": "00"},
             "url": "/api/resources/m2/derivatives/9/file", "speaker": "S1", "person": "Ali", "voice_id": 2,
             "line": "let's go", "line_t0": 0.0, "line_t1": 2.0, "text": "Q3 budget", "recording": "m2",
             "recording_name": "Budget"}]});
        let f = frames_view(&v);
        assert_eq!(
            f["frames"][0],
            json!({"t": 1.0, "person": "Ali", "speaker": "S1", "said": "let's go", "on_screen": "Q3 budget",
                   "image": "/api/resources/m2/derivatives/9/file", "recording": "m2", "recording_name": "Budget"})
        );
        assert_eq!(f["person"], json!("Ali"));
    }

    #[test]
    fn a_person_and_the_collections_are_cut_down() {
        let p = json!({"voice": {"id": 4, "name": "Ali"}, "stats": {"first": 1699693200.0, "last": null},
                       "together": [], "by_month": [],
                       "recordings": [{"id": 5, "name": "a", "dated": 1699693200.0, "seconds": 54.0, "lines": 18, "path": "/x"}]});
        let v = person_view(&p);
        assert_eq!(v["stats"]["first"], "2023-11-11T09:00:00Z");
        assert_eq!(v["recordings"][0]["minutes_speaking"], 0.9);
        assert!(v["recordings"][0].get("path").is_none());
        let c = collections_view(
            &json!([{"id": 1, "name": "Budget", "text": "budget", "members": 3, "seconds": 3600.0,
                                          "first": 1699693200.0, "last": null}]),
        );
        assert_eq!(c["collections"][0]["hours"], 1.0);
        assert_eq!(c["collections"][0]["rule"], "budget");
    }
}
