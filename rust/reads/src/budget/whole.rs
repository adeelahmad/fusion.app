//! One limit for all of it (ADR-188): the most Fusion may take on this computer, everything counted, which the limit
//! on its own files (`local_gb`) leaves out: the databases, the search indexes, the models, the copies kept before
//! updates, the backups' own cache, email, programs it fetched.
//!
//! `total_gb` in `<home>/storage.json`; 0 or missing: no limit. Near it, room is made from what can be had again:
//! working copies first (they're made or fetched again when needed), then as [`super::make_room`] does for the rest.
//! Nothing of the person's is ever deleted to make room: when that isn't enough, Fusion stops taking in new things and
//! says what takes the most.

use super::*;

/// One line of what uses what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub name: &'static str,
    pub label: &'static str,
    pub bytes: u64,
}

/// Every group, in the order the page has them when they're the same size.
const GROUPS: [(&str, &str); 13] = [
    ("recordings", "Recordings and files Fusion keeps"),
    ("mail", "Email"),
    ("databases", "Databases"),
    ("search", "Search by meaning"),
    ("models", "AI models"),
    ("made", "Files made from yours"),
    ("teach", "Datasets and fine-tuning"),
    ("mirror", "Fetched from your stores"),
    ("updates", "Copies kept before updates"),
    ("backup", "Backups' working copies"),
    ("programs", "Programs Fusion fetched"),
    ("cache", "Other working copies"),
    ("other", "Settings and everything else"),
];

/// Working copies that are made or fetched again when they're needed, below the cache folder.
const AGAIN: [&str; 4] = ["web", "offsite", "backup/try", "backup/repositories"];
/// A working copy used this recently stays.
pub(super) const AGAIN_AGE: Duration = Duration::from_secs(3600);

/// The group of a file at `rel` below the home.
fn group_of(rel: &Path) -> &'static str {
    let mut parts = rel.components().map(|c| c.as_os_str().to_string_lossy());
    let first = parts.next().unwrap_or_default().to_string();
    let second = parts.next().map(|x| x.to_string());
    match (first.as_str(), second.as_deref()) {
        ("cache", Some(x)) => cache_group(x),
        ("models" | "audiosep", Some(_)) => "models",
        ("derived" | "made" | "shared" | "exports" | "sent", Some(_)) => "made",
        ("datasets" | "tune" | "evals", Some(_)) => "teach",
        ("mail", Some(_)) => "mail",
        ("lancedb", Some(_)) => "search",
        ("remote_cache" | "vfs-cache", Some(_)) => "mirror",
        ("before-updates", Some(_)) => "updates",
        ("archive-staging", Some(_)) => "backup",
        (
            "runtimes" | "tools" | "python" | "whisper.cpp" | "node-builds" | "webapp" | "web"
            | "refine" | "sandbox-check" | "functions" | "plugins",
            Some(_),
        ) => "programs",
        (
            "inbox" | "added" | "data" | "capture" | "recordings" | "imports" | "vault" | "in",
            Some(_),
        ) => "recordings",
        (f, None) if [".db", ".db-wal", ".db-shm"].iter().any(|e| f.ends_with(e)) => "databases",
        _ => "other",
    }
}

/// The group of what's in the cache folder by the name of its first folder: the models are most of it.
fn cache_group(first: &str) -> &'static str {
    match first {
        "backup" | "offsite" => "backup",
        "web" | "flows" | "tracks" | "python-run" => "cache",
        _ => "models",
    }
}

pub(super) fn cache_dir(c: &ST::Ctx) -> PathBuf {
    match c.env.non_empty("PYTTS_CACHE") {
        Some(d) => PathBuf::from(fusion_config::path::expanduser(d, c.env)),
        None => c.home.join("cache"),
    }
}

/// Bytes by group, walked now. What's kept outside the home (the cache, the mirror, the inbox, the catalogue, when the
/// settings put them elsewhere) counts too; a link's target doesn't, as it's the person's own.
fn walk_all(c: &ST::Ctx) -> Vec<Group> {
    let mut by: HashMap<&'static str, u64> = HashMap::new();
    let mut add = |g: &'static str, n: u64| *by.entry(g).or_default() += n;
    for f in files(c.home) {
        let g = f.path.strip_prefix(c.home).map_or("other", group_of);
        add(g, f.size);
    }
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let mut counted = vec![real(c.home)];
    let cache = cache_dir(c);
    if !counted.iter().any(|x| real(&cache).starts_with(x)) {
        for f in files(&cache) {
            let g = f
                .path
                .strip_prefix(&cache)
                .ok()
                .and_then(|r| r.components().next())
                .map_or("cache", |x| cache_group(&x.as_os_str().to_string_lossy()));
            add(g, f.size);
        }
        counted.push(real(&cache));
    }
    for p in parts(c) {
        let d = real(&p.dir);
        if counted.iter().any(|x| d.starts_with(x)) {
            continue;
        }
        let g = match p.name {
            "mirror" | "stream" => "mirror",
            "derived" | "made" => "made",
            "inbox" => "recordings",
            _ => "teach",
        };
        add(g, files(&p.dir).iter().map(|f| f.size).sum());
        counted.push(d);
    }
    let db = PathBuf::from(fusion_config::path::expanduser(
        &c.cfg.get("db").to_str(),
        c.env,
    ));
    if !counted.iter().any(|x| real(&db).starts_with(x)) {
        add("databases", std::fs::metadata(&db).map_or(0, |m| m.len()));
    }
    GROUPS
        .iter()
        .map(|&(name, label)| Group {
            name,
            label,
            bytes: by.get(name).copied().unwrap_or(0),
        })
        .collect()
}

/// Everything is walked at most this often, and more often close to the limit.
const FAR: Duration = Duration::from_secs(300);
const CLOSE: Duration = Duration::from_secs(30);

/// When it was added up, for which home, and what there was.
type Known = Option<(Instant, PathBuf, Vec<Group>)>;

static WHOLE: LazyLock<Mutex<Known>> = LazyLock::new(|| Mutex::new(None));

/// Forget what was walked (after files were dropped or fetched).
pub fn forget() {
    if let Ok(mut g) = WHOLE.lock() {
        *g = None;
    }
}

/// Bytes by group.
pub fn groups(c: &ST::Ctx) -> Vec<Group> {
    let limit = load(c.home).total();
    if let Ok(g) = WHOLE.lock()
        && let Some((at, home, v)) = g.as_ref()
        && home == c.home
    {
        let used: u64 = v.iter().map(|x| x.bytes).sum();
        let close = limit.is_some_and(|l| used >= l - l / 10);
        if at.elapsed() < if close { CLOSE } else { FAR } {
            return v.clone();
        }
    }
    let v = walk_all(c);
    if let Ok(mut g) = WHOLE.lock() {
        *g = Some((Instant::now(), c.home.to_path_buf(), v.clone()));
    }
    v
}

/// All of it, in bytes.
pub fn used(c: &ST::Ctx) -> u64 {
    groups(c).iter().map(|g| g.bytes).sum()
}

/// Working copies dropped, least recently used first, until `over` bytes are freed: how many files, and their bytes.
pub(super) fn drop_working_copies(c: &ST::Ctx, over: u64) -> (u64, u64) {
    let cache = cache_dir(c);
    let now = SystemTime::now();
    let (mut n, mut freed) = (0, 0);
    for dir in AGAIN {
        let mut fs: Vec<File> = files(&cache.join(dir))
            .into_iter()
            .filter(|f| now.duration_since(f.used).is_ok_and(|a| a >= AGAIN_AGE))
            .collect();
        fs.sort_by_key(|f| f.used);
        for f in fs {
            if freed >= over {
                return (n, freed);
            }
            if std::fs::remove_file(&f.path).is_ok() {
                n += 1;
                freed += f.size;
            }
        }
    }
    (n, freed)
}

/// `850 MB`, `12.1 GB`.
fn amount(n: u64) -> String {
    if (n as f64) < GB {
        format!("{} MB", n.div_ceil(1 << 20))
    } else {
        gb(n)
    }
}

/// What takes the most, for a message: `AI models 12.1 GB, Email 8.0 GB and Databases 2.2 GB`.
fn most(gs: &[Group]) -> String {
    let mut gs: Vec<&Group> = gs.iter().filter(|g| g.bytes > 0).collect();
    gs.sort_by_key(|g| std::cmp::Reverse(g.bytes));
    let said: Vec<String> = gs
        .iter()
        .take(3)
        .map(|g| format!("{} {}", g.label, amount(g.bytes)))
        .collect();
    match said.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        Some((last, _)) => last.clone(),
        None => "nothing yet".to_string(),
    }
}

/// The error when everything together is over its limit and no more room can be made.
pub(super) fn full(c: &ST::Ctx, used: u64, limit: u64, need: u64, why: &str) -> PyError {
    PyError::new(
        "StorageFull",
        format!(
            "Fusion has reached the limit you set: {} used of {}{}. It has stopped taking in new things; nothing of \
             yours was deleted. {why}The most is taken by {}. Raise the limit or see what can go under \
             Settings › Storage.",
            amount(used),
            amount(limit),
            if need > 0 {
                format!(", and {} more is needed", amount(need))
            } else {
                String::new()
            },
            most(&groups(c)),
        ),
    )
}

/// `GET /api/storage/local`'s `total`: the limit, what's used, and by what (biggest first).
pub(super) fn to_py(c: &ST::Ctx) -> Py {
    let l = load(c.home);
    let mut gs = groups(c);
    let used: u64 = gs.iter().map(|g| g.bytes).sum();
    gs.retain(|g| g.bytes > 0);
    gs.sort_by_key(|g| std::cmp::Reverse(g.bytes));
    dict([
        ("total_gb", float(l.total_gb)),
        ("limit", l.total().map_or(Py::None, |b| int(b as i64))),
        ("used", int(used as i64)),
        ("full", Py::Bool(l.total().is_some_and(|b| used >= b))),
        (
            "groups",
            Py::List(
                gs.iter()
                    .map(|g| {
                        dict([
                            ("name", s(g.name)),
                            ("label", s(g.label)),
                            ("bytes", int(g.bytes as i64)),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}
