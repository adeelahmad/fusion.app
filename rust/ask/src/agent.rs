//! An agent for a flow's node (`agent.run` in fusion-steps): the chat's loop ([`crate::research::Run`]) given an
//! objective instead of a question, the tools the node picks (some, many or all of the chat's: the recordings, their
//! meaning, the knowledge graph, fixes, earlier conversations, the web, the resource's folder, the sandboxed shell), and
//! its own limits: tool calls (turns), minutes, tokens, the model's context, when the conversation compacts and how much
//! it keeps, and how often a reply cut by the output limit is carried on. Its answer is checked by the node (a JSON
//! value of the shape it asked for) and mended once when it isn't. There is no second agent runtime: the chat's tools,
//! shell and model client are the ones used.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_config::Env;
use fusion_config::settings::Paths;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::conversations::Conversations;
use crate::folders::Folders;
use crate::gate::Gate;
use crate::llm::Client;
use crate::meaning::Meaning;
use crate::recordings::Recordings;
use crate::research::{End, Limits, Options, Run, State};
use crate::retry::Breakers;
use crate::sandbox::{Exec, Sandbox};
use crate::settings::{self, Files, SearchKinds};
use crate::tools::{Sources, WebSources};

/// The tools a node can pick, by group (a node may also name single tools).
pub const GROUPS: [&str; 8] = [
    "recordings",
    "meaning",
    "graph",
    "fixes",
    "conversations",
    "web",
    "files",
    "shell",
];

/// The tools in a group (None: not a group).
pub fn group(name: &str) -> Option<Vec<String>> {
    let names: Vec<String> = match name {
        "recordings" => [
            "search_words",
            "read_recording",
            "recording_info",
            "list_recordings",
            "list_speakers",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect(),
        "meaning" => vec!["search_meaning".into()],
        "graph" => vec!["graph_find".into(), "graph_walk".into()],
        "fixes" => crate::fixing::specs()
            .iter()
            .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
            .collect(),
        "conversations" => vec!["search_conversations".into(), "read_conversation".into()],
        "web" => vec!["web_search".into(), "read_web_page".into()],
        "files" => ["search_files", "read_file", "list_folder", "run_command"]
            .iter()
            .map(|s| s.to_string())
            .collect(),
        "shell" => vec!["bash".into()],
        _ => return None,
    };
    Some(names)
}

/// What a group is called where a person picks one, and what it lets the agent do.
fn group_words(name: &str) -> (&'static str, &'static str) {
    match name {
        "recordings" => ("Recordings", "Search and read what was said"),
        "meaning" => (
            "Search by meaning",
            "Find passages and files close to an idea",
        ),
        "graph" => ("People and things", "Look up the graph and follow it"),
        "fixes" => (
            "Corrections",
            "Change transcripts and the graph (every change can be undone)",
        ),
        "conversations" => ("Earlier chats", "Search and read past conversations"),
        "web" => (
            "Web",
            "Search the web and read pages (what it searches for leaves this computer)",
        ),
        "files" => ("Files", "Search and read the file's folder"),
        "shell" => ("Shell", "Run commands in a sandbox, the file read-only"),
        _ => ("Tools", ""),
    }
}

/// What one tool does, in a few words, where a person picks it.
fn tool_words(name: &str) -> &'static str {
    match name {
        "search_words" => "Search recordings by their words",
        "read_recording" => "Read a transcript",
        "recording_info" => "See a recording's details",
        "list_recordings" => "List recordings by date, length or language",
        "list_speakers" => "List who speaks",
        "list_things" => "List what else is in a collection",
        "search_meaning" => "Search by meaning",
        "graph_find" => "Find a person, place or thing",
        "graph_walk" => "Follow how things are connected",
        "fix_line" => "Correct a line",
        "fix_words" => "Correct a word everywhere in a recording",
        "graph_fix" => "Rename a thing or change its type",
        "graph_merge" => "Join two that are the same",
        "graph_link" => "Add or remove a connection",
        "graph_forget" => "Take a thing out of the graph",
        "undo_fix" => "Undo a correction",
        "search_conversations" => "Search past chats",
        "read_conversation" => "Read a past chat",
        "web_search" => "Search the web",
        "read_web_page" => "Read a web page",
        "search_files" => "Search the text of files",
        "read_file" => "Read a file",
        "list_folder" => "List a folder",
        "run_command" => "Run a read-only command on the files",
        "bash" => "Run a shell command in the sandbox",
        _ => "",
    }
}

/// The groups with their tools, for a list to pick from.
pub fn catalogue() -> Vec<Value> {
    GROUPS
        .iter()
        .map(|g| {
            let (title, doc) = group_words(g);
            let tools: Vec<Value> = group(g)
                .unwrap_or_default()
                .iter()
                .map(|t| json!({"name": t, "doc": tool_words(t)}))
                .collect();
            json!({"group": g, "title": title, "doc": doc, "tools": tools})
        })
        .collect()
}

/// The tool names a pick stands for (`all`, or nothing: every group), with the group each came from.
pub fn expand(pick: &[String]) -> Vec<String> {
    let all = pick.is_empty() || pick.iter().any(|p| p.trim() == "all");
    let given: Vec<String> = if all {
        GROUPS.iter().map(|g| g.to_string()).collect()
    } else {
        pick.iter().map(|p| p.trim().to_string()).collect()
    };
    let mut out: Vec<String> = Vec::new();
    for g in given {
        for n in group(&g).unwrap_or_else(|| vec![g.clone()]) {
            if !n.is_empty() && !out.contains(&n) {
                out.push(n);
            }
        }
    }
    out
}

fn wants(names: &[String], group_name: &str) -> bool {
    group(group_name).is_some_and(|g| g.iter().any(|n| names.contains(n)))
}

/// The opening instructions when a node gives none.
pub const INSTRUCTIONS: &str = "You are an agent in one of the person's workflows in Fusion, working on one resource \
(a file, and what Fusion knows about it). Do the objective you're given with the tools you have: look at the evidence \
before you conclude, say how sure you are, and never invent what the evidence doesn't show. When you're done, reply \
with only the result, in the shape asked for.";

/// What a node asks of the agent.
#[derive(Clone, Default)]
pub struct Task {
    /// The objective, filled, with what the node tells about the resource and the shape of the answer.
    pub objective: String,
    /// The opening instructions (empty: [`INSTRUCTIONS`]).
    pub instructions: String,
    /// What to ask for when a budget runs out (`{cut}` is what ran out; empty: the chat's final answer).
    pub finish: String,
    /// The endpoint (empty: Settings › Ask's default, else Settings › AI's `main`) and model (empty: the endpoint's).
    pub endpoint: String,
    pub model: String,
    /// The tools: groups ([`GROUPS`]) and single tool names; empty or `all`: every one.
    pub tools: Vec<String>,
    /// Tool calls (turns), minutes, web pages.
    pub steps: u32,
    pub minutes: u32,
    pub pages: u32,
    pub limits: Limits,
    /// The model's context in tokens, and the most an answer may take (0: the endpoint's).
    pub context_tokens: u64,
    pub answer_tokens: u64,
    /// The folder the resource's file is in: the files tools and the shell read it (read-only).
    pub folder: Option<PathBuf>,
    /// A recording: the archive's tools see only it when `only_this` (else the whole archive).
    pub media_id: Option<i64>,
    pub only_this: bool,
    /// Hand over to Settings › Ask's fallback model when this one can't be reached.
    pub fallback: bool,
    /// A number for the sandbox's name, and the sandbox's own folder (its commands and their bridge).
    pub vm_id: i64,
    pub work: PathBuf,
    /// Labels kept on the sandbox (what started it), for the Sandboxes page; see [`crate::sandbox::Plan`].
    pub vm_labels: Vec<(String, String)>,
    /// Where `bash` runs (None: the runner for `place`).
    pub exec: Option<Arc<dyn Exec>>,
    /// Where the shell's VM runs: this machine or a node (ADR-100; the default: Settings › Sandboxes).
    pub place: crate::sandbox::Place,
    /// The files of `folder` the shell needs (sent to a node; all of it when empty).
    pub only: Vec<String>,
}

/// How a run went.
pub struct Outcome {
    pub state: State,
    /// The answer checked by the node's `check` (None: it never passed, `problem` says why).
    pub value: Option<Value>,
    pub problem: Option<String>,
    /// The tools the model was given, by name.
    pub tools: Vec<String>,
    /// What the node asked for that this build or the settings don't have (the shell without a sandbox, ...).
    pub missing: Vec<String>,
}

/// Why a run ended without an answer.
pub enum Stop {
    Cancelled,
    Failed(String),
    /// A paid call held back by an AI budget (ADR-065): `wait` when it waits for room, else it fails.
    OverBudget {
        message: String,
        wait: bool,
    },
}

/// Runs the agent: from `state` (an earlier attempt's, or the default), saving it after every step with `save`, and
/// telling what it does with `emit` (the chat's events). The answer is checked with `check`, and mended once.
pub async fn run(
    env: &Env,
    task: &Task,
    state: State,
    check: &(dyn Fn(&str) -> Result<Value, String> + Send + Sync),
    cancel: CancellationToken,
    emit: &(dyn Fn(Value) + Send + Sync),
    save: &(dyn Fn(&State) + Send + Sync),
) -> Result<Outcome, Stop> {
    let ai = settings::ai(env).map_err(Stop::Failed)?;
    let files = Files {
        home: PathBuf::from(Paths::from_env(env).home.to_string()),
    };
    let (s, _) = files.load();
    let secrets = files.secrets_now();
    let eps = crate::service::endpoints(env, &ai, &s, &secrets);
    let (mut ep, model) =
        crate::service::choose(&eps, &s, &task.endpoint, &task.model).map_err(Stop::Failed)?;
    if task.context_tokens > 0 {
        ep.context_tokens = task.context_tokens;
    }
    if task.answer_tokens > 0 {
        ep.max_tokens = task.answer_tokens;
    }
    let fallback = if task.fallback {
        s.models
            .fallback
            .as_ref()
            .and_then(|f| crate::service::choose(&eps, &s, &f.endpoint, &f.model).ok())
            .filter(|(e, m)| !(e.id == ep.id && *m == model))
    } else {
        None
    };

    let names = expand(&task.tools);
    let mut missing = Vec::new();
    let archive = wants(&names, "recordings")
        || wants(&names, "meaning")
        || wants(&names, "graph")
        || wants(&names, "fixes")
        || wants(&names, "conversations");
    let cat = if archive {
        let path = if ai.db.is_empty() {
            Paths::from_env(env).default_db().to_string()
        } else {
            ai.db.clone()
        };
        match Recordings::open(&path) {
            Ok(r) => Some(Arc::new(r)),
            Err(e) => {
                missing.push(format!("the recordings ({e})"));
                None
            }
        }
    } else {
        None
    };
    let scope = match (&cat, task.media_id) {
        (Some(c), Some(m)) if task.only_this => c.recording_scope(m).ok().map(Arc::new),
        _ => None,
    };
    let ids = scope.as_ref().map(|x| x.ids.clone());
    let recordings = cat.clone().filter(|_| {
        wants(&names, "recordings")
            || wants(&names, "meaning")
            || wants(&names, "graph")
            || wants(&names, "fixes")
    });
    let kinds = SearchKinds {
        words: names.iter().any(|n| n == "search_words"),
        meaning: wants(&names, "meaning"),
        graph: wants(&names, "graph"),
    };
    let meaning = match &recordings {
        Some(c) if kinds.meaning => Meaning::from_env(env)
            .ok()
            .filter(|m| m.coverage(c.store(), ids.as_deref()).is_ok_and(|v| v.any()))
            .map(Arc::new),
        _ => None,
    };
    let graph = kinds.graph
        && recordings
            .as_ref()
            .is_some_and(|c| c.graph_size(ids.as_deref()).unwrap_or(0) > 0);
    let conversations = match &cat {
        Some(c) if wants(&names, "conversations") => Some(Conversations {
            rec: c.clone(),
            exclude: None,
            collection: None,
            media: if task.only_this { task.media_id } else { None },
        }),
        _ => None,
    };
    let folder = task
        .folder
        .as_ref()
        .filter(|f| f.is_dir())
        .map(|f| f.to_string_lossy().to_string());
    let folders = match &folder {
        Some(f) if wants(&names, "files") => {
            let fs = Folders::new(&[], &s.files, &ai.home).with_chat(std::slice::from_ref(f), None);
            if fs.list.is_empty() {
                missing
                    .push("the file's folder (it is inside Fusion's own folder, or gone)".into());
                None
            } else {
                Some(fs)
            }
        }
        _ => None,
    };
    let sandbox = if wants(&names, "shell") {
        match task
            .exec
            .clone()
            .map(Ok)
            .unwrap_or_else(|| fusion_sandbox::exec_for(&task.place))
        {
            Ok(exec) => {
                let mounts: Vec<(String, PathBuf)> = folder
                    .iter()
                    .map(|f| ("in".to_string(), PathBuf::from(f)))
                    .collect();
                match Sandbox::new(
                    exec,
                    task.vm_id,
                    &mounts,
                    None,
                    false,
                    task.work.clone(),
                    &ai.home,
                ) {
                    Ok(mut sb) => {
                        // not a chat's: its own name and labels, so the Sandboxes page tells them apart
                        sb.plan.name = sb.plan.name.replacen("fusion-chat-", "fusion-agent-", 1);
                        sb.plan.labels = task.vm_labels.clone();
                        if let Some(m) = sb.plan.mounts.first_mut() {
                            m.only = task.only.clone();
                        }
                        Some(sb)
                    }
                    Err(e) => {
                        missing.push(format!("the shell ({e})"));
                        None
                    }
                }
            }
            Err(e) => {
                missing.push(format!("the shell ({e})"));
                None
            }
        }
    } else {
        None
    };
    let http = crate::llm::http_client().map_err(Stop::Failed)?;
    let sources = Sources {
        recordings,
        web: wants(&names, "web").then(|| WebSources {
            settings: s.web.clone(),
            secrets: secrets.clone(),
            breakers: Arc::new(Breakers::default()),
            http: http.clone(),
        }),
        folders,
        kinds,
        meaning,
        graph,
        conversations,
        scope,
        fixes: wants(&names, "fixes"),
        sandbox,
        only: Some(names),
        assist: None,
        chat: None,
    };
    let offered: Vec<String> = crate::tools::specs(&sources)
        .iter()
        .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
        .collect();
    for m in &missing {
        emit(json!({"type": "note", "text": format!("not available: {m}")}));
    }
    let options = Options {
        question: task.objective.clone(),
        endpoint: ep.id.clone(),
        model: model.clone(),
        recordings: sources.recordings.is_some(),
        web: sources.web.is_some(),
        depth: "quick".into(),
        steps: task.steps.clamp(1, settings::MAX_STEPS),
        minutes: task.minutes.clamp(1, 240),
        pages: task.pages.min(100),
        search: sources.kinds.clone(),
        fixes: sources.fixes,
        ..Options::default()
    };
    let gate = Arc::new(Gate::new(ai.concurrent, ai.per_minute));
    let client = Client::new(gate, ai.policy.clone(), ai.call_timeout).map_err(Stop::Failed)?;
    let instructions = if task.instructions.trim().is_empty() {
        INSTRUCTIONS.to_string()
    } else {
        task.instructions.clone()
    };
    let mut run = Run {
        client: &client,
        endpoint: ep,
        model,
        fallback,
        sources: &sources,
        options: &options,
        history: Vec::new(),
        continuing: false,
        attachments: Vec::new(),
        output_language: ai.output_language.clone(),
        cancel: cancel.clone(),
        emit,
        save,
        limits: task.limits.clone(),
        instructions: Some(instructions),
        finish: (!task.finish.trim().is_empty()).then(|| task.finish.clone()),
    };
    let mut st = state;
    match run.go(&mut st).await {
        End::Stopped => return Err(Stop::Cancelled),
        End::Failed(m) => return Err(Stop::Failed(m)),
        End::OverBudget { message, wait } => return Err(Stop::OverBudget { message, wait }),
        End::Done => {}
    }
    let (value, problem) = match check(&st.answer) {
        Ok(v) => (Some(v), None),
        Err(why) => {
            emit(
                json!({"type": "note", "text": format!("the answer isn't the shape asked for ({why}): asking once more")}),
            );
            let again = run
                .follow_up(
                    &mut st,
                    &format!(
                        "That reply doesn't work: {why}. Reply again with only the result, in the shape asked for, \
                         nothing else."
                    ),
                )
                .await;
            match again {
                Err(e) if e.cancelled => return Err(Stop::Cancelled),
                Err(e) => (None, Some(e.message)),
                Ok(a) => match check(&a) {
                    Ok(v) => (Some(v), None),
                    Err(why) => (None, Some(why)),
                },
            }
        }
    };
    Ok(Outcome {
        state: st,
        value,
        problem,
        tools: offered,
        missing,
    })
}

/// The folder a file is in, when it is one on this computer.
pub fn folder_of(file: &Path) -> Option<PathBuf> {
    file.parent().filter(|p| p.is_dir()).map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_says_what_it_does() {
        for g in catalogue() {
            assert!(!g["title"].as_str().unwrap_or("").is_empty(), "{g}");
            for t in g["tools"].as_array().into_iter().flatten() {
                assert!(!t["doc"].as_str().unwrap_or("").is_empty(), "{t}");
            }
        }
    }

    #[test]
    fn picks_expand_to_tools() {
        let all = expand(&[]);
        assert!(all.contains(&"bash".to_string()));
        assert!(all.contains(&"search_words".to_string()));
        assert!(all.contains(&"web_search".to_string()));
        assert_eq!(expand(&["all".into()]), all);
        let some = expand(&["graph".into(), "read_file".into()]);
        assert_eq!(some, vec!["graph_find", "graph_walk", "read_file"]);
        assert!(wants(&some, "graph"));
        assert!(wants(&some, "files"));
        assert!(!wants(&some, "shell"));
    }
}
