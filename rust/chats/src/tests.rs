use std::io::Write as _;
use std::path::PathBuf;

use serde_json::{Value, json};

use crate::{App, Chat, Files, Role, Trouble, What, dates, read};

struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Home {
        let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let p = base.join(format!("fusion-chats-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Home(p)
    }

    fn zip(&self, name: &str, files: &[(&str, Vec<u8>)]) -> PathBuf {
        let p = self.0.join(name);
        let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
        for (n, b) in files {
            z.start_file(*n, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(b).unwrap();
        }
        z.finish().unwrap();
        p
    }

    fn file(&self, name: &str, text: &str) -> PathBuf {
        let p = self.0.join(name);
        std::fs::write(&p, text).unwrap();
        p
    }

    fn open(&self, p: &PathBuf) -> Files {
        Files::open(std::slice::from_ref(p), &self.0.join("work")).unwrap()
    }

    fn all(&self, p: &PathBuf) -> (Vec<Chat>, Files) {
        let mut f = self.open(p);
        let mut out = Vec::new();
        read(&mut f, &mut |c, _| {
            out.push(c);
            true
        })
        .unwrap();
        (out, f)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn said(c: &Chat) -> Vec<(&'static str, &str)> {
    c.messages
        .iter()
        .map(|m| (m.role.as_str(), m.text.as_str()))
        .collect()
}

fn node(id: &str, parent: Option<&str>, kids: &[&str], message: Value) -> (String, Value) {
    (
        id.into(),
        json!({"id": id, "parent": parent, "children": kids, "message": message}),
    )
}

fn say(role: &str, at: f64, content: Value, more: Value) -> Value {
    let mut m = json!({"author": {"role": role}, "create_time": at, "content": content, "weight": 1.0,
        "metadata": {}, "recipient": "all"});
    for (k, v) in more.as_object().unwrap() {
        m[k] = v.clone();
    }
    m
}

fn text(t: &str) -> Value {
    json!({"content_type": "text", "parts": [t]})
}

fn gpt() -> Value {
    let map: serde_json::Map<String, Value> = [
        node("root", None, &["sys"], Value::Null),
        node("sys", Some("root"), &["q"], say("system", 0.0, text(""), json!({"weight": 0.0}))),
        node(
            "q",
            Some("sys"),
            &["old", "think"],
            say(
                "user",
                1_750_000_000.5,
                json!({"content_type": "multimodal_text", "parts": [
                    {"content_type": "image_asset_pointer", "asset_pointer": "file-service://file-AbCdEf123456"},
                    "What bird is this?", null]}),
                json!({"metadata": {"attachments": [{"id": "file-AbCdEf123456", "name": "bird.jpg"}]}}),
            ),
        ),
        node("old", Some("q"), &[], say("assistant", 1_750_000_005.0, text("A gull."), json!({}))),
        node(
            "think",
            Some("q"),
            &["call"],
            say(
                "assistant",
                1_750_000_006.0,
                json!({"content_type": "thoughts", "thoughts": [{"summary": "Looking", "content": "A long bill."}]}),
                json!({}),
            ),
        ),
        node(
            "call",
            Some("think"),
            &["found"],
            say(
                "assistant",
                1_750_000_007.0,
                json!({"content_type": "code", "language": "unknown", "text": "{\"query\": \"wading birds\"}"}),
                json!({"recipient": "web.search"}),
            ),
        ),
        node(
            "found",
            Some("call"),
            &["a"],
            say("tool", 1_750_000_008.0, text("Three pages"), json!({"author": {"role": "tool", "name": "web.search"}})),
        ),
        node(
            "a",
            Some("found"),
            &["hid"],
            say(
                "assistant",
                1_750_000_009.0,
                text("It's a **heron** \u{e200}cite\u{e202}turn0search0\u{e201}. Seen 【4†source】 near lakes 【really】."),
                json!({"metadata": {"model_slug": "gpt-4o", "content_references": [
                    {"matched_text": "\u{e200}cite\u{e202}turn0search0\u{e201}", "alt": "([birds.example](https://birds.example/heron))",
                     "items": [{"url": "https://birds.example/heron", "title": "Herons"}]}]}}),
            ),
        ),
        node(
            "hid",
            Some("a"),
            &[],
            say("user", 1_750_000_010.0, text("hidden"), json!({"metadata": {"is_visually_hidden_from_conversation": true}})),
        ),
    ]
    .into_iter()
    .collect();
    json!({"title": "Bird on the lake", "create_time": 1_750_000_000.25, "update_time": 1_750_000_009.0,
        "conversation_id": "6890-aa", "current_node": "hid", "is_starred": true, "mapping": map})
}

#[test]
fn chatgpt_reads_the_branch_that_was_open_with_its_steps_and_pictures() {
    let h = Home::new("gpt");
    let second = json!({"title": null, "create_time": 1_740_000_000.0, "id": "b", "current_node": "gone",
        "mapping": {"x": {"parent": null, "children": [], "message": say("user", 0.0, text("Only a question"), json!({}))}}});
    let p = h.zip(
        "export.zip",
        &[
            (
                "conversations-000.json",
                serde_json::to_vec(&json!([gpt()])).unwrap(),
            ),
            (
                "conversations-001.json",
                serde_json::to_vec(&json!([second])).unwrap(),
            ),
            ("chat.html", b"<html>the same again</html>".to_vec()),
            (
                "user.json",
                br#"{"id": "u", "email": "someone@example.com"}"#.to_vec(),
            ),
            (
                "shared_conversations.json",
                br#"[{"id": "s", "conversation_id": "6890-aa", "title": "x"}]"#.to_vec(),
            ),
            ("file-AbCdEf123456-bird.jpg", b"\xff\xd8\xff".to_vec()),
        ],
    );
    let (all, f) = h.all(&p);
    assert_eq!(all.len(), 2);
    let c = &all[0];
    assert_eq!(
        (c.app, c.key.as_str(), c.starred),
        (App::ChatGpt, "6890-aa", true)
    );
    assert_eq!(c.url, "https://chatgpt.com/c/6890-aa");
    assert_eq!((c.created, c.updated), (1_750_000_000.25, 1_750_000_009.0));
    assert_eq!(
        said(c),
        [
            ("user", "What bird is this?"),
            (
                "assistant",
                "It's a **heron** ([birds.example](https://birds.example/heron)). Seen  near lakes 【really】."
            )
        ]
    );
    let q = &c.messages[0];
    assert_eq!(q.files.len(), 1);
    assert_eq!(q.files[0].name, "bird.jpg");
    let What::In(i) = q.files[0].what else {
        panic!()
    };
    assert_eq!(f.all[i].path, "file-AbCdEf123456-bird.jpg");
    let a = &c.messages[1];
    assert_eq!(a.model, "gpt-4o");
    let kinds: Vec<&str> = a
        .steps
        .iter()
        .map(|s| s["type"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["thinking", "tool", "result"]);
    assert_eq!(a.steps[1]["args"]["query"], "wading birds");
    assert_eq!(
        a.sources,
        [json!({"kind": "web", "url": "https://birds.example/heron", "title": "Herons"})]
    );
    // no title, no current node, no time on its message
    assert_eq!(all[1].title, "Only a question");
    assert_eq!(all[1].messages[0].at, 1_740_000_000.0);
}

#[test]
fn claude_reads_blocks_attachments_and_the_pages_it_wrote() {
    let h = Home::new("claude");
    let v = json!([
        {"uuid": "c-1", "name": "Garden plan", "created_at": "2025-09-01T08:00:00.123456Z", "updated_at": "2025-09-01T09:00:00Z",
         "chat_messages": [
            {"uuid": "m1", "sender": "human", "text": "Plan my garden", "created_at": "2025-09-01T08:00:00Z",
             "content": [{"type": "text", "text": "Plan my garden"}],
             "attachments": [{"file_name": "beds.csv", "extracted_content": "bed,size\nA,2"}], "files": [{"file_name": "yard.png"}]},
            {"uuid": "m2", "sender": "assistant", "created_at": "2025-09-01T08:01:00Z",
             "text": "```\nThis block is not supported on your current device yet.\n```\nHere it is.",
             "content": [
                {"type": "thinking", "thinking": "Two beds."},
                {"type": "tool_use", "name": "artifacts", "input": {"id": "plan", "type": "text/markdown", "title": "Plan", "command": "create", "content": "# Beds\nA: beans"}},
                {"type": "tool_result", "name": "artifacts", "content": [{"type": "text", "text": "OK"}]},
                {"type": "tool_use", "name": "artifacts", "input": {"id": "plan", "command": "update", "old_str": "beans", "new_str": "peas"}},
                {"type": "text", "text": "Here it is.", "citations": [{"title": "Peas", "url": "https://garden.example/peas"}]}]}]},
        {"uuid": "c-2", "name": "", "created_at": "2025-09-02T08:00:00Z", "updated_at": "2025-09-02T08:00:00Z", "chat_messages": []},
        {"uuid": "c-3", "name": "Two answers", "created_at": "2025-09-03T08:00:00Z", "updated_at": "2025-09-03T08:00:00Z",
         "chat_messages": [
            {"uuid": "1", "sender": "human", "text": "Hi", "parent_message_uuid": "0"},
            {"uuid": "2", "sender": "assistant", "text": "First", "parent_message_uuid": "1"},
            {"uuid": "3", "sender": "assistant", "text": "```\nThis block is not supported on your current device yet.\n```\nSecond", "parent_message_uuid": "1"}]}
    ]);
    let p = h.zip(
        "data.zip",
        &[
            ("conversations.json", serde_json::to_vec(&v).unwrap()),
            (
                "users.json",
                br#"[{"uuid": "u", "full_name": "Sam"}]"#.to_vec(),
            ),
            (
                "projects.json",
                br#"[{"uuid": "p", "name": "Home", "docs": []}]"#.to_vec(),
            ),
        ],
    );
    let (all, f) = h.all(&p);
    assert_eq!(crate::quick(&f), Some(App::Claude));
    assert_eq!(all.len(), 2, "an empty chat isn't brought");
    let c = &all[0];
    assert_eq!(
        (c.app, c.title.as_str(), c.created),
        (App::Claude, "Garden plan", 1_756_713_600.0)
    );
    assert_eq!(
        said(c),
        [("user", "Plan my garden"), ("assistant", "Here it is.")]
    );
    assert_eq!(
        c.messages[0].files[0].what,
        What::Text("bed,size\nA,2".into())
    );
    assert_eq!(c.messages[0].files[1].what, What::Missing);
    assert_eq!(c.messages[1].files.len(), 1);
    assert_eq!(c.messages[1].files[0].name, "Plan.md");
    assert_eq!(
        c.messages[1].files[0].what,
        What::Text("# Beds\nA: peas".into())
    );
    assert_eq!(
        c.messages[1].sources[0]["url"],
        "https://garden.example/peas"
    );
    assert_eq!(said(&all[1]), [("user", "Hi"), ("assistant", "Second")]);
}

const PAGE: &str = "<html><head><style>.x{}</style></head><body><div class=\"mdl-grid\">\
<div class=\"outer-cell mdl-cell mdl-cell--12-col mdl-shadow--2dp\"><div class=\"mdl-grid\"><div class=\"header-cell mdl-cell mdl-cell--12-col\"><p class=\"mdl-typography--title\">Gemini Apps<br></p></div>\
<div class=\"content-cell mdl-cell mdl-cell--6-col mdl-typography--body-1\">Prompted\u{a0}And for two people?<br>Dec 3, 2025, 10:05:00\u{202f}AM AEDT<br><p>Then <strong>double</strong> it.</p><ul><li>rice</li><li>beans</li></ul></div><div class=\"content-cell mdl-cell mdl-cell--6-col mdl-typography--body-1 mdl-typography--text-right\"></div></div></div>\
<div class=\"outer-cell mdl-cell mdl-cell--12-col mdl-shadow--2dp\"><div class=\"mdl-grid\"><div class=\"header-cell\"><p>Gemini Apps<br></p></div>\
<div class=\"content-cell mdl-typography--body-1\">Prompted\u{a0}What can I cook &amp; freeze?<br>Attached 1 file.<br>-\u{a0}<a href=\"pantry-1.png\">pantry-1.png</a><br>Dec 3, 2025, 10:00:00\u{202f}AM AEDT<br><p>Rice.</p></div></div></div>\
<div class=\"outer-cell\"><div class=\"header-cell\"><p>Gemini Apps<br></p></div><div class=\"content-cell\">Eingegebener Prompt:\u{a0}Guten Tag<br>01.12.2025, 09:00:00 MEZ<br><p>Hallo</p></div></div>\
<div class=\"outer-cell\"><div class=\"header-cell\"><p>Gemini Apps<br></p></div><div class=\"content-cell\">Created Gemini Canvas titled\u{a0}List<br>Dec 1, 2025, 9:00:00 AM GMT<br></div></div>\
<div class=\"outer-cell\"><div class=\"header-cell\"><p>Search<br></p></div><div class=\"content-cell\">Searched for\u{a0}shoes<br>Dec 1, 2025, 9:00:00 AM GMT<br></div></div>\
</div></body></html>";

#[test]
fn gemini_page_is_put_together_as_chats() {
    let h = Home::new("gemini");
    let p = h.zip(
        "takeout.zip",
        &[
            (
                "Takeout/My Activity/Gemini Apps/MyActivity.html",
                PAGE.into(),
            ),
            (
                "Takeout/My Activity/Gemini Apps/pantry-1.png",
                b"\x89PNG".to_vec(),
            ),
        ],
    );
    let (all, _) = h.all(&p);
    assert_eq!(all.len(), 2);
    assert_eq!(
        said(&all[0]),
        [("user", "Guten Tag"), ("assistant", "Hallo")]
    );
    assert_eq!(all[0].created, dates::secs(&json!("2025-12-01T08:00:00Z")));
    let c = &all[1];
    assert_eq!(c.title, "What can I cook & freeze?");
    assert_eq!(c.created, dates::secs(&json!("2025-12-02T23:00:00Z")));
    let s = said(c);
    assert_eq!(s[0].1, "What can I cook & freeze?");
    assert_eq!(s[2].1, "And for two people?");
    assert!(
        s[3].1.starts_with("Then **double** it.") && s[3].1.contains("- rice"),
        "{}",
        s[3].1
    );
    assert_eq!(c.messages[0].files[0].name, "pantry-1.png");
    assert!(matches!(c.messages[0].files[0].what, What::In(_)));
    // the same export again has the same keys
    let (again, _) = h.all(&p);
    assert_eq!(again[1].key, c.key);
}

#[test]
fn gemini_json_uses_the_chat_google_names() {
    let h = Home::new("gemini-json");
    let e = |title: &str, url: &str, time: &str, html: &str| {
        json!({"header": "Gemini Apps", "title": title, "titleUrl": url, "time": time, "products": ["Gemini Apps"],
            "safeHtmlItem": [{"html": html}]})
    };
    let v = json!([
        e("Prompted Later on", "https://gemini.google.com/app/c_0123456789abcdef", "2025-12-05T10:00:00.5Z", "<p>Sure</p>"),
        e("Prompted Something else", "https://gemini.google.com/app/fedcba9876543210", "2025-12-04T10:01:00Z", "<p>B</p>"),
        e("Prompted Start", "https://gemini.google.com/app/0123456789abcdef", "2025-12-04T10:00:00Z", "<p>A</p>"),
        {"header": "Gemini Apps", "title": "Used Gemini Apps", "time": "2025-12-01T10:00:00Z", "products": ["Gemini Apps"],
         "details": [{"name": "Request", "value": "By name"}, {"name": "Response", "value": "Yes"}]},
        {"header": "Gemini Apps", "title": "Gave feedback", "time": "2025-12-01T11:00:00Z", "products": ["Gemini Apps"]},
        {"header": "YouTube", "title": "Watched a video", "time": "2025-12-01T10:00:00Z", "products": ["YouTube"]}
    ]);
    let p = h.file("MyActivity.json", &v.to_string());
    let (all, _) = h.all(&p);
    assert_eq!(all.len(), 3);
    assert_eq!(said(&all[0]), [("user", "By name"), ("assistant", "Yes")]);
    assert_eq!(
        said(&all[1]),
        [
            ("user", "Start"),
            ("assistant", "A"),
            ("user", "Later on"),
            ("assistant", "Sure")
        ]
    );
    assert_eq!(all[1].url, "https://gemini.google.com/app/0123456789abcdef");
}

#[test]
fn ai_studio_prompts_are_chats() {
    let h = Home::new("studio");
    let p = h.file(
        "Poem about rain",
        &json!({"runSettings": {"model": "models/gemini-2.5-pro"}, "chunkedPrompt": {"chunks": [
            {"text": "A poem", "role": "user"}, {"text": "Hmm", "role": "model", "isThought": true}, {"text": "Rain falls", "role": "model"}]}})
        .to_string(),
    );
    let (all, _) = h.all(&p);
    assert_eq!(
        (all[0].title.as_str(), all[0].messages[1].model.as_str()),
        ("Poem about rain", "gemini-2.5-pro")
    );
    assert_eq!(
        said(&all[0]),
        [("user", "A poem"), ("assistant", "Rain falls")]
    );
}

#[test]
fn standard_shapes_are_read_as_json_lines_or_one_file() {
    let h = Home::new("open");
    let p = h.file(
        "all.jsonl",
        concat!(
            "\u{feff}",
            r#"{"messages": [{"role": "system", "content": "Be brief"}, {"role": "user", "content": [{"type": "text", "text": "Sum?"}]}, {"role": "assistant", "content": null, "tool_calls": [{"id": "1", "function": {"name": "add", "arguments": "{\"a\": 1}"}}]}, {"role": "tool", "tool_call_id": "1", "content": "2"}, {"role": "assistant", "content": "2"}]}"#,
            "\n",
            r#"{"id": "sg", "conversations": [{"from": "human", "value": "Hello"}, {"from": "gpt", "value": "Hi"}]}"#,
            "\n\n",
            r#"{"id": "w", "title": "Web UI", "updated_at": 1750000100, "created_at": 1750000000, "chat": {"history": {"currentId": "2", "messages": {"1": {"role": "user", "content": "Q", "parentId": null}, "2": {"role": "assistant", "content": "A", "parentId": "1", "model": "llama"}}}}}"#,
            "\n",
            r#"{"messages": [{"creator": {"name": "Sam"}, "text": "a chat between people"}]}"#,
            "\n"
        ),
    );
    let (all, _) = h.all(&p);
    assert_eq!(all.len(), 3);
    assert_eq!(said(&all[0]), [("user", "Sum?"), ("assistant", "2")]);
    let steps = &all[0].messages[1].steps;
    assert_eq!(steps[0]["text"], "Instructions: Be brief");
    assert_eq!(
        steps[2],
        json!({"type": "result", "name": "add", "text": "2"})
    );
    assert_eq!(said(&all[1]), [("user", "Hello"), ("assistant", "Hi")]);
    assert_eq!(
        (all[2].title.as_str(), all[2].messages[1].model.as_str()),
        ("Web UI", "llama")
    );
    let fusion = h.file(
        "ask.json",
        &json!({"conversations": [{"messages": [{"role": "user", "content": "When?"}, {"role": "assistant", "content": "Now"}],
            "metadata": {"source": "fusion.ask", "conversation_id": 7, "title": "Times", "created": "2026-01-01T00:00:00Z",
                "turns": [{"asked": "2026-01-01T00:00:00Z", "answered": "2026-01-01T00:01:00Z", "model": "m", "sources": [{"kind": "web", "url": "https://a.example"}], "attachments": []}]}}]})
        .to_string(),
    );
    let (all, _) = h.all(&fusion);
    assert_eq!((all[0].app, all[0].title.as_str()), (App::Fusion, "Times"));
    assert_eq!(all[0].messages[1].at - all[0].messages[0].at, 60.0);
    assert_eq!(all[0].messages[1].sources.len(), 1);
}

#[test]
fn a_broken_file_keeps_what_came_before_and_says_so() {
    let h = Home::new("broken");
    let mut t = json!([gpt()]).to_string();
    t.pop();
    t.push_str(", {\"mapping\": {");
    let (all, f) = h.all(&h.file("conversations.json", &t));
    assert_eq!(all.len(), 1);
    assert!(f.left[0].1.contains("download it again"), "{:?}", f.left);
    // and a stop is a stop
    let p = h.file("two.json", &json!([gpt(), gpt()]).to_string());
    let mut n = 0;
    let r = read(&mut h.open(&p), &mut |_, _| {
        n += 1;
        false
    });
    assert!(matches!(r, Err(Trouble::Stopped)));
    assert_eq!(n, 1);
}

#[test]
fn times_in_many_languages() {
    let at = |t: &str| dates::secs(&json!(t));
    for (line, iso) in [
        (
            "Dec 3, 2025, 10:00:00\u{202f}PM UTC",
            "2025-12-03T22:00:00Z",
        ),
        ("3 Dec 2025, 12:00:00 GMT", "2025-12-03T12:00:00Z"),
        ("Dec 3, 2025, 12:00:00 AM PST", "2025-12-03T08:00:00Z"),
        ("3 déc. 2025, 10:00:00 CET", "2025-12-03T09:00:00Z"),
        ("2025/12/03 10:00:00 JST", "2025-12-03T01:00:00Z"),
        (
            "3 de ago. de 2025, 10:00:00 GMT-03:00",
            "2025-08-03T13:00:00Z",
        ),
        ("3 juil. 2025, 10:00:00 UTC+05:30", "2025-07-03T04:30:00Z"),
        ("13/12/2025, 10:00:00 GMT", "2025-12-13T10:00:00Z"),
    ] {
        assert_eq!(dates::line(line), Some(at(iso)), "{line}");
    }
    assert_eq!(
        dates::line("2025年12月3日 10:00:00 JST").map(|t| t > 0.0),
        None
    );
    assert_eq!(dates::line("How long is 10:00:00?"), None);
    assert_eq!(
        dates::secs(&json!(1_750_000_000_123_i64)),
        1_750_000_000.123
    );
}

#[test]
fn a_long_export_is_read_a_chat_at_a_time() {
    let h = Home::new("long");
    let one = json!([gpt()]).to_string();
    let one = &one[1..one.len() - 1];
    let n = 3000;
    let p = h.file(
        "conversations.json",
        &format!("[{}]", vec![one; n].join(",")),
    );
    let mut seen = 0;
    let mut last = 0;
    read(&mut h.open(&p), &mut |c, (at, of)| {
        assert!(at >= last && at <= of);
        last = at;
        seen += 1;
        c.messages[0].role == Role::User
    })
    .unwrap();
    assert_eq!(seen, n);
}
