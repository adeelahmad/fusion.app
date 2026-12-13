use super::*;

fn home(name: &str) -> PathBuf {
    let base = std::env::var_os("TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target"));
    let p = base.join(format!("spend-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    p
}

fn claude() -> Target {
    Target::new("main", "anthropic", "", "claude-sonnet-5-5")
}

#[test]
fn prices_in_order() {
    let mut p = Prices::default();
    // the table
    let t = claude();
    let price = p.price(&t);
    assert_eq!(
        (price.input, price.output, price.from.as_str()),
        (2.0, 10.0, "table")
    );
    assert!(price.paid && price.estimated);
    // a router's id and Bedrock's
    assert_eq!(
        p.price(&Target::new(
            "x",
            "openrouter",
            "",
            "anthropic/claude-opus-5-5"
        ))
        .input,
        4.0
    );
    assert_eq!(
        p.price(&Target::new(
            "x",
            "custom",
            "",
            "us.anthropic.claude-haiku-5-5"
        ))
        .input,
        0.10
    );
    // longest start wins
    assert_eq!(
        p.price(&Target::new("x", "openai", "", "gpt-5-mini")).input,
        0.25
    );
    // local servers are free
    let ollama = Target::new("lan", "ollama", "http://localhost:11434/v1", "qwen3:8b");
    assert!(!p.price(&ollama).paid);
    assert!(
        !p.price(&Target::new(
            "x",
            "custom",
            "http://192.168.1.20:8080/v1",
            "gpt-5"
        ))
        .paid
    );
    // an unknown cloud model: the fallback, estimated
    let odd = Target::new("x", "custom", "https://api.example.com/v1", "mystery-1");
    assert_eq!(p.price(&odd).from, "fallback");
    // the user's model entry, then the endpoint's
    p.models.push(ModelPrice {
        pattern: "claude-sonnet-*".into(),
        input: 1.0,
        output: 2.0,
        paid: true,
    });
    assert_eq!(p.price(&t).from, "model");
    p.endpoints.insert(
        "main".into(),
        EndpointPrice {
            paid: Some(false),
            ..Default::default()
        },
    );
    assert!(!p.price(&t).paid);
    // a local server the user says is paid
    p.endpoints.insert(
        "ollama".into(),
        EndpointPrice {
            paid: Some(true),
            input: Some(0.5),
            output: Some(1.0),
        },
    );
    assert_eq!(p.price(&ollama).input, 0.5);
}

#[test]
fn glob_matches() {
    assert!(prices::glob("gpt-5*", "GPT-5-mini"));
    assert!(prices::glob("*/claude-*", "openrouter/claude-x"));
    assert!(prices::glob("a*c*e", "abcde"));
    assert!(!prices::glob("a*c*e", "abcdf"));
    assert!(!prices::glob("gpt-5", "gpt-5-mini"));
}

#[test]
fn ledger_state_and_guard() {
    let h = home("guard");
    let s = Spend::open(&h).unwrap();
    let scope = Scope::flow("notes", "r1", "llm", 7, 42);
    // no budget: everything goes through
    let k = s.guard(&scope, &claude(), 1_000_000, 0).unwrap();
    assert!((k.usd - 2.0).abs() < 1e-9);
    s.record(&scope, &claude(), 1_000_000, 100_000, Some(k));
    let st = s.state(&scope);
    assert!((st.spent_month - 3.0).abs() < 1e-9, "{st:?}");
    assert!((st.spent_run - 3.0).abs() < 1e-9);
    assert!((st.spent_item - 3.0).abs() < 1e-9);
    assert_eq!(st.remaining, None);
    // free calls are written, never counted
    s.record(
        &scope,
        &Target::new("main", "ollama", "", "llama"),
        5000,
        5000,
        None,
    );
    assert!((s.state(&scope).spent_month - 3.0).abs() < 1e-9);
    assert_eq!(s.state(&scope).tokens_month, 1_110_000);

    // a run budget of $4: a $2 call passes and holds, a second is refused while the first runs
    let mut b = Budgets {
        run_usd: Some(4.0),
        ..Default::default()
    };
    s.set_budgets(&b).unwrap();
    let held = s.guard(&scope, &claude(), 500_000, 0).unwrap();
    assert!((s.state(&scope).spent_run - 4.0).abs() < 1e-9);
    let over = s.guard(&scope, &claude(), 500_000, 0).err().unwrap();
    assert_eq!(over.budget, "run");
    assert!(over.queue);
    assert!(
        over.message().contains("run's AI budget"),
        "{}",
        over.message()
    );
    drop(held);
    assert!((s.state(&scope).spent_run - 3.0).abs() < 1e-9);
    // another run isn't held back by it
    let other = Scope::flow("notes", "r2", "llm", 1, 42);
    assert!(s.guard(&other, &claude(), 1_000_000, 0).is_ok());
    // a free call always passes
    assert!(
        s.guard(
            &scope,
            &Target::new("main", "ollama", "", "llama"),
            10_000_000,
            0
        )
        .is_ok()
    );

    // the workflow's month budget, then the month's; stop instead of queue
    b.flows.insert(
        "notes".into(),
        FlowBudget {
            month_usd: Some(3.5),
            ..Default::default()
        },
    );
    b.run_usd = None;
    b.on_over = OnOver::Stop;
    s.set_budgets(&b).unwrap();
    let over = s.guard(&other, &claude(), 500_000, 0).err().unwrap();
    assert_eq!(
        (over.budget.as_str(), over.queue),
        ("workflow month", false)
    );
    b.month_usd = Some(1.0);
    s.set_budgets(&b).unwrap();
    assert_eq!(
        s.guard(&Scope::chat(), &claude(), 1, 0)
            .err()
            .unwrap()
            .budget,
        "month"
    );
    // the chat has no run or item budget
    assert_eq!(s.state(&Scope::chat()).limit_run, None);
    // budgets below 0 are refused
    assert!(
        s.set_budgets(&Budgets {
            month_usd: Some(-1.0),
            ..Default::default()
        })
        .is_err()
    );

    let r = s.report(None);
    assert_eq!(r["total"]["calls"], json!(2));
    assert_eq!(r["flows"][0]["flow"], json!("notes"));
    let run = s.run("r1");
    assert_eq!(run["flow"], json!("notes"));
    assert_eq!(run["nodes"][0]["node"], json!("llm"));
    let _ = std::fs::remove_dir_all(&h);
}

#[test]
fn item_budget_per_resource() {
    let h = home("item");
    let s = Spend::open(&h).unwrap();
    s.set_budgets(&Budgets {
        item_usd: Some(1.0),
        ..Default::default()
    })
    .unwrap();
    let a = Scope::flow("f", "r", "n", 1, 10);
    let b = Scope::flow("f", "r", "n", 2, 11);
    s.record(&a, &claude(), 400_000, 0, None);
    assert_eq!(
        s.guard(&a, &claude(), 200_000, 0).err().map(|o| o.budget),
        Some("item".into())
    );
    assert!(s.guard(&b, &claude(), 200_000, 0).is_ok());
    let _ = std::fs::remove_dir_all(&h);
}

#[test]
fn month_dates() {
    use chrono::TimeZone;
    let h = home("dates");
    let s = Spend::open(&h).unwrap();
    let at = Local
        .with_ymd_and_hms(2026, 2, 10, 12, 0, 0)
        .single()
        .unwrap();
    let st = s.state_at(&Scope::chat(), at, false);
    assert_eq!(
        (
            st.month.as_str(),
            st.day_of_month,
            st.days_in_month,
            st.days_left
        ),
        ("2026-02", 10, 28, 18)
    );
    assert_eq!(st.weekday, 2);
    let _ = std::fs::remove_dir_all(&h);
}

#[tokio::test]
async fn scope_reaches_the_task() {
    assert_eq!(current(), None);
    let got = scoped(Scope::flow("f", "r", "n", 1, 2), async { current() }).await;
    assert_eq!(got.map(|s| s.flow), Some("f".into()));
}
