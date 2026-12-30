use super::*;

fn none() -> Answers {
    Answers {
        mail: Value::Null,
        papers: Value::Null,
        due: Value::Null,
        calendar: Value::Null,
        todos: Value::Null,
        collections: Value::Null,
        approvals: Value::Null,
        datasets: Value::Null,
        alerts: Value::Null,
        jobs: Value::Null,
        agents: Value::Null,
    }
}

fn words(p: &Parts, part: &str) -> Vec<String> {
    p.get(part)
        .map(|m| m.you.iter().map(|w| w.what.clone()).collect())
        .unwrap_or_default()
}

#[test]
fn nothing_waits_when_nothing_can_be_read() {
    assert!(waits(&none()).is_empty());
}

#[test]
fn what_waits_is_said_in_words() {
    let p = waits(&Answers {
        mail: json!({"unread": {"primary": 3, "mailings": 40}}),
        papers: json!({"items": [{}]}),
        calendar: json!({"invitations": [{}, {}]}),
        todos: json!({"today": "2026-12-30", "todos": [
            {"due": "2026-12-29"}, {"due": "2026-12-30"}, {"due": "2026-12-31"}, {"due": null}, {"due": ""}]}),
        collections: json!([{"id": 1, "new": 4}, {"id": 2, "new": 0}]),
        approvals: json!({"pending": 1}),
        datasets: json!({"datasets": [
            {"latest": {"state": "draft", "counts": {"review": 5}}},
            {"latest": {"state": "frozen", "counts": {"review": 2}}}, {"latest": null}]}),
        alerts: json!({"items": [
            {"kind": "failed", "count": 2, "read": false}, {"kind": "failed", "count": 1, "read": true},
            {"kind": "transcribed", "count": 9, "read": false}]}),
        ..none()
    });
    assert_eq!(words(&p, "email"), ["3 unread emails"]);
    assert_eq!(words(&p, "people"), ["1 document to file"]);
    assert_eq!(words(&p, "calendar"), ["2 invitations to answer"]);
    assert_eq!(words(&p, "todos"), ["1 overdue", "1 due today"]);
    assert_eq!(words(&p, "collections"), ["1 with something new"]);
    assert_eq!(words(&p, "automate"), ["1 step that needs your OK"]);
    assert_eq!(words(&p, "teach"), ["5 examples to check"]);
    assert_eq!(words(&p, "capture"), ["2 recordings that failed"]);
}

#[test]
fn agents_are_shown_where_they_look() {
    let p = waits(&Answers {
        agents: json!({"areas": {
            "email": {"waiting": 2, "working": ["Morning post"]}, "docs": {"waiting": 0, "working": []},
            "nowhere": {"waiting": 5, "working": []}}}),
        jobs: json!([
            {"kind": "graph", "status": "running", "title": "Build the graph"},
            {"kind": "graph", "status": "done", "title": "Old"},
            {"kind": "backup", "status": "running", "title": "Backup"}]),
        ..none()
    });
    assert_eq!(p.keys().copied().collect::<Vec<_>>(), ["email", "people"]);
    assert_eq!(p["email"].agent[0].what, "2 new things for your agents");
    assert_eq!(p["email"].working, ["Morning post"]);
    assert_eq!(p["people"].working, ["Build the graph"]);
    assert!(p["people"].you.is_empty());
}

#[test]
fn an_agent_is_shown_a_little_after_its_step_and_once() {
    let mut b = Board::default();
    let t = Instant::now();
    let (one, news) = b.start("email", "Assistant", t);
    assert!(news);
    let (two, news) = b.start("email", "Assistant", t);
    assert!(!news);
    b.stop(one, t);
    b.stop(two, t);
    let soon = t + LINGER / 2;
    let p = with(Parts::new(), b.shown(soon));
    assert_eq!(p["email"].working, ["Assistant"]);
    assert!(b.shown(t + LINGER).is_empty());
    assert!(b.start("email", "Assistant", t + LINGER).1);
}

#[test]
fn a_route_or_a_tool_belongs_to_a_part() {
    assert_eq!(part_of("/api/mail/messages/3"), Some("email"));
    assert_eq!(part_of("/api/todos?done=1"), Some("todos"));
    assert_eq!(part_of("/api/my-notes"), Some("docs"));
    assert_eq!(part_of("/api/flows/x/run"), Some("automate"));
    assert_eq!(part_of("/api/settings"), None);
    assert_eq!(part_of("/"), None);
    assert_eq!(part_of_tool("create_dataset"), "teach");
    assert_eq!(part_of_tool("search_pictures"), "photos");
    assert_eq!(part_of_tool("list_documents"), "people");
    assert_eq!(part_of_tool("search_words"), "docs");
}
