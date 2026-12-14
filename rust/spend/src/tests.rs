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

// ------------------------------------------------------------------------------------------------ the cost layer (ADR-112)

#[test]
fn a_v1_ledger_is_brought_forward() {
    let h = home("v1");
    std::fs::create_dir_all(&h).unwrap();
    {
        let c = Connection::open(h.join("spend.db")).unwrap();
        c.execute_batch(&format!("{SCHEMA}PRAGMA user_version = 1;"))
            .unwrap();
        c.execute(
            "INSERT INTO calls (at, month, day, source, model, usd, paid) VALUES (1, '2026-12', '2026-12-01', 'chat', \
             'gpt-5', 0.5, 1)",
            [],
        )
        .unwrap();
    }
    let s = Spend::open(&h).unwrap();
    let c = lock(&s.db);
    let v: i64 = c
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v, SCHEMA_VERSION);
    let (kind, usd): (String, f64) = c
        .query_row("SELECT kind, usd FROM calls", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((kind.as_str(), usd), ("model", 0.5));
    drop(c);
    // opening again changes nothing
    drop(s);
    assert!(Spend::open(&h).is_ok());
}

#[test]
fn services_are_priced_from_the_table_then_yours() {
    let h = home("svc");
    let s = Spend::open(&h).unwrap();
    let put = Use::new(Kind::Aws, "aws:s3:PutObject").quantity(1000.0, "request");
    let e = s.estimate_cost(&put);
    assert!((e.usd - 0.005).abs() < 1e-9, "{e:?}");
    assert_eq!((e.from.as_str(), e.unit.as_str()), ("table", "request"));
    let mut p = s.prices();
    p.services.push(ServicePrice {
        pattern: "aws:s3:*".into(),
        unit: "request".into(),
        usd: 0.001,
    });
    s.set_prices(&p).unwrap();
    let e = s.estimate_cost(&put);
    assert!((e.usd - 1.0).abs() < 1e-9);
    assert_eq!(e.from, "yours");
    // the caller's quote wins, a bill wins over all
    let q = Use::new(Kind::Machine, "machine:lambda:gpu_1x_a10")
        .quantity(4.0, "hour")
        .at(0.75);
    assert_eq!(s.estimate_cost(&q).usd, 3.0);
    assert_eq!(s.estimate_cost(&q.clone().usd(2.5)).from, "bill");
    // unknown: nothing counted
    let e = s.estimate_cost(&Use::new(Kind::Http, "http:example.org").quantity(5.0, "request"));
    assert_eq!((e.usd, e.from.as_str()), (0.0, "none"));
}

#[test]
fn machines_ask_for_a_grant_and_run_on_the_yes() {
    let h = home("grant");
    let s = Spend::open(&h).unwrap();
    let scope = Scope::flow("gpu", "", "pool", 0, 0).with_source("machines");
    let u = Use::new(Kind::Machine, "machine:runpod:A40")
        .what("2 hours of an A40 on RunPod")
        .quantity(2.0, "hour")
        .at(0.40);
    let g = match s.ask(&scope, &u) {
        Err(Hold::Grant(g)) => *g,
        other => panic!("expected a grant, got {:?}", other.map(|g| g.estimate)),
    };
    assert_eq!(g.state, "waiting");
    assert!((g.usd - 0.8).abs() < 1e-9);
    assert!(g.message().contains("needs your OK"));
    // asking again doesn't pile up grants
    assert!(matches!(s.ask(&scope, &u), Err(Hold::Grant(g2)) if g2.id == g.id));
    assert_eq!(s.grants(Some("waiting"), 10).len(), 1);
    // yes, up to $2
    let g = s.decide(g.id, true, Some(2.0), None, "owner", "").unwrap();
    assert_eq!((g.state.as_str(), g.cap_usd), ("yes", 2.0));
    let go = s.ask(&scope, &u).expect("the yes covers it");
    assert_eq!(go.grant, Some(g.id));
    s.record_cost(&scope, &u, Some(go));
    assert!((s.grant(g.id).unwrap().spent_usd - 0.8).abs() < 1e-9);
    // a second $0.80 fits, a third doesn't: a new grant waits
    let go = s.ask(&scope, &u).expect("still room");
    s.record_cost(&scope, &u, Some(go));
    assert!(
        matches!(s.ask(&scope, &u), Err(Hold::Grant(g3)) if g3.id != g.id && g3.state == "waiting")
    );
    // a no is said back
    let no = s.grants(Some("waiting"), 1).remove(0);
    s.decide(no.id, false, None, None, "owner", "too dear")
        .unwrap();
    let held = s.ask(&scope, &u).err().expect("said no");
    assert!(!held.waits());
    assert!(held.message().contains("You said no"));
    // the report shows it all
    let r = s.report(None);
    assert_eq!(r["kinds"][0]["kind"], "machine");
    assert!((r["kinds"][0]["paid_usd"].as_f64().unwrap() - 1.6).abs() < 1e-9);
}

#[test]
fn small_uses_go_without_asking_and_big_ones_ask() {
    let h = home("above");
    let s = Spend::open(&h).unwrap();
    let scope = Scope::default().with_source("plugin");
    let small = Use::new(Kind::Aws, "aws:s3:PutObject").quantity(10.0, "request");
    assert!(s.ask(&scope, &small).is_ok());
    let big = Use::new(Kind::Aws, "aws:s3:PutObject").quantity(1_000_000.0, "request");
    assert!(matches!(s.ask(&scope, &big), Err(Hold::Grant(_))));
    // model calls never ask: ADR-065's budgets hold them
    let model = Use::new(Kind::Model, "gpt-5").usd(50.0);
    assert!(s.ask(&scope, &model).is_ok());
}

#[test]
fn a_kind_has_its_own_month() {
    let h = home("kinds");
    let s = Spend::open(&h).unwrap();
    let mut b = s.budgets();
    b.kinds.insert("aws".into(), 0.5);
    b.grants.above_usd = None;
    s.set_budgets(&b).unwrap();
    let scope = Scope::default();
    let u = Use::new(Kind::Aws, "aws:lambda:Invoke").usd(0.4);
    let go = s.ask(&scope, &u).unwrap();
    s.record_cost(&scope, &u, Some(go));
    match s.ask(&scope, &u) {
        Err(Hold::Over(o)) => assert_eq!(o.budget, "aws month"),
        _ => panic!("the aws month is spent"),
    }
    // other kinds aren't held by it
    assert!(
        s.ask(&scope, &Use::new(Kind::Http, "http:x").usd(0.4))
            .is_ok()
    );
    let mut bad = s.budgets();
    bad.kinds.insert("boats".into(), 1.0);
    assert!(s.set_budgets(&bad).is_err());
}

#[test]
fn a_meter_writes_by_the_hour_and_stops_at_the_cap() {
    let h = home("meter");
    let s = Spend::open(&h).unwrap();
    let scope = Scope::default().with_source("machines");
    let u = Use::new(Kind::Machine, "machine:aws:g5.xlarge")
        .quantity(1.0, "hour")
        .at(1.0);
    let g = match s.ask(&scope, &u) {
        Err(Hold::Grant(g)) => *g,
        _ => panic!("machines ask"),
    };
    s.decide(g.id, true, Some(1.5), None, "owner", "").unwrap();
    let go = s.ask(&scope, &u).unwrap();
    let id = s.meter_start(&scope, &u, 1.0, Some(go));
    assert_eq!(s.meters().len(), 1);
    let start = lock(&s.db)
        .query_row("SELECT started FROM meters WHERE id = ?1", [id], |r| {
            r.get::<_, f64>(0)
        })
        .unwrap();
    let t = s.meter_tick_at(id, start + 3600.0, false);
    assert!((t.usd - 1.0).abs() < 1e-6 && t.stop.is_none(), "{t:?}");
    // the cap is $1.50: another 30 minutes reaches it
    let t = s.meter_tick_at(id, start + 5400.0, false);
    assert!(
        t.stop.as_deref().unwrap_or("").contains("you allowed"),
        "{t:?}"
    );
    let t = s.meter_tick_at(id, start + 5400.0, true);
    assert!((t.total_usd - 1.5).abs() < 1e-6);
    assert!(s.meters().is_empty());
    assert!((s.grant(g.id).unwrap().spent_usd - 1.5).abs() < 1e-6);
}

#[test]
fn a_billed_call_counts_the_bill() {
    let h = home("billed");
    let s = Spend::open(&h).unwrap();
    let t = Target::new(
        "x",
        "openrouter",
        "https://openrouter.ai/api/v1",
        "anthropic/claude-sonnet-5-5",
    );
    let e = s.record_billed(&Scope::chat(), &t, 1000, 100, 0.0123, None);
    assert!(e.paid && !e.estimated);
    assert_eq!(e.usd, 0.0123);
}

#[test]
fn a_yes_to_a_shown_price_is_the_grant() {
    let h = home("confirm");
    let s = Spend::open(&h).unwrap();
    let u = Use::new(Kind::Training, "training:runpod").usd(3.0);
    cost::confirm(Kind::Training, "training:*", "the price box");
    let go = s.ask(&Scope::default(), &u).expect("confirmed");
    let g = s.grant(go.grant.unwrap()).unwrap();
    assert_eq!(
        (g.state.as_str(), g.decided_by.as_str()),
        ("yes", "the price box")
    );
    // used once
    let other = Use::new(Kind::Training, "training:lambda").usd(3.0);
    assert!(s.ask(&Scope::default(), &other).is_err());
}
