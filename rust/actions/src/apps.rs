//! What an AI app connected over MCP may do with the named actions (ADR-223): which ones it has, and which wait for
//! the owner's yes. It never gets a raw route, and "Allow everything" isn't for it: that mode is for when the owner
//! is watching, and nobody watches an app.

use crate::{Action, Mode, Need, Risk, all, never};

/// Changes to the examples of a dataset: an app has tools of its own for them, whose rows wait for the owner's review
/// (ADR-127).
const REVIEWED: [&str; 4] = [
    "dataset_rows_add",
    "dataset_row_edit",
    "dataset_decide",
    "dataset_freeze",
];

/// Where a change decides what runs, or what Fusion does from then on: an app asks for these too.
const REACHING: [&str; 10] = [
    // (it reads files on this computer by their paths)
    "/api/ask/import",
    "/api/agents",
    // (the steps of a task are what's done in the owner's apps)
    "/api/routines",
    "/api/settings",
    "/api/storage/features/",
    "/api/marketplace/",
    "/api/functions/",
    "/api/plugins/",
    "/api/hooks/",
    "/api/python/",
];

/// Why an app doesn't have this action; None: it has it.
pub fn not_for_apps(a: &Action) -> Option<&'static str> {
    if REVIEWED.contains(&a.name) {
        return Some(
            "an app's examples wait for the owner's review: use add_examples, edit_example and freeze_dataset_version",
        );
    }
    if a.name == "login_find" {
        return Some(
            "which logins the owner has isn't for apps: Fusion's own MCP token has find_login",
        );
    }
    if a.name == "task_try" {
        return Some(
            "using the owner's apps freely has a switch of its own: Fusion's own MCP token has use_apps",
        );
    }
    if ["apps_do", "apps_status"].contains(&a.name) {
        return Some(
            "using this Mac's apps has a switch of its own (ADR-218): Fusion's own MCP token has use_apps",
        );
    }
    if a.name == "vault" {
        return Some("what's in the vault is the owner's alone, by name too");
    }
    if a.with.contains(r#""chat": "this""#) {
        return Some("that's for a conversation in Fusion: use undo_action with the step's id");
    }
    never(a.method, a.path)
}

/// The actions an app has.
pub fn for_apps() -> impl Iterator<Item = &'static Action> {
    all().filter(|a| not_for_apps(a).is_none())
}

/// Whether a step an app wants runs now or waits for the owner. `risk`: with what it carries
/// ([`crate::call_risk`]). Reading is what the owner connected it for; what can be undone goes ahead unless
/// the owner chose to be asked for everything; the rest asks each time, whatever the mode.
pub fn decide_app(mode: Mode, risk: Risk, a: &Action) -> Need {
    let saves_flow = a.method == "PUT" && a.path.starts_with("/api/flows/");
    let reaching = saves_flow || REACHING.iter().any(|p| a.path.starts_with(p));
    match risk {
        Risk::Read => Need::Run,
        Risk::Change if mode != Mode::Ask && !reaching => Need::Run,
        _ => Need::Ask,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action;

    fn need(mode: Mode, name: &str) -> Need {
        let a = action(name).unwrap();
        decide_app(mode, a.risk, a)
    }

    #[test]
    fn an_app_asks_for_what_is_hard_to_undo_whatever_the_mode() {
        for mode in [Mode::Ask, Mode::Autopilot, Mode::Everything] {
            assert_eq!(need(mode, "todos"), Need::Run);
            for name in [
                "collection_delete",
                "file_share",
                "files_trash",
                "add_folder",
                "chat_train",
                "settings_set",
                "marketplace_install",
                "function_save",
                "flow_save",
                "hook_change",
                "feature_turn",
                "agent_add",
                "chats_import",
                "agent_turn",
                "task_save",
                "task_do",
            ] {
                assert_eq!(need(mode, name), Need::Ask, "{name} in {mode:?}");
            }
        }
        assert_eq!(need(Mode::Everything, "todo_add"), Need::Run);
        assert_eq!(need(Mode::Autopilot, "mail_do"), Need::Run);
        assert_eq!(need(Mode::Ask, "todo_add"), Need::Ask);
    }

    #[test]
    fn an_app_has_every_action_but_the_reviewed_and_the_conversations_own() {
        for name in REVIEWED.iter().chain(&[
            "undo_last",
            "login_find",
            "vault",
            "apps_do",
            "apps_status",
            "task_try",
        ]) {
            assert!(not_for_apps(action(name).unwrap()).is_some(), "{name}");
        }
        let left = all().count() - for_apps().count();
        assert!(left <= 11, "{left} are left out");
        for name in ["mail_box", "todo_add", "event_add", "photos", "briefing"] {
            assert!(for_apps().any(|a| a.name == name), "{name}");
        }
    }
}
