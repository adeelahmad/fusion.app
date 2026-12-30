use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::*;

fn home(name: &str) -> PathBuf {
    let h = std::env::current_dir()
        .unwrap_or_default()
        .join("target")
        .join("assistant-tests")
        .join(name);
    let _ = std::fs::remove_dir_all(&h);
    std::fs::create_dir_all(&h).unwrap();
    h
}

pub(super) fn fresh(name: &str) -> Arc<Assistant> {
    let h = home(name);
    Arc::new(Assistant {
        home: h.clone(),
        pending: Mutex::new(HashMap::new()),
        grants: Mutex::new(HashMap::new()),
        steps: Mutex::new(load_steps(&h)),
        seq: Mutex::new(0),
    })
}

#[test]
fn the_mode_is_kept_in_the_home_and_autopilot_by_default() {
    let a = fresh("mode");
    assert_eq!(mode(&a.home), Mode::Autopilot);
    save_mode(&a.home, Mode::Ask).unwrap();
    assert_eq!(mode(&a.home), Mode::Ask);
    std::fs::write(a.home.join(SETTINGS), "not json").unwrap();
    assert_eq!(mode(&a.home), Mode::Autopilot);
}

#[test]
fn what_a_call_is() {
    let s = size("collection_delete", &json!({"id": 3})).unwrap();
    assert_eq!(s.risk, Risk::Destructive);
    assert_eq!(s.key, "collection_delete");
    let s = size(
        "fusion_api",
        &json!({"method": "delete", "path": "/api/datasets/x"}),
    )
    .unwrap();
    assert_eq!(s.risk, Risk::Destructive);
    assert_eq!(s.key, "fusion_api DELETE /api/datasets/{}");
    assert_eq!(size("bash", &json!({})).unwrap().key, "local");
    assert_eq!(size("search_words", &json!({})).unwrap().risk, Risk::Read);
    let e = size(
        "fusion_api",
        &json!({"method": "POST", "path": "/api/approvals/1/answer"}),
    )
    .err()
    .unwrap();
    assert!(e.contains("yours to do"), "{e}");
}

/// Runs `permit` while another task answers the question it raises.
async fn permit_with(
    a: &Arc<Assistant>,
    tool: &str,
    args: Value,
    reply: Option<Answer>,
) -> (Result<(), String>, usize) {
    let asked = Arc::new(AtomicUsize::new(0));
    let seen = asked.clone();
    let who = a.clone();
    let note = move |v: Value| {
        if v["type"] == "permission" {
            seen.fetch_add(1, Ordering::SeqCst);
            if let Some(r) = reply.clone() {
                let id = v["id"].as_str().unwrap_or_default().to_string();
                let who = who.clone();
                tokio::spawn(async move {
                    who.answer(&id, r).unwrap();
                });
            }
        }
    };
    let cancel = CancellationToken::new();
    let turn = Turn {
        chat: Some(7),
        note: &note,
        cancel: &cancel,
        small: false,
        wary: false,
    };
    let r = a.permit(&turn, tool, &args).await;
    (r, asked.load(Ordering::SeqCst))
}

#[tokio::test]
async fn autopilot_asks_for_local_files_once_per_conversation_and_for_deletes() {
    let a = fresh("autopilot");
    // reads and changes go ahead
    assert_eq!(
        permit_with(&a, "search", json!({"q": "x"}), None).await,
        (Ok(()), 0)
    );
    assert_eq!(
        permit_with(&a, "tag_add", json!({}), None).await,
        (Ok(()), 0)
    );
    // the first reach to this computer asks; allowed for the conversation, the next doesn't
    assert_eq!(
        permit_with(&a, "read_file", json!({"path": "a"}), Some(Answer::Chat)).await,
        (Ok(()), 1)
    );
    assert_eq!(
        permit_with(&a, "bash", json!({"command": "ls"}), None).await,
        (Ok(()), 0)
    );
    // a delete asks; a no is said to the model
    let (r, n) = permit_with(
        &a,
        "collection_delete",
        json!({"id": 1}),
        Some(Answer::No("keep it".into())),
    )
    .await;
    assert_eq!(n, 1);
    assert!(r.unwrap_err().contains("keep it"));
    // a paid step asks every time, even after "for this conversation"
    assert_eq!(
        permit_with(&a, "chat_train", json!({}), Some(Answer::Chat)).await,
        (Ok(()), 1)
    );
    assert_eq!(
        permit_with(&a, "chat_train", json!({}), Some(Answer::Once)).await,
        (Ok(()), 1)
    );
    assert!(a.pending().is_empty());
}

#[tokio::test]
async fn ask_mode_asks_for_reads_too_and_everything_asks_for_nothing() {
    let a = fresh("modes");
    save_mode(&a.home, Mode::Ask).unwrap();
    assert_eq!(
        permit_with(&a, "search", json!({}), Some(Answer::Once)).await,
        (Ok(()), 1)
    );
    assert_eq!(
        permit_with(&a, "search", json!({}), Some(Answer::Chat)).await,
        (Ok(()), 1)
    );
    assert_eq!(
        permit_with(&a, "search", json!({}), None).await,
        (Ok(()), 0)
    );
    save_mode(&a.home, Mode::Everything).unwrap();
    assert_eq!(
        permit_with(&a, "collection_delete", json!({}), None).await,
        (Ok(()), 0)
    );
    assert_eq!(
        permit_with(&a, "chat_train", json!({}), None).await,
        (Ok(()), 0)
    );
    // what no agent may call stays out of reach, in every mode
    let (r, _) = permit_with(
        &a,
        "fusion_api",
        json!({"method": "PUT", "path": "/api/assistant"}),
        None,
    )
    .await;
    assert!(r.is_err());
}

#[tokio::test]
async fn a_stopped_conversation_gives_up_its_question() {
    let a = fresh("stop");
    let cancel = CancellationToken::new();
    let note = |_v: Value| {};
    let turn = Turn {
        chat: Some(1),
        note: &note,
        cancel: &cancel,
        small: false,
        wary: false,
    };
    cancel.cancel();
    let r = a
        .permit(&turn, "collection_delete", &json!({"id": 2}))
        .await;
    assert!(r.unwrap_err().contains("didn't allow"));
    assert!(a.pending().is_empty());
}

#[test]
fn steps_are_kept_and_an_undone_step_is_read_back_as_undone() {
    let a = fresh("steps");
    let mut s = Step {
        id: "s1".into(),
        chat: Some(3),
        tool: "tag_add".into(),
        undo: Some("tag_remove".into()),
        ..Step::default()
    };
    a.log(&s);
    a.log(&Step {
        id: "s2".into(),
        chat: Some(4),
        ..Step::default()
    });
    s.undone = true;
    a.log(&s);
    let back = load_steps(&a.home);
    assert_eq!(back.len(), 2);
    assert!(back[0].undone);
    assert_eq!(a.steps(Some(3)).len(), 1);
    assert_eq!(a.steps(None).len(), 2);
}

#[test]
fn the_tools_are_every_action_and_what_finds_the_rest() {
    let a = fresh("tools");
    let specs = a.specs();
    assert_eq!(specs.len(), actions::all().count() + 5);
    assert!(
        a.owns("fusion_api")
            && a.owns("collection_add")
            && a.owns("show_plan")
            && !a.owns("search_words")
    );
    assert!(a.instructions().contains("Autopilot"));
}

#[tokio::test]
async fn routes_are_found_by_words() {
    let a = fresh("find");
    let note = |_v: Value| {};
    let cancel = CancellationToken::new();
    let turn = Turn {
        chat: None,
        note: &note,
        cancel: &cancel,
        small: false,
        wary: false,
    };
    let out = a
        .call(&turn, "find_actions", &json!({"find": "datasets freeze"}))
        .await
        .unwrap();
    assert!(out.contains("/freeze"), "{out}");
    let none = a
        .call(&turn, "find_actions", &json!({"find": "zzzz"}))
        .await
        .unwrap();
    assert!(none.starts_with("Nothing fits"));
}

#[tokio::test]
async fn a_plan_run_all_allows_its_steps_but_not_paid_ones() {
    let a = fresh("plan");
    save_mode(&a.home, Mode::Ask).unwrap();
    let plan = json!({"goal": "tidy", "steps": [
        {"tool": "tag_add", "does": "tag them", "args": {"target": "r1", "add": ["x"]}},
        {"tool": "collection_delete", "does": "drop the old one", "args": {"id": 3}},
        {"tool": "speech_train", "does": "train", "args": {}}]});
    assert_eq!(
        permit_with(&a, "show_plan", plan.clone(), Some(Answer::Chat)).await,
        (Ok(()), 1)
    );
    // run it all: the plan's changes and deletes go ahead in this conversation, the paid step still asks
    assert_eq!(
        permit_with(&a, "tag_add", json!({}), None).await,
        (Ok(()), 0)
    );
    assert_eq!(
        permit_with(&a, "collection_delete", json!({"id": 3}), None).await,
        (Ok(()), 0)
    );
    let (r, asked) = permit_with(
        &a,
        "speech_train",
        json!({}),
        Some(Answer::No(String::new())),
    )
    .await;
    assert!(r.is_err() && asked == 1);
    // a plan the person doesn't want stops the work, with their note
    let (r, _) = permit_with(
        &a,
        "show_plan",
        plan.clone(),
        Some(Answer::No("not today".into())),
    )
    .await;
    assert!(r.unwrap_err().contains("not today"));
    // in Allow everything it's only shown
    save_mode(&a.home, Mode::Everything).unwrap();
    assert_eq!(permit_with(&a, "show_plan", plan, None).await, (Ok(()), 0));
    assert!(
        permit_with(&a, "show_plan", json!({"goal": "x", "steps": []}), None)
            .await
            .0
            .is_err()
    );
}

#[tokio::test]
async fn a_question_is_on_the_approvals_page_and_answered_there() {
    let a = fresh("approvals");
    let who = a.clone();
    let note = move |v: Value| {
        if v["type"] == "permission" {
            let home = who.home.clone();
            tokio::spawn(async move {
                let pending = approve::list(&home, Some(approve::State::Pending), 10).unwrap();
                assert_eq!(pending.len(), 1);
                assert_eq!(pending[0].flow, "assistant");
                assert!(pending[0].title.starts_with("The assistant asks"));
                approve::answer(&home, pending[0].id, true, "you", "telegram", None).unwrap();
            });
        }
    };
    let cancel = CancellationToken::new();
    let turn = Turn {
        chat: Some(9),
        note: &note,
        cancel: &cancel,
        small: false,
        wary: false,
    };
    let r = a
        .permit(&turn, "collection_delete", &json!({"id": 3}))
        .await;
    assert_eq!(r, Ok(()));
    assert!(a.pending().is_empty());
    // answered in the chat, the approval is settled too
    let (r, _) = permit_with(
        &a,
        "collection_delete",
        json!({"id": 4}),
        Some(Answer::No("no".into())),
    )
    .await;
    assert!(r.is_err());
    assert!(
        approve::list(&a.home, Some(approve::State::Pending), 10)
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_request_brings_the_actions_nearest_to_it() {
    let a = fresh("near");
    let names: Vec<String> = a
        .specs_for("make a collection called garden", 12)
        .await
        .iter()
        .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
        .collect();
    assert!(
        names.contains(&"collection_create".to_string()),
        "{names:?}"
    );
    assert!(names.contains(&FIND.to_string()) && names.len() <= 17);
    // a page asked for by name is opened, with no model asked
    assert_eq!(
        a.meant("open the backups page").await,
        Meant::Do(vec![Choice {
            name: OPEN.into(),
            about: "Open Backups".into(),
            args: Some(json!({"page": "/system/backups"})),
            reads: true,
        }])
    );
    // what's offered is found again by its words, and what takes reading first is a page
    let pause = actions::action("pause").unwrap();
    assert_eq!(
        a.offered(&pause.short()).map(|c| c.name).as_deref(),
        Some("pause")
    );
    let settings = choice(
        actions::action("settings_set").unwrap(),
        "change the speech language",
    );
    assert_eq!(settings.name, OPEN);
}

#[test]
fn names_stand_for_ids() {
    let list = json!([{"id": 1, "name": "Garden"}, {"id": 2, "name": "Garden plans"}, {"id": 3, "name": "Launch"}]);
    assert_eq!(id_of(&list, "garden"), Ok(json!(1)));
    assert_eq!(id_of(&list, "the launch collection"), Ok(json!(3)));
    assert_eq!(id_of(&list, "plans"), Ok(json!(2)));
    let todos = json!({"todos": [{"id": 7, "text": "Buy milk", "home_id": 2, "home": "Garden"}]});
    assert_eq!(id_of(&todos, "buy milk"), Ok(json!(7)));
    assert!(id_of(&list, "gard").unwrap_err().contains("Ask which one"));
    assert!(
        id_of(&list, "kitchen")
            .unwrap_err()
            .contains("Garden plans")
    );
    let flows = json!({"flows": [{"id": "pictures", "name": "Pictures"}]});
    assert_eq!(
        id_of(&flows, "the pictures workflow"),
        Ok(json!("pictures"))
    );
}

#[test]
fn the_only_one_needs_no_name() {
    assert_eq!(
        only_one(&json!({"places": [{"id": 4, "name": "Disk", "label": "The disk"}]})),
        Ok(json!(4))
    );
    let two = json!([{"id": 1, "name": "Disk"}, {"id": 2, "name": "NAS"}]);
    assert!(only_one(&two).unwrap_err().contains("Disk, NAS"));
    assert!(only_one(&json!([])).is_err());
}

#[tokio::test]
async fn an_action_done_by_name_asks_as_itself() {
    let a = fresh("do");
    save_mode(&a.home, Mode::Autopilot).unwrap();
    let call = |name: &str| json!({"action": name, "args": {"id": 3}});
    assert_eq!(
        permit_with(&a, DO, call("collections"), None).await,
        (Ok(()), 0)
    );
    // (a delete behind do_action is still a delete)
    let (r, asked) = permit_with(
        &a,
        DO,
        call("collection_delete"),
        Some(Answer::No(String::new())),
    )
    .await;
    assert!(r.is_err() && asked == 1);
    // neither finding an action nor a button to a page asks, in any mode
    save_mode(&a.home, Mode::Ask).unwrap();
    assert_eq!(
        permit_with(&a, FIND, json!({"find": "tags"}), None).await,
        (Ok(()), 0)
    );
    assert_eq!(
        permit_with(&a, OPEN, json!({"page": "Tags"}), None).await,
        (Ok(()), 0)
    );
}

#[tokio::test]
async fn secrets_and_settings_that_reach_far() {
    let a = fresh("far");
    save_mode(&a.home, Mode::Everything).unwrap();
    // a password or key is never the AI's to type, whatever the mode
    let key = json!({"method": "PUT", "path": "/api/settings", "body": {"ai_api_key": "abc"}});
    let (r, asked) = permit_with(&a, "fusion_api", key, None).await;
    assert!(r.is_err() && asked == 0, "{r:?}");
}

#[test]
fn an_answer_is_made_to_fit() {
    let rows: Vec<Value> = (0..500)
        .map(|i| json!({"id": i, "name": format!("Recording {i}"), "note": null, "tags": []}))
        .collect();
    let t = text_of(&json!({ "rows": rows }), FEW);
    assert!(t.chars().count() < FEW + 100, "{}", t.len());
    assert!(t.contains("Recording 0") && t.contains("more") && !t.contains("null"));
    assert_eq!(text_of(&json!({"ok": true}), FEW), r#"{"ok":true}"#);
}
