//! pytts in Rust, one binary: `pytts api` (the server), `pytts ui` (the web app) and every other
//! command (the CLI crate). No Python: with `PYTTS_STANDALONE=0` the Python original is started
//! behind the front door, to check the port against it.

mod added;
mod agents;
mod ask;
mod ask_model;
mod askers;
mod assistant;
mod briefing;
mod browsers;
mod calendar;
mod chats;
mod chats_in;
mod cli;
mod clips;
mod copies;
mod data;
mod data_graph;
mod dav;
mod dbpedia_node;
mod demo;
mod dictionary;
mod ease;
mod encryption;
mod everything;
mod facts_models;
mod feature_use;
mod feeds;
mod flowcli;
mod flows;
mod guard;
mod gym;
mod have;
mod home_place;
mod hookscli;
mod imports;
mod incoming;
mod learning;
mod local_ai;
mod logins;
mod made;
mod mail_answer;
mod market;
mod marks;
mod mattermost;
mod mcp;
mod memory;
mod menus;
mod mine;
mod monitor;
mod my_voice;
mod namespaces;
mod nightly;
mod offline;
mod original;
mod phones;
mod photos;
mod pilot;
#[cfg(target_os = "macos")]
mod pilot_eyes;
mod place;
mod plugin;
mod plugin_calls;
mod prefer_fill;
mod python;
mod recorder;
mod remote;
mod remote_papers;
mod routines;
mod sandbox;
mod sandboxes;
mod search;
mod sending;
mod sent;
mod share;
mod socket;
mod sources;
mod spotlight;
mod storage_features;
mod synced;
mod tables;
mod talk;
mod telegram;
mod train_remote;
mod triage;
mod tryout;
mod ui;
#[allow(
    unused_imports,
    reason = "the generated router imports each method function it may wire"
)]
mod units;
mod usage;
mod voice;
mod write;
mod writing;
// Automate › Functions and `fusion functions`: Lambda handlers in sandboxes (ADR-106, ADR-114)
mod folder_search;
mod functions;

use std::process::ExitCode;

use axum::serve::ListenerExt;
use fusion_config::{Env, ports};

use cli::Mode;

/// How long a stopping server waits for its open connections to close. The web app's event streams stay
/// open as long as a browser tab does, so without a limit a stopped Fusion can live on for hours, holding
/// flows.db and the Telegram bot from the Fusion started after it.
const SHUTDOWN_GRACE: std::time::Duration = std::time::Duration::from_secs(10);
/// What work on other threads gets to end by itself once the app is done.
const BLOCKING_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// `served` to its end, or, once `stopping` is told, at most `grace` more ([`SHUTDOWN_GRACE`]): past that
/// the connections still open are left to close with the process.
async fn within_grace(
    served: impl std::future::Future<Output = std::io::Result<()>>,
    stopping: std::sync::Arc<tokio::sync::Notify>,
    grace: std::time::Duration,
) -> std::io::Result<()> {
    tokio::pin!(served);
    tokio::select! {
        r = &mut served => r,
        () = async {
            stopping.notified().await;
            tokio::time::sleep(grace).await;
        } => {
            eprintln!(
                "fusion: connections still open {}s after stopping (a browser tab's event stream?); stopping anyway",
                grace.as_secs()
            );
            Ok(())
        }
    }
}

/// Runs a picture model for fusion-images (`yunet`, ...) through fusion-ml's ONNX Runtime.
fn picture_model(
    id: &str,
    inputs: Vec<fusion_images::infer::Tensor>,
) -> Result<Vec<fusion_images::infer::Tensor>, String> {
    let inputs = inputs
        .into_iter()
        .map(|t| (t.name, t.shape, t.data))
        .collect();
    let out = fusion_ml::vision::run(id, inputs).map_err(|e| e.0)?;
    Ok(out
        .into_iter()
        .map(|(name, shape, data)| fusion_images::infer::Tensor { name, shape, data })
        .collect())
}

/// Runs a picture model that reads words too (`owlv2`) through fusion-ml.
fn prompted_model(
    id: &str,
    texts: &[String],
    inputs: Vec<fusion_images::infer::Tensor>,
) -> Result<Vec<fusion_images::infer::Tensor>, String> {
    let inputs = inputs
        .into_iter()
        .map(|t| (t.name, t.shape, t.data))
        .collect();
    let out = fusion_ml::vision::run_prompted(id, texts, inputs).map_err(|e| e.0)?;
    Ok(out
        .into_iter()
        .map(|(name, shape, data)| fusion_images::infer::Tensor { name, shape, data })
        .collect())
}

/// Where the built-in captioner's files are kept (tests point it elsewhere first).
static BLIP_CACHE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// The built-in captioner and its place in the memory limit.
type HeldCaptioner = Option<(fusion_candle::blip::Captioner, fusion_memory::Resident)>;

/// The built-in captioner, loaded on first use (its files downloaded first, pinned; ADR-070) and kept while there's
/// room for it under the memory limit.
static CAPTIONER: std::sync::Mutex<HeldCaptioner> = std::sync::Mutex::new(None);

/// Let the captioner go when the memory limit needs the room: not while it writes (it holds the lock).
fn unload_captioner() -> bool {
    CAPTIONER
        .try_lock()
        .is_ok_and(|mut held| held.take().is_some())
}

/// Writes about a picture with a built-in model, for fusion-images: BLIP on candle (`blip`, no prompt) or Florence-2
/// on ONNX Runtime (`florence-2`, asked `prompt`; ADR-071).
fn caption_model(
    id: &str,
    prompt: &str,
    pixels: fusion_images::infer::Tensor,
) -> Result<String, String> {
    if id == fusion_images::florence::MODEL {
        return fusion_ml::florence::generate(pixels.data, prompt, 256).map_err(|e| e.0);
    }
    if id != fusion_images::describe::MODEL {
        return Err(format!("there's no captioning model called {id}"));
    }
    let mut held = CAPTIONER
        .lock()
        .map_err(|_| "the captioner broke on an earlier picture; restart Fusion".to_string())?;
    if held.is_none() {
        let cache = BLIP_CACHE.get_or_init(|| fusion_pipeline::work::cache_dir().join("blip"));
        let log = |line: &str| eprintln!("fusion: captioner: {line}");
        let (weights, tokenizer) = fusion_candle::blip::fetch(cache, &log).map_err(|e| e.0)?;
        let device = fusion_candle::pick_device("auto", true);
        let lease = fusion_memory::admit(
            "the captioner",
            fusion_memory::model_size(&weights, 400 * fusion_memory::MIB),
            std::time::Duration::from_secs(15 * 60),
        )
        .map_err(|e| e.to_string())?;
        let model =
            fusion_candle::blip::Captioner::load(&weights, &tokenizer, &device).map_err(|e| e.0)?;
        *held = Some((model, lease.keep(unload_captioner)));
    }
    match held.as_mut() {
        Some((c, kept)) => {
            kept.touch();
            c.caption(&pixels.data).map_err(|e| e.0)
        }
        None => Err("the captioner didn't load".into()),
    }
}

/// Where docling.rs finds the page layout models (ADR-126): `<home>/models/docling`, unless the person set
/// `DOCLING_RS_MODELS_DIR` themselves. docling reads it from the environment, so it's set first thing in `main`.
fn layout_models_dir() {
    if std::env::var_os(fusion_layout::models::DIR_VAR).is_some_and(|v| !v.is_empty()) {
        return;
    }
    let env = fusion_config::env::Env::process();
    let paths = fusion_config::settings::Paths::from_env(&env);
    let dir = fusion_layout::models::dir_in(std::path::Path::new(&paths.home.to_string()));
    // SAFETY: this runs as the program's first statement, before any thread is started, so nothing else reads or
    // writes the environment while it changes.
    unsafe {
        std::env::set_var(fusion_layout::models::DIR_VAR, dir);
    }
}

fn main() -> ExitCode {
    leave(run())
}

/// The end of the process, with `code`. Not by returning from `main`: the exit handlers that run then free
/// whisper.cpp's Metal device while the speech model is still loaded, and ggml aborts there (code 134 and a crash
/// report on a Mac, after a transcription that worked). Everything of Fusion's own has ended by now.
#[cfg(unix)]
fn leave(code: ExitCode) -> ExitCode {
    use std::io::Write;
    // (an ExitCode doesn't say its number)
    let Some(number) = (0..=u8::MAX).find(|n| ExitCode::from(*n) == code) else {
        return code;
    };
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    // SAFETY: _exit ends the process at once; `run` has returned, so its runtime, databases and files are closed,
    // and what was printed is flushed above.
    unsafe { libc::_exit(i32::from(number)) }
}

#[cfg(not(unix))]
fn leave(code: ExitCode) -> ExitCode {
    code
}

fn run() -> ExitCode {
    // a crash writes no copy of the memory, where the archive's key is
    fusion_secret::no_dumps();
    // where the home is (ADR-188), before anything reads it: a drive that isn't connected is waited for, and the last of a
    // move is done
    {
        let words: Vec<String> = std::env::args_os()
            .skip(1)
            .map(|a| a.to_string_lossy().into_owned())
            .filter(|a| a != "--debug")
            .collect();
        if let Some(stop) = home_place::gate(&words) {
            return stop;
        }
    }
    // fusion clips …: the clipboard history alone. Before everything else: Fusion.app's background part starts it for
    // each thing copied while Fusion is closed, so no models, no copy before an update, nothing but its own files
    {
        let words: Vec<String> = std::env::args_os()
            .skip(1)
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        if words.first().is_some_and(|w| w == "clips") {
            return clips::command(&words[1..]);
        }
    }
    layout_models_dir();
    // local embeddings (rag.py's fastembed) in this process, for the models fusion-ml runs
    fusion_reads::rag::set_local_embed(fusion_ml::textembed::fastembed);
    // which of the words the graph picks out are names, and of what
    fusion_reads::graph_names::set_model(|texts, tag| {
        use fusion_reads::graph_names::Missing;
        let read = || fusion_ml::names::read(texts, tag).map_err(|e| Missing::Away(e.0));
        if fusion_ml::fetch::is_not_waiting() {
            return read(); // (a step waits its own way)
        }
        // no recording waits minutes for a download that may never come
        match fusion_ml::fetch::not_waiting(read) {
            (Err(_), Some(_)) => Err(Missing::Coming),
            (r, _) => r,
        }
    });
    // Fusion's own chat model (the `fusion` AI provider, and what AI uses with nothing set up): its loopback server
    fusion_reads::llm::set_builtin(local_ai::server);
    // the catalogue extensions this binary has (ADR-025), so a salvage keeps their tables; nothing is opened here
    fusion_resources::register();
    fusion_datasets::register();
    fusion_steps::faces::register();
    fusion_steps::pictures::register();
    // sound search (ADR-088): the CLAP vectors `sound.embed` keeps
    fusion_steps::sounds::register();
    fusion_steps::scenes::register();
    // the voice index flows keep (`voice.index`, ADR-066)
    fusion_steps::voices::register();
    // email (P14): who was in each email, linked to people
    fusion_mail::people::register();
    // what a Merge people moved, to be moved back on Unmerge (ADR-093)
    fusion_catalogue::people::register();
    fusion_reads::homes::register();
    fusion_reads::shelf::register();
    fusion_reads::moments::register();
    fusion_reads::unsure::register();
    fusion_reads::shelf::refresh_with(fusion_steps::shelf::pick_files);
    fusion_reads::todos::register();
    fusion_reads::links::register();
    // every event once, for search and links (ADR-202)
    fusion_calendar::index::register();
    // fine-tuning the embedding model (ADR-034): its extension, and the adapter search by meaning uses
    fusion_tune::register();
    // facts and questions in every resource's text (ADR-118): the extension, and the models that find them
    fusion_facts::register();
    // what models found, asked about and confirmed by the person (ADR-222)
    fusion_confirm::register();
    fusion_steps::who::register();
    fusion_facts::make::set_models(facts_models::load);
    // the models kept without a place in the memory budget, let go when idle or paused all the same
    fusion_memory::also("the question writer", fusion_facts::make::let_go);
    fusion_memory::also("the text reader", fusion_steps::vision::let_go);
    fusion_memory::also("the speech and voice models", fusion_steps::audio::let_go);
    // Catch up: what people said they would do for each other (ADR-144)
    fusion_catchup::register();
    fusion_noticed::register();
    fusion_todos::register();
    // notes of your own: the tree they're in and their pages' versions (ADR-198)
    fusion_pages::register();
    // the person's own folders: stars, trash, versions (ADR-194)
    fusion_files::register();
    // documents filed under people (ADR-148), and the numbers on them kept from whatever leaves this computer
    fusion_papers::register();
    // the cards people have in address books, on Fusion's own record of a person (ADR-203)
    fusion_contacts::register();
    fusion_gallery::register();
    // what the sites followed wrote (ADR-206)
    fusion_catalogue::extend::register(feeds::posts::EXTENSION);
    fusion_config::screen::set(fusion_papers::hidden::SCREEN);
    let _ = fusion_mcp::tools::SCREEN.set(fusion_papers::hidden::mask);
    let _ = fusion_telegram::bot::SCREEN.set(fusion_papers::hidden::mask);
    // the voice the owner gave Fusion to read in (ADR-181)
    fusion_ml::zonos::set_own(my_voice::numbers);
    // fine-tuning the speech model (ADR-038): its models are measured with this binary's own whisper.cpp
    fusion_tune::speech::set_transcriber(speech_transcribe);
    fusion_tune::speech::remote::set_plugins(plugin::compute_call, plugin::compute_list);
    // and what training there costs, checked against and written to the AI spend ledger (ADR-065)
    fusion_tune::speech::remote::set_spend(plugin::training_check, plugin::training_record);
    // the cost layer (ADR-112) in front of plugins' calls out: priced hosts and AWS operations asked for and counted
    fusion_plugins::net::set_meter(std::sync::Arc::new(plugin::CallOutCost));
    // and behind plugin nodes' replies: jobs that run by the hour elsewhere (SageMaker, Batch, ECS) metered
    fusion_flow::contract::set_cost_hook(plugin::plugin_cost);
    // chat models fine-tuned through a fine-tuning plugin (OpenAI-compatible; ADR-041 amended 2026-12-07)
    fusion_tune::chat::set_list(plugin::finetune_list);
    // rented machines (ADR-109): started through a `compute/machine` plugin, metered by the cost layer (ADR-112)
    {
        let (call, spend) = plugin::machine_hooks();
        fusion_scale::set_hooks(call, Some(spend));
    }
    // Fusion's own steps done here for another of the owner's machines (ADR-134)
    fusion_sandbox::native::set_worker(Some(std::sync::Arc::new(fusion_steps::away::Steps)));
    // and what this one's flows want of the work other machines keep for it (ADR-156)
    fusion_sandbox::native::set_items(Some(std::sync::Arc::new(fusion_steps::away::FlowItems)));
    offline::start();
    new_home();
    // Fusion's memory limit (ADR-053): what the owner set, or what the app gave this run
    memory::start();
    // the picture nodes' models (faces, ADR-048) on this binary's ONNX Runtime
    fusion_images::infer::set_runner(Box::new(picture_model));
    // and CLIP's text side, for search by words and tags (ADR-051)
    fusion_images::infer::set_text_runner(Box::new(|id, texts| {
        fusion_ml::vision::embed_texts(id, texts).map_err(|e| e.0)
    }));
    // and OWLv2, which reads what to find beside the picture (ADR-060)
    fusion_images::infer::set_prompted_runner(Box::new(prompted_model));
    // and the built-in captioners, BLIP on candle (ADR-070) and Florence-2 (ADR-071)
    fusion_images::infer::set_caption_runner(Box::new(caption_model));
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    // every command but api and ui runs in the CLI crate (unit 12)
    // (--debug, on any command, as the original takes it)
    let words: Vec<String> = args
        .iter()
        .filter(|a| *a != "--debug")
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let debug = words.len() != args.len();
    // the key of a locked archive's databases, before anything opens them (ADR-150)
    fusion_stores::locked::take_key(
        &Env::process(),
        copies::option(&words, "config"),
        copies::option(&words, "db"),
    );
    // fusion encryption ...: what's locked, and getting back in
    if words.first().is_some_and(|w| w == "encryption") {
        return encryption::command(&words[1..]);
    }
    // before anything opens the databases: a copy of them when another Fusion used them last (ADR-147)
    if let Some(stop) = copies::before(&words) {
        return stop;
    }
    // fusion copies [list|go-back|skip]: those copies
    if words.first().is_some_and(|w| w == "copies") {
        return copies::command(&words[1..]);
    }
    // fusion send|known|menus: files, links and words sent to Fusion from other apps (ADR-152)
    match words.first().map(String::as_str) {
        Some("send") => return sending::send(&after(&args)),
        Some("known") => return sending::known(&after(&args)),
        Some("menus") => return menus::command(&words[1..]),
        _ => {}
    }
    // fusion photos …: a photo library out of iCloud Photos (ADR-151), and the helper that asks the Photos app
    if let Some(w) = words.first() {
        if w == "photos" {
            return photos::command(&words[1..]);
        }
        if w == photos::HELPER {
            return std::process::ExitCode::from(u8::from(fusion_photos::library::serve() != 0));
        }
    }
    // fusion import …: notes from Trilium, Notion and Apple Notes (ADR-176)
    if words.first().is_some_and(|w| w == "import") {
        return imports::command(&words[1..]);
    }
    // fusion export-everything: all of it in open formats (ADR-219)
    if words.first().is_some_and(|w| w == "export-everything") {
        return everything::command(&words[1..]);
    }
    // fusion grep …: a folder where it is, by words and by meaning (ADR-191)
    if words.first().is_some_and(|w| w == "grep") {
        return folder_search::command(&words[1..]);
    }
    // fusion plugin ...: the plugin commands (ADR-027, ADR-038)
    if words.first().is_some_and(|w| w == "plugin") {
        return plugin::run(&words[1..]);
    }
    // fusion market ...: workflows and plugins from registries, published as pull requests (ADR-124)
    if words.first().is_some_and(|w| w == "market") {
        return market::run(&words[1..]);
    }
    // fusion flow run <flow> <file>...: a flow on files, through the running app (P16)
    if words.first().is_some_and(|w| w == "flow") {
        return flowcli::main(&words[1..]);
    }
    // fusion hooks ...: webhooks, through the running app (ADR-062)
    if words.first().is_some_and(|w| w == "hooks") {
        return hookscli::main(&words[1..]);
    }
    // fusion secrets [status|os|file]: where the secrets are kept (ADR-042)
    if words.first().is_some_and(|w| w == "secrets") {
        return secrets_command(&words[1..]);
    }
    // fusion memory [status|limit <size>|idle <minutes>]: Fusion's memory limit (ADR-053)
    if words.first().is_some_and(|w| w == "memory") {
        return memory::command(&words[1..]);
    }
    // fusion sources [<folder> --kinds ... --flow id=on|off]: what each watched folder takes and runs (ADR-060)
    if words.first().is_some_and(|w| w == "sources") {
        return sources::command(&words[1..]);
    }
    // fusion prefs [status|native|file]: where the settings are kept (ADR-043)
    if words.first().is_some_and(|w| w == "prefs") {
        return prefs_command(&words[1..]);
    }
    // fusion mesh ...: the mesh's CA and devices (ADR-080)
    if words.first().is_some_and(|w| w == "mesh") {
        let env = fusion_config::env::Env::process();
        let paths = fusion_config::settings::Paths::from_env(&env);
        let home = std::path::PathBuf::from(paths.home.to_string());
        let now = fusion_mesh::api::now();
        return match fusion_mesh::cli::run(&home, &words[1..], now) {
            Ok(text) => {
                print!("{text}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(if e.status == 400 { 2 } else { 1 })
            }
        };
    }
    // fusion train-remote check|trial <plugin>: a compute plugin tried with real keys, on invented data (ADR-041)
    if words.first().is_some_and(|w| w == "train-remote") {
        return train_remote::command(&words[1..]);
    }
    // fusion ns [list|new|use|rename|order|delete|restore]: namespaces (ADR-076)
    if words
        .first()
        .is_some_and(|w| w == "ns" || w == "namespaces")
    {
        return namespaces::command(&words[1..]);
    }
    // fusion demo load [--use]: invented meetings in a Demo namespace, to try Fusion with
    if words.first().is_some_and(|w| w == "demo") {
        return demo::command(&words[1..]);
    }
    // fusion try [--stop]: the guided session on an invented family's files, in a namespace of its own
    if words.first().is_some_and(|w| w == "try") {
        return tryout::command(&words[1..]);
    }
    // fusion functions ls|add|show|invoke|stop|rm: Lambda handlers in sandboxes (ADR-106, ADR-114)
    if words.first().is_some_and(|w| w == "functions") {
        return functions::command(&words[1..]);
    }
    // fusion chats ls|export|read|collect: Ask's conversations exported, and collections of what the AI read (ADR-116)
    if words.first().is_some_and(|w| w == "chats") {
        return chats::command(&words[1..]);
    }
    // fusion usage-stats [status|preview|on|off]: anonymous usage statistics, off unless turned on (ADR-107)
    if words.first().is_some_and(|w| w == "usage-stats") {
        return usage::command(&words[1..]);
    }
    // fusion sandbox [check]: boot the microVM once (ADR-031)
    if words.first().is_some_and(|w| w == "sandbox") {
        return sandbox::command(&words[1..]);
    }
    // fusion python ...: the Python node's runtime and approvals (P6b, ADR-038)
    if words.first().is_some_and(|w| w == "python") {
        return python::run(&words[1..]);
    }
    let mut args = args;
    // (a first word that isn't a command is a file: the transcription run; none at all: the server)
    let (cmd, rest) = fusion_cli::run::command(&words);
    // (`pytts --debug` alone is the run with nothing given, as in the original; nothing at all: the server)
    if (!words.is_empty() || debug) && fusion_cli::OWN.contains(&cmd) {
        match fusion_cli::run(cmd, rest, debug, original::ROOT) {
            fusion_cli::Outcome::Exit(code) => {
                if cmd == "serve" {
                    locked_logs(&words);
                }
                return ExitCode::from(u8::try_from(code).unwrap_or(1));
            }
            // (`serve --api-only` is `api ...`: served below, as if asked for)
            fusion_cli::Outcome::Run(run) => {
                args = run.into_iter().map(std::ffi::OsString::from).collect();
                if debug && args.first().is_some_and(|a| a == "api") {
                    args.push("--debug".into()); // (the original takes it from there)
                }
            }
        }
    }
    // pytts api and pytts ui: read as argparse reads them (its help and usage errors are the
    // original's), then served here
    if let Some(cmd) = args
        .first()
        .and_then(|a| a.to_str())
        .filter(|c| matches!(*c, "api" | "ui"))
        .map(str::to_string)
    {
        let rest: Vec<String> = args[1..]
            .iter()
            .filter(|a| *a != "--debug")
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let debug = rest.len() + 1 != args.len();
        match fusion_cli::spelled(&cmd, &rest) {
            Err(code) => return ExitCode::from(u8::try_from(code).unwrap_or(1)),
            Ok(words) => {
                args = std::iter::once(cmd)
                    .chain(words)
                    .chain(debug.then(|| "--debug".to_string()))
                    .map(std::ffi::OsString::from)
                    .collect();
            }
        }
    }
    match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => {
            let code = rt.block_on(app(args));
            // what had to end has ended: a download that waits to try again doesn't hold up the exit (or, after a
            // change of namespace, the next start)
            rt.shutdown_timeout(BLOCKING_GRACE);
            // (under `fusion serve`, that one ends last)
            if Env::process().non_empty("PYTTS_SUPERVISOR").is_none() {
                locked_logs(&words);
            }
            code
        }
        Err(e) => {
            eprintln!("fusion: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The logs of a locked archive, locked too as Fusion closes (ADR-150).
fn locked_logs(words: &[String]) {
    fusion_stores::locked::closing(
        &Env::process(),
        copies::option(words, "config"),
        copies::option(words, "db"),
    );
}

async fn app(args: Vec<std::ffi::OsString>) -> ExitCode {
    let mut env = Env::process();
    if args.iter().any(|a| a == "--debug") {
        env.set("PYTTS_DEBUG", "1"); // (debug logging, as the original's main sets it)
    }
    match cli::parse(&args, &env) {
        Ok(Mode::Api {
            host,
            port,
            other_port,
            launch,
            config,
            db,
        }) => {
            let mut units_env = env.clone();
            if launch == original::Launch::Recording {
                // as rust/tools/original.sh starts the original on the fixture
                let repo = std::fs::canonicalize(original::ROOT)
                    .unwrap_or_else(|_| std::path::PathBuf::from(original::ROOT));
                for k in [
                    "PYTTS_AI_API_KEY",
                    "OPENAI_API_KEY",
                    "PYTTS_CONFIG",
                    "WFT_CONFIG",
                    "PYTTS_SUPERVISOR",
                ] {
                    units_env.remove(k);
                }
                units_env.set("PYTTS_HOME", &place::recording_home(original::ROOT));
                let bin = repo.join("tests/bin");
                units_env.set("PYTTS_RCLONE", &bin.join("rclone").to_string_lossy());
                let path = format!("{}:{}", bin.display(), env.get("PATH").unwrap_or_default());
                units_env.set("PATH", &path);
                if original::standalone() {
                    prepare_fixture(&repo, &place::recording_home(original::ROOT), &env);
                }
            }
            fusion_reads::tools::set_base_path(units_env.get("PATH").unwrap_or_default());
            place::set(place::Place {
                host: if host.is_empty() {
                    "0.0.0.0".into()
                } else {
                    host.clone()
                },
                env: units_env,
                config,
                db,
            });
            serve(&env, host, port, other_port, launch).await
        }
        Ok(Mode::Ui { host, port, api }) => serve_ui(&env, &host, port, &api, &args).await,
        Ok(Mode::UiBuild) => build_ui(),
        Err(failure) => {
            eprintln!("{}", failure.message);
            ExitCode::from(failure.status)
        }
    }
}

/// The fixture as rust/tools/original.sh prepares it for the original (the recording, the front door alone):
/// a fresh copy's own dates moved to today, the recordings copied afresh to where the catalogue has them.
fn prepare_fixture(repo: &std::path::Path, home: &str, env: &Env) {
    // the dates are moved by the original's script, so only a parity build (`--features parity`) runs it:
    // the fusion binary runs no Python (unit SB)
    #[cfg(not(feature = "parity"))]
    let _ = home;
    #[cfg(feature = "parity")]
    if std::path::Path::new(home) != repo.join("rust/fixture/home") {
        let python = env
            .non_empty("PYTTS_PYTHON")
            .unwrap_or("python3.11")
            .to_string();
        let script = repo.join("rust/tools/shift_fixture_dates.py");
        let db = std::path::Path::new(home).join("pytts.db");
        if let Err(e) = std::process::Command::new(&python)
            .arg("-I")
            .arg(&script)
            .arg(&db)
            .status()
        {
            eprintln!("fusion: the fixture's dates: {e}");
        }
    }
    let folder = fixture_folder(env.non_empty("PARITY_FIXTURES"));
    let media = folder.join("media");
    let _ = std::fs::remove_dir_all(&folder);
    let _ = std::fs::create_dir_all(&media);
    for e in std::fs::read_dir(repo.join("rust/fixture/media"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let dest = media.join(e.file_name());
        if std::fs::copy(e.path(), &dest).is_ok()
            && let Ok(meta) = e.metadata()
            && let (Ok(modified), Ok(accessed)) = (meta.modified(), meta.accessed())
            && let Ok(f) = std::fs::File::options().write(true).open(&dest)
        {
            let _ = f.set_times(
                std::fs::FileTimes::new()
                    .set_modified(modified)
                    .set_accessed(accessed),
            );
        }
    }
}

/// Where prepare_fixture puts the fixture's recordings: /tmp/pytts-rust-fixture, as the recording had them,
/// unless the replay's tools name a folder for fixtures (PARITY_FIXTURES, which only they set: never /tmp);
/// then its pytts-rust-fixture, and rust/tools/shift_fixture_dates.py points the fresh copy's catalogue there.
fn fixture_folder(fixtures: Option<&str>) -> std::path::PathBuf {
    match fixtures.filter(|f| !f.is_empty()) {
        Some(f) => std::path::Path::new(f).join("pytts-rust-fixture"),
        None => std::path::PathBuf::from("/tmp/pytts-rust-fixture"),
    }
}

/// How serving ended.
enum Ended {
    /// Ctrl-C, SIGTERM, or the supervisor gone.
    Asked,
    /// The original stopped on its own, with this status (75: it was asked to restart).
    Original(i32),
}

/// `fusion secrets`: where the home's secrets are; `os` moves them into the system's own store (Keychain,
/// Credential Manager, Secret Service), `file` back to files readable by you only.
fn secrets_command(words: &[String]) -> ExitCode {
    let env = Env::process();
    let paths = fusion_config::settings::Paths::from_env(&env);
    let home = std::path::PathBuf::from(paths.home.to_string());
    let name = fusion_config::vault::store_name();
    let moved = match words.first().map(String::as_str) {
        None | Some("status") => Ok(Vec::new()),
        Some("os") => fusion_config::vault::enable(&home),
        Some("file") => fusion_config::vault::disable(&home),
        Some(_) => {
            eprintln!(
                "usage: fusion secrets [status|os|file]\n  status  where the secrets are (the default)\n  \
                 os      move them into {name}\n  file    move them back to files readable by you only"
            );
            return ExitCode::from(2);
        }
    };
    if let Err(e) = moved {
        eprintln!("fusion secrets: {e}; they stay where they are");
        return ExitCode::FAILURE;
    }
    let st = fusion_config::vault::status(&home);
    let list = |k: &str| {
        st[k]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "none".into())
    };
    if st["store"] == "os" {
        println!("secrets: kept in {name} ({})", list("in_store"));
        if list("on_disk") != "none" {
            println!("on disk, moved in at the next start: {}", list("on_disk"));
        }
    } else {
        println!(
            "secrets: in files readable by you only, in {} ({}); `fusion secrets os` moves them into {name}",
            home.display(),
            list("on_disk")
        );
    }
    ExitCode::SUCCESS
}

/// `fusion prefs`: where the settings are; `native` moves config.yml's values into the plist (macOS) or the
/// registry (Windows), `file` back to config.yml.
fn prefs_command(words: &[String]) -> ExitCode {
    use fusion_config::prefs;
    let paths = fusion_config::settings::Paths::from_env(&Env::process());
    let moved = match words.first().map(String::as_str) {
        None | Some("status") => Ok(true),
        Some("native") if !fusion_has_native_prefs() => {
            eprintln!(
                "fusion prefs: this system keeps preferences in files ($XDG_CONFIG_HOME): config.yml stays"
            );
            return ExitCode::FAILURE;
        }
        Some("native") => prefs::enable(&paths),
        Some("file") => prefs::disable(&paths),
        Some(_) => {
            eprintln!(
                "usage: fusion prefs [status|native|file]\n  status  where the settings are (the default)\n  \
                 native  move them into {}\n  file    move them back to config.yml",
                prefs::location()
            );
            return ExitCode::from(2);
        }
    };
    if let Err(e) = moved {
        eprintln!(
            "fusion prefs: {}; the settings stay where they are",
            e.message
        );
        return ExitCode::FAILURE;
    }
    let st = prefs::status(&paths);
    println!("settings: in {}", st["where"].as_str().unwrap_or_default());
    ExitCode::SUCCESS
}

fn fusion_has_native_prefs() -> bool {
    !fusion_config::prefs::location().is_empty()
}

/// A home Fusion has never run in starts with the new installs' settings: DBpedia off, and models and a memory limit
/// that suit this computer (ADR-145). First of all, since every command here that starts something leaves a file
/// that says the home isn't new (`serve` makes the access token before it starts the API). By its old name the
/// program keeps the original's defaults, as the parity cases expect.
fn new_home() {
    let starts = std::env::args()
        .skip(1)
        .find(|a| a != "--debug")
        .is_some_and(|w| matches!(w.as_str(), "serve" | "api" | "watch" | "run" | "demo"));
    if !starts
        || fusion_config::brand::invoked_as() != fusion_config::brand::BIN
        || std::env::args().any(|a| a == "--help" || a == "-h")
    {
        return;
    }
    let paths = fusion_config::settings::Paths::from_env(&Env::process());
    let computer = fusion_config::fresh::Computer {
        memory: fusion_memory::total_memory(),
        gpu: fusion_pipeline::whisper::DEVICE != "cpu",
    };
    match fusion_config::fresh::seed(&paths, computer) {
        Ok(None) => {}
        Ok(Some(said)) => eprintln!("fusion: {said}"),
        Err(e) => eprintln!("fusion: settings: {}", e.message),
    }
}

async fn serve(
    env: &Env,
    host: String,
    port: u16,
    other_port: &str,
    launch: original::Launch,
) -> ExitCode {
    let host = if host.is_empty() {
        "0.0.0.0".to_string()
    } else {
        host
    };
    // As the original: an earlier pytts web app on the port is stopped, anything else is a message.
    if launch != original::Launch::Recording
        && let Err(e) = ports::claim(&host, port, "the API", other_port)
    {
        eprintln!(
            "{}",
            if e.kind == "SystemExit" {
                e.message
            } else {
                format!("fusion: {}: {}", e.kind, e.message)
            }
        );
        return ExitCode::FAILURE;
    }
    // Bound before the original starts, so a port in use fails at once and nothing is left running.
    let listener = match tokio::net::TcpListener::bind((host.as_str(), port)).await {
        Ok(listener) => listener,
        Err(e) if ports::io_in_use(&e) => {
            eprintln!(
                "fusion api: port {port} on {host} is taken (fusion api --port N for another)"
            );
            return ExitCode::from(ports::IN_USE as u8);
        }
        Err(e) => {
            eprintln!("fusion: can't listen on {host}:{port}: {e}");
            return ExitCode::FAILURE;
        }
    };
    original::report_fallbacks();
    let alone = original::standalone();
    let launch_watch = match &launch {
        original::Launch::Python { rest } => Some(rest.iter().any(|a| a == "--watch")),
        original::Launch::Recording => None,
    };
    // a copy of the databases put back when it was asked for, and one made before this program changes them, when
    // another Fusion used them last (ADR-147)
    if alone && matches!(launch, original::Launch::Python { .. }) {
        use fusion_stores::before_update as copies;
        let place = place::get();
        let given = || (&place.env, place.config.clone(), place.db.clone());
        let (env, config, db) = given();
        let back = copies::go_back_if_asked(env, config, db);
        let (env, config, db) = given();
        for said in [back, copies::before_anything(env, config, db)] {
            match said {
                Ok(m) => m.iter().for_each(|m| eprintln!("fusion: {m}")),
                Err(e) => {
                    eprintln!("fusion: {e}");
                    return ExitCode::FAILURE;
                }
            }
        }
    }
    if alone || original::owns("backup") {
        // a restored catalogue and settings go in place before anything opens the catalogue
        let place = place::get();
        if let Some(said) = fusion_stores::backup_api::apply_pending(
            &place.env,
            place.config.clone(),
            place.db.clone(),
        ) {
            eprintln!("fusion: {said}");
        }
        offline::restored();
    }
    // secrets into the system's own store (Keychain, Credential Manager, Secret Service) for the usual
    // home, or back to files with FUSION_SECRET_STORE=file (fusion_config::vault, ADR-042); after a
    // restore, so restored secrets files move in too
    if alone && matches!(launch, original::Launch::Python { .. }) {
        let env = place::get().env.clone();
        let said = tokio::task::spawn_blocking(move || {
            let paths = fusion_config::settings::Paths::from_env(&env);
            let home = std::path::PathBuf::from(paths.home.to_string());
            let secrets = fusion_config::vault::startup_env(&env, &home);
            // rclone's settings, when 0.1.0 to 0.5.0 locked them with a password that could be guessed (tried again
            // whenever storage is used)
            let conf = home.join("rclone.conf");
            let storage = (fusion_reads::storage::encrypted(&conf) == Some(true))
                .then(|| fusion_reads::rclone_conf::settle(&home).err())
                .flatten()
                .map(|e| format!("couldn't lock rclone.conf again: {e}"));
            // the settings into the plist or the registry, the same way (prefs.rs, ADR-043)
            let settings = fusion_config::prefs::startup_env(&env, &paths);
            // (a new home: this program made it, so its next start copies nothing)
            let first = fusion_stores::before_update::Copies::of(&env, None, None)
                .and_then(|c| c.first_run(&fusion_stores::before_update::this_program()))
                .err()
                .map(|e| format!("copies before updates: {}", e.message));
            [secrets, storage, settings, first]
        })
        .await;
        for said in said.into_iter().flatten().flatten() {
            eprintln!("fusion: {said}");
        }
    }
    // the databases locked, or made readable again, when that was asked for (ADR-150): nothing has one open yet
    if alone && matches!(launch, original::Launch::Python { .. }) {
        let _ = tokio::task::spawn_blocking(|| {
            use fusion_stores::locked;
            let place = place::get();
            // (again: a copy or a backup put back may be a locked one)
            locked::take_key(&place.env, place.config.clone(), place.db.clone());
            locked::do_what_was_asked(&place.env, place.config.clone(), place.db.clone(), &|m| {
                eprintln!("fusion: {m}")
            });
            locked::started(&place.env, place.config.clone(), place.db.clone(), |m| {
                eprintln!("fusion: {m}")
            });
        })
        .await;
    }
    // the API's file socket (api_socket), as the original's server opens it (the original opens its
    // own when there is one; the recording's fixture has none)
    let socket = if alone && matches!(launch, original::Launch::Python { .. }) {
        match file_socket() {
            Ok(socket) => socket,
            Err(message) => {
                eprintln!("fusion api: {message}");
                return ExitCode::from(ports::IN_USE as u8);
            }
        }
    } else {
        None
    };
    let original = if alone {
        // the access token (web.token), as the original's server makes it: when there's none, and a
        // new one with --new-token (the recording's fixture keeps its own)
        if let original::Launch::Python { rest } = &launch {
            let rotate = rest.iter().any(|a| a == "--new-token");
            let paths = fusion_config::settings::Paths::from_env(&place::get().env);
            let home = std::path::PathBuf::from(paths.home.to_string());
            if let Err(e) = fusion_cli::services::token(&home, rotate) {
                eprintln!("fusion: {}: {}", e.kind, e.message);
                return ExitCode::FAILURE;
            }
        }
        eprintln!("fusion api (Rust): http://{host}:{port}/api");
        original::Original::none()
    } else {
        let original = match original::Original::start(launch).await {
            Ok(original) => original,
            Err(message) => {
                eprintln!("fusion: {message}");
                return ExitCode::FAILURE;
            }
        };
        eprintln!(
            "fusion api (Rust front door): http://{host}:{port}/api, the Python original on {}",
            original.base()
        );
        place::set_original(original.base());
        fusion_reads::jobs_api::set_original(original.base());
        original::set_global(&original);
        original
    };
    let watch = matches!(&launch_watch, Some(true));
    start_services(alone);
    if alone {
        let place = place::get();
        let api =
            fusion_reads::api::shared(place.env.clone(), place.config.clone(), place.db.clone());
        home_place::start(api.clone());
        // (what's fetched, such as a model, stays within the limit under Storage)
        let _ = fusion_ml::fetch::ROOM.set(added::room);
        // (and nothing is fetched for a feature that's off, ADR-213)
        let _ = fusion_ml::fetch::ALLOWED.set(storage_features::may_download);
        let _ = fusion_candle::fetch::ALLOWED.set(storage_features::may_download);
        let _ = fusion_vision::models::ALLOWED.set(storage_features::may_download);
        let _ = fusion_layout::models::ALLOWED.set(storage_features::may_download);
        fusion_server::runtime::start(api, &host, port, watch).await;
    }
    // Started by a supervisor (pytts serve, the desktop app): stop with it, however it ends.
    #[cfg(unix)]
    ports::leave_with_parent(env, || {
        let _ = nix::sys::signal::kill(nix::unistd::getpid(), nix::sys::signal::Signal::SIGTERM);
    });
    #[cfg(not(unix))]
    let _ = env;
    // the MCP server (rust/mcp: its own port, the tunnels its settings ask for) and its settings page's routes
    let units_env = place::get().env.clone();
    let mcp = mcp::start(&units_env, &host, port).await;
    // webhooks' calls that come through the MCP server's tunnel are answered as this server's own /hooks/{id}
    fusion_mcp::server::set_hook_handler(Some(std::sync::Arc::new(units::hook_call)));
    // and paired phones' (ADR-139), as this server's own /phone/v1/…
    let phones = phones::state(&units_env, &host, port, mcp.clone());
    fusion_mcp::server::set_phone_handler(Some(phones::tunnel_handler(phones.clone())));
    // and what was shared by a link, whose address is the tunnel's (ADR-194)
    fusion_mcp::server::set_shared_handler(Some(std::sync::Arc::new(units::shared_call)));
    phones::links_open_at(&phones);
    // the Telegram bot (rust/telegram: alerts from the notifications, questions to Ask; long polling, no port)
    let telegram = telegram::start(&units_env, &host, port).await;
    // Mattermost (rust/mattermost: chosen channels read in, questions answered; Fusion calls it, no port)
    let mattermost = mattermost::start(&units_env, &host, port).await;
    let app = app_routes(
        ask_routes(env, &host),
        &units_env,
        &host,
        mcp.clone(),
        telegram.clone(),
        mattermost.clone(),
        phones.clone(),
    )
    .with_state(original.clone());
    // a paired phone's calls are answered by the app's own routes (ADR-142)
    phones.set_app(remote::handler(
        app.clone(),
        mcp::home(&units_env),
        ui::dist(),
    ));
    // the assistant's tools call the app's own routes through it (ADR-126)
    assistant::set_app(app.clone());
    plugin_calls::set_app(app.clone(), port);
    plugin::keep_watch(mcp::home(&units_env));
    // and so does whoever signed in through the tunnel (ADR-140)
    if let Some(m) = &mcp {
        m.set_app(remote::handler(
            app.clone(),
            mcp::home(&units_env),
            ui::dist(),
        ));
    }
    let listener = listener.tap_io(|tcp| {
        let _ = tcp.set_nodelay(true);
    });
    let (ended_tx, ended_rx) = tokio::sync::oneshot::channel();
    let stopping = original.clone();
    let done = tokio_util::sync::CancellationToken::new();
    let on_socket = socket.map(|socket| socket.serve(app.clone(), done.clone()));
    let stopping_now = std::sync::Arc::new(tokio::sync::Notify::new());
    let told = stopping_now.clone();
    let served = axum::serve(listener, app).with_graceful_shutdown(async move {
        let ended = tokio::select! {
            () = original::shutdown_signal() => Ended::Asked,
            status = stopping.ended() => Ended::Original(status),
            () = fusion_server::restart_asked() => Ended::Original(ports::RESTART),
        };
        let _ = tokio::task::spawn_blocking(logins::ended).await;
        // (a recording that's going is on the disk first, whatever else takes its time)
        let _ = tokio::task::spawn_blocking(recorder::end).await;
        done.cancel(); // (the file socket stops taking requests too)
        units::fusion_reads::stop_streams(); // (open pages' event streams end, so the shutdown can finish)
        // The original's event streams stay open until it stops: stop it first, so the open
        // connections end and the shutdown can finish.
        stopping.stop().await;
        let _ = ended_tx.send(ended);
        told.notify_one();
    });
    let served = within_grace(
        std::future::IntoFuture::into_future(served),
        stopping_now,
        SHUTDOWN_GRACE,
    )
    .await;
    original.stop().await;
    if let Some(on_socket) = on_socket {
        on_socket.await;
    }
    if let Some(m) = &mcp {
        m.stop().await; // its tunnels closed: they live in this process
    }
    if let Some(t) = &telegram {
        t.stop().await; // what it read is confirmed to Telegram, so it isn't read again
    }
    if let Some(m) = &mattermost {
        m.stop().await; // (where each channel was read to is kept)
    }
    flows::stop().await; // (Fusion's flow runner: running items finish, or go back to ready for the next start)
    fusion_stores::repository::quit(); // (a backup under way goes on at the next start)
    ::fusion_reads::storage::stop_serving(); // (what players read from a remote)
    if let Err(e) = served {
        eprintln!("fusion: serving: {e}");
        return ExitCode::FAILURE;
    }
    match ended_rx.await {
        // Under pytts serve, 75 asks it to start the API again; any other status is the original's.
        Ok(Ended::Original(status)) => {
            if status != ports::RESTART {
                eprintln!("fusion: the Python original stopped (status {status})");
            }
            ExitCode::from(u8::try_from(status).unwrap_or(1))
        }
        Ok(Ended::Asked) | Err(_) => ExitCode::SUCCESS,
    }
}

/// The API's file socket (api_socket: `server.socket_path`), open and listening; None when the settings
/// ask for none. Err: why it can't be used (another API's, or something else is there).
fn file_socket() -> Result<Option<socket::FileSocket>, String> {
    let place = place::get();
    let api = fusion_reads::api::shared(place.env.clone(), place.config.clone(), place.db.clone());
    let cfg = api
        .cfg()
        .map_err(|e| format!("{}: {}", e.kind, e.message))?;
    let at = fusion_cli::services::socket_path(&cfg, &place.env)
        .map_err(|e| format!("{}: {}", e.kind, e.message))?;
    if at.is_empty() {
        return Ok(None);
    }
    let socket = match socket::FileSocket::open(&at) {
        Ok(socket) => socket,
        // (Windows: a pipe that can't be made is said, and the port still works)
        Err(e) if cfg!(windows) => {
            eprintln!("fusion api: no named pipe ({e}); the port still works");
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    println!("fusion api: also on the {} {at}", socket::KIND);
    Ok(Some(socket))
}

/// What this front door runs itself instead of the original (ADR-019: the lift): the notifications'
/// look and the backups (their routes and their schedule), unless the reads unit is sent back to the
/// original (`RUST_ANYTHING_UNIT_PYTTS_READS=original`).
fn start_services(alone: bool) {
    let place = place::get();
    let api = fusion_reads::api::shared(place.env.clone(), place.config.clone(), place.db.clone());
    fusion_reads::api::add_handler(if alone {
        fusion_server::handle
    } else {
        fusion_server::handle_original
    });
    // Fusion's resources (`/api/resources…`, ADR-025): Rust's own, with or without the original
    fusion_reads::api::add_handler(fusion_resources::api::route);
    // the picture of an area highlighted on a PDF (`/api/resource-highlights/{id}/image`, ADR-177)
    fusion_reads::api::add_handler(fusion_documents::excerpt::route);
    // a document to look at: its pages, rows or words
    fusion_reads::api::add_handler(fusion_documents::show::route);
    // Repair hears its cleaned clips with the whisper.cpp in this program (set once: a second start keeps it)
    let _ = fusion_server::repair::HEAR.set(voice::hear_clip);
    // the words transcription wasn't sure of
    fusion_reads::api::add_handler(fusion_reads::unsure::route);
    // subtitles made elsewhere taken as a recording's transcript
    fusion_reads::api::add_handler(fusion_reads::subtitles::route);
    // screen capture (`/api/capture…`, ADR-045): its settings and the recorder this process runs
    fusion_reads::api::add_handler(fusion_server::capture::route);
    // the Python node (`/api/python…`, P6b), before the flows' routes: a flow saved from the canvas has its
    // Python code approved as it's saved
    fusion_reads::api::add_handler(python::route);
    // Fusion's flows (`/api/flows…`, ADR-025): the routes always (without the runner they say why); the runner when
    // the API runs alone (the watcher and the catalogue are this process's)
    fusion_reads::api::add_handler(fusion_steps::api::route);
    // webhooks (ADR-062): /api/hooks…, the calls (/hooks/{id}) and a run's steps
    fusion_reads::api::add_handler(fusion_steps::hooks::route);
    // eval sets and base-vs-tuned comparisons (`/api/evals…`, ADR-081)
    fusion_reads::api::add_handler(fusion_steps::evals::route);
    // benchmarks: trusted evaluation data for an agent, in a loop (`/api/bench…`, ADR-083)
    fusion_reads::api::add_handler(fusion_steps::bench::api::route);
    // datasets from documents, topics and pictures (ADR-090): the home's prompt templates, chunks cut by hand, label
    // trees
    fusion_reads::api::add_handler(fusion_steps::prompts::route);
    fusion_reads::api::add_handler(fusion_steps::chunk::route);
    fusion_reads::api::add_handler(fusion_steps::makedata::route);
    // events (ADR-079): /api/events, heard by event triggers, waits and cancels
    fusion_reads::api::add_handler(fusion_steps::events::route);
    // Fusion's datasets and ontology (`/api/datasets…`, `/api/ontology…`, plan P8): Rust's own, with or without the original
    fusion_reads::api::add_handler(fusion_datasets::api::route);
    // kinds of things and typed links (ADR-101)
    fusion_reads::api::add_handler(fusion_datasets::kinds_api::route);
    // face recognition (`/api/faces…`, ADR-049): the switch, people and groups; its model downloads into <home>/models
    fusion_reads::api::add_handler(fusion_steps::faces::route);
    // a person's Voices tab: speakers that sound like them to confirm or turn down, and a clip of each to listen to
    fusion_reads::api::add_handler(fusion_steps::voices::route);
    // a resource's metadata and tags (`/api/resources/{id}/metadata|tags`, `/api/tags…`, ADR-066)
    fusion_reads::api::add_handler(fusion_steps::metadata::route);
    fusion_reads::api::add_handler(fusion_steps::pictures::route);
    // sounds found by words and sounds like a moment (`/api/sounds…`, ADR-088)
    fusion_reads::api::add_handler(fusion_steps::sounds::route);
    fusion_reads::api::add_handler(fusion_steps::everything::route);
    // search over every kind of file with operators, tabs and tools (`/api/search/all…`, ADR-141)
    fusion_reads::api::add_handler(fusion_steps::finder::route);
    fusion_reads::api::add_handler(fusion_steps::shelf::route);
    // moments of recordings kept as clips (`/api/moments`, ADR-209)
    fusion_reads::api::add_handler(fusion_reads::moments::route);
    fusion_reads::api::add_handler(fusion_steps::decide::route);
    fusion_reads::api::add_handler(fusion_steps::checks::route);
    // a live camera or microphone read as it goes, nothing kept (`/api/live`, ADR-179)
    fusion_reads::api::add_handler(fusion_steps::live::route);
    fusion_steps::live_words::set_hearer(voice::hear_live);
    // scene search (`/api/scenes/search`, ADR-089): a video's shots found by words or by a picture
    fusion_reads::api::add_handler(fusion_steps::scenes::route);
    // the Sandboxes page (`/api/sandboxes…`): the microVMs, what started each, their images and disk
    fusion_reads::api::add_handler(sandboxes::route);
    // a node's Sandboxes page, shown on the machine that asks (ADR-100)
    fusion_sandbox::set_home(&fusion_reads::api::home(&api));
    fusion_sandbox::set_manager(Some(std::sync::Arc::new(sandboxes::Manager)));
    // stopped VMs idle longer than the Sandboxes page's setting (3 days) are removed every hour
    sandboxes::start_cleanup(fusion_reads::api::home(&api));
    // DBpedia through one of the owner's nodes (`/api/graph/dbpedia/node…`, ADR-101), and this machine's own
    // Spotlight VM, which another node may ask for
    fusion_reads::api::add_handler(dbpedia_node::route);
    // the demo (`/api/demo`): the first-run screen's "Explore the demo"
    fusion_reads::api::add_handler(demo::route);
    // Try everything (`/api/try…`, ADR-153): a guided session on an invented family's files
    tryout::tidy(&api.env);
    fusion_reads::api::add_handler(tryout::route);
    // anonymous usage statistics (`/api/usage-stats`, ADR-107): the first-run question and Settings › Privacy
    fusion_reads::api::add_handler(usage::route);
    // what you use, counted and shown on this computer only (`/api/feature-use…`, ADR-165)
    fusion_reads::api::add_handler(feature_use::route);
    // live processor, memory and graphics charts, this machine's and each node's, with limits (`/api/monitor…`)
    fusion_reads::api::add_handler(monitor::route);
    // voice chat: what's said heard by whisper.cpp, replies spoken by the system's voices (`/api/voice…`)
    fusion_reads::api::add_handler(voice::route);
    fusion_reads::api::add_handler(my_voice::route);
    monitor::start(&api);
    // slowing down and waiting by itself when the computer is busy with something else (`/api/ease…`, ADR-185)
    fusion_reads::api::add_handler(ease::route);
    ease::start(&api);
    // your words and snippets for the keyboards, and the clipboard history (`/api/dictionary…`, `/api/clips…`)
    fusion_reads::api::add_handler(dictionary::route);
    // everything in one box, as you type (`/api/spotlight`, Cmd+K and Quick Search)
    fusion_reads::api::add_handler(spotlight::route);
    // what's sent from other apps, and what Fusion knows about a file (`/api/sent…`, `/api/known`, ADR-152)
    fusion_reads::api::add_handler(sent::route);
    // the copies saved before updates, and going back to one (`/api/before-updates…`, ADR-147)
    fusion_reads::api::add_handler(copies::route);
    // where the home folder is, and moving it (`/api/home…`, ADR-188)
    fusion_reads::api::add_handler(home_place::route);
    // everything out in open formats (`/api/everything…`, ADR-219)
    fusion_reads::api::add_handler(fusion_export::api::route);
    // what each feature takes, and turning one off (`/api/storage/features…`, ADR-213)
    fusion_reads::api::add_handler(storage_features::route);
    // examples from a spreadsheet, CSV or JSON file
    fusion_reads::api::add_handler(tables::route);
    fusion_reads::api::add_handler(encryption::route);
    fusion_reads::api::add_handler(clips::route);
    clips::start(fusion_reads::api::home(&api));
    // your devices' dictionary, clipboard and search index through iCloud Drive (`/api/sync…`, ADR-143)
    fusion_reads::api::add_handler(synced::route);
    // your own AI models, taught from your files on this computer (`/api/mine…`, ADR-146)
    mine::start(fusion_reads::api::home(&api));
    search::start();
    ask_model::start(fusion_reads::api::home(&api)); // Ask's own model, taught its calls (ADR-183)
    fusion_reads::api::add_handler(mine::route);
    // a photo library out of iCloud Photos (`/api/photos…`, ADR-151)
    fusion_reads::api::add_handler(photos::route);
    // the Photos page: every photo and video by day, small copies, edits (`/api/gallery…`, ADR-195)
    fusion_reads::api::add_handler(fusion_gallery::api::route);
    // notes from other apps (`/api/import…`, ADR-176)
    fusion_reads::api::add_handler(imports::route);
    // cameras, microphones, screens and windows recorded at once (`/api/recorder…`, ADR-158)
    fusion_reads::api::add_handler(recorder::route);
    // tasks shown once and done again, and the agent that learns from them (`/api/routines…`, ADR-216)
    fusion_reads::api::add_handler(routines::route);
    routines::agent::start(fusion_reads::api::home(&api));
    // using the apps on this Mac when told to in plain words (`/api/pilot…`, ADR-218)
    fusion_reads::api::add_handler(pilot::route);
    // the serverless track's functions (`/api/functions…`, ADR-106, ADR-114)
    fusion_reads::api::add_handler(functions::route);
    dbpedia_node::install(fusion_reads::api::home(&api));
    fusion_reads::api::add_handler(fusion_steps::lookalike::route);
    // a person's approval in a flow (`/api/approvals…`): the Approvals page, Telegram's buttons, agents
    fusion_reads::api::add_handler(fusion_steps::approve::route);
    // a state machine's Task waiting for its token (`/api/states…`, ADR-106): SendTaskSuccess/Failure/Heartbeat
    fusion_reads::api::add_handler(fusion_steps::task_tokens::route);
    // a pool of rented machines that asks before each start asks through the cost layer's grants (ADR-109, ADR-112)
    fusion_scale::set_grants(plugin::machine_grants());
    // a recording's steps on screen (`/api/resources/{id}/actions`, `/task`, ADR-055): the task label and their review
    fusion_reads::api::add_handler(fusion_steps::actions::route);
    // AI spend (`/api/spend…`, ADR-065): the ledger every model call is written to, the prices and the budgets
    match fusion_spend::install(&fusion_reads::api::home(&api)) {
        Ok(_) => {}
        Err(e) => {
            eprintln!("AI spend: {e} (model calls go unrecorded and no budget holds them back)")
        }
    }
    fusion_reads::api::add_handler(fusion_steps::budget::route);
    fusion_ml::vision::set_models_dir(fusion_reads::api::home(&api).join("models"));
    // fine-tuning the embedding model (`/api/tune…`, ADR-034)
    fusion_reads::api::add_handler(fusion_tune::api::route);
    // a resource's Facts and Questions tabs (`/api/facts…`, ADR-118)
    fusion_reads::api::add_handler(fusion_facts::api::route);
    fusion_reads::api::add_handler(fusion_confirm::api::route);
    // Catch up (`/api/catch-up…`, ADR-144)
    fusion_reads::api::add_handler(fusion_catchup::api::route);
    // Worth knowing: what files say together (`/api/noticed…`, ADR-153)
    fusion_reads::api::add_handler(fusion_noticed::api::route);
    // everything there is to do (`/api/todos/all`, ADR-180)
    fusion_reads::api::add_handler(fusion_todos::api::route);
    // notes of your own, and every page saved together with what others wrote, with versions (`/api/my-notes…`, ADR-198)
    fusion_reads::api::add_handler(fusion_pages::api::route);
    fusion_pages::api::watch_with(|api| {
        let folder = fusion_reads::api::home(api).join(added::FOLDER);
        if let Err(e) = added::take_in(api, &folder, &serde_json::json!({"kinds": added::KINDS})) {
            eprintln!("fusion: the folder of notes isn't watched: {e}");
        }
    });
    fusion_pages::api::start(&api);
    // the person's own folders (`/api/files/in…`, ADR-194)
    fusion_reads::api::add_handler(fusion_files::api::route);
    // documents and family (`/api/papers…`, `/api/family…`, ADR-148)
    fusion_papers::api::guard(&api);
    fusion_reads::api::add_handler(fusion_papers::api::route);
    // `/api/contacts…` (ADR-203)
    fusion_reads::api::add_handler(fusion_contacts::api::route);
    // and the "same or not" adapters the owner picked (ADR-082): faces, voices and pictures compared through them
    fusion_tune::same::view::load(&fusion_reads::api::home(&api));
    // refining datasets (`/api/refine…`, ADR-056): OpenRefine (a VM of Fusion's own, or the owner's) and Python fixes
    fusion_reads::api::add_handler(fusion_refine::api::route);
    // email accounts (`/api/mail…`, P14): the inboxes watched over IMAP, and the people in their mail
    fusion_reads::api::add_handler(fusion_mail::api::route);
    // notices on the owner's phones, tablets and browsers (`/api/push…`, ADR-199)
    fusion_reads::api::add_handler(fusion_push::api::route);
    // the mesh (`/api/mesh…`, ADR-080): Fusion's Nebula certificate authority, its devices, QR codes to join
    fusion_reads::api::add_handler(fusion_mesh::api::route);
    fusion_mesh::mesh::keep_renewed(fusion_reads::api::home(&api));
    // the mesh's tunnel (ADR-080, part 2): this machine on the mesh while it's on; devices reach the web app and the
    // API at its mesh address
    fusion_mesh::tunnel::start(fusion_reads::api::home(&api), mesh_ports(place));
    // Fusion's plugins (`/api/plugins…`, plan P6)
    fusion_reads::api::add_handler(plugin::route);
    // the marketplace (`/api/marketplace…`, ADR-124)
    fusion_reads::api::add_handler(market::route);
    if alone {
        // the daily usage statistics, only when the user said yes (ADR-107); quiet when offline
        usage::start(place.env.clone());
        feature_use::start(place.env.clone());
        flows::start(&api);
        // the learning loops the owner turned on (ADR-103): a turn when enough new corrections are in
        fusion_tune::learn::keep_learning(api.clone());
        // and every night, once it is turned on (ADR-184): when the computer is free, and what writes the examples
        nightly::start(&api);
        // the watched email accounts (P14): each new message catalogued, for the `email` flow
        fusion_mail::watch::start(api.clone());
        // what the phones are told of, as it happens
        fusion_reads::notify::add_forward(fusion_push::listen(fusion_reads::api::home(&api)));
        // what other apps sent, taken in as it comes, and the right-click menus that send it (ADR-152)
        sent::start(api.clone());
        menus::start(&place.env);
        // the sync folder, once it's turned on (ADR-143)
        synced::start(&api);
        // an import of photos that Fusion was stopped in, and its albums (ADR-151)
        photos::start(&api);
        // notes from other apps that Fusion was stopped in, and what the library is told of them (ADR-176)
        imports::start(&api);
        fusion_files::start(&api);
        // documents in watched folders on a remote, Google Docs among them, copied here (ADR-176)
        let _ = fusion_watch::TAKE_PAPERS.set(remote_papers::take);
        // recordings a crash left, and what's to be written on new ones (ADR-158)
        recorder::start(&api);
    }
    if !alone && original::rust_owns().is_empty() {
        return;
    }
    fusion_reads::near::keep(api.clone()); // words spelled otherwise (search_engine auto or sonic)
    if alone || original::owns("notify") {
        // birthdays and other days of people, told in the bell in time (ADR-193)
        fusion_papers::days::start(api.clone());
        // address books kept in step, and people with their contacts (ADR-203)
        fusion_contacts::far::start(api.clone());
        fusion_reads::notify::start(api.clone());
    }
    if alone || original::owns("backup") {
        fusion_reads::api::add_handler(fusion_stores::backup_api::handle);
        fusion_stores::backup_api::start(api);
    }
}

/// A command's own words as the system gave them (a file's name may be anything), without `--debug`.
fn after(args: &[std::ffi::OsString]) -> Vec<std::ffi::OsString> {
    let mut rest = args.iter().filter(|a| *a != "--debug");
    rest.next();
    rest.cloned().collect()
}

/// The TCP ports devices reach at this machine's mesh address: the web app's, the API's and the nodes link's, from
/// the settings.
fn mesh_ports(place: &place::Place) -> Vec<u16> {
    use pycompat::{Dict, Py};
    let paths = fusion_config::settings::Paths::from_env(&place.env);
    let Ok((cfg, _)) = fusion_config::settings::load(
        &Py::Dict(Dict::new()),
        place.config.as_deref(),
        &paths,
        &place.env,
    ) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for key in ["web_port", "api_port", "node_port"] {
        let port = match cfg.get(key) {
            Py::Int(p) => u16::try_from(p).ok(),
            // the nodes link's port when it isn't set: other Fusion machines on the mesh reach this one's nodes
            // service at its mesh address (ADR-102)
            Py::None if key == "node_port" => u16::try_from(fusion_nodes::nodes::DEFAULT_PORT).ok(),
            _ => None,
        };
        if let Some(p) = port
            && p != 0
            && !out.contains(&p)
        {
            out.push(p);
        }
    }
    out
}

/// Unit 2b's routes (Ask), unless its kill switch sends it back to the original
/// (RUST_ANYTHING_UNIT_ASK=original) or it can't start (its reason is printed).
/// Every route the server answers: Ask's, the MCP server's and Telegram's settings pages, failed files, and the units.
/// axum panics when two of them take the same method on the same path, so a test builds it all (`router_tests`).
fn app_routes(
    ask: axum::Router<original::Original>,
    env: &Env,
    host: &str,
    mcp: Option<std::sync::Arc<fusion_mcp::Mcp>>,
    telegram: Option<std::sync::Arc<fusion_telegram::Telegram>>,
    mattermost: Option<std::sync::Arc<fusion_mattermost::Mattermost>>,
    phones: phones::PhonesState,
) -> axum::Router<original::Original> {
    ask.merge(mcp::routes(env, host, mcp.clone()))
        // the whole app through the tunnel: who may sign in (ADR-140)
        .merge(remote::routes(env, host, mcp))
        // the assistant docked on every page: its mode, questions, steps (ADR-126)
        .merge(assistant::router(env, host))
        .merge(marks::router(env, host)) // what waits, and agents at work, on the bar's buttons
        .merge(namespaces::router(env, host))
        .merge(telegram::routes(env, host, telegram))
        .merge(mattermost::routes(env, host, mattermost))
        // a plugin's calls of the API: its screens', and its programs' with its token (ADR-162)
        .merge(plugin_calls::router(host, mcp::home(env)))
        .merge(phones::router(phones))
        .merge(routines::router())
        .merge(pilot::router()) // using this Mac's apps (ADR-218)
        // the browser extension and the browsers it's in (ADR-208)
        .merge(browsers::router(env, host))
        .merge(recorder::router()) // cameras, microphones and screens at once (ADR-158)
        .merge(triage::router()) // failed files (rust/server triage): Rust's own routes
        .merge(units::router())
        // what a feature that's off isn't asked for (ADR-213)
        .layer(axum::middleware::from_fn(storage_features::layer))
        // counts which parts of the app are used, only when usage statistics are on (ADR-107)
        .layer(axum::middleware::from_fn(usage::layer))
        // and which features you use, on this computer only (ADR-165)
        .layer(axum::middleware::from_fn(feature_use::layer))
}

fn ask_routes(env: &Env, host: &str) -> axum::Router<original::Original> {
    if env.get("RUST_ANYTHING_UNIT_ASK") == Some("original") {
        return axum::Router::new();
    }
    let home = fusion_config::settings::Paths::from_env(env)
        .home
        .to_string();
    match fusion_ask::Ask::new(env.clone()) {
        Ok(ask) => {
            sent::read_links_with(ask.clone());
            everything::set_up(ask.clone(), env);
            // every app action as the assistant's tools, under its permission mode (ADR-126)
            let at = std::path::Path::new(&home);
            fusion_steps::approve::started_again(at, &["assistant", "routines", "Using apps"]);
            ask.set_assist(assistant::shared(at));
            let state = ask::AskState {
                ask,
                guard: guard::Guard::new(host, std::path::Path::new(&home)),
            };
            // a search's AI answer and web results (ADR-141) use Ask's models and its SearXNG address
            ask::router(state.clone())
                .merge(added::router(state.clone()))
                .merge(feeds::router(state.clone()))
                .merge(calendar::router(state.clone()))
                .merge(agents::router(state.clone()))
                .merge(logins::router(state.clone()))
                .merge(dav::router(state.clone()))
                .merge(briefing::router(state.clone()))
                .merge(data::router(state.clone()))
                .merge(folder_search::router(state.clone()))
                .merge(made::router(state.clone()))
                .merge(share::router(state.clone()))
                .merge(gym::router(state.clone()))
                .merge(talk::router(state.clone()))
                .merge(askers::router(state.clone(), &mcp::home(env)))
                .merge(write::router(state.clone()))
                .merge(mail_answer::router(state.clone()))
                .merge(writing::router(state.clone()))
                .merge(search::router(state))
        }
        Err(e) => {
            eprintln!("fusion: Ask isn't available ({e}): /api/ask goes to the original");
            axum::Router::new()
        }
    }
}

/// `pytts ui`: the web app service (unit 11, `ui.rs`). SIGUSR2 (System › Web app › Restart) stops it
/// and starts it again: under pytts serve by exiting with RESTART, on its own by running itself again.
async fn serve_ui(
    env: &Env,
    host: &str,
    port: u16,
    api: &str,
    args: &[std::ffi::OsString],
) -> ExitCode {
    if let Err(e) = ports::claim(host, port, "the web app", "--port") {
        eprintln!(
            "{}",
            if e.kind == "SystemExit" {
                e.message
            } else {
                format!("fusion: {}: {}", e.kind, e.message)
            }
        );
        return ExitCode::FAILURE;
    }
    let dist = ui::dist();
    let server = match ui::Ui::new(api, host, dist.clone()) {
        Ok(mut s) => {
            s.home = Some(std::path::PathBuf::from(
                fusion_config::settings::Paths::from_env(env)
                    .home
                    .to_string(),
            ));
            s
        }
        Err(e) => {
            eprintln!("fusion ui: {e}");
            return ExitCode::FAILURE;
        }
    };
    let bind = if host.is_empty() { "0.0.0.0" } else { host };
    let listener = match tokio::net::TcpListener::bind((bind, port)).await {
        Ok(l) => l,
        Err(e) if ports::io_in_use(&e) => {
            eprintln!("fusion ui: port {port} on {host} is taken (fusion ui --port N for another)");
            return ExitCode::from(ports::IN_USE as u8);
        }
        Err(e) => {
            eprintln!("fusion: can't listen on {host}:{port}: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!(
        "fusion ui {}: http://{host}:{port}/ (the API: {api}){}",
        fusion_config::VERSION,
        if ui::built(&dist) {
            ""
        } else {
            " - the web app isn't built: fusion ui --build"
        }
    );
    #[cfg(unix)]
    ports::leave_with_parent(env, || {
        let _ = nix::sys::signal::kill(nix::unistd::getpid(), nix::sys::signal::Signal::SIGTERM);
    });
    #[cfg(not(unix))]
    let _ = env;
    let restart = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    #[cfg_attr(
        not(unix),
        expect(unused_variables, reason = "only Unix's SIGUSR2 asks for a restart")
    )]
    let asked = restart.clone();
    let stopping_now = std::sync::Arc::new(tokio::sync::Notify::new());
    let told = stopping_now.clone();
    let served = axum::serve(listener, server.router()).with_graceful_shutdown(async move {
        #[cfg(unix)]
        {
            let mut usr2 =
                match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::user_defined2())
                {
                    Ok(s) => s,
                    Err(_) => {
                        original::shutdown_signal().await;
                        told.notify_one();
                        return;
                    }
                };
            tokio::select! {
                () = original::shutdown_signal() => {}
                _ = usr2.recv() => asked.store(true, std::sync::atomic::Ordering::SeqCst),
            }
        }
        #[cfg(not(unix))]
        original::shutdown_signal().await;
        told.notify_one();
    });
    let served = within_grace(
        std::future::IntoFuture::into_future(served),
        stopping_now,
        SHUTDOWN_GRACE,
    )
    .await;
    if let Err(e) = served {
        eprintln!("fusion: serving: {e}");
        return ExitCode::FAILURE;
    }
    if restart.load(std::sync::atomic::Ordering::SeqCst) {
        return restart_self(env, args);
    }
    ExitCode::SUCCESS
}

/// `ports.restart_self`: under pytts serve, exit with RESTART (it starts this again); on its own,
/// run this same command line again.
fn restart_self(env: &Env, args: &[std::ffi::OsString]) -> ExitCode {
    if env.non_empty("PYTTS_SUPERVISOR").is_some() {
        return ExitCode::from(ports::RESTART as u8);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        if let Ok(me) = std::env::current_exe() {
            let mut again = std::process::Command::new(me);
            // (by the name it was started with: `pytts` through the old name's link stays `pytts`)
            if let Some(name) = std::env::args_os().next() {
                again.arg0(name);
            }
            let e = again.args(args).exec();
            eprintln!("fusion ui: restarting: {e}");
        }
    }
    #[cfg(not(unix))]
    let _ = args;
    ExitCode::FAILURE
}

/// `pytts ui --build`: npm ci (or install) and npm run build in web/, writing web/dist.
fn build_ui() -> ExitCode {
    let source = std::path::Path::new(original::ROOT).join("web");
    let dist = ui::dist();
    let fail = |m: String| {
        eprintln!("{m}");
        ExitCode::FAILURE
    };
    if !source.join("package.json").is_file() {
        return fail("the web app's source (web/) isn't here: this is an installed copy, which comes with the app built. \
                     Rebuilding needs a source checkout."
            .into());
    }
    let Some(npm) = fusion_reads::tools::find("npm", "") else {
        return fail("building the web app needs Node.js 20+ (npm): https://nodejs.org or your package manager".into());
    };
    let steps: [&[&str]; 2] = [
        if source.join("package-lock.json").is_file() {
            &["ci"]
        } else {
            &["install"]
        },
        &["run", "build"],
    ];
    for step in steps {
        println!("fusion: npm {} (in {})", step.join(" "), source.display());
        let status = std::process::Command::new(&npm)
            .args(step)
            .current_dir(&source)
            .env("npm_config_fund", "false")
            .env("npm_config_audit", "false")
            .status();
        match status {
            Ok(s) if s.success() => {}
            Ok(s) => {
                return fail(format!(
                    "`{}` failed (exit {})",
                    step.join(" "),
                    s.code().unwrap_or(-1)
                ));
            }
            Err(e) => return fail(format!("`{}` failed ({e})", step.join(" "))),
        }
    }
    if !ui::built(&dist) {
        return fail(format!(
            "the build finished but {} isn't there",
            dist.join("index.html").display()
        ));
    }
    println!("fusion: built {}", dist.display());
    ExitCode::SUCCESS
}

/// A clip heard by the built-in whisper.cpp as transcription runs it (the owner's language, threads, beam and
/// whisper_args), for the speech model's before-and-after word error rate (ADR-038).
fn speech_transcribe(
    model: &std::path::Path,
    samples: &[f32],
    cfg: &fusion_config::Settings,
) -> Result<String, String> {
    let int = |k: &str, d: i64| cfg.get(k).to_str().trim().parse::<i64>().unwrap_or(d);
    let o = fusion_pipeline::whisper::Opts {
        model: model.to_path_buf(),
        language: cfg
            .get("language")
            .str_value()
            .unwrap_or("auto")
            .to_string(),
        threads: int("threads", 4).clamp(1, 64) as i32,
        beam_size: int("beam_size", 5).clamp(1, 16) as i32,
        with_context: false,
        extra: shlex::split(&cfg.get("whisper_args").to_str()).unwrap_or_default(),
    };
    let segs = fusion_pipeline::whisper::transcribe(&o, samples, |_| {}, None)?;
    Ok(segs
        .iter()
        .map(|s| s.2.trim())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" "))
}

#[cfg(test)]
mod fixture_tests {
    use std::path::PathBuf;

    #[test]
    fn the_fixture_moves_only_when_the_tools_name_a_folder() {
        // nothing set (the app as everyone runs it): where it always was
        assert_eq!(
            super::fixture_folder(None),
            PathBuf::from("/tmp/pytts-rust-fixture")
        );
        assert_eq!(
            super::fixture_folder(Some("")),
            PathBuf::from("/tmp/pytts-rust-fixture")
        );
        // the replay's tools: in their folder
        assert_eq!(
            super::fixture_folder(Some("/scratch/fixtures")),
            PathBuf::from("/scratch/fixtures/pytts-rust-fixture")
        );
    }
}

/// The built-in captioner from a folder that already holds its two files (`FUSION_BLIP_DIR`; CI doesn't download
/// 271 MB for this): a picture gets a caption.
#[cfg(test)]
mod caption_model_tests {
    use fusion_images::image::{DynamicImage, Rgb, RgbImage};

    #[test]
    fn the_built_in_captioner_describes_a_picture() {
        let Some(dir) = std::env::var_os("FUSION_BLIP_DIR").map(std::path::PathBuf::from) else {
            return;
        };
        // the cache as fetch keeps it, made of links to the folder's files
        let cache = std::path::PathBuf::from(std::env::var_os("TMPDIR").unwrap_or_default())
            .join(format!("blip-cache-{}", std::process::id()));
        for f in [fusion_candle::blip::WEIGHTS, fusion_candle::blip::TOKENIZER] {
            let to = f.local_path(&cache);
            if let Some(p) = to.parent() {
                assert!(std::fs::create_dir_all(p).is_ok());
            }
            #[cfg(unix)]
            assert!(std::os::unix::fs::symlink(dir.join(f.path), &to).is_ok());
            #[cfg(not(unix))]
            assert!(std::fs::copy(dir.join(f.path), &to).is_ok());
        }
        let _ = super::BLIP_CACHE.set(cache.clone());
        fusion_images::infer::set_caption_runner(Box::new(super::caption_model));
        let img = DynamicImage::ImageRgb8(RgbImage::from_fn(640, 480, |_, y| {
            if y < 240 {
                Rgb([135, 206, 235])
            } else {
                Rgb([34, 139, 34])
            }
        }));
        let words = fusion_images::describe::describe(&img);
        let _ = std::fs::remove_dir_all(&cache);
        match words {
            Ok(w) => assert!(w.chars().next().is_some_and(char::is_uppercase), "{w}"),
            Err(e) => panic!("{}", e.message),
        }
    }
}

/// Florence-2 through this binary's runners, from a folder that already holds its files (`FUSION_FLORENCE_DIR`, the
/// same folder as `FUSION_DETECT_DIR` when both are set: the models folder is set once): a drawn red square is
/// captioned and found where it was drawn.
#[cfg(test)]
mod florence_model_tests {
    use fusion_images::image::{DynamicImage, Rgb, RgbImage};

    #[test]
    fn florence_captions_and_finds_a_drawn_red_square() {
        let Some(dir) = std::env::var_os("FUSION_FLORENCE_DIR") else {
            return;
        };
        fusion_ml::vision::set_models_dir(std::path::PathBuf::from(dir));
        fusion_images::infer::set_caption_runner(Box::new(super::caption_model));
        let mut img = RgbImage::from_pixel(640, 480, Rgb([245, 245, 245]));
        for y in 200..360 {
            for x in 360..560 {
                img.put_pixel(x, y, Rgb([220, 20, 20]));
            }
        }
        let img = DynamicImage::ImageRgb8(img);
        let words = fusion_images::florence::caption(&img, fusion_images::florence::Detail::Short);
        assert!(
            words
                .as_ref()
                .is_ok_and(|w| w.to_lowercase().contains("red")),
            "{words:?}"
        );
        let found = fusion_images::florence::find(&img, &["a red square".into()]);
        let Ok(found) = found else {
            panic!("{found:?}");
        };
        assert!(
            found
                .iter()
                .any(|o| (o.x - 360.0).abs() < 25.0 && (o.y - 200.0).abs() < 25.0),
            "{found:?}"
        );
    }
}

/// The picture models through this binary's runners, on a drawn picture, from a folder that already holds them
/// (`FUSION_DETECT_DIR`; CI doesn't download 190 MB for this): OWLv2 finds the red square where it was drawn.
#[cfg(test)]
mod picture_model_tests {
    use fusion_images::image::{DynamicImage, Rgb, RgbImage};

    #[test]
    fn owlv2_finds_a_drawn_red_square_yolox_runs_and_nothing_is_flagged() {
        let Some(dir) = std::env::var_os("FUSION_DETECT_DIR") else {
            return;
        };
        fusion_ml::vision::set_models_dir(std::path::PathBuf::from(dir));
        fusion_images::infer::set_runner(Box::new(super::picture_model));
        fusion_images::infer::set_prompted_runner(Box::new(super::prompted_model));
        fusion_images::infer::set_text_runner(Box::new(|id, texts| {
            fusion_ml::vision::embed_texts(id, texts).map_err(|e| e.0)
        }));
        let mut img = RgbImage::from_pixel(640, 480, Rgb([245, 245, 245]));
        for y in 200..360 {
            for x in 360..560 {
                img.put_pixel(x, y, Rgb([220, 20, 20]));
            }
        }
        let img = DynamicImage::ImageRgb8(img);
        let found = fusion_images::objects::find(
            &img,
            &["a red square".into(), "a dog".into()],
            fusion_images::objects::FIND_AT,
        )
        .unwrap();
        let best = found.first().unwrap();
        assert_eq!(best.label, "a red square", "{found:?}");
        let (cx, cy) = (best.x + best.width / 2.0, best.y + best.height / 2.0);
        assert!(
            (cx - 460.0).abs() < 40.0 && (cy - 280.0).abs() < 40.0,
            "{best:?}"
        );
        // nothing everyday on a plain picture
        let objects =
            fusion_images::objects::detect(&img, fusion_images::objects::DETECT_AT).unwrap();
        assert!(objects.iter().all(|o| o.score < 0.9), "{objects:?}");
        // and a red square is nothing to flag
        let m = fusion_images::moderate::moderate(&img).unwrap();
        assert!(
            m.flagged(fusion_images::moderate::FLAG_AT).is_empty(),
            "{m:?}"
        );
    }
}

#[cfg(test)]
mod grace_tests {
    use super::within_grace;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::sync::Notify;

    #[tokio::test]
    async fn a_server_that_never_finishes_stops_after_the_grace() {
        let stopping = Arc::new(Notify::new());
        stopping.notify_one();
        let never = std::future::pending::<std::io::Result<()>>();
        let ended = tokio::time::timeout(
            Duration::from_secs(5),
            within_grace(never, stopping, Duration::from_millis(50)),
        )
        .await;
        assert!(matches!(ended, Ok(Ok(()))));
    }

    #[tokio::test]
    async fn without_a_stop_it_waits_for_the_server() {
        let stopping = Arc::new(Notify::new());
        let never = std::future::pending::<std::io::Result<()>>();
        let ended = tokio::time::timeout(
            Duration::from_millis(200),
            within_grace(never, stopping, Duration::from_millis(10)),
        )
        .await;
        assert!(ended.is_err());
    }

    #[tokio::test]
    async fn a_server_that_ends_gives_its_own_result() {
        let stopping = Arc::new(Notify::new());
        let failed = async { Err(std::io::Error::other("bind")) };
        let ended = within_grace(failed, stopping, Duration::from_secs(60)).await;
        assert!(ended.is_err());
    }
}

/// The whole router builds: no two routes take the same method on the same path (axum panics at start when they do,
/// as `GET /api/events` did twice once). Ask's routes are in it when Ask starts on an empty home.
#[cfg(test)]
mod router_tests {
    #[test]
    fn every_route_is_taken_once() {
        let home = std::path::PathBuf::from(std::env::var_os("TMPDIR").unwrap_or_default())
            .join(format!("router-test-{}", std::process::id()));
        assert!(std::fs::create_dir_all(&home).is_ok());
        let mut env = fusion_config::Env::default();
        env.set("FUSION_HOME", &home.to_string_lossy());
        env.set("PYTTS_HOME", &home.to_string_lossy());
        // axum panics here, failing the test, when two routes overlap
        let app = super::app_routes(
            super::ask_routes(&env, "127.0.0.1"),
            &env,
            "127.0.0.1",
            None,
            None,
            None,
            super::phones::state(&env, "127.0.0.1", 0, None),
        );
        let _ = std::fs::remove_dir_all(&home);
        assert!(app.has_routes());
    }
}
