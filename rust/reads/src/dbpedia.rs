//! DBpedia for the knowledge graph (dbpedia.py): what a name is (a person, a place, an
//! organisation...), its DBpedia resource, Wikidata id and its names in other scripts. Lookup (a
//! name alone), Spotlight (a text) and SPARQL; one request at a time with a gap between them, tried
//! again after a 429 or a server error, and every answer kept in a cache beside the catalogue
//! (<catalogue>.dbpedia.db, shared with the original: the same cache keys). A local copy of
//! DBpedia's labels answers lookups with nothing sent.
//!
//! Through a node (ADR-101): with a node chosen ([`DBpedia::set_node`]), lookups, Spotlight and SPARQL go over
//! the node link to one of the owner's own machines, which answers from its own services (DBpedia Spotlight in a
//! microsandbox VM there, its label copy, a Lookup or SPARQL it runs) and never from the internet ([`serve`]).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use fusion_catalogue::sql::Conn;
use fusion_config::settings::Settings;
use fusion_config::{PyError, Result};
use pycompat::{Dict, Py};

use crate::py::{dict, float, int, s};

pub const USER_AGENT: &str =
    "pytts-knowledge-graph (self-hosted archive; one request at a time, answers cached)";

/// DBpedia ontology class -> the graph's type, most specific first.
pub const CLASS_TO_TYPE: [(&str, &str); 58] = [
    ("Person", "Person"),
    ("Deity", "Person"),
    ("FictionalCharacter", "Person"),
    ("Software", "Product"),
    ("Device", "Product"),
    ("Automobile", "Product"),
    ("Work", "Product"),
    ("Company", "Organization"),
    ("Band", "Organization"),
    ("SportsTeam", "Organization"),
    ("PoliticalParty", "Organization"),
    ("EducationalInstitution", "Organization"),
    ("Organisation", "Organization"),
    ("University", "Organization"),
    ("College", "Organization"),
    ("School", "Organization"),
    ("Bank", "Organization"),
    ("Airline", "Organization"),
    ("Newspaper", "Organization"),
    ("Hospital", "Location"),
    ("Country", "Location"),
    ("City", "Location"),
    ("Town", "Location"),
    ("Village", "Location"),
    ("State", "Location"),
    ("Province", "Location"),
    ("Region", "Location"),
    ("District", "Location"),
    ("AdministrativeRegion", "Location"),
    ("Island", "Location"),
    ("Mountain", "Location"),
    ("River", "Location"),
    ("Lake", "Location"),
    ("Airport", "Location"),
    ("Station", "Location"),
    ("Stadium", "Location"),
    ("Park", "Location"),
    ("Museum", "Location"),
    ("Mosque", "Location"),
    ("ReligiousBuilding", "Location"),
    ("Hotel", "Location"),
    ("Restaurant", "Location"),
    ("ShoppingMall", "Location"),
    ("Road", "Location"),
    ("Settlement", "Location"),
    ("PopulatedPlace", "Location"),
    ("Building", "Location"),
    ("Place", "Location"),
    ("Location", "Location"),
    ("Holiday", "Event"),
    ("Event", "Event"),
    ("SocietalEvent", "Event"),
    ("Food", "Concept"),
    ("Species", "Concept"),
    ("Disease", "Concept"),
    ("Language", "Concept"),
    ("EthnicGroup", "Concept"),
    ("Currency", "Concept"),
];

/// `LinkDown(text)`: DBpedia can't be reached now: try again later.
pub fn link_down(m: impl Into<String>) -> PyError {
    PyError::new("LinkDown", m.into())
}

/// `key(name)`: a name folded for matching: NFKC, case and accents off, punctuation as spaces.
pub fn key(name: &str) -> String {
    let folded = pycompat::casefold(&pycompat::nfkc(name));
    let bare: String = pycompat::nfd(&folded)
        .chars()
        .filter(|c| !pycompat::is_mark_nonspacing(*c))
        .collect();
    let spaced = pycompat::re!(r"[\W_]+").sub_with(&bare, 0, |_| " ".into());
    pycompat::strip(&spaced).to_string()
}

/// `classes_of(values)`: DBpedia ontology class names from type URIs, 'DBpedia:City' tags or names
/// like 'Populated Place'.
pub fn classes_of<S: AsRef<str>>(values: &[S]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for v in values {
        let v = pycompat::strip(v.as_ref());
        if v.is_empty() {
            continue;
        }
        let c = if let Some(rest) = v.strip_prefix("http://dbpedia.org/ontology/") {
            rest.rsplit('/').next().unwrap_or(rest).to_string()
        } else if let Some(rest) = v.strip_prefix("DBpedia:") {
            rest.to_string()
        } else if v.contains('/') || v.contains(':') {
            continue;
        } else {
            v.replace(' ', "")
        };
        if !c.is_empty() && !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

/// `map_type(classes)`: the graph's type for the most specific class it knows.
pub fn map_type(classes: &[String]) -> Option<&'static str> {
    CLASS_TO_TYPE
        .iter()
        .find(|(c, _)| classes.iter().any(|x| x == c))
        .map(|(_, t)| *t)
}

fn strip_tags(text: &str) -> String {
    let t = pycompat::re!(r"<[^>]+>").sub_with(text, 0, |_| String::new());
    pycompat::strip(&t).to_string()
}

fn first(v: &Py) -> String {
    match v {
        Py::List(items) => items.first().map(Py::to_str).unwrap_or_default(),
        x if !x.truthy() => String::new(),
        x => x.to_str(),
    }
}

/// `urllib.parse.urlencode(params)`.
pub fn urlencode(params: &[(&str, Py)]) -> String {
    let q = |t: &str| {
        let mut out = String::new();
        for b in t.bytes() {
            match b {
                b' ' => out.push('+'),
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => {
                    out.push(b as char)
                }
                _ => out.push_str(&format!("%{b:02X}")),
            }
        }
        out
    };
    params
        .iter()
        .map(|(k, v)| format!("{}={}", q(k), q(&v.to_str())))
        .collect::<Vec<_>>()
        .join("&")
}

/// A request's cache key (the original's: sha256 of `[kind, url, sorted params]`, 40 hex digits).
fn cache_key(kind: &str, url: &str, params: &[(&str, Py)]) -> Result<String> {
    use sha2::Digest;
    let mut sorted: Vec<&(&str, Py)> = params.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let items = Py::List(
        sorted
            .iter()
            .map(|(k, v)| Py::List(vec![s(*k), v.clone()]))
            .collect(),
    );
    let text = pycompat::json_dumps(&Py::List(vec![s(kind), s(url), items]), false)
        .map_err(|e| PyError::new("TypeError", e))?;
    Ok(sha2::Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()[..40]
        .to_string())
}

/// The DBpedia client: its settings, the cache and how it has done.
pub struct DBpedia {
    pub path: String,
    mode: String,
    lookup_url: String,
    spotlight_url: String,
    sparql_url: String,
    confidence: f64,
    gap: f64,
    backoff: f64,
    tries: u32,
    last: f64,
    stats: [i64; 3],
    db: Conn,
    /// The node asked instead of DBpedia's own services ("": none).
    node: String,
    /// Answering for another machine: only services on this one's network.
    local_only: bool,
}

/// Asks a node (by id or name) one DBpedia question over the node link (set by the server: [`set_via`]).
pub type Via = Arc<dyn Fn(&str, Dict) -> Result<Dict> + Send + Sync>;
/// Starts, stops or tells the state of this machine's own DBpedia service VM (`start` | `stop` | `state`).
pub type Service = Arc<dyn Fn(&str) -> Result<Dict> + Send + Sync>;

static VIA: Mutex<Option<Via>> = Mutex::new(None);
static SERVICE: Mutex<Option<Service>> = Mutex::new(None);
static LOCAL_SPOTLIGHT: Mutex<Option<String>> = Mutex::new(None);

/// How questions reach a node (the server sets it once its node link is there).
pub fn set_via(via: Via) {
    *VIA.lock().unwrap_or_else(|e| e.into_inner()) = Some(via);
}

/// One message to a node over the node link (by id or name), as DBpedia's questions go.
pub fn ask_node(node: &str, msg: Dict) -> Result<Dict> {
    let via = VIA.lock().unwrap_or_else(|e| e.into_inner()).clone();
    match via {
        Some(f) => f(node, msg),
        None => Err(link_down(
            "the node link isn't running here (it runs with `fusion serve`)",
        )),
    }
}

/// This machine's own DBpedia service (the build with the sandbox sets it).
pub fn set_service(service: Service) {
    *SERVICE.lock().unwrap_or_else(|e| e.into_inner()) = Some(service);
}

/// The address of this machine's own Spotlight while its VM runs (None: not running).
pub fn set_local_spotlight(url: Option<String>) {
    *LOCAL_SPOTLIGHT.lock().unwrap_or_else(|e| e.into_inner()) = url;
}

/// This machine's own Spotlight's address, while its VM runs.
pub fn local_spotlight() -> Option<String> {
    LOCAL_SPOTLIGHT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// This machine's DBpedia service VM: `start` | `stop` | `state`.
pub fn service(action: &str) -> Result<Dict> {
    let svc = SERVICE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    match svc {
        Some(f) => f(action),
        None => Err(PyError::new(
            "ValueError",
            "this Fusion can't run DBpedia's service itself (it's built without the sandbox)",
        )),
    }
}

/// Whether an address is on the owner's own machines: this one, the local network, a `.local` name.
pub fn is_local(url: &str) -> bool {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let authority = authority.rsplit('@').next().unwrap_or_default();
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next().unwrap_or_default()
    } else {
        authority.split(':').next().unwrap_or_default()
    };
    let host = host.to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") {
        return true;
    }
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => {
            ip.is_loopback() || ip.is_private() || ip.is_link_local() || {
                let o = ip.octets();
                o[0] == 100 && (64..128).contains(&o[1]) // the shared range overlay networks use
            }
        }
        Ok(std::net::IpAddr::V6(ip)) => {
            ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00 // unique local
        }
        Err(_) => false,
    }
}

fn setting(cfg: &Settings, k: &str, default: &str) -> String {
    let v = crate::py::str_or_empty(cfg.get(k));
    if v.is_empty() { default.into() } else { v }
}

impl DBpedia {
    /// `DBpedia(cfg)`: the cache beside the catalogue (made when it isn't there).
    pub fn new(cfg: &Settings) -> Result<DBpedia> {
        let db = crate::py::str_or_empty(cfg.get("db"));
        let db = if db.is_empty() {
            "pytts.db".to_string()
        } else {
            db
        };
        let p = fusion_config::path::PurePath::new(&db);
        let path = p
            .parent()
            .join(&format!("{}.dbpedia.db", p.stem()))
            .to_string();
        if let Some(dir) = std::path::Path::new(&path).parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| fusion_config::path::os_error(&e, &dir.to_string_lossy()))?;
        }
        let conn = Conn::open(&path, 30.0, false)?;
        conn.execute("PRAGMA journal_mode=WAL", &[])?;
        conn.executescript(
            "CREATE TABLE IF NOT EXISTS answers (key TEXT PRIMARY KEY, kind TEXT, status INTEGER, body TEXT, \
             fetched REAL);CREATE TABLE IF NOT EXISTS labels (key TEXT NOT NULL, label TEXT, uri TEXT NOT NULL, \
             types TEXT, PRIMARY KEY (key, uri));CREATE TABLE IF NOT EXISTS prefs (key TEXT PRIMARY KEY, value TEXT);",
        )?;
        conn.commit()?;
        let mut d = DBpedia {
            path,
            mode: String::new(),
            lookup_url: String::new(),
            spotlight_url: String::new(),
            sparql_url: String::new(),
            confidence: 0.5,
            gap: 0.5,
            backoff: 2.0,
            tries: 4,
            last: 0.0,
            stats: [0; 3],
            db: conn,
            node: String::new(),
            local_only: false,
        };
        d.configure(cfg);
        Ok(d)
    }

    /// The settings as they are now (graph_api's reload).
    pub fn configure(&mut self, cfg: &Settings) {
        let m = crate::py::str_or_empty(cfg.get("graph_dbpedia"));
        self.mode = if m.is_empty() {
            "off".into()
        } else {
            m.to_lowercase()
        };
        self.lookup_url = setting(
            cfg,
            "dbpedia_lookup_url",
            "https://lookup.dbpedia.org/api/search",
        );
        self.spotlight_url = setting(
            cfg,
            "dbpedia_spotlight_url",
            "https://api.dbpedia-spotlight.org/en/annotate",
        );
        self.sparql_url = setting(cfg, "dbpedia_sparql_url", "https://dbpedia.org/sparql");
        self.confidence = crate::py::number(cfg.get("dbpedia_confidence")).unwrap_or(0.5);
        if !self.local_only {
            self.node = self.node().unwrap_or_default();
        }
    }

    /// The node DBpedia's questions go to ("": DBpedia's own services, as the addresses say).
    pub fn node(&self) -> Result<String> {
        Ok(self
            .db
            .first("SELECT value FROM prefs WHERE key = 'node'", &[])?
            .map(|r| crate::py::str_or_empty(r.get("value")))
            .unwrap_or_default())
    }

    /// Sends DBpedia's questions to this node (by id or name) from now on ("": not through a node).
    pub fn set_node(&mut self, node: &str) -> Result<()> {
        let node = pycompat::strip(node).to_string();
        self.db.execute(
            "INSERT OR REPLACE INTO prefs VALUES ('node', ?)",
            &[s(node.clone())],
        )?;
        self.db.commit()?;
        self.node = node;
        Ok(())
    }

    /// One question to the node: its answer's `results`, kept in the cache like the services' answers.
    fn via(&mut self, kind: &str, params: &[(&str, Py)]) -> Result<Vec<Py>> {
        let node = self.node.clone();
        let ck = cache_key(&format!("node:{kind}"), &node, params)?;
        if let Some(row) = self
            .db
            .first("SELECT body FROM answers WHERE key = ?", &[s(ck.clone())])?
        {
            self.stats[1] += 1;
            if let Ok(Py::List(l)) = pycompat::json_loads(&row.get("body").to_str()) {
                return Ok(l);
            }
        }
        let mut msg = Dict::new();
        msg.insert(s("t"), s("dbpedia"));
        msg.insert(s("kind"), s(kind));
        for (k, v) in params {
            msg.insert(s(*k), v.clone());
        }
        self.stats[0] += 1;
        let answer = ask_node(&node, msg).map_err(|e| {
            self.stats[2] += 1;
            link_down(format!("DBpedia through the node {node}: {}", e.message))
        })?;
        let results = match answer.get_str("results") {
            Some(Py::List(l)) => l.clone(),
            _ => Vec::new(),
        };
        let body = pycompat::json_dumps(&Py::List(results.clone()), false)
            .map_err(|e| PyError::new("TypeError", e))?;
        self.db.execute(
            "INSERT OR REPLACE INTO answers VALUES (?, ?, ?, ?, ?)",
            &[
                s(ck),
                s(format!("node:{kind}")),
                int(200),
                s(body),
                float(fusion_catalogue::clock::time()),
            ],
        )?;
        self.db.commit()?;
        Ok(results)
    }

    fn dicts(list: Vec<Py>) -> Vec<Dict> {
        list.into_iter()
            .filter_map(|x| match x {
                Py::Dict(d) => Some(d),
                _ => None,
            })
            .collect()
    }

    /// Refuses a service that isn't on this machine's network, when answering for another machine.
    fn local(&self, what: &str, url: &str) -> Result<()> {
        if !self.local_only || is_local(url) {
            return Ok(());
        }
        Err(PyError::new(
            "ValueError",
            format!(
                "this node has no {what} of its own (its address is {url}, not on this network): start DBpedia's \
                 service on it (Settings, Knowledge graph, DBpedia through a node) or give the address of one it runs"
            ),
        ))
    }

    /// `mode`: off | names | text.
    pub fn mode(&self) -> &str {
        &self.mode
    }

    /// `_ask(kind, url, params, method, accept)`: the answer's text (None: the service said it has
    /// nothing). Cached by the whole request.
    fn ask(
        &mut self,
        kind: &str,
        url: &str,
        params: &[(&str, Py)],
        post: bool,
        accept: &str,
    ) -> Result<Option<String>> {
        let ck = cache_key(kind, url, params)?;
        if let Some(row) = self.db.first(
            "SELECT status, body FROM answers WHERE key = ?",
            &[s(ck.clone())],
        )? {
            self.stats[1] += 1;
            let status = crate::db::i(row.get("status")).unwrap_or(0);
            return Ok((200..300)
                .contains(&status)
                .then(|| row.get("body").to_str()));
        }
        let data = urlencode(params);
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .build()
            .into();
        let (mut status, mut body) = (0u16, String::new());
        for attempt in 0..self.tries {
            let wait = self.last + self.gap - fusion_catalogue::clock::time();
            if wait > 0.0 {
                std::thread::sleep(Duration::from_secs_f64(wait));
            }
            self.last = fusion_catalogue::clock::time();
            self.stats[0] += 1;
            let sent = if post {
                agent
                    .post(url)
                    .header("User-Agent", USER_AGENT)
                    .header("Accept", accept)
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .send(data.as_bytes())
            } else {
                agent
                    .get(&format!("{url}?{data}"))
                    .header("User-Agent", USER_AGENT)
                    .header("Accept", accept)
                    .call()
            };
            let mut retry_after = 0.0;
            match sent {
                Ok(mut r) => {
                    status = r.status().as_u16();
                    retry_after = r
                        .headers()
                        .get("Retry-After")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.parse::<f64>().ok())
                        .unwrap_or(0.0);
                    body = r.body_mut().read_to_string().unwrap_or_default();
                }
                Err(e) => {
                    status = 0;
                    body = e.to_string();
                }
            }
            if (200..500).contains(&status) && status != 429 {
                break;
            }
            self.stats[2] += 1;
            if attempt + 1 >= self.tries {
                let host = url
                    .split("://")
                    .nth(1)
                    .and_then(|r| r.split('/').next())
                    .unwrap_or_default();
                let head: String = body.chars().take(160).collect();
                let code = if status == 0 {
                    "no answer".to_string()
                } else {
                    status.to_string()
                };
                return Err(link_down(
                    pycompat::strip(&format!("DBpedia ({host}): {code} {head}")).to_string(),
                ));
            }
            let pause = retry_after
                .max(self.backoff * 2f64.powi(attempt as i32))
                .min(30.0);
            std::thread::sleep(Duration::from_secs_f64(pause));
        }
        self.db.execute(
            "INSERT OR REPLACE INTO answers VALUES (?, ?, ?, ?, ?)",
            &[
                s(ck),
                s(kind),
                int(i64::from(status)),
                s(body.clone()),
                float(fusion_catalogue::clock::time()),
            ],
        )?;
        self.db.commit()?;
        Ok((200..300).contains(&status).then_some(body))
    }

    /// `lookup(name)`: resources called this: [{uri, label, classes, type, comment, refs}], the
    /// local copy first.
    pub fn lookup(&mut self, name: &str, max_results: i64) -> Result<Vec<Dict>> {
        let k = key(name);
        if k.is_empty() {
            return Ok(Vec::new());
        }
        let here = self.labels(&k)?;
        if !here.is_empty() {
            return Ok(here);
        }
        if !self.node.is_empty() {
            let got = self.via("lookup", &[("name", s(name)), ("max", int(max_results))])?;
            return Ok(Self::dicts(got));
        }
        let url = self.lookup_url.clone();
        self.local("DBpedia Lookup", &url)?;
        self.ask_lookup(&url, name, max_results)
    }

    /// The local copy's resources called this (a folded name).
    fn labels(&self, k: &str) -> Result<Vec<Dict>> {
        let rows = self.db.all(
            "SELECT label, uri, types FROM labels WHERE key = ? LIMIT 20",
            &[s(k)],
        )?;
        if !rows.is_empty() {
            return Ok(rows
                .iter()
                .map(|r| {
                    let types = crate::py::str_or_empty(r.get("types"));
                    let cls = classes_of(&types.split(',').collect::<Vec<_>>());
                    let mut d = Dict::new();
                    d.insert(s("uri"), r.get("uri").clone());
                    d.insert(s("label"), r.get("label").clone());
                    d.insert(s("type"), map_type(&cls).map_or(Py::None, s));
                    d.insert(s("classes"), crate::py::strs(&cls));
                    d.insert(s("comment"), s(""));
                    d.insert(s("refs"), int(0));
                    d.insert(s("local"), Py::Bool(true));
                    d
                })
                .collect());
        }
        Ok(Vec::new())
    }

    fn ask_lookup(&mut self, url: &str, name: &str, max_results: i64) -> Result<Vec<Dict>> {
        let Some(text) = self.ask(
            "lookup",
            url,
            &[
                ("query", s(name)),
                ("format", s("JSON")),
                ("maxResults", int(max_results)),
            ],
            false,
            "application/json",
        )?
        else {
            return Ok(Vec::new());
        };
        let Ok(doc) = pycompat::json_loads(&text) else {
            return Ok(Vec::new());
        };
        let docs = crate::py::iter_or_empty(Some(crate::py::get_attr(&doc, "docs")?))?;
        let mut out = Vec::new();
        for d in &docs {
            let uri = first(crate::py::get_or_none(d, "resource"));
            if uri.is_empty() {
                continue;
            }
            let mut types: Vec<String> =
                crate::py::iter_or_empty(Some(crate::py::get_or_none(d, "type")))?
                    .iter()
                    .map(Py::to_str)
                    .collect();
            types.extend(
                crate::py::iter_or_empty(Some(crate::py::get_or_none(d, "typeName")))?
                    .iter()
                    .map(Py::to_str),
            );
            let cls = classes_of(&types);
            let refs = pycompat::float_from_str(&first(crate::py::get_or_none(d, "refCount")))
                .map_or(0, |f| f as i64);
            let label = strip_tags(&first(crate::py::get_or_none(d, "label")));
            let label = if label.is_empty() {
                uri.rsplit('/').next().unwrap_or_default().replace('_', " ")
            } else {
                label
            };
            let redirects: Vec<String> =
                crate::py::iter_or_empty(Some(crate::py::get_or_none(d, "redirectlabel")))?
                    .iter()
                    .map(|x| strip_tags(&x.to_str()))
                    .collect();
            let comment: String = strip_tags(&first(crate::py::get_or_none(d, "comment")))
                .chars()
                .take(600)
                .collect();
            let mut o = Dict::new();
            o.insert(s("uri"), s(uri));
            o.insert(s("label"), s(label));
            o.insert(s("redirects"), crate::py::strs(&redirects));
            o.insert(s("classes"), crate::py::strs(&cls));
            o.insert(s("type"), map_type(&cls).map_or(Py::None, s));
            o.insert(s("comment"), s(comment));
            o.insert(s("refs"), int(refs));
            out.push(o);
        }
        Ok(out)
    }

    /// `best(name, hint)`: the resource this name most likely is: called exactly that (or
    /// redirected from it), of a type that fits the hint, the most referred to.
    pub fn best(&mut self, name: &str, hint: Option<&str>) -> Result<Option<Dict>> {
        let k = key(name);
        let mut fits: Vec<Dict> = Vec::new();
        for c in self.lookup(name, 5)? {
            let mut names = vec![crate::db::at(&c, "label").to_str()];
            names.extend(
                crate::py::iter_or_empty(c.get_str("redirects"))?
                    .iter()
                    .map(Py::to_str),
            );
            if !names.iter().any(|n| key(n) == k) {
                continue;
            }
            let typ = crate::db::at(&c, "type");
            if let Some(h) = hint
                && h != "Other"
                && h != "Concept"
                && typ.truthy()
                && typ.to_str() != h
            {
                continue;
            }
            fits.push(c);
        }
        let rank = |c: &Dict| {
            (
                !matches!(crate::db::at(c, "type"), Py::None),
                crate::db::i(crate::db::at(c, "refs")).unwrap_or(0),
            )
        };
        let mut best: Option<Dict> = None;
        for c in fits {
            if best.as_ref().is_none_or(|b| rank(&c) > rank(b)) {
                best = Some(c);
            }
        }
        Ok(best)
    }

    /// `spot(text)`: the names in a text, linked: [{surface, offset, uri, classes, type, score, support}].
    pub fn spot(&mut self, text: &str) -> Result<Vec<Dict>> {
        if pycompat::strip(text).is_empty() {
            return Ok(Vec::new());
        }
        if !self.node.is_empty() {
            let conf = self.confidence;
            let got = self.via("spot", &[("text", s(text)), ("confidence", float(conf))])?;
            return Ok(Self::dicts(got));
        }
        let url = self.spotlight_url.clone();
        self.local("DBpedia Spotlight", &url)?;
        let conf = self.confidence;
        let Some(body) = self.ask(
            "spot",
            &url,
            &[("text", s(text)), ("confidence", float(conf))],
            true,
            "application/json",
        )?
        else {
            return Ok(Vec::new());
        };
        let Ok(doc) = pycompat::json_loads(&body) else {
            return Ok(Vec::new());
        };
        let res = crate::py::get_attr(&doc, "Resources")?.clone();
        let res = match res {
            Py::List(l) => l,
            x if !x.truthy() => Vec::new(),
            x => vec![x],
        };
        let mut out = Vec::new();
        for r in &res {
            let g = |k: &str| crate::py::get_or_none(r, k).clone();
            let cls = classes_of(
                &crate::py::str_or_empty(&g("@types"))
                    .split(',')
                    .collect::<Vec<_>>(),
            );
            let offset = crate::py::py_int(&if g("@offset").truthy() {
                g("@offset")
            } else {
                int(0)
            });
            let score = pycompat::float_from_str(&if g("@similarityScore").truthy() {
                g("@similarityScore").to_str()
            } else {
                "0".into()
            });
            let support = crate::py::py_int(&if g("@support").truthy() {
                g("@support")
            } else {
                int(0)
            });
            let (Ok(offset), Ok(score), Ok(support)) = (offset, score, support) else {
                continue;
            };
            let (surface, uri) = (
                crate::py::str_or_empty(&g("@surfaceForm")),
                crate::py::str_or_empty(&g("@URI")),
            );
            if surface.is_empty() || uri.is_empty() {
                continue;
            }
            let mut o = Dict::new();
            o.insert(s("surface"), s(surface));
            o.insert(s("offset"), int(offset));
            o.insert(s("uri"), s(uri));
            o.insert(s("classes"), crate::py::strs(&cls));
            o.insert(s("type"), map_type(&cls).map_or(Py::None, s));
            o.insert(s("score"), float(score));
            o.insert(s("support"), int(support));
            out.push(o);
        }
        Ok(out)
    }

    fn sparql(&mut self, query: &str) -> Result<Vec<Py>> {
        if !self.node.is_empty() {
            return self.via("sparql", &[("query", s(query))]);
        }
        let url = self.sparql_url.clone();
        if self.local_only && !is_local(&url) {
            return Ok(Vec::new()); // no SPARQL of its own: the cards go without an abstract
        }
        let Some(body) = self.ask(
            "sparql",
            &url,
            &[
                ("query", s(query)),
                ("format", s("application/sparql-results+json")),
            ],
            false,
            "application/sparql-results+json",
        )?
        else {
            return Ok(Vec::new());
        };
        let Ok(doc) = pycompat::json_loads(&body) else {
            return Ok(Vec::new());
        };
        let results = crate::py::get_attr(&doc, "results")?;
        crate::py::iter_or_empty(crate::py::get(results, "bindings"))
    }

    /// `about(uri)`: a resource's English abstract and picture, for its card.
    pub fn about(&mut self, uri: &str) -> Result<Py> {
        if pycompat::re!(r#"https?://dbpedia\.org/resource/[^<>"\s{}|\\^`]+"#)
            .fullmatch(uri)
            .is_none()
        {
            return Ok(Py::Dict(Dict::new()));
        }
        let rows = self.sparql(&format!(
            "SELECT ?abstract ?thumb WHERE {{ OPTIONAL {{ <{uri}> dbo:abstract ?abstract FILTER(LANG(?abstract) = 'en') }} \
             OPTIONAL {{ <{uri}> dbo:thumbnail ?thumb }} }} LIMIT 1"
        ))?;
        let Some(b) = rows.first() else {
            return Ok(Py::Dict(Dict::new()));
        };
        let value = |k: &str| {
            crate::py::str_or_empty(crate::py::get_or_none(
                crate::py::get_or_none(b, k),
                "value",
            ))
        };
        Ok(dict([
            (
                "abstract",
                s(value("abstract").chars().take(1200).collect::<String>()),
            ),
            ("thumbnail", s(value("thumb"))),
        ]))
    }

    /// `_put(rows)`: labels for the local copy (key, label, uri, types), put and committed; how many.
    pub fn put_labels(&self, rows: &[Vec<Py>]) -> Result<i64> {
        if rows.is_empty() {
            return Ok(0);
        }
        self.db
            .executemany("INSERT OR REPLACE INTO labels VALUES (?, ?, ?, ?)", rows)?;
        self.db.commit()?;
        Ok(rows.len() as i64)
    }

    /// `counts()`: the cache's size and how the requests went.
    pub fn counts(&self) -> Result<Py> {
        let n = |sql: &str| -> Result<Py> {
            Ok(self
                .db
                .first(sql, &[])?
                .map(|r| r.values.first().cloned().unwrap_or(Py::None))
                .unwrap_or(Py::None))
        };
        Ok(dict([
            ("cached_answers", n("SELECT COUNT(*) FROM answers")?),
            ("local_labels", n("SELECT COUNT(*) FROM labels")?),
            ("requests", int(self.stats[0])),
            ("cached", int(self.stats[1])),
            ("failed", int(self.stats[2])),
            ("mode", s(self.mode.clone())),
            ("path", s(self.path.clone())),
        ]))
    }
}

/// The graph's DBpedia (one per process, made when first needed).
static DBP: Mutex<Option<DBpedia>> = Mutex::new(None);

/// `with(dbp)`: the client, its settings as they are now; None when the cache can't be opened.
pub fn with<T>(cfg: &Settings, f: impl FnOnce(&mut DBpedia) -> Result<T>) -> Result<Option<T>> {
    let mut g = DBP.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        match DBpedia::new(cfg) {
            Ok(d) => *g = Some(d),
            Err(e) => {
                crate::logs::info(&format!("graph: DBpedia cache: {}: {}", e.kind, e.message));
                return Ok(None);
            }
        }
    }
    let Some(d) = g.as_mut() else {
        return Ok(None);
    };
    d.configure(cfg);
    f(d).map(Some)
}

/// What a name is, from Spotlight alone (for a node with Spotlight and no Lookup): the resources it links
/// the whole name to, in Lookup's shape.
fn names_by_spot(d: &mut DBpedia, name: &str, max_results: i64) -> Result<Vec<Dict>> {
    let k = key(name);
    let mut out: Vec<Dict> = Vec::new();
    for r in d.spot(name)? {
        let surface = crate::db::at(&r, "surface").to_str();
        let uri = crate::db::at(&r, "uri").to_str();
        if key(&surface) != k || out.iter().any(|o| crate::db::at(o, "uri").to_str() == uri) {
            continue;
        }
        let label = uri.rsplit('/').next().unwrap_or_default().replace('_', " ");
        let mut o = Dict::new();
        o.insert(s("uri"), s(uri));
        o.insert(s("label"), s(label));
        o.insert(s("redirects"), crate::py::strs(&[surface]));
        o.insert(s("classes"), crate::db::at(&r, "classes").clone());
        o.insert(s("type"), crate::db::at(&r, "type").clone());
        o.insert(s("comment"), s(""));
        o.insert(s("refs"), crate::db::at(&r, "support").clone());
        out.push(o);
        if out.len() as i64 >= max_results {
            break;
        }
    }
    Ok(out)
}

/// A node's answer to another machine's DBpedia question (`{t: dbpedia, kind, ...}`): from this machine's own
/// services only (its Spotlight VM, its label copy, a Lookup or SPARQL on its network), never the internet.
pub fn serve(cfg: &Settings, msg: &Dict) -> Result<Dict> {
    // its own client (the same cache): never the node this machine itself may send its own questions to
    let mut d = DBpedia::new(cfg)?;
    d.local_only = true;
    d.node.clear();
    if let Some(url) = local_spotlight() {
        d.spotlight_url = url;
    }
    let results = answer(&mut d, msg)?;
    let mut reply = Dict::new();
    reply.insert(s("results"), Py::List(results));
    Ok(reply)
}

fn answer(d: &mut DBpedia, msg: &Dict) -> Result<Vec<Py>> {
    let text = |k: &str| msg.get_str(k).map(Py::to_str).unwrap_or_default();
    let dicts = |l: Vec<Dict>| l.into_iter().map(Py::Dict).collect::<Vec<_>>();
    match text("kind").as_str() {
        "lookup" => {
            let name = text("name");
            let max = msg
                .get_str("max")
                .and_then(|m| crate::py::py_int(m).ok())
                .unwrap_or(5)
                .clamp(1, 20);
            let here = d.labels(&key(&name))?;
            if !here.is_empty() {
                return Ok(dicts(here));
            }
            let lookup = d.lookup_url.clone();
            if is_local(&lookup) {
                return Ok(dicts(d.ask_lookup(&lookup, &name, max)?));
            }
            let spotlight = d.spotlight_url.clone();
            d.local("DBpedia Lookup or Spotlight", &spotlight)?;
            Ok(dicts(names_by_spot(d, &name, max)?))
        }
        "spot" => {
            if let Some(c) = msg.get_str("confidence").and_then(crate::py::number) {
                d.confidence = c.clamp(0.0, 1.0);
            }
            Ok(dicts(d.spot(&text("text"))?))
        }
        "sparql" => d.sparql(&text("query")),
        other => Err(PyError::new(
            "ValueError",
            format!("no such DBpedia question: {other}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_folded_as_python_folds_them() {
        assert_eq!(key("  Café  Straße! "), "cafe strasse");
        assert_eq!(key("Khan_Sahab"), "khan sahab");
        assert_eq!(key("ﬁne"), "fine");
        assert_eq!(
            classes_of(&[
                "http://dbpedia.org/ontology/City",
                "DBpedia:Place",
                "Populated Place",
                "x:y"
            ]),
            vec!["City", "Place", "PopulatedPlace"]
        );
        assert_eq!(map_type(&["Village".to_string()]), Some("Location"));
        assert_eq!(
            urlencode(&[("q", s("a b&c")), ("n", int(5))]),
            "q=a+b%26c&n=5"
        );
    }

    #[test]
    fn local_addresses_are_the_owners_machines() {
        for yes in [
            "http://127.0.0.1:2222/rest/annotate",
            "http://localhost/rest",
            "http://[::1]:80/x",
            "http://192.168.1.20:8080/api/search",
            "http://10.0.0.5/sparql",
            "http://box.local:2222/rest",
            "http://100.70.1.2/rest",
            "http://[fd12::1]/x",
        ] {
            assert!(is_local(yes), "{yes}");
        }
        for no in [
            "https://api.dbpedia-spotlight.org/en/annotate",
            "https://lookup.dbpedia.org/api/search",
            "http://8.8.8.8/x",
            "http://localhost.evil.com/x",
            "http://user@lookup.dbpedia.org/",
        ] {
            assert!(!is_local(no), "{no}");
        }
    }

    fn settings(name: &str) -> Settings {
        let dir =
            std::env::temp_dir().join(format!("fusion-dbpedia-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = Settings::defaults(&fusion_config::settings::PATHS);
        cfg.set("db", s(dir.join("pytts.db").to_string_lossy().to_string()));
        cfg
    }

    fn ask(kind: &str, pairs: &[(&str, Py)]) -> Dict {
        let mut m = Dict::new();
        m.insert(s("t"), s("dbpedia"));
        m.insert(s("kind"), s(kind));
        for (k, v) in pairs {
            m.insert(s(*k), v.clone());
        }
        m
    }

    #[test]
    fn a_node_answers_only_from_its_own_machines() -> Result<()> {
        let cfg = settings("serve");
        // the default addresses are DBpedia's public ones: refused, nothing sent
        let refused = serve(&cfg, &ask("lookup", &[("name", s("Lahore"))]));
        let message = refused.err().map(|e| e.message).unwrap_or_default();
        assert!(
            message.contains("no DBpedia Lookup or Spotlight of its own"),
            "{message}"
        );
        let refused = serve(&cfg, &ask("spot", &[("text", s("Lahore is a city"))]));
        assert!(refused.is_err());
        // no SPARQL of its own: nothing, not an error
        let none = serve(&cfg, &ask("sparql", &[("query", s("SELECT 1"))]))?;
        assert_eq!(none.get_str("results"), Some(&Py::List(Vec::new())));
        // its label copy answers
        let d = DBpedia::new(&cfg)?;
        d.put_labels(&[vec![
            s("lahore"),
            s("Lahore"),
            s("http://dbpedia.org/resource/Lahore"),
            s("City"),
        ]])?;
        let got = serve(&cfg, &ask("lookup", &[("name", s("Lahore"))]))?;
        let Some(Py::List(l)) = got.get_str("results") else {
            panic!("no results: {got:?}");
        };
        assert_eq!(l.len(), 1);
        assert!(
            pycompat::json_dumps(&l[0], false)
                .unwrap_or_default()
                .contains("resource/Lahore")
        );
        Ok(())
    }

    #[test]
    fn with_a_node_chosen_questions_go_to_it_and_are_kept() -> Result<()> {
        let cfg = settings("via");
        let mut d = DBpedia::new(&cfg)?;
        d.set_node("gpu-box")?;
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = calls.clone();
        set_via(Arc::new(move |node: &str, msg: Dict| {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            assert_eq!(node, "gpu-box");
            assert_eq!(
                msg.get_str("kind").map(Py::to_str).as_deref(),
                Some("lookup")
            );
            let mut hit = Dict::new();
            hit.insert(s("uri"), s("http://dbpedia.org/resource/Multan"));
            hit.insert(s("label"), s("Multan"));
            hit.insert(s("type"), s("Location"));
            let mut reply = Dict::new();
            reply.insert(s("results"), Py::List(vec![Py::Dict(hit)]));
            Ok(reply)
        }));
        let first = d.lookup("Multan", 5)?;
        assert_eq!(first.len(), 1);
        let again = d.lookup("Multan", 5)?;
        assert_eq!(again.len(), first.len());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        // the choice is kept with the cache
        assert_eq!(DBpedia::new(&cfg)?.node()?, "gpu-box");
        d.set_node("")?;
        assert_eq!(DBpedia::new(&cfg)?.node()?, "");
        Ok(())
    }
}
