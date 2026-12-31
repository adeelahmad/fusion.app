//! Ask's own model (ADR-183): Fusion's small chat model taught to turn a request into calls, on this computer.
//!
//! A taught one is a folder, `<home>/tune/ask/<name>/`, in the open PEFT layout, with `made.json` beside it: what it
//! was taught on, and which wording of the question it learned ([`calls::WORDING`]). `using.json` says which one Ask
//! uses; without it Ask uses the one that comes with Fusion ([`INSIDE`]). One that learned another wording, or another
//! base than the model Ask runs, isn't used: then Ask asks its model the way it did before any was taught.
//!
//! It learns from practice requests made from the actions themselves ([`fusion_calls::practice`]), and from the
//! requests a person picks out of their own Ask conversations: rows of the dataset `ask-requests`, each a request and
//! the calls it came to. The learning loop (ADR-184) says when; [`Asks`] is its teacher.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use fusion_ask::calls;
use fusion_ask::service::Did as Run;
use fusion_calls::held_out::{self, Case, Did, Want};
use fusion_calls::{before, meaning, near, practice};
use fusion_candle::chat::{self, Own};
use fusion_candle::teach::{self, Example, Place, Plan, STOPPED, Step};
use fusion_catalogue::Store;
use fusion_config::PyError;
use fusion_datasets::rows::Row;
use fusion_datasets::{edit, store as datasets};
use fusion_tune::learn::teacher::{Job, Taught, Teacher};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::dictionary::now;
use crate::local_ai::{self, Kept};

/// What a taught one's name starts with wherever a model is named.
const PREFIX: &str = "ask/";
/// The one that comes with Fusion: what the 1.5B model was taught on 531 practice requests (`fusion_calls::practice`,
/// nobody's own words), its weights at half precision. A change of [`calls::WORDING`] or of the base needs a new one.
const INSIDE: &str = "fusion";
const INSIDE_WORDING: u32 = 1;
static INSIDE_FILES: (&[u8], &[u8]) = (
    include_bytes!("../assets/ask/adapter_config.json"),
    include_bytes!("../assets/ask/adapter_model.safetensors"),
);
/// What the larger model is called where Ask's model is picked.
pub const LARGER: &str = "Fusion's larger model (2.5 GB)";
/// The dataset of what a person picked.
const DATASET: &str = "ask-requests";
const KIND: &str = "tool_call";
/// How many requests one training reads: as many as [`teach::MOST_TOKENS`] has room for. A person's own are among
/// them three times, and take at most half.
const REQUESTS: usize = 800;
const TIMES: usize = 3;
/// Practice requests held aside to tell which round is best, and held-out ones a taught model is judged by.
const TO_CHECK: usize = 60;
const TO_JUDGE: usize = 48;
/// The most of a person's requests listed to pick from.
const MOST_LISTED: usize = 200;
const REPLY: usize = 200;
const WAIT: Duration = Duration::from_secs(15 * 60);
const MIB: u64 = fusion_memory::MIB;
/// The memory a computer needs for the larger model to be offered (it holds 3 GB; teaching it
/// takes 13, which [`teach::room`] works out).
const FOR_LARGER: u64 = 11 * 1024 * MIB;

static HOME: OnceLock<PathBuf> = OnceLock::new();

/// What a taught model was made from.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Made {
    at: i64,
    base: String,
    wording: u32,
    /// Requests it learned from, and how many of them were the person's.
    examples: usize,
    own: usize,
    version: Option<i64>,
    /// The examples it is being taught, so a training is only carried on with the same ones.
    of: String,
    done: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Using {
    name: String,
}

fn root(home: &Path) -> PathBuf {
    home.join("tune").join("ask")
}

/// Where the model that compares meanings is kept.
fn cache(home: &Path) -> PathBuf {
    home.join("models").join("fastembed")
}

/// A name is a folder's: letters, digits and dashes.
fn folder(home: &Path, name: &str) -> Option<PathBuf> {
    let ok = !name.is_empty()
        && name.len() <= 48
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    ok.then(|| root(home).join(name))
}

fn read<T: serde::de::DeserializeOwned>(p: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(p).ok()?).ok()
}

fn write(p: &Path, v: &impl Serialize) -> fusion_config::Result<()> {
    let b = serde_json::to_vec_pretty(v).map_err(|e| wrong(e.to_string()))?;
    fusion_tune::adapter::write_atomic(p, &b)
}

fn wrong(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m.into())
}

fn made(home: &Path, name: &str) -> Option<Made> {
    read(&folder(home, name)?.join("made.json"))
}

/// A taught model that's whole, and learned to be asked the way Ask asks now.
fn usable(home: &Path, name: &str) -> Option<Made> {
    made(home, name).filter(|m| m.done && m.wording == calls::WORDING)
}

fn using(home: &Path) -> Option<String> {
    read::<Using>(&root(home).join("using.json"))
        .map(|u| u.name)
        .filter(|n| usable(home, n).is_some())
}

pub fn start(home: PathBuf) {
    let _ = HOME.set(home);
    let taught = std::sync::Arc::new(Asks);
    if let Err(e) = fusion_tune::learn::teacher::set(fusion_tune::learn::Loop::Ask, Some(taught)) {
        eprintln!("fusion: Ask's own model can't learn: {}", e.message);
    }
}

/// The larger model as an endpoint in Ask, on a computer with room for it: its id, its title and its name.
pub fn larger() -> Option<(String, String, String)> {
    (fusion_memory::total_memory() >= FOR_LARGER).then(|| {
        (
            chat::MODEL_4B.to_string(),
            LARGER.to_string(),
            chat::MODEL_4B.to_string(),
        )
    })
}

/// Where a taught one's weights are, by the name it's asked for under. None: not a name of ours.
pub fn weights(name: &str) -> Option<Result<Kept, String>> {
    let id = name.strip_prefix(PREFIX)?;
    if id == INSIDE {
        return Some(Ok(Kept::Inside(INSIDE_FILES)));
    }
    let home = HOME.get()?;
    Some(
        usable(home, id)
            .and_then(|_| folder(home, id))
            .map(Kept::Folder)
            .ok_or_else(|| format!("The model for Chats, {id}, isn't there any more.")),
    )
}

/// The model a taught one was taught on. None: not a name of ours.
pub fn taught_on(name: &str) -> Option<&'static Own> {
    let id = name.strip_prefix(PREFIX)?;
    if id == INSIDE {
        return Some(Own::named(chat::MODEL));
    }
    let m = made(HOME.get()?, id)?;
    Some(Own::of_base(&m.base))
}

/// The one that comes with Fusion, for `model` (its name, or empty for Fusion's own). None: it was taught on another.
fn inside(model: &str) -> Option<String> {
    let fits =
        Own::named(model).name == Own::named(chat::MODEL).name && INSIDE_WORDING == calls::WORDING;
    fits.then(|| format!("{PREFIX}{INSIDE}"))
}

/// The taught one Ask uses with `model`: the person's, else the one that comes with Fusion.
fn with(home: &Path, model: &str) -> Option<String> {
    if model == fusion_ml::gemma4::MODEL {
        return None; // (not one of those that are taught, though Fusion runs it)
    }
    using(home)
        .filter(|n| made(home, n).is_some_and(|m| m.base == Own::named(model).base))
        .map(|n| format!("{PREFIX}{n}"))
        .or_else(|| inside(model))
}

/// Whether the person has Ask do things the way it did before its model was taught (Settings › Ask).
fn turned_off(home: &Path) -> bool {
    let files = fusion_ask::settings::Files {
        home: home.to_path_buf(),
    };
    files.load().0.models.untaught
}

/// What `model` makes of a request when it was taught Ask's calls; None: it wasn't.
pub fn asked(model: &str, days: &str, request: &str) -> Option<(Did, Vec<Value>)> {
    let home = HOME.get()?;
    let name = with(home, model).filter(|_| !turned_off(home))?;
    let shown = near::actions(&cache(home), &[request.to_string()], true).pop()?;
    let specs: Vec<Value> = shown.iter().map(|a| a.spec()).collect();
    match local_ai::reply_as(&name, &calls::ask(&specs, days, request), REPLY, WAIT) {
        Ok(reply) => Some((held_out::done(&reply, &specs, request), specs)),
        Err(e) => {
            // (the request is still answered, the way it was before)
            eprintln!("fusion: Ask's own model: {e}");
            None
        }
    }
}

// ---------------------------------------------------------------------------------------------- a person's requests

/// Whether what this model wrote may teach another one: its provider's terms allow it, or it runs on the person's own
/// computers.
fn may_teach(provider: &str, base_url: &str) -> bool {
    use fusion_tune::learn::terms::{Says, Teaches, of};
    provider == fusion_reads::llm::BUILTIN
        || matches!(
            of(provider, base_url, Teaches::Writing).says,
            Says::Own | Says::Allowed
        )
}

/// What a past question came to, as calls to learn: the steps that changed something, else what it looked up. None:
/// nothing the small model could have known from the request alone.
fn lesson(r: &Run) -> Option<Vec<(String, Value)>> {
    use fusion_actions::Risk;
    let mut all: Vec<(String, Value, bool)> = Vec::new();
    for (name, args) in &r.calls {
        let (name, args) = crate::assistant::meant(name, args);
        let Some(a) = fusion_actions::action(name).filter(|a| !a.takes_reading()) else {
            continue;
        };
        let args = args.as_object().cloned().unwrap_or_default();
        let whole = r.calls.len() == 1;
        let said = fusion_ask::doing::checked(&a.spec(), args, &r.asked, whole);
        let changes = a.risk != Risk::Read;
        match said {
            Ok(args) => all.push((name.to_string(), args, changes)),
            // (it did it with something it had read first)
            Err(_) if changes => return None,
            Err(_) => {}
        }
    }
    let changed = all.iter().any(|c| c.2);
    let mut out: Vec<(String, Value)> = Vec::new();
    for (name, args, changes) in all {
        if changes == changed && !out.contains(&(name.clone(), args.clone())) {
            out.push((name, args));
        }
    }
    (!out.is_empty() && out.len() <= 4).then_some(out)
}

/// The kept rows of the newest version: a draft's too.
fn kept(st: &Store, version: Option<i64>) -> fusion_config::Result<Vec<Value>> {
    let Some(d) = datasets::find(st, DATASET)? else {
        return Ok(Vec::new());
    };
    let v = match version {
        Some(n) => datasets::version(st, d.id, n)?,
        None => datasets::versions(st, d.id)?.into_iter().next(),
    };
    match v {
        Some(v) => datasets::members(st, v.id, Some(datasets::KEPT), None, 0, 100_000),
        None => Ok(Vec::new()),
    }
}

/// A row the person picked, not another way to ask it that a model wrote.
fn picked(row: &Value) -> bool {
    row["data"]["way_of"].is_null()
}

/// The person's past requests that could teach Ask's model, newest first.
pub fn requests(st: &Store, runs: &[Run]) -> Result<Value, String> {
    let have: Vec<String> = kept(st, None)
        .map_err(|e| e.message)?
        .iter()
        .filter_map(|r| r["data"]["run"].as_str().map(str::to_string))
        .collect();
    let (mut list, mut others) = (Vec::new(), 0);
    for r in runs {
        if !may_teach(&r.provider, &r.base_url) {
            others += 1;
            continue;
        }
        let Some(calls) = lesson(r) else { continue };
        if list.len() >= MOST_LISTED {
            break;
        }
        let calls: Vec<Value> = calls
            .iter()
            .map(|(name, args)| {
                let about = fusion_actions::action(name).map(fusion_actions::Action::short);
                json!({"name": name, "about": about, "args": args})
            })
            .collect();
        list.push(
            json!({"run": r.run, "asked": r.asked, "at": r.at, "calls": calls,
                         "picked": have.contains(&r.run)}),
        );
    }
    Ok(json!({"requests": list, "others": others, "picked": have.len(), "dataset": DATASET}))
}

/// These of the person's past requests put in the dataset: how many are new to it.
pub fn pick(st: &Store, runs: &[Run], ids: &[String]) -> Result<Value, String> {
    let have: Vec<String> = kept(st, None)
        .map_err(|e| e.message)?
        .iter()
        .filter_map(|r| r["data"]["run"].as_str().map(str::to_string))
        .collect();
    let rows: Vec<(Row, Option<String>)> = runs
        .iter()
        .filter(|r| ids.contains(&r.run) && !have.contains(&r.run))
        .filter(|r| may_teach(&r.provider, &r.base_url))
        .filter_map(|r| {
            let mut row = Row::new(KIND, r.asked.trim().to_string(), calls::write(&lesson(r)?));
            row.data = json!({"run": r.run, "days": crate::assistant::days_from(r.at)});
            Some((row, None))
        })
        .collect();
    if rows.is_empty() {
        return Err("Pick at least one request that isn't there yet.".into());
    }
    let n = rows.len();
    let d = dataset(st).map_err(|e| e.message)?;
    edit::add(st, &d, rows, "ask", None, datasets::KEPT).map_err(|e| e.message)?;
    Ok(json!({"added": n, "dataset": DATASET}))
}

fn dataset(st: &Store) -> fusion_config::Result<datasets::Dataset> {
    match datasets::find(st, DATASET)? {
        Some(d) => Ok(d),
        None => datasets::create(
            st,
            DATASET,
            "Requests in Chats",
            Some(
                "Requests you picked from your own chats, each with what the AI should do. Fusion's own model learns from them on this computer.",
            ),
            Some("tool_call"),
            None,
        ),
    }
}

/// A row as a request with its calls. None: its answer isn't calls Fusion knows (someone edited it, or an action was
/// renamed).
fn request(row: &Value) -> Option<practice::Request> {
    let asked = row["input"].as_str()?.trim();
    let said = row["output"].as_str()?.trim();
    let specs: Vec<Value> = said
        .lines()
        .filter_map(|l| fusion_actions::action(l.split([' ', '{']).next()?))
        .map(fusion_actions::Action::spec)
        .collect();
    let calls: Vec<(String, Value)> = match calls::read(said, &specs) {
        calls::Reply::Calls(c) => c.into_iter().map(|(n, a)| (n, Value::Object(a))).collect(),
        calls::Reply::None if said == "none" => Vec::new(),
        calls::Reply::None => return None,
    };
    (!asked.is_empty()).then(|| practice::Request {
        asked: asked.to_string(),
        days: row["data"]["days"]
            .as_str()
            .unwrap_or(held_out::DAYS)
            .to_string(),
        calls,
    })
}

/// A request as something to judge by.
fn case(r: &practice::Request) -> Case {
    Case {
        asked: r.asked.clone(),
        want: r
            .calls
            .iter()
            .map(|(n, a)| Want {
                actions: vec![n.clone()],
                parts: a.as_object().cloned().unwrap_or_default(),
            })
            .collect(),
    }
}

/// At most `most` of these, spread evenly.
pub fn spread<T>(of: Vec<T>, most: usize) -> Vec<T> {
    let n = of.len();
    if n <= most {
        return of;
    }
    of.into_iter()
        .enumerate()
        .filter(|(i, _)| i * most / n != (i + 1) * most / n)
        .map(|x| x.1)
        .collect()
}

// ---------------------------------------------------------------------------------------------- the teacher

/// The teacher of Ask's loop.
struct Asks;

/// The model Ask uses, when it's one of Fusion's own: that one is taught.
pub fn asks_with(home: &Path) -> &'static Own {
    let files = fusion_ask::settings::Files {
        home: home.to_path_buf(),
    };
    let picked = files.load().0.models.default.map(|d| d.model);
    Own::named(picked.as_deref().unwrap_or_default())
}

fn in_split(rows: &[Value], split: &str) -> Vec<practice::Request> {
    rows.iter()
        .filter(|r| r["split"] == split)
        .filter_map(request)
        .collect()
}

/// What a version teaches: examples, those that tell which round is best, and how many are the person's.
fn lessons(home: &Path, rows: &[Value]) -> Option<(Vec<Example>, Vec<Example>, usize)> {
    let cache = cache(home);
    let own = in_split(rows, "train");
    let mine = own.len();
    let own = spread(own, REQUESTS / 2 / TIMES);
    let mut all = practice::requests(1, REQUESTS - own.len() * TIMES);
    for _ in 0..TIMES {
        all.extend(own.iter().cloned());
    }
    let mut check = practice::requests(2, TO_CHECK * 3);
    check.retain(|r| !all.iter().any(|a| a.asked == r.asked));
    check.truncate(TO_CHECK);
    check.extend(in_split(rows, "validation"));
    // (without the model that compares meanings it would learn from other lists than it's asked with)
    meaning::near(&cache, &["a request".to_string()], true)?;
    let examples = |of: &[practice::Request]| -> Vec<Example> {
        practice::examples(&cache, of, true, 1)
            .iter()
            .filter_map(|e| Example::of(e["messages"].as_array()?))
            .collect()
    };
    Some((examples(&all), examples(&check), mine))
}

pub fn digest(of: &[Example]) -> String {
    let mut h = Sha256::new();
    for e in of {
        h.update(e.prompt.as_bytes());
        h.update([0]);
        h.update(e.answer.as_bytes());
        h.update([0]);
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

const NO_MEANING: &str = "The model that compares meanings couldn't be downloaded. Check the internet connection, and Fusion tries again.";

impl Teacher for Asks {
    fn dataset(&self) -> &'static str {
        DATASET
    }

    fn corrections(&self, st: &Store, _: &Path) -> fusion_config::Result<i64> {
        Ok(kept(st, None)?.iter().filter(|r| picked(r)).count() as i64)
    }

    fn ready(&self, _: &Store, home: &Path) -> Option<String> {
        let own = asks_with(home);
        (!local_ai::is_here(own)).then(|| {
            "Fusion's own model isn't on this computer yet. Ask a question with it once, and it's downloaded.".into()
        })
    }

    /// Other ways to ask what the person picked, written by the AI in Settings › AI when its terms allow that, else
    /// by Fusion's own model. One that no longer says everything the calls need is left out.
    fn gather(
        &self,
        st: &Store,
        _: &Path,
        stop: &dyn Fn() -> bool,
    ) -> fusion_config::Result<usize> {
        let rows = kept(st, None)?;
        let done: Vec<&str> = rows
            .iter()
            .filter_map(|r| r["data"]["way_of"].as_str())
            .collect();
        let mut new = Vec::new();
        for r in &rows {
            // (what it's judged by stays the person's own words)
            let id = r["data"]["run"].as_str().unwrap_or_default();
            if !picked(r) || r["split"] != "train" || id.is_empty() || done.contains(&id) {
                continue;
            }
            if stop() {
                break;
            }
            let Some(q) = request(r) else { continue };
            let Ok(ways) = crate::mine::ways_to_ask(&crate::added::api(), &q.asked, may_teach)
            else {
                break;
            };
            for w in ways {
                if means_the_same(&w, &q) {
                    let mut row =
                        Row::new(KIND, w, r["output"].as_str().unwrap_or_default().into());
                    row.data = json!({"way_of": id, "days": q.days});
                    new.push((row, Some("train".to_string())));
                }
            }
        }
        let n = new.len();
        if n > 0 {
            edit::add(st, &dataset(st)?, new, "other_ways", None, datasets::KEPT)?;
        }
        Ok(n)
    }

    fn train(&self, st: &Store, home: &Path, job: &Job) -> fusion_config::Result<Taught> {
        if let Some(name) = &job.going_on
            && usable(home, name).is_some()
        {
            return Ok(Taught::Done(name.clone()));
        }
        let going_on = job
            .going_on
            .as_deref()
            .and_then(|n| Some((n.to_string(), made(home, n)?)));
        let own = match &going_on {
            Some((_, m)) => Own::of_base(&m.base),
            None => asks_with(home),
        };
        let (examples, check, mine) =
            lessons(home, &kept(st, job.version)?).ok_or_else(|| wrong(NO_MEANING))?;
        let of = digest(&examples);
        let name = going_on
            .as_ref()
            .map_or_else(|| format!("a{}", now()), |g| g.0.clone());
        let dir = folder(home, &name).ok_or_else(|| wrong(format!("{name} isn't a name")))?;
        let at = dir.join("learning");
        // (another version of Fusion has other actions, so other examples: it starts over)
        let mut place = going_on
            .filter(|g| g.1.of == of)
            .and_then(|_| Place::load(&at));
        let mut m = Made {
            at: now(),
            base: own.base.into(),
            wording: calls::WORDING,
            examples: examples.len(),
            own: mine,
            version: job.version,
            of,
            done: false,
        };
        std::fs::create_dir_all(&dir).map_err(|e| wrong(format!("{}: {e}", dir.display())))?;
        write(&dir.join("made.json"), &m)?;
        let mut far = String::from("reading the requests");
        match taught(
            own,
            ("Teaching the model for Chats", teach::LONGEST),
            &examples,
            &check,
            &mut place,
            job,
            &mut far,
        )? {
            Some(lora) => {
                lora.save(&dir).map_err(|e| wrong(e.0))?;
                (m.at, m.done) = (now(), true);
                write(&dir.join("made.json"), &m)?;
                if at.is_dir() {
                    std::fs::remove_dir_all(&at)
                        .map_err(|e| wrong(format!("{}: {e}", at.display())))?;
                }
                Ok(Taught::Done(name))
            }
            None => {
                if let Some(p) = &place {
                    p.save(&at).map_err(|e| wrong(e.0))?;
                }
                Ok(Taught::Paused { name, note: far })
            }
        }
    }

    fn score(
        &self,
        st: &Store,
        home: &Path,
        name: Option<&str>,
        version: Option<i64>,
        stop: &dyn Fn() -> bool,
    ) -> fusion_config::Result<Vec<f64>> {
        // the person's own that were held out, and some of those Fusion keeps apart
        let mut all: Vec<(Case, String)> = in_split(&kept(st, version)?, "test")
            .iter()
            .map(|r| (case(r), r.days.clone()))
            .collect();
        all.extend(
            spread(held_out::cases(), TO_JUDGE)
                .into_iter()
                .map(|c| (c, held_out::DAYS.to_string())),
        );
        let asked: Vec<String> = all.iter().map(|c| c.0.asked.clone()).collect();
        let cache = cache(home);
        let vectors = meaning::near(&cache, &asked, true).ok_or_else(|| wrong(NO_MEANING))?;
        let shown = near::actions(&cache, &asked, true);
        // (as it is, Ask has the one that comes with Fusion, where there's one for its model)
        let own = asks_with(home).name;
        let learned = match name {
            Some(n) => Some(format!("{PREFIX}{n}")),
            None => inside(own),
        };
        let model = learned.clone().unwrap_or_else(|| own.to_string());
        let mut say = |t: &[Value], most: usize| local_ai::reply_as(&model, t, most, WAIT);
        let mut out = Vec::new();
        for (((c, days), v), s) in all.iter().zip(&vectors).zip(&shown) {
            if stop() {
                break;
            }
            let did = if learned.is_some() {
                let specs: Vec<Value> = s.iter().map(|a| a.spec()).collect();
                let reply = say(&calls::ask(&specs, days, &c.asked), REPLY).map_err(wrong)?;
                held_out::done(&reply, &specs, &c.asked)
            } else {
                before::done(&mut say, v, days, &c.asked).map_err(wrong)?
            };
            out.push(f64::from(u8::from(held_out::mark(c, &did).right)));
        }
        Ok(out)
    }

    fn in_use(&self, home: &Path) -> Option<String> {
        using(home)
    }

    fn switch(&self, _: &Store, home: &Path, name: Option<&str>) -> fusion_config::Result<()> {
        if let Some(n) = name
            && usable(home, n).is_none()
        {
            return Err(wrong(format!(
                "The model for Chats, {n}, isn't there any more, or an update of Fusion asks it another way. Press Run now to teach a new one."
            )));
        }
        let name = name.unwrap_or_default().to_string();
        std::fs::create_dir_all(root(home)).map_err(|e| wrong(e.to_string()))?;
        write(&root(home).join("using.json"), &Using { name })
    }
}

/// Another way to ask a request still says everything its calls need.
fn means_the_same(way: &str, r: &practice::Request) -> bool {
    if way == r.asked {
        return false;
    }
    let specs: Vec<Value> = r
        .calls
        .iter()
        .filter_map(|c| fusion_actions::action(&c.0))
        .map(fusion_actions::Action::spec)
        .collect();
    let said = |asked: &str| held_out::done(&calls::write(&r.calls), &specs, asked);
    said(way) == said(&r.asked)
}

/// How long the `left` steps take when `done` of them took `took`: ", about 2 hours left at most" (it ends sooner when
/// more steps don't make it better). Nothing before there's enough to go by.
fn time_left(done: usize, took: Duration, left: usize) -> String {
    if done < 5 {
        return String::new();
    }
    let minutes = took.as_secs_f64() / done as f64 * left as f64 / 60.0;
    match minutes.ceil() as u64 {
        0..=1 => ", about a minute left at most".into(),
        m @ 2..=89 => format!(", about {m} minutes left at most"),
        m => format!(", about {} hours left at most", (m + 30) / 60),
    }
}

/// The teaching itself, for `what`: what it's called in the memory list, and the most tokens of one example. None: told to stop by `job` (`place` has where it was, once it was learning).
pub fn taught(
    own: &Own,
    what: (&str, usize),
    examples: &[Example],
    check: &[Example],
    place: &mut Option<Place>,
    job: &Job,
    far: &mut String,
) -> fusion_config::Result<Option<fusion_candle::qwen::Lora>> {
    let (weights, tokenizer) = local_ai::files_of(own).map_err(wrong)?;
    // (the faster way only where it leaves the rest of the computer enough)
    let room = |light: bool| {
        teach::room(&weights, teach::MOST_TOKENS, light)
            .map(|r| {
                r + if what.1 > teach::LONGEST {
                    1536 * MIB
                } else {
                    0
                }
            })
            .map_err(|e| wrong(e.to_string()))
    };
    let light = room(false)? > fusion_memory::total_memory() / 10 * 6;
    let room = room(light)?;
    let plan = Plan {
        light,
        longest: what.1,
        ..Plan::of(examples.len())
    };
    let mut since = None;
    let mut step = |s: Step| {
        match s {
            Step::Reading(i, n) => {
                *far = format!("read {i} of {n} examples");
                (job.far)(far);
            }
            Step::Learning { done, of, .. } => {
                *far = format!("{done} of {of} steps");
                let (first, at) = *since.get_or_insert_with(|| (done, Instant::now()));
                let left = time_left(done - first, at.elapsed(), of.saturating_sub(done));
                (job.far)(&format!("{far}{left}"));
            }
            Step::Checked { .. } => {}
        }
        !(job.stop)()
    };
    let mut on_cpu = false;
    loop {
        local_ai::unload();
        let _room = fusion_memory::admit(what.0, room, WAIT).map_err(|e| wrong(e.to_string()))?;
        let device = if on_cpu {
            fusion_candle::Device::Cpu
        } else {
            fusion_candle::pick_device("auto", true)
        };
        let made = teach::teach_from(
            place, &weights, &tokenizer, &device, examples, check, &plan, &mut step,
        );
        match made {
            Ok(t) => return Ok(Some(t.lora)),
            Err(e) if e.0 == STOPPED => return Ok(None),
            Err(e) if !device.is_cpu() => {
                eprintln!(
                    "fusion: teaching on the graphics chip failed ({}), so the processor takes over",
                    e.0
                );
                on_cpu = true;
            }
            Err(e) => return Err(wrong(e.0)),
        }
    }
}

#[cfg(test)]
mod tests;
