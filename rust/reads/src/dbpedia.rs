//! DBpedia for the knowledge graph (dbpedia.py): what a name is (a person, a place, an
//! organisation...), its DBpedia resource, Wikidata id and its names in other scripts. Lookup (a
//! name alone), Spotlight (a text) and SPARQL; one request at a time with a gap between them, tried
//! again after a 429 or a server error, and every answer kept in a cache beside the catalogue
//! (<catalogue>.dbpedia.db, shared with the original: the same cache keys). A local copy of
//! DBpedia's labels answers lookups with nothing sent.

use std::sync::Mutex;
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
             types TEXT, PRIMARY KEY (key, uri));",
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
        let ck: String = sha2::Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()[..40]
            .to_string();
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
        let url = self.lookup_url.clone();
        let Some(text) = self.ask(
            "lookup",
            &url,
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
        let url = self.spotlight_url.clone();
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
        let url = self.sparql_url.clone();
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
}
