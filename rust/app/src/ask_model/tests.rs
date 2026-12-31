use fusion_calls::held_out::done;

use super::*;

fn home(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fusion-ask-model-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&d).ok();
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn catalogue(home: &Path) -> Store {
    Store::new(&home.join("pytts.db").to_string_lossy())
        .and_then(Store::open)
        .unwrap()
}

fn run(id: &str, provider: &str, asked: &str, calls: Vec<(&str, Value)>) -> Run {
    Run {
        run: id.into(),
        asked: asked.into(),
        at: 1_798_500_000.0,
        provider: provider.into(),
        base_url: String::new(),
        calls: calls.into_iter().map(|(n, a)| (n.into(), a)).collect(),
    }
}

/// What a past question teaches: what it changed rather than what it looked up first, and nothing the request
/// itself didn't say.
#[test]
fn a_request_teaches_what_it_said() {
    let own = fusion_reads::llm::BUILTIN;
    let tag = ("tag_add", json!({"add": ["garden"], "target": "m4"}));
    let asked = "tag recording 4 with garden";
    let want = Some(vec![(tag.0.to_string(), tag.1.clone())]);
    assert_eq!(lesson(&run("a", own, asked, vec![tag.clone()])), want);
    // through do_action, after a look at the tags
    let around = vec![
        ("tags", json!({})),
        ("do_action", json!({"action": "tag_add", "args": tag.1})),
    ];
    assert_eq!(lesson(&run("b", own, asked, around)), want);
    // it knew the file from somewhere else
    assert_eq!(
        lesson(&run("c", own, "tag it with garden", vec![tag])),
        None
    );
    // only the archive was searched
    let search = vec![("search_words", json!({"query": "roof"}))];
    assert_eq!(lesson(&run("d", own, "who fixed the roof", search)), None);
}

#[test]
fn whose_words_may_teach() {
    assert!(may_teach(fusion_reads::llm::BUILTIN, ""));
    assert!(may_teach("ollama", ""));
    assert!(may_teach("openai", "http://localhost:1234/v1"));
    assert!(!may_teach("openai", ""));
    assert!(!may_teach("openai", "https://models.example.com/v1"));
    assert!(!may_teach("anthropic", ""));
    assert!(!may_teach("", "")); // (its endpoint was removed: nobody knows any more)
}

/// Picked requests are rows of the dataset, once each, and come back as what they were.
#[test]
fn picked_requests_are_kept_and_read_back() {
    let h = home("picked");
    let st = catalogue(&h);
    let own = fusion_reads::llm::BUILTIN;
    let runs = vec![
        run(
            "r1",
            own,
            "tag recording 4 with garden",
            vec![("tag_add", json!({"add": ["garden"], "target": "m4"}))],
        ),
        run(
            "r2",
            "openai",
            "pause everything",
            vec![("pause", json!({}))],
        ),
        run("r3", own, "back up now", vec![("backup_now", json!({}))]),
    ];
    let v = requests(&st, &runs).unwrap();
    assert_eq!(v["others"], 1);
    assert_eq!(v["requests"].as_array().unwrap().len(), 2);
    assert_eq!(Asks.corrections(&st, &h).unwrap(), 0);

    let ids = ["r1".to_string(), "r2".into()];
    assert_eq!(pick(&st, &runs, &ids).unwrap()["added"], 1);
    assert!(pick(&st, &runs, &ids).is_err());
    assert_eq!(Asks.corrections(&st, &h).unwrap(), 1);
    let v = requests(&st, &runs).unwrap();
    assert_eq!(v["requests"][0]["picked"], true);
    assert_eq!(v["requests"][1]["picked"], false);

    let rows = kept(&st, None).unwrap();
    let back = request(&rows[0]).unwrap();
    assert_eq!(back.asked, "tag recording 4 with garden");
    assert_eq!(
        back.calls,
        [(
            "tag_add".to_string(),
            json!({"add": ["garden"], "target": "m4"})
        )]
    );
    assert!(back.days.starts_with("Today is "), "{}", back.days);
    // what it came to is right by its own measure
    let c = case(&back);
    let specs = [fusion_actions::action("tag_add").unwrap().spec()];
    let did = done(&calls::write(&back.calls), &specs, &back.asked);
    assert!(held_out::mark(&c, &did).right);
    // one someone edited into something Fusion doesn't know teaches nothing
    let broken = json!({"input": "do it", "output": "launch_rocket {}", "data": {}});
    assert!(request(&broken).is_none());
}

#[test]
fn another_way_still_says_it_all() {
    let r = practice::Request {
        asked: "tag recording 4 with garden".into(),
        days: held_out::DAYS.into(),
        calls: vec![("tag_add".into(), json!({"add": ["garden"], "target": "m4"}))],
    };
    assert!(means_the_same("put the garden tag on recording 4", &r));
    assert!(!means_the_same("put a tag on recording 4", &r));
    assert!(!means_the_same("tag recording 5 with garden", &r));
}

/// Only a whole one that learned to be asked the way Ask asks is used, and only with the model it was taught on.
#[test]
fn one_is_used_only_where_it_fits() {
    let h = home("using");
    let st = catalogue(&h);
    let put = |name: &str, base: &str, wording: u32, done: bool| {
        let dir = folder(&h, name).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let m = Made {
            base: base.into(),
            wording,
            done,
            ..Made::default()
        };
        write(&dir.join("made.json"), &m).unwrap();
    };
    let small = Own::named("").base;
    put("a1", small, calls::WORDING, true);
    put("a2", small, calls::WORDING, false);
    put("a3", small, calls::WORDING + 1, true);
    assert!(folder(&h, "../a1").is_none());
    assert_eq!(Asks.in_use(&h), None);
    assert!(Asks.switch(&st, &h, Some("a2")).is_err());
    assert!(Asks.switch(&st, &h, Some("a3")).is_err());
    Asks.switch(&st, &h, Some("a1")).unwrap();
    assert_eq!(Asks.in_use(&h).as_deref(), Some("a1"));
    assert_eq!(with(&h, "").as_deref(), Some("ask/a1"));
    assert_eq!(with(&h, chat::MODEL).as_deref(), Some("ask/a1"));
    assert_eq!(with(&h, chat::MODEL_4B), None);
    Asks.switch(&st, &h, None).unwrap();
    assert_eq!(with(&h, "").as_deref(), Some("ask/fusion"));
}

/// The one that comes with Fusion fits the model and the wording Ask uses, reads whole, and can be turned off.
#[test]
fn one_comes_with_fusion() {
    let h = home("inside");
    assert_eq!(
        INSIDE_WORDING,
        calls::WORDING,
        "Ask's wording changed: teach the model again and put it in assets/ask"
    );
    assert_eq!(with(&h, chat::MODEL).as_deref(), Some("ask/fusion"));
    assert_eq!(with(&h, "").as_deref(), Some("ask/fusion"));
    assert_eq!(with(&h, chat::MODEL_4B), None);
    assert_eq!(with(&h, fusion_ml::gemma4::MODEL), None);
    assert_eq!(
        taught_on("ask/fusion").map(|o| o.name),
        Some(Own::named(chat::MODEL).name)
    );
    let (config, weights) = INSIDE_FILES;
    let lora =
        fusion_candle::qwen::Lora::read(config, weights, &fusion_candle::Device::Cpu).unwrap();
    assert_eq!(lora.base, Own::named(chat::MODEL).base);
    assert_eq!(lora.pairs.len(), 8 * 7);

    assert!(!turned_off(&h));
    std::fs::write(h.join("ask.json"), r#"{"models": {"untaught": true}}"#).unwrap();
    assert!(turned_off(&h));
}

#[test]
fn spread_evenly() {
    assert_eq!(spread((0..3).collect::<Vec<_>>(), 5), [0, 1, 2]);
    let s = spread((0..149).collect::<Vec<i32>>(), 48);
    assert_eq!(s.len(), 48);
    assert!(s[0] < 5 && s[47] > 140, "{s:?}");
}

#[test]
fn how_long_is_left() {
    let left = |done, took, left| super::time_left(done, Duration::from_secs(took), left);
    assert_eq!(left(2, 20, 100), "");
    assert_eq!(left(10, 100, 3), ", about a minute left at most");
    assert_eq!(left(10, 100, 60), ", about 10 minutes left at most");
    assert_eq!(left(10, 100, 1516), ", about 4 hours left at most");
}
