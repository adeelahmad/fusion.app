//! Chats brought in from other apps, kept with Ask's own (ADR-220): once, brought up to date, taken back, found, named,
//! starred, deleted, and out again in the shapes other apps read. Invented chats on a copy of the fixture's archive.

use std::path::{Path, PathBuf};

use fusion_ask::Ask;
use fusion_ask::export::{Format, Options};
use fusion_ask::kept::Which;
use serde_json::{Value, json};

struct Home {
    dir: PathBuf,
    ask: Ask,
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn home(name: &str) -> Home {
    let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
    let dir = base.join(format!("fusion-ask-chats-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home/pytts.db"),
        home.join("pytts.db"),
    )
    .unwrap();
    std::fs::write(
        home.join("config.yml"),
        format!("db: {}\n", home.join("pytts.db").display()),
    )
    .unwrap();
    let mut env = fusion_config::Env::only(&["HOME", "PATH"]);
    env.set("PYTTS_HOME", &home.to_string_lossy());
    let ask = Ask::new(env).unwrap();
    Home {
        dir,
        ask: std::sync::Arc::try_unwrap(ask).unwrap_or_else(|_| panic!("one owner")),
    }
}

/// A ChatGPT chat: what was said in turn, from `at`.
fn gpt(id: &str, title: &str, at: f64, said: &[&str]) -> Value {
    let mut map = serde_json::Map::new();
    for (i, t) in said.iter().enumerate() {
        let role = if i % 2 == 0 { "user" } else { "assistant" };
        let mut parts = vec![json!(t)];
        let mut more = json!({"model_slug": "gpt-4o"});
        if i == 0 {
            parts.insert(
                0,
                json!({"content_type": "image_asset_pointer", "asset_pointer": "file-service://file-Pic111"}),
            );
            more = json!({"attachments": [{"id": "file-Pic111", "name": "shed.png"}, {"id": "file-Gone", "name": "list.pdf"}]});
        }
        map.insert(
            i.to_string(),
            json!({"id": i.to_string(), "parent": (i > 0).then(|| (i - 1).to_string()), "children": [],
                "message": {"author": {"role": role}, "create_time": at + i as f64, "weight": 1.0, "recipient": "all",
                    "metadata": more, "content": {"content_type": if i == 0 {"multimodal_text"} else {"text"}, "parts": parts}}}),
        );
    }
    json!({"title": title, "create_time": at, "update_time": at + said.len() as f64, "conversation_id": id,
           "current_node": (said.len() - 1).to_string(), "mapping": map})
}

fn export(dir: &Path, chats: &[Value]) -> PathBuf {
    let p = dir.join("export");
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(p.join("conversations.json"), json!(chats).to_string()).unwrap();
    std::fs::write(p.join("file-Pic111-shed.png"), b"\x89PNG and the rest").unwrap();
    p
}

fn bring(h: &Home, p: &Path) -> fusion_ask::bring::Brought {
    h.ask
        .bring(&[p.to_path_buf()], &h.dir.join("work"), &mut |_| true)
        .unwrap_or_else(|e| panic!("{}", e.0))
}

fn find(h: &Home, w: Which) -> Vec<Value> {
    h.ask
        .history(&w, 100, 0)
        .unwrap_or_else(|e| panic!("{}", e.0))["chats"]
        .as_array()
        .unwrap()
        .clone()
}

fn from(app: &str) -> Which {
    Which {
        source: app.into(),
        ..Which::default()
    }
}

fn titles(v: &[Value]) -> Vec<&str> {
    v.iter().map(|c| c["title"].as_str().unwrap()).collect()
}

#[test]
fn an_export_comes_once_and_a_newer_one_brings_what_changed() {
    let h = home("again");
    let before = find(&h, Which::default()).len();
    let shed = gpt(
        "a",
        "Garden shed",
        1_750_000_000.0,
        &["How do I build a shed?", "Start with a base."],
    );
    let soup = gpt("b", "Soup", 1_750_100_000.0, &["A soup?", "Leek soup."]);
    let p = export(&h.dir, &[shed.clone(), soup.clone()]);
    let got = bring(&h, &p);
    assert_eq!((got.added(), got.updated, got.same), (2, 0, 0));
    // the picture is in the export once and in both chats
    assert_eq!((got.files, got.missing), (2, 2));
    assert_eq!(
        got.says(),
        "Brought in 2 chats from ChatGPT. The export names 2 files it doesn't have."
    );
    let all = find(&h, from("chatgpt"));
    assert_eq!(titles(&all), ["Soup", "Garden shed"]);
    assert_eq!(all[1]["url"], "https://chatgpt.com/c/a");
    let id = all[1]["id"].as_i64().unwrap();
    assert_eq!(find(&h, Which::default()).len(), before + 2);

    let again = bring(&h, &p);
    assert_eq!((again.added(), again.same), (0, 2));
    assert_eq!(again.says(), "Every chat in it was already here.");

    // named and starred here, then gone on in ChatGPT
    h.ask
        .change_chat(id, &json!({"title": "My shed", "starred": true}))
        .unwrap_or_else(|e| panic!("{}", e.0));
    let more = gpt(
        "a",
        "Garden shed plans",
        1_750_000_000.0,
        &[
            "How do I build a shed?",
            "Start with a base.",
            "And the roof?",
            "Felt it.",
        ],
    );
    let got = bring(&h, &export(&h.dir, &[more, soup]));
    assert_eq!((got.added(), got.updated, got.same), (0, 1, 1));
    let all = find(&h, from("chatgpt"));
    let c = all.iter().find(|c| c["id"] == id).unwrap();
    assert_eq!(
        (c["title"].as_str(), c["starred"].as_bool()),
        (Some("My shed"), Some(true))
    );
    assert_eq!(c["questions"], 2);
}

#[test]
fn chats_are_found_by_word_and_by_app_and_deleted_for_good() {
    let h = home("find");
    let p = export(
        &h.dir,
        &[
            gpt(
                "a",
                "Garden shed",
                1_750_000_000.0,
                &["How do I build a shed?", "Start with a concrete base."],
            ),
            gpt(
                "b",
                "Soup",
                1_750_100_000.0,
                &["A soup?", "Leek 100% soup."],
            ),
        ],
    );
    bring(&h, &p);
    let q = |q: &str| Which {
        q: q.into(),
        ..Which::default()
    };
    let got = find(&h, q("concrete SHED"));
    assert_eq!(titles(&got), ["Garden shed"]);
    assert!(got[0]["snippet"].as_str().unwrap().contains("concrete"));
    assert_eq!(titles(&find(&h, q("100%"))), ["Soup"]);
    assert!(find(&h, q("concrete leek")).is_empty());
    let id = got[0]["id"].as_i64().unwrap();
    let kept = h.dir.join(format!("home/ask-chats/{id}/files/shed.png"));
    assert!(kept.is_file());
    h.ask.delete_chat(id).unwrap_or_else(|e| panic!("{}", e.0));
    assert!(!kept.exists());
    assert_eq!(titles(&find(&h, from("chatgpt"))), ["Soup"]);
    assert!(h.ask.delete_chat(id).is_err());
    assert!(h.ask.change_chat(id, &json!({"title": "x"})).is_err());
}

#[test]
fn undo_takes_back_only_what_that_import_added() {
    let h = home("undo");
    let before = find(&h, Which::default()).len();
    let one = gpt("a", "One", 1_750_000_000.0, &["1?", "1."]);
    bring(&h, &export(&h.dir, std::slice::from_ref(&one)));
    let two = gpt("b", "Two", 1_750_000_100.0, &["2?", "2."]);
    let got = bring(&h, &export(&h.dir, &[one, two]));
    assert_eq!(got.added(), 1);
    let (gone, stayed) = h
        .ask
        .unbring(&got.batch)
        .unwrap_or_else(|e| panic!("{}", e.0));
    assert_eq!((gone, stayed), (1, 0));
    assert_eq!(titles(&find(&h, from("chatgpt"))), ["One"]);
    assert_eq!(find(&h, Which::default()).len(), before + 1);
}

#[test]
fn what_goes_out_comes_back_the_same() {
    let h = home("round");
    let p = export(
        &h.dir,
        &[
            gpt(
                "a",
                "Garden shed",
                1_750_000_000.0,
                &["How do I build a shed?", "Start with a base."],
            ),
            gpt("b", "Soup", 1_750_100_000.0, &["A soup?", "Leek soup."]),
        ],
    );
    bring(&h, &p);
    for format in [
        Format::ChatGpt,
        Format::ShareGpt,
        Format::Json,
        Format::Jsonl,
    ] {
        let o = Options {
            format,
            combine: true,
            system: false,
            steps: true,
        };
        let out = h
            .ask
            .export_chats(&json!("from:chatgpt"), &o)
            .unwrap_or_else(|e| panic!("{}", e.0));
        let to = h.dir.join(&out.name);
        std::fs::write(&to, &out.bytes).unwrap();
        // into another archive: every word is there
        let other = home(&format!("round-{}", out.name.replace('.', "-")));
        let got = bring(&other, &to);
        assert_eq!(got.added(), 2, "{}: {}", out.name, got.says());
        let all = find(
            &other,
            Which {
                q: "leek".into(),
                ..Which::default()
            },
        );
        assert_eq!(all.len(), 1, "{}", out.name);
        // (JSON Lines is only the messages, as training wants them)
        if matches!(format, Format::ChatGpt | Format::Json) {
            assert_eq!(all[0]["title"], "Soup", "{}", out.name);
        }
        let _ = std::fs::remove_file(&to);
    }
    // this archive's own export brought back into it adds nothing
    for format in [
        Format::Json,
        Format::ChatGpt,
        Format::Jsonl,
        Format::ShareGpt,
    ] {
        let o = Options {
            format,
            combine: true,
            system: false,
            steps: true,
        };
        let out = h
            .ask
            .export_chats(&json!("all"), &o)
            .unwrap_or_else(|e| panic!("{}", e.0));
        let to = h.dir.join(&out.name);
        std::fs::write(&to, &out.bytes).unwrap();
        let n = find(&h, Which::default()).len();
        let got = bring(&h, &to);
        assert_eq!(
            (got.added(), find(&h, Which::default()).len()),
            (0, n),
            "{}",
            got.says()
        );
    }
    // a chat that begins the same and goes on otherwise is another one
    let to = h.dir.join("other.jsonl");
    let said = json!({"messages": [{"role": "user", "content": "A soup?"}, {"role": "assistant", "content": "Tomato soup."}]});
    std::fs::write(&to, said.to_string()).unwrap();
    assert_eq!(bring(&h, &to).added(), 1);
}

#[test]
fn a_file_that_is_no_chat_says_so() {
    let h = home("none");
    let p = h.dir.join("notes.json");
    std::fs::write(&p, r#"{"a": 1}"#).unwrap();
    let e = h
        .ask
        .bring(&[p], &h.dir.join("work"), &mut |_| true)
        .err()
        .unwrap();
    assert!(e.0.contains("ChatGPT"), "{}", e.0);
}
