//! End to end with invented mail only: a scripted IMAP server on 127.0.0.1, an account set up through `/api/mail`,
//! its new messages taken once each into a copy of the fixture's catalogue, then the email nodes over one of them
//! (facts, the attachments of the kinds the account takes, text, people linked to a person the catalogue knows).

#[path = "../tests/support/fake_server.rs"]
mod fake_server;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fusion_flow::step::{Shard, Step, StepCtx, StepEnv, StepOutputs};
use fusion_flow::{Checkpoint, ResourceView, Resources, RunId, StepError};
use fusion_reads::api::{Api, Reply, Request};
use fusion_resources::engine::{self, CatalogueResources};
use fusion_steps::App;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use fake_server::{PASSWORD, Shared, USER, serve};

/// A folder of the test's own (under TMPDIR), gone when dropped.
pub(crate) struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn dir(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!(
        "fusion-mail-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    Dir(d)
}

/// A home with a copy of the fixture's catalogue and config, and an `Api` over it.
pub(crate) fn fixture(d: &Dir) -> (PathBuf, Arc<Api>) {
    let home = d.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let fx = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home"));
    std::fs::copy(fx.join("pytts.db"), home.join("pytts.db")).unwrap();
    std::fs::copy(fx.join("config.yml"), home.join("config.yml")).unwrap();
    let mut env = fusion_config::Env::default();
    env.set("HOME", &d.0.to_string_lossy());
    env.set("PYTTS_HOME", &home.to_string_lossy());
    env.set("PYTTS_CACHE", &d.0.join("cache").to_string_lossy());
    (home, Arc::new(Api::new(env, None, None)))
}

pub(crate) fn call(
    api: &Arc<Api>,
    route: &str,
    params: &[(&str, &str)],
    body: Value,
) -> (u16, Value) {
    let req = Request {
        method: route.split(' ').next().unwrap_or("GET").to_string(),
        params: params
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<HashMap<_, _>>(),
        query: Vec::new(),
        headers: Vec::new(),
        body: if body.is_null() {
            Vec::new()
        } else {
            body.to_string().into_bytes()
        },
        scheme: "http".into(),
    };
    match crate::api::route(api, route, &req).unwrap().unwrap() {
        Reply::Json { status, body } => (status, pycompat::to_json(&body)),
        _ => panic!("not JSON"),
    }
}

struct AppHost(App);

impl fusion_flow::Host for AppHost {
    fn as_any(&self) -> &dyn std::any::Any {
        &self.0
    }
}

#[derive(Default)]
struct Kept(Mutex<Option<Value>>);

impl Checkpoint for Kept {
    fn load(&self) -> Option<Value> {
        self.0.lock().unwrap().clone()
    }

    fn save(&self, state: &Value) -> Result<(), StepError> {
        *self.0.lock().unwrap() = Some(state.clone());
        Ok(())
    }
}

/// The Inbox, showing `show`.
fn inbox_shown(api: &Arc<Api>, show: &str) -> Value {
    let req = Request {
        method: "GET".into(),
        params: HashMap::new(),
        query: vec![("show".into(), show.into())],
        headers: Vec::new(),
        body: Vec::new(),
        scheme: "http".into(),
    };
    match crate::api::route(api, "GET /api/mail/inbox", &req)
        .unwrap()
        .unwrap()
    {
        Reply::Json { body, .. } => pycompat::to_json(&body),
        _ => panic!("the Inbox didn't answer JSON"),
    }
}

async fn run(step: &dyn Step, env: &StepEnv, r: &ResourceView) -> Result<StepOutputs, StepError> {
    let params = json!({});
    let shard = Shard::whole();
    let run = RunId("test-run".into());
    let progress = |_: f64| {};
    let kept = Kept::default();
    let ctx = StepCtx {
        resource: r,
        params: &params,
        shard: &shard,
        run: &run,
        node: "n",
        item: 1,
        attempt: 1,
        cancel: CancellationToken::new(),
        work_dir: env.work_root.join(step.spec().kind.replace('.', "-")),
        env,
        progress: &progress,
        checkpoint: &kept,
    };
    step.run(ctx, Default::default()).await
}

const WITH_ATTACHMENTS: &str = "From: \"Ada Lovelace\" <ada@example.com>\r\n\
To: Charles Babbage <charles@example.com>, team@example.com\r\n\
Subject: Notes on the engine\r\n\
Date: Mon, 5 Oct 2026 09:30:00 +0000\r\n\
Message-ID: <engine-1@example.com>\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=\"b1\"\r\n\
\r\n\
--b1\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
The analytical engine weaves algebraic patterns.\r\n\
--b1\r\n\
Content-Type: audio/mpeg\r\n\
Content-Disposition: attachment; filename=\"voice note.mp3\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
SUQzBAAAAAAAAA==\r\n\
--b1\r\n\
Content-Type: application/pdf\r\n\
Content-Disposition: attachment; filename=\"../plans.pdf\"\r\n\
\r\n\
%PDF-1.4 invented\r\n\
--b1--\r\n";

const PLAIN: &str = "From: charles@example.com\r\nTo: ada@example.com\r\nSubject: Re: Notes\r\n\
Date: Tue, 6 Oct 2026 10:00:00 +0000\r\nMessage-ID: <engine-2@example.com>\r\n\
In-Reply-To: <engine-1@example.com>\r\n\r\nThank you.\r\n";

#[tokio::test(flavor = "multi_thread")]
async fn an_account_takes_new_mail_once_and_the_email_nodes_read_it() {
    let d = dir("e2e");
    let (home, api) = fixture(&d);

    // a person the catalogue knows, by the name the sender goes by
    let st = api.store().unwrap();
    fusion_reads::db::exec(
        &st,
        "INSERT INTO voices(name, created, updated) VALUES ('Ada Lovelace', 0, 0)",
        &[],
    )
    .unwrap();
    fusion_reads::db::commit(&st).unwrap();

    let shared = Shared::default();
    shared
        .lock()
        .unwrap()
        .messages
        .insert(3, WITH_ATTACHMENTS.as_bytes().to_vec());
    let port = serve(shared.clone());

    // a bad account is refused, saying why
    let (status, bad) = call(
        &api,
        "POST /api/mail/accounts",
        &[],
        json!({"host": "imap.example.com", "user": "x@example.com", "tls": "none"}),
    );
    assert_eq!(status, 400, "{bad}");
    assert!(
        bad["error"].as_str().unwrap().contains("clear text"),
        "{bad}"
    );

    // set up: tried at once, the password kept apart, only recordings taken from attachments
    let (status, added) = call(
        &api,
        "POST /api/mail/accounts",
        &[],
        json!({"host": "127.0.0.1", "port": port, "tls": "none", "user": USER, "secret": PASSWORD,
               "backfill": true, "kinds": ["audio"], "flows": {"transcription": false}}),
    );
    assert_eq!(status, 200, "{added}");
    assert_eq!(added["test"]["ok"], json!(true), "{added}");
    let id = added["account"]["id"].as_str().unwrap().to_string();
    assert_eq!(id, "user");
    assert_eq!(added["account"]["has_secret"], json!(true));
    let saved = std::fs::read_to_string(home.join(crate::settings::FILE)).unwrap();
    assert!(!saved.contains(PASSWORD), "{saved}");
    let (_, listed) = call(&api, "GET /api/mail", &[], Value::Null);
    assert!(!listed.to_string().contains(PASSWORD));
    assert_eq!(listed["accounts"][0]["watch_path"], json!("imap:user"));

    // a wrong password is a plain failure, and nothing is kept
    let (_, wrong) = call(
        &api,
        "POST /api/mail/accounts/{id}/test",
        &[("id", &id)],
        json!({"secret": "nope"}),
    );
    assert_eq!(wrong["ok"], json!(false));
    assert!(
        wrong["error"].as_str().unwrap().contains("login"),
        "{wrong}"
    );

    // look now: the message is taken and catalogued, left unread
    let (status, looked) = call(
        &api,
        "POST /api/mail/accounts/{id}/look",
        &[("id", &id)],
        Value::Null,
    );
    assert_eq!(status, 200, "{looked}");
    assert_eq!(looked["taken"], json!(1));
    let commands = shared.lock().unwrap().commands.clone();
    assert!(
        commands.iter().any(|c| c == "UID FETCH 3 BODY.PEEK[]"),
        "{commands:?}"
    );
    assert!(
        !commands.iter().any(|c| c.starts_with("UID STORE")),
        "{commands:?}"
    );

    // a new message arrives: only it is taken; looking again takes nothing
    shared
        .lock()
        .unwrap()
        .messages
        .insert(4, PLAIN.as_bytes().to_vec());
    let (_, looked) = call(
        &api,
        "POST /api/mail/accounts/{id}/look",
        &[("id", &id)],
        Value::Null,
    );
    assert_eq!(looked["taken"], json!(1));
    let (_, looked) = call(
        &api,
        "POST /api/mail/accounts/{id}/look",
        &[("id", &id)],
        Value::Null,
    );
    assert_eq!(looked["taken"], json!(0));

    // the Inbox: the one with attachments was taken in; the plain thank-you (no one known in it) held back, not a
    // resource, still there to read; imported by hand and assigned to a person, it becomes one
    let count =
        |sql: &str| fusion_reads::db::i(&fusion_reads::db::scalar(&st, sql, &[]).unwrap()).unwrap();
    assert_eq!(
        count("SELECT COUNT(*) FROM resources WHERE watch_path = 'imap:user'"),
        1
    );
    let (status, shown) = call(&api, "GET /api/mail/inbox", &[], Value::Null);
    assert_eq!(status, 200, "{shown}");
    assert_eq!(
        (shown["relevant"].clone(), shown["held"].clone()),
        (json!(1), json!(1))
    );
    assert_eq!(shown["items"][0]["subject"], json!("Notes on the engine"));
    assert!(
        shown["items"][0]["reasons"][0]
            .as_str()
            .unwrap()
            .starts_with("2 attachments, among them a recording"),
        "{shown}"
    );
    let held = inbox_shown(&api, "held");
    assert_eq!(held["items"].as_array().unwrap().len(), 1, "{held}");
    assert_eq!(held["items"][0]["subject"], json!("Re: Notes"));
    assert_eq!(held["items"][0]["relevant"], json!(false));
    assert_eq!(held["items"][0]["resource_id"], Value::Null);
    let held_id = held["items"][0]["id"].as_i64().unwrap().to_string();
    // it waits for the user until it's left out, and again after that is taken back
    assert_eq!(inbox_shown(&api, "waiting")["total"], json!(1));
    for (undo, waiting) in [(false, 0), (true, 1)] {
        let (status, left) = call(
            &api,
            "POST /api/mail/inbox/{id}/leave",
            &[("id", &held_id)],
            json!({"undo": undo}),
        );
        assert_eq!(status, 200, "{left}");
        assert_eq!(inbox_shown(&api, "waiting")["total"], json!(waiting));
    }
    let (status, read) = call(
        &api,
        "GET /api/mail/inbox/{id}",
        &[("id", &held_id)],
        Value::Null,
    );
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["message"]["body"], json!("Thank you."));
    let (status, imported) = call(
        &api,
        "POST /api/mail/inbox/{id}/import",
        &[("id", &held_id)],
        json!({"people": ["Ahad"]}),
    );
    assert_eq!(status, 200, "{imported}");
    assert_eq!(imported["people"], json!(["Ahad"]));
    let plain_ref = imported["ref"].as_str().unwrap().to_string();
    let ahad = fusion_resources::people::of_person(&st, "Ahad", None, 10).unwrap();
    let ahad = pycompat::to_json(&ahad);
    assert_eq!(ahad["items"][0]["ref"], json!(plain_ref));
    assert_eq!(ahad["items"][0]["how"], json!("about"));
    let (status, _) = call(
        &api,
        "GET /api/mail/inbox/{id}",
        &[("id", "999")],
        Value::Null,
    );
    assert_eq!(status, 404);

    let rows = fusion_reads::db::all(
        &st,
        "SELECT id, kind, origin, path, url, watch_path, mime FROM resources WHERE watch_path = 'imap:user' ORDER BY id",
        &[],
    )
    .unwrap();
    assert_eq!(rows.len(), 2);
    let first = &rows[0];
    let rid = fusion_reads::db::i(fusion_reads::db::at(first, "id")).unwrap();
    assert_eq!(fusion_reads::db::at(first, "kind").to_str(), "email");
    assert_eq!(fusion_reads::db::at(first, "origin").to_str(), "imported");
    assert_eq!(
        fusion_reads::db::at(first, "url").to_str(),
        "imap://user@127.0.0.1/INBOX;UIDVALIDITY=42/;UID=3"
    );
    let path = fusion_reads::db::at(first, "path").to_str();
    assert!(
        path.starts_with(&home.join("mail/user").to_string_lossy().into_owned()),
        "{path}"
    );
    assert_eq!(
        fusion_crypt::door::read(std::path::Path::new(&path)).unwrap(),
        WITH_ATTACHMENTS.as_bytes()
    );

    // the email nodes over the first message
    let resources = CatalogueResources::new(engine::open(&api.db_path()).unwrap());
    let view = resources.views(&[rid]).unwrap().remove(0);
    let env = StepEnv {
        host: Arc::new(AppHost(App::bare(api.clone()))),
        work_root: d.0.join("work"),
    };

    let parsed = run(&crate::steps::Parse::new(), &env, &view).await.unwrap();
    let facts = &parsed.facts[0].data;
    assert_eq!(facts["title"], json!("Notes on the engine"));
    assert_eq!(facts["author"], json!("Ada Lovelace"));
    assert_eq!(facts["dated"], json!(1_791_192_600.0));
    assert_eq!(
        facts["email"]["from"],
        json!(["Ada Lovelace <ada@example.com>"])
    );
    assert_eq!(facts["email"]["message_id"], json!("engine-1@example.com"));
    assert_eq!(facts["email"]["attachments"], json!(["voice note.mp3"]));
    assert_eq!(facts["email"]["left_out"][0]["name"], json!("plans.pdf"));
    assert_eq!(facts["email"]["left_out"][0]["kind"], json!("document"));
    assert_eq!(parsed.children.len(), 1);
    let child = &parsed.children[0];
    assert_eq!(
        (child.kind.as_str(), child.part.as_deref()),
        ("audio", Some("att:1"))
    );
    assert_eq!(
        std::fs::read(child.path.as_ref().unwrap()).unwrap(),
        b"ID3\x04\0\0\0\0\0\0"
    );
    assert!(fusion_flow::Role::Derive.allows(&parsed).is_ok());

    let text = run(&crate::steps::Text::new(), &env, &view).await.unwrap();
    let kinds: Vec<&str> = text.texts.iter().map(|t| t.kind.as_str()).collect();
    assert_eq!(kinds, ["subject", "body"]);
    assert!(text.texts[1].text.contains("algebraic patterns"));
    assert!(fusion_flow::Role::Extract.allows(&text).is_ok());

    let people = run(&crate::steps::People::new(), &env, &view)
        .await
        .unwrap();
    assert_eq!(people.facts[0].data, json!({"people": ["Ada Lovelace"]}));
    assert!(fusion_flow::Role::Meta.allows(&people).is_ok());

    // the addresses, and who they are: Ada's matched by name; Charles linked by hand (made a person); then not
    let (_, found) = call(&api, "GET /api/mail/people", &[], Value::Null);
    let ada = found["addresses"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["address"] == "ada@example.com")
        .unwrap()
        .clone();
    assert_eq!(
        (ada["person"].clone(), ada["how"].clone()),
        (json!("Ada Lovelace"), json!("matched"))
    );
    let (status, linked) = call(
        &api,
        "PUT /api/mail/people",
        &[],
        json!({"address": "Charles@Example.com", "person": "Charles Babbage"}),
    );
    assert_eq!(status, 200, "{linked}");
    let vid = linked["voice_id"].as_i64().unwrap();
    assert_eq!(crate::people::emails_of(&st, vid, 10).unwrap(), vec![rid]);
    let (_, unlinked) = call(
        &api,
        "PUT /api/mail/people",
        &[],
        json!({"address": "charles@example.com", "person": null}),
    );
    assert_eq!(unlinked["person"], Value::Null);
    let (status, _) = call(
        &api,
        "PUT /api/mail/people",
        &[],
        json!({"address": "nobody@example.com", "person": "X"}),
    );
    assert_eq!(status, 404);

    // changes keep the id; removing forgets the password and keeps the mail
    let (status, changed) = call(
        &api,
        "PUT /api/mail/accounts/{id}",
        &[("id", &id)],
        json!({"kinds": ["audio", "document"], "id": "other"}),
    );
    assert_eq!(status, 200, "{changed}");
    assert_eq!(changed["account"]["id"], json!("user"));
    let (status, _) = call(
        &api,
        "PUT /api/mail/accounts/{id}",
        &[("id", &id)],
        json!({"colour": "red"}),
    );
    assert_eq!(status, 400);
    let (status, _) = call(
        &api,
        "DELETE /api/mail/accounts/{id}",
        &[("id", &id)],
        Value::Null,
    );
    assert_eq!(status, 200);
    assert!(!crate::settings::has_secret(&home, &id));
    let (_, listed) = call(&api, "GET /api/mail", &[], Value::Null);
    assert_eq!(listed["accounts"], json!([]));
    assert_eq!(
        fusion_reads::db::i(
            &fusion_reads::db::scalar(
                &st,
                "SELECT COUNT(*) FROM resources WHERE watch_path = 'imap:user'",
                &[]
            )
            .unwrap()
        ),
        Some(2)
    );
}

#[test]
fn the_email_flow_reads() {
    let flows = crate::flows::flows();
    assert_eq!(flows.len(), 2);
    assert_eq!(flows[0].id, crate::flows::EMAIL);
    assert_eq!(flows[1].id, crate::flows::MAILBOX);
    let kinds: Vec<String> = crate::steps::steps()
        .iter()
        .map(|s| s.spec().kind.clone())
        .collect();
    assert_eq!(
        kinds,
        [
            "email.parse",
            "email.text",
            "email.people",
            "email.thread",
            "email.split",
            "out.email"
        ]
    );
    for s in crate::steps::steps() {
        assert!(s.spec().check().is_empty(), "{:?}", s.spec().check());
    }
}

/// A stand-in for the built-in local embedding model (the real one is ONNX, downloaded): words hashed into 64 slots.
fn fake_embed(
    _model: &str,
    _cache: &Path,
    texts: &[String],
) -> Option<Result<Vec<Vec<f32>>, String>> {
    Some(Ok(texts
        .iter()
        .map(|t| {
            // what EmbeddingGemma is told a text is (a query or a document) isn't its words
            let t = ["task: search result | query: ", "title: none | text: "]
                .iter()
                .find_map(|p| t.strip_prefix(p))
                .unwrap_or(t);
            let mut v = vec![0f32; 64];
            for w in t.to_lowercase().split(|c: char| !c.is_alphanumeric()) {
                if w.chars().count() < 3 {
                    continue;
                }
                let h = w.bytes().fold(2166136261u32, |h, b| {
                    (h ^ u32::from(b)).wrapping_mul(16777619)
                });
                v[(h % 64) as usize] += 1.0;
            }
            v[63] += 0.01;
            v
        })
        .collect()))
}

/// The built-in `email` flow run by the engine over an .eml file: its text, then Index text by meaning after it, so
/// search by meaning finds the email (ADR-075); a second run embeds nothing again.
#[test]
fn the_email_flow_indexes_its_text_by_meaning() {
    use fusion_flow::{ItemFilter, RunOptions, Runner, RunnerConfig, Scope};
    use fusion_resources::DerivedStore;
    use fusion_resources::engine::CatalogueOutputs;
    use std::time::{Duration, Instant};

    fusion_reads::rag::set_local_embed(fake_embed);
    let d = dir("meaning");
    let (home, api) = fixture(&d);
    let mails = d.0.join("mail");
    std::fs::create_dir_all(&mails).unwrap();
    let eml = mails.join("rent.eml");
    std::fs::write(
        &eml,
        "From: landlord@example.com\r\nTo: ada@example.com\r\nSubject: Rent for March\r\n\
         Date: Tue, 6 Oct 2026 10:00:00 +0000\r\nMessage-ID: <rent-1@example.com>\r\n\r\n\
         The rent is late again; please pay it before Friday or a penalty applies.\r\n",
    )
    .unwrap();
    let st = engine::open(&api.db_path()).unwrap();
    let got = pycompat::to_json(
        &fusion_resources::model::find_path(&st, &eml.to_string_lossy(), true).unwrap(),
    );
    let rid: i64 = got["ref"].as_str().unwrap()[1..].parse().unwrap();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let store = Arc::new(CatalogueOutputs::new(
        st.clone(),
        DerivedStore::for_home(&home, &api.env),
        fusion_steps::settings::made_store(&home, &api.env),
    ));
    let mut cfg = RunnerConfig::new(
        home.join("flows.db"),
        d.0.join("cache/flows"),
        store,
        Arc::new(CatalogueResources::new(st.clone())),
    );
    cfg.handle = Some(rt.handle().clone());
    cfg.lanes = fusion_steps::settings::load(&home).classes;
    cfg.commit_ms = 20;
    let mut cat = fusion_steps::catalog().unwrap();
    for s in crate::steps::steps() {
        cat.register(s).unwrap();
    }
    let runner = Runner::start(cfg, cat, Arc::new(AppHost(App::bare(api.clone())))).unwrap();
    for f in crate::flows::flows() {
        runner.put_flow(f).unwrap();
    }
    let run_once = || {
        let run = runner
            .start_run(
                crate::flows::EMAIL,
                Scope::Ids { ids: vec![rid] },
                RunOptions::default(),
            )
            .unwrap();
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            let state = runner.run_info(&run).map(|i| i.state).unwrap_or_default();
            if state == "done" || state == "failed" {
                break;
            }
            assert!(Instant::now() < end, "the run didn't finish");
            std::thread::sleep(Duration::from_millis(50));
        }
        runner
            .items(&run, &ItemFilter::default(), None, 200)
            .unwrap()
    };
    // the fixture's settings embed with an AI provider (which may charge): the node runs and skips, saying why
    let items = run_once();
    let meaning = items.iter().find(|i| i.node == "meaning").unwrap();
    assert_eq!(meaning.state, "done", "{items:?}");
    let st = api.store().unwrap();
    let paid = fusion_reads::rag::Embedder::new(&api.cfg().unwrap(), &home).unwrap();
    assert!(!fusion_reads::rag_texts::free(&paid.id), "{}", paid.id);
    assert_eq!(
        fusion_reads::rag_texts::coverage(&st, &home, &paid.id).unwrap(),
        (1, 0)
    );

    // the built-in local model: embedded as the flow runs
    let yml = home.join("config.yml");
    let mut conf = std::fs::read_to_string(&yml).unwrap();
    conf.push_str("\nembed_provider: fastembed\n");
    std::fs::write(&yml, conf).unwrap();
    let items = run_once();
    let meaning = items.iter().find(|i| i.node == "meaning").unwrap();
    assert_eq!(meaning.state, "done", "{items:?}");
    let cfg = api.cfg().unwrap();
    let home = fusion_reads::api::home(&api);
    let emb = fusion_reads::rag::Embedder::new(&cfg, &home).unwrap();
    assert!(fusion_reads::rag_texts::free(&emb.id), "{}", emb.id);
    assert_eq!(
        fusion_reads::rag_texts::coverage(&st, &home, &emb.id).unwrap(),
        (1, 1)
    );
    let hits = fusion_reads::rag_texts::search(&st, &emb, "late rent penalty before friday", 3, 2)
        .unwrap();
    assert_eq!(hits.first().map(|h| h.resource_id), Some(rid), "{hits:?}");
    assert_eq!(hits[0].kind, "email");
    assert!(hits[0].text.contains("penalty applies"), "{hits:?}");
    assert!(hits[0].kinds.contains("subject") && hits[0].kinds.contains("body"));
    assert!(
        fusion_reads::rag_texts::stale(&st, &emb)
            .unwrap()
            .is_empty()
    );

    // again: up to date, nothing embedded twice
    let items = run_once();
    assert!(
        items
            .iter()
            .any(|i| i.node == "meaning" && (i.state == "done" || i.state == "cached")),
        "{items:?}"
    );
    assert_eq!(
        fusion_reads::rag_texts::coverage(&st, &home, &emb.id).unwrap(),
        (1, 1)
    );
    drop(runner);
}

#[test]
fn relevance_rules_take_attachments_known_people_and_graph_names_and_hold_the_rest() {
    use crate::relevance::{Known, judge};
    let mut known = Known::default();
    known.people.insert("ahad".into());
    known.terms.insert("hillside school".into());
    known
        .addresses
        .insert("coach@example.org".into(), "Sam Coach".into());
    let read = |raw: &str| crate::parse::parse(raw.as_bytes()).unwrap();

    // a school's letter with a PDF: relevant for the attachment, and it names the child and the school
    let letter = read(
        "From: office@hillside.example\r\nTo: me@example.com\r\nSubject: Admission confirmed for Ahad\r\n\
Date: Mon, 5 Oct 2026 09:30:00 +0000\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
--b\r\nContent-Type: text/plain\r\n\r\nWelcome to Hillside School.\r\n--b\r\nContent-Type: application/pdf\r\n\
Content-Disposition: attachment; filename=\"confirmation.pdf\"\r\n\r\n%PDF-1.4 invented\r\n--b--\r\n",
    );
    let v = judge(&letter, &known, "me@example.com");
    assert!(v.relevant);
    assert_eq!(
        v.reasons,
        [
            "a PDF attached (confirmation.pdf)",
            "mentions Ahad",
            "mentions Hillside School (in your graph)"
        ]
    );

    // from someone you know: relevant with nothing attached
    let note = read(
        "From: Coach <coach@example.org>\r\nTo: me@example.com\r\nSubject: Saturday\r\n\r\nSee you.\r\n",
    );
    assert_eq!(
        judge(&note, &known, "me@example.com").reasons,
        ["with Sam Coach (people you know)"]
    );

    // from someone you know by name, at an address not linked to them yet
    known.people.insert("john foo".into());
    let first = read(
        "From: John Foo <john@example.net>\r\nTo: me@example.com\r\nSubject: Saturday\r\n\r\nSee you.\r\n",
    );
    assert_eq!(
        judge(&first, &known, "me@example.com").reasons,
        ["with John Foo (by name: link the address to them)"]
    );

    // the account's own address doesn't count as someone you know
    let mut mine = known.clone();
    mine.addresses.insert("me@example.com".into(), "Me".into());
    let plain = read(
        "From: shop@example.net\r\nTo: me@example.com\r\nSubject: Your order\r\n\r\nThanks.\r\n",
    );
    assert!(!judge(&plain, &mine, "Me@Example.com").relevant);

    // a newsletter naming the school is still junk: bulk mail counts only attachments and people you know
    let news = read(
        "From: news@example.net\r\nTo: me@example.com\r\nList-Unsubscribe: <mailto:u@example.net>\r\n\
Subject: Hillside School weekly offers\r\n\r\nBuy now.\r\n",
    );
    let v = judge(&news, &known, "me@example.com");
    assert!(!v.relevant);
    assert!(v.reasons[0].starts_with("bulk mail"), "{v:?}");

    // a tiny inline-sized picture (a logo) isn't a photo; a calendar invite isn't a document
    let logo = read(
        "From: a@example.net\r\nTo: me@example.com\r\nSubject: Hi\r\nMIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nhello\r\n--b\r\n\
Content-Type: image/png\r\nContent-Disposition: attachment; filename=\"logo.png\"\r\n\r\nPNG\r\n--b\r\n\
Content-Type: text/calendar\r\nContent-Disposition: attachment; filename=\"invite.ics\"\r\n\r\nBEGIN:VCALENDAR\r\n--b--\r\n",
    );
    assert!(!judge(&logo, &known, "me@example.com").relevant);

    // names match whole words only: "Ahadi" isn't Ahad
    let other =
        read("From: a@example.net\r\nTo: me@example.com\r\nSubject: Ahadi called\r\n\r\nOk.\r\n");
    assert!(!judge(&other, &known, "me@example.com").relevant);
}

const REPLY: &str = "From: Bob <bob@example.com>\r\nTo: ada@example.com\r\nSubject: Re: Notes on the engine\r\n\
Date: Wed, 7 Oct 2026 10:00:00 +0000\r\nMessage-ID: <engine-3@example.com>\r\n\
References: <engine-1@example.com> <engine-2@example.com>\r\n\r\nI agree.\r\n\r\nOn Tue, Charles wrote:\r\n> Thank you.\r\n";

fn get(api: &Arc<Api>, route: &str, params: &[(&str, &str)], query: &[(&str, &str)]) -> Value {
    let own = |l: &[(&str, &str)]| {
        l.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<Vec<_>>()
    };
    let req = Request {
        method: "GET".into(),
        params: own(params).into_iter().collect(),
        query: own(query),
        headers: Vec::new(),
        body: Vec::new(),
        scheme: "http".into(),
    };
    match crate::api::route(api, route, &req).unwrap().unwrap() {
        Reply::Json { body, .. } => pycompat::to_json(&body),
        _ => panic!("{route} didn't answer JSON"),
    }
}

/// Old mail from an mbox, twice over, then the same account's folders: every message once, conversations whole.
#[tokio::test(flavor = "multi_thread")]
async fn old_mail_and_more_folders_come_in_once_and_make_whole_conversations() {
    use fusion_resources::model::{self, Kind, NewResource, Origin};
    let d = dir("mbox");
    let (home, api) = fixture(&d);
    let st = api.store().unwrap();
    let from = "From x@example.com Mon Oct  5 10:00:00 2026\r\n";
    let spam = PLAIN
        .replace("engine-2", "spam-1")
        .replace("Subject", "X-Gmail-Labels: Spam\r\nSubject");
    let file = d.0.join("All mail.mbox");
    // (the answer before what it answers, as exports often are)
    std::fs::write(
        &file,
        format!("{from}{REPLY}\r\n{from}{WITH_ATTACHMENTS}\r\n{from}{spam}\r\n"),
    )
    .unwrap();
    let mut r = NewResource::new(Kind::Mailbox, Origin::Imported);
    r.path = Some(file.to_string_lossy().into_owned());
    r.name = Some("All mail.mbox".into());
    let (rid, _) = model::add(&st, &r).unwrap();
    let resources = CatalogueResources::new(engine::open(&api.db_path()).unwrap());
    let view = resources.views(&[rid]).unwrap().remove(0);
    let env = StepEnv {
        host: Arc::new(AppHost(App::bare(api.clone()))),
        work_root: d.0.join("work"),
    };
    let split = crate::steps::Split::new();
    let done = run(&split, &env, &view).await.unwrap();
    assert_eq!(
        done.facts[0].data["mailbox"],
        json!({"messages": 3, "taken": 1, "held": 1, "had": 0, "thrown_away": 1, "unread": 0})
    );
    assert!(fusion_flow::Role::Derive.allows(&done).is_ok());
    let again = run(&split, &env, &view).await.unwrap();
    assert_eq!(again.facts[0].data["mailbox"]["had"], json!(2));
    assert_eq!(crate::mbox::count(&st, rid).unwrap(), 2);
    // kept where the backups look
    assert_eq!(
        std::fs::read_dir(home.join(format!("mail/mbox-x{rid}/spool")))
            .unwrap()
            .count(),
        2
    );

    // the account has the first again, and the one between: only that is new, in both folders
    let shared = Shared::default();
    {
        let mut s = shared.lock().unwrap();
        s.messages.insert(3, WITH_ATTACHMENTS.as_bytes().to_vec());
        s.messages.insert(4, PLAIN.as_bytes().to_vec());
    }
    let port = serve(shared.clone());
    let (status, added) = call(
        &api,
        "POST /api/mail/accounts",
        &[],
        json!({"host": "127.0.0.1", "port": port, "tls": "none", "user": USER, "secret": PASSWORD,
               "backfill": true, "folders": ["[Gmail]/Sent Mail", "INBOX", "[Gmail]/Sent Mail"]}),
    );
    assert_eq!(status, 200, "{added}");
    let id = added["account"]["id"].as_str().unwrap().to_string();
    let (_, folders) = call(
        &api,
        "POST /api/mail/accounts/{id}/folders",
        &[("id", &id)],
        Value::Null,
    );
    assert_eq!(
        folders["folders"],
        json!([{"name": "INBOX", "shown": "INBOX", "special": null},
               {"name": "[Gmail]/Sent Mail", "shown": "[Gmail]/Sent Mail", "special": "sent"},
               {"name": "Re&AOc-us", "shown": "Reçus", "special": null}])
    );
    let (status, looked) = call(
        &api,
        "POST /api/mail/accounts/{id}/look",
        &[("id", &id)],
        Value::Null,
    );
    assert_eq!(status, 200, "{looked}");
    let selected: Vec<String> = shared
        .lock()
        .unwrap()
        .commands
        .iter()
        .filter(|c| c.starts_with("SELECT"))
        .cloned()
        .collect();
    assert!(
        selected.iter().any(|c| c.contains("Sent Mail")),
        "{selected:?}"
    );

    let list = |q: &[(&str, &str)]| get(&api, "GET /api/mail/inbox", &[], q);
    let flat = list(&[("show", "all")]);
    assert_eq!(flat["total"], json!(3), "{flat}");
    let grouped = list(&[("show", "all"), ("threads", "1")]);
    assert_eq!(grouped["total"], json!(1), "{grouped}");
    assert_eq!(
        grouped["items"][0]["subject"],
        json!("Re: Notes on the engine")
    );
    assert_eq!(grouped["items"][0]["in_thread"], json!(3));
    let row = grouped["items"][0]["id"].to_string();
    let t = get(
        &api,
        "GET /api/mail/inbox/{id}/thread",
        &[("id", &row)],
        &[],
    );
    let bodies: Vec<&str> = t["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["body"].as_str().unwrap())
        .collect();
    assert_eq!(
        bodies,
        [
            "The analytical engine weaves algebraic patterns.",
            "Thank you.",
            "I agree."
        ]
    );
    assert_eq!(t["messages"][2]["quoted"], json!(true));
    assert_eq!(t["messages"][2]["this"], json!(true));

    // the node gives the same conversation from any email in it
    let email = t["messages"][0]["resource_id"].as_i64().unwrap();
    let view = resources.views(&[email]).unwrap().remove(0);
    let out = run(&crate::steps::Thread::new(), &env, &view)
        .await
        .unwrap();
    let text = crate::steps::thread_text(&t);
    assert!(
        text.starts_with("Ada Lovelace, 2026-10-05 09:30: Notes on the engine\n"),
        "{text}"
    );
    assert!(fusion_flow::Role::Extract.allows(&out).is_ok());

    // a catalogue whose mail was kept before conversations were
    fusion_reads::db::exec(&st, "UPDATE mail_inbox SET thread = NULL", &[]).unwrap();
    fusion_reads::db::exec(&st, "DELETE FROM mail_threads", &[]).unwrap();
    fusion_reads::db::commit(&st).unwrap();
    assert_eq!(crate::threads::backfill(&st, 2).unwrap(), 2);
    assert_eq!(crate::threads::backfill(&st, 2).unwrap(), 1);
    assert_eq!(crate::threads::backfill(&st, 2).unwrap(), 0);
    assert_eq!(
        list(&[("show", "all"), ("threads", "1")])["total"],
        json!(1)
    );
}

/// Important email (ADR-199), as it comes: judged, told of on time and once, put right by the owner, and looked at
/// again when the rules change.
#[test]
fn important_mail_is_told_of_as_it_comes_and_put_right() {
    use crate::imap::{MessageSink as _, SpooledMessage};
    use crate::settings::{Account, MailSettings};
    let d = dir("important");
    let (home, api) = fixture(&d);
    let account = Account {
        id: "me".into(),
        host: "imap.example.org".into(),
        user: "me@example.org".into(),
        ..Account::default()
    };
    crate::settings::save(
        &home,
        &MailSettings {
            accounts: vec![account.clone()],
            ..MailSettings::default()
        },
    )
    .unwrap();
    let now = fusion_catalogue::clock::time() as i64;
    let spool = home.join("mail/me/spool");
    std::fs::create_dir_all(&spool).unwrap();
    let mut sink = crate::watch::Catalogue {
        api: api.clone(),
        account,
    };
    let mut uid = 0;
    let mut come = |mailbox: &str, ago: i64, from: &str, subject: &str, more: &str, body: &str| {
        uid += 1;
        let to = if from.contains("me@example.org") {
            "clara@example.net"
        } else {
            "me@example.org"
        };
        let date = mail_parser::DateTime::from_timestamp(now - ago).to_rfc822();
        let raw = format!(
            "{more}From: {from}\r\nTo: {to}\r\nSubject: {subject}\r\nDate: {date}\r\nMessage-ID: <m{uid}@x.example>\r\n\r\n{body}\r\n"
        );
        let path = spool.join(format!("{uid}.eml"));
        std::fs::write(&path, &raw).unwrap();
        sink.deliver(&SpooledMessage {
            mailbox: mailbox.into(),
            uid_validity: 1,
            uid,
            stem: uid.to_string(),
            path: path.clone(),
            size: raw.len() as u64,
        })
        .unwrap();
        let st = api.store().unwrap();
        crate::inbox::known(&st, &path.to_string_lossy(), None)
            .unwrap()
            .unwrap()
            .0
    };
    let told = || {
        let n = fusion_reads::notify::get(&api).unwrap();
        let l = pycompat::to_json(&n.listing(50, None, false));
        let mut l: Vec<(String, String, String)> = l["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["kind"] == "email")
            .map(|i| {
                let t = |k: &str| i[k].as_str().unwrap_or_default().to_string();
                (t("title"), t("body"), t("link"))
            })
            .collect();
        l.sort();
        l
    };
    let day = 86_400;

    // what the owner sent, and what a stranger or a shop sends, isn't told
    come(
        "Sent",
        3 * day,
        "me@example.org",
        "Saturday",
        "",
        "Are you coming?",
    );
    come(
        "INBOX",
        60,
        "Sam Reed <sam@example.net>",
        "Hello",
        "",
        "A word about us.",
    );
    come(
        "INBOX",
        60,
        "no-reply@shop.example",
        "Your order",
        "List-Unsubscribe: <mailto:u@shop.example>\r\n",
        "On its way.",
    );
    assert!(told().is_empty());

    // an answer is, with who, what about and why
    let reply = "In-Reply-To: <m1@x.example>\r\n";
    let clara = "Clara Moss <clara@example.net>";
    let answer = come("INBOX", 60, clara, "Re: Saturday", reply, "Yes!");
    assert_eq!(
        told(),
        [(
            "Clara Moss".to_string(),
            "Re: Saturday\nAn answer in a conversation you wrote in".to_string(),
            format!("/inbox?id={answer}")
        )]
    );
    // the same message in another folder too isn't told twice; one another folder brought first is told once
    let st = api.store().unwrap();
    crate::important::arrived(&api, answer, "INBOX", &crate::settings::Account::default());
    assert_eq!(told().len(), 1);
    let boxed = |view: &str, q: &str| {
        crate::boxes::list(
            &st,
            &crate::boxes::Asked {
                view: view.into(),
                q: Some(q.into()),
                limit: 50,
                ..Default::default()
            },
            &Default::default(),
        )
        .unwrap()
    };
    let l = boxed("important", "");
    assert_eq!(l["total"], json!(1), "{l}");
    assert_eq!(l["items"][0]["important"], json!(true));
    assert_eq!(
        l["items"][0]["important_why"],
        json!([
            "An answer in a conversation you wrote in",
            "From someone you've written to"
        ])
    );
    assert_eq!(boxed("anywhere", "is:important")["total"], json!(1));
    // the same in a folder where mail is put away is marked and not told; so is old mail
    come(
        "Friends",
        50,
        clara,
        "Re: Saturday, again",
        reply,
        "And Sunday?",
    );
    come(
        "INBOX",
        4 * day,
        clara,
        "Re: Saturday, long ago",
        reply,
        "Hm.",
    );
    assert_eq!(told().len(), 1);
    // what waited for this computer comes as one
    come(
        "INBOX",
        3 * 3600,
        clara,
        "Re: Saturday, noon",
        reply,
        "At noon.",
    );
    come(
        "INBOX",
        2 * 3600,
        clara,
        "Re: Saturday, one",
        reply,
        "Or at one.",
    );
    let all = told();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].0, "2 important emails came earlier");
    assert_eq!(all[0].1, "From Clara Moss");

    // a warning: from a sender known before, that the owner's own mail server vouched for
    let bank = "Mill Bank <no-reply@bank.example>";
    let pass = "Authentication-Results: mx.example.org; dmarc=pass header.from=bank.example\r\n";
    let first = come("INBOX", 60, bank, "Your payment failed", pass, "Look.");
    come("INBOX", 9 * day, bank, "Welcome", pass, "Hello.");
    let forged = come("INBOX", 60, bank, "Your payment failed!", "", "Look.");
    let real = come("INBOX", 60, bank, "Your payment has failed", pass, "Look.");
    let marked = |id: i64| {
        get(
            &api,
            "GET /api/mail/inbox/{id}",
            &[("id", &id.to_string())],
            &[],
        )["important"]
            == json!(true)
    };
    assert_eq!(
        [marked(first), marked(forged), marked(real), marked(answer)],
        [false, false, true, true]
    );
    let shown = inbox_shown(&api, "important");
    assert_eq!(shown["total"], json!(6), "{shown}");

    // the owner says otherwise: this one, then its sender for good
    let id = answer.to_string();
    let put = |route: &str, p: &[(&str, &str)], b: Value| call(&api, route, p, b);
    let mark = "PUT /api/mail/inbox/{id}/important";
    let (status, row) = put(mark, &[("id", &id)], json!({"important": false}));
    assert_eq!((status, &row["important"]), (200, &json!(false)));
    assert_eq!(row["important_why"], json!(["You marked it not important"]));
    let (status, _) = put(
        mark,
        &[("id", &real.to_string())],
        json!({"important": true, "sender": true}),
    );
    assert_eq!(status, 200);
    let settled = || while crate::important::backfill(&api, 3).unwrap() > 0 {};
    settled();
    let (_, v) = put("GET /api/mail/important", &[], Value::Null);
    assert_eq!(v["settings"]["always"], json!(["no-reply@bank.example"]));
    // (four from Clara, three from the bank this week; its welcome is older)
    assert_eq!(v["week"]["important"], json!(7), "{v}");

    // a rule turned off is applied to the mail that's here, and what the owner marked stays
    let (status, _) = put(
        "PUT /api/mail/important",
        &[],
        json!({"replies": false, "people": false, "words": ["about us"]}),
    );
    assert_eq!(status, 200);
    settled();
    assert!(!marked(answer) && marked(real) && marked(first));
    let (_, v) = put("GET /api/mail/important", &[], Value::Null);
    let subjects: Vec<&str> = v["last"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["subject"].as_str().unwrap())
        .collect();
    assert!(
        subjects.contains(&"Hello") && !subjects.iter().any(|s| s.starts_with("Re:")),
        "{v}"
    );
    assert_eq!(
        put("PUT /api/mail/important", &[], json!({"loud": true})).0,
        400
    );
    assert_eq!(
        put(mark, &[("id", "999999")], json!({"important": true})).0,
        404
    );
}
