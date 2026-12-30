//! The tools that do things in Fusion (ADR-223): the app's named actions, found by what they do and done under the
//! owner's permissions. They need fusion.actions: the MCP token has it, and an OAuth app has it once the owner lets
//! it do things. A step that waits for the owner answers at once with an id, and `action_result` tells how it ended:
//! a call through a tunnel can't be held open while someone thinks.

use async_trait::async_trait;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

/// The tools of this file, listed and answered only with fusion.actions.
pub const TOOLS: [&str; 5] = [
    "find_actions",
    "look_with_action",
    "do_action",
    "action_result",
    "undo_action",
];

/// The tool needs fusion.actions.
pub fn is_action(name: &str) -> bool {
    TOOLS.contains(&name)
}

/// The app's actions, given by the app. `who` is the connected app's name.
#[async_trait]
pub trait AppActions: Send + Sync {
    /// The actions nearest to `what`, or those of one `area`; neither: the areas.
    async fn find(&self, what: &str, area: &str) -> String;
    /// Does an action. `reads`: only one that reads.
    async fn act(&self, who: &str, name: &str, args: &Value, reads: bool)
    -> Result<String, String>;
    /// How a step that waited, or took long, ended.
    async fn result(&self, who: &str, id: &str) -> Result<String, String>;
    /// Takes back a step this app took.
    async fn undo(&self, who: &str, step: &str) -> Result<String, String>;
    /// What any tool gave this app: an order to an AI hidden in it makes its next changes ask (ADR-214).
    fn heard(&self, _who: &str, _text: &str) {}
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct FindActionsArgs {
    /// What to do or see, in a few words: "add a to-do", "archive an email", "photos of last summer".
    pub find: Option<String>,
    /// Every action of one area instead, such as Email, Calendar or Files. Leave both out for the list of areas.
    pub area: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ActionArgs {
    /// The action's name, as find_actions gives it.
    pub action: String,
    /// What it takes, by name.
    #[serde(default)]
    pub args: serde_json::Map<String, Value>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ActionResultArgs {
    /// The id do_action or look_with_action gave.
    pub id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UndoActionArgs {
    /// The step's id, as do_action gave it.
    pub step: String,
}
