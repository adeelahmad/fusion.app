//! A chat brought into a locked library (ADR-150, ADR-220): its picture is kept locked, and reads as it was. In a
//! program of its own, since the key belongs to the whole process.

use std::path::PathBuf;

use fusion_ask::Ask;
use serde_json::json;

#[test]
fn a_picture_that_comes_with_a_chat_is_locked_too() {
    let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
    let dir = base.join(format!("fusion-ask-chats-locked-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (home, export) = (dir.join("home"), dir.join("export"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&export).unwrap();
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

    let picture = b"\x89PNG and a shed";
    std::fs::write(export.join("file-Pic111-shed.png"), picture).unwrap();
    let chat = json!([{"title": "Shed", "create_time": 1_750_000_000.0, "update_time": 1_750_000_001.0,
        "conversation_id": "a", "current_node": "0", "mapping": {"0": {"id": "0", "parent": null, "children": [],
            "message": {"author": {"role": "user"}, "create_time": 1_750_000_000.0, "weight": 1.0, "recipient": "all",
                "metadata": {"attachments": [{"id": "file-Pic111", "name": "shed.png"}]},
                "content": {"content_type": "multimodal_text", "parts": [
                    {"content_type": "image_asset_pointer", "asset_pointer": "file-service://file-Pic111"}, "How do I build this?"]}}}}}]);
    std::fs::write(export.join("conversations.json"), chat.to_string()).unwrap();

    fusion_crypt::door::use_key(&[7; 32], true);
    let got = ask
        .bring(&[export], &dir.join("work"), &mut |_| true)
        .unwrap_or_else(|e| panic!("{}", e.0));
    assert_eq!((got.added(), got.files), (1, 1));
    let kept = ask.attachments_dir(got.only.unwrap()).join("shed.png");
    assert!(fusion_crypt::door::looks_locked(&kept));
    assert_eq!(fusion_crypt::door::read(&kept).unwrap(), picture);
    let _ = std::fs::remove_dir_all(&dir);
}
