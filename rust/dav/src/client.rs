//! One server, spoken to.

use std::io::Read;
use std::net::IpAddr;
use std::time::Duration;

use base64::Engine;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::xml::{self, Node};

/// What's kept there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    /// CalDAV
    Calendars,
    /// CardDAV
    Contacts,
}

impl Service {
    fn well_known(self) -> &'static str {
        match self {
            Service::Calendars => "/.well-known/caldav",
            Service::Contacts => "/.well-known/carddav",
        }
    }

    fn home(self) -> &'static str {
        match self {
            Service::Calendars => "calendar-home-set",
            Service::Contacts => "addressbook-home-set",
        }
    }

    fn collection(self) -> &'static str {
        match self {
            Service::Calendars => "calendar",
            Service::Contacts => "addressbook",
        }
    }

    fn data(self) -> &'static str {
        match self {
            Service::Calendars => "calendar-data",
            Service::Contacts => "address-data",
        }
    }

    fn space(self) -> &'static str {
        match self {
            Service::Calendars => "urn:ietf:params:xml:ns:caldav",
            Service::Contacts => "urn:ietf:params:xml:ns:carddav",
        }
    }

    fn content(self) -> &'static str {
        match self {
            Service::Calendars => "text/calendar; charset=utf-8",
            Service::Contacts => "text/vcard; charset=utf-8",
        }
    }

    /// What a new thing's file ends in.
    pub fn ends(self) -> &'static str {
        match self {
            Service::Calendars => ".ics",
            Service::Contacts => ".vcf",
        }
    }
}

#[derive(Clone)]
pub enum Auth {
    Basic {
        user: String,
        password: String,
    },
    /// An OAuth access token (Google).
    Bearer(String),
    None,
}

/// Why something wasn't done, in words for the person ([`std::fmt::Display`]).
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// The name or the password isn't taken.
    SignIn(String),
    /// Signed in, but not allowed (a calendar shared to be read only).
    Refused(String),
    /// It isn't there.
    Missing,
    /// It was changed there since it was last read.
    Changed,
    /// No answer now: worth trying again later.
    Offline(String),
    Other(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::SignIn(s) | Error::Refused(s) | Error::Offline(s) | Error::Other(s) => {
                f.write_str(s)
            }
            Error::Missing => f.write_str("It isn't there any more."),
            Error::Changed => f.write_str("It was changed there in the meantime."),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// A calendar or an address book.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Collection {
    /// Its whole address.
    pub url: String,
    pub name: String,
    /// `#rrggbb`, or nothing.
    pub colour: String,
    pub writable: bool,
    /// It changes whenever something in it does.
    pub ctag: Option<String>,
    /// For [`Client::changes`].
    pub token: Option<String>,
    /// What a calendar takes: `VEVENT`, `VTODO`…; empty when the server doesn't say (everything).
    pub takes: Vec<String>,
}

/// What an account has.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    /// Where its calendars or address books are.
    pub home: String,
    /// The owner's own addresses there (`mailto:` left out): who they are on an invitation.
    pub me: Vec<String>,
    pub collections: Vec<Collection>,
}

/// What's different in a collection since a token.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changes {
    /// Everything there is, not only what changed: what isn't in `changed` is gone.
    pub whole: bool,
    /// The path of each thing that's new or changed, and its etag.
    pub changed: Vec<(String, String)>,
    pub gone: Vec<String>,
    /// To ask with the next time.
    pub token: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Its path on the server.
    pub href: String,
    pub etag: String,
    pub text: String,
}

/// How a thing is written, so nothing newer is ever written over.
#[derive(Clone, Copy, Debug)]
pub enum Put<'a> {
    /// Only if there's nothing there.
    New,
    /// Only over the version with this etag.
    Over(&'a str),
}

pub struct Client {
    agent: ureq::Agent,
    base: Url,
    auth: Auth,
}

/// An answer from the server.
struct Answer {
    status: u16,
    at: Url,
    etag: Option<String>,
    /// How it wants to be signed in to.
    wants: String,
    /// What it says it can do.
    can: String,
    body: String,
}

/// The most an answer may hold.
const MOST: u64 = 96 << 20;
/// Things asked for at once.
const AT_ONCE: usize = 40;
const AGENT: &str = "Fusion (CalDAV and CardDAV)";

/// Whether an address is on this computer or this network, where a server often has no certificate.
pub fn near(u: &Url) -> bool {
    match u.host() {
        Some(url::Host::Ipv4(a)) => a.is_loopback() || a.is_private() || a.is_link_local(),
        Some(url::Host::Ipv6(a)) => {
            a.is_loopback() || (a.segments()[0] & 0xfe00) == 0xfc00 || IpAddr::V6(a).is_loopback()
        }
        Some(url::Host::Domain(d)) => {
            d == "localhost"
                || !d.contains('.')
                || [".local", ".lan", ".home.arpa", ".internal", ".localhost"]
                    .iter()
                    .any(|e| d.ends_with(e))
        }
        None => false,
    }
}

/// Whether what's for `a` may be given to `b`: the same server, or one below the other.
fn same_site(a: &Url, b: &Url) -> bool {
    if a.scheme() == "https" && b.scheme() != "https" {
        return false;
    }
    let (Some(x), Some(y)) = (a.host_str(), b.host_str()) else {
        return false;
    };
    let below = |x: &str, y: &str| {
        x.strip_suffix(y)
            .is_some_and(|r| r.ends_with('.') && y.contains('.'))
    };
    // (each iCloud account lives on a server of its own: p42-caldav.icloud.com)
    let apple = |h: &str| h.ends_with(".icloud.com") || h.ends_with(".icloud.com.cn");
    (x == y && (a.port_or_known_default() == b.port_or_known_default() || b.scheme() == "https"))
        || below(x, y)
        || below(y, x)
        || (apple(x) && apple(y))
}

impl Client {
    /// `url`: the server's address, as the person has it; `dav.example.com` will do.
    pub fn new(url: &str, auth: Auth) -> Result<Client> {
        let typed = url.trim();
        let whole = if typed.contains("://") {
            typed.to_string()
        } else {
            format!("https://{typed}")
        };
        let base = Url::parse(&whole)
            .ok()
            .filter(|u| u.host_str().is_some_and(|h| !h.is_empty()))
            .ok_or_else(|| Error::Other("That isn't an address of a server.".into()))?;
        if !(base.scheme() == "https" || base.scheme() == "http" && near(&base)) {
            return Err(Error::Other(
                "Use an address that starts with https://, so your password can't be read on the way."
                    .into(),
            ));
        }
        let mut config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .allow_non_standard_methods(true)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .user_agent(AGENT)
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_global(Some(Duration::from_secs(120)));
        if near(&base) {
            config = config.proxy(None);
        }
        Ok(Client {
            agent: config.build().into(),
            base,
            auth,
        })
    }

    pub fn host(&self) -> &str {
        self.base.host_str().unwrap_or_default()
    }

    fn at(&self, url: &str) -> Result<Url> {
        let u = self
            .base
            .join(url)
            .map_err(|_| Error::Other("The server gave an address that can't be read.".into()))?;
        self.trusted(&u)?;
        Ok(u)
    }

    fn trusted(&self, u: &Url) -> Result<()> {
        if same_site(&self.base, u) {
            return Ok(());
        }
        Err(Error::Other(format!(
            "{} sends you on to {}. If that's yours too, use that address.",
            self.host(),
            u.host_str().unwrap_or_default()
        )))
    }

    fn ask(&self, method: &str, at: &Url, heads: &[(&str, &str)], body: &str) -> Result<Answer> {
        let mut at = at.clone();
        for _ in 0..8 {
            self.trusted(&at)?;
            let mut r = ureq::http::Request::builder()
                .method(method)
                .uri(at.as_str());
            for (k, v) in heads {
                r = r.header(*k, *v);
            }
            r = match &self.auth {
                Auth::Basic { user, password } => {
                    let b = base64::engine::general_purpose::STANDARD
                        .encode(format!("{user}:{password}"));
                    r.header("authorization", format!("Basic {b}"))
                }
                Auth::Bearer(t) => r.header("authorization", format!("Bearer {t}")),
                Auth::None => r,
            };
            let r = r
                .body(body.to_string())
                .map_err(|_| Error::Other("That address can't be asked.".into()))?;
            let host = at.host_str().unwrap_or_default().to_string();
            let mut got = self.agent.run(r).map_err(|e| {
                // (said by its host: an address can hold more than that)
                let why = match e {
                    ureq::Error::Timeout(_) => "it took too long",
                    ureq::Error::HostNotFound => {
                        "there's no such server, or this computer is offline"
                    }
                    ureq::Error::Tls(_) | ureq::Error::Rustls(_) => "its certificate isn't good",
                    // (it's on the same network, or this computer: being offline isn't why)
                    _ if near(&at) => "nothing answers at that address",
                    _ => "this computer may be offline",
                };
                Error::Offline(format!("{host} can't be reached: {why}."))
            })?;
            let head = |k: &str| {
                got.headers()
                    .get(k)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string)
            };
            let status = got.status().as_u16();
            if matches!(status, 301 | 302 | 303 | 307 | 308)
                && let Some(next) = head("location").and_then(|l| at.join(&l).ok())
            {
                at = next;
                continue;
            }
            let (etag, wants) = (head("etag"), head("www-authenticate").unwrap_or_default());
            // (said in one line, or in several of the same name)
            let can = got.headers().get_all("dav").iter();
            let can = can.filter_map(|v| v.to_str().ok()).collect::<Vec<_>>();
            let can = can.join(",").to_lowercase();
            let mut raw = Vec::new();
            got.body_mut()
                .as_reader()
                .take(MOST + 1)
                .read_to_end(&mut raw)
                .map_err(|_| {
                    Error::Offline(format!("{host} stopped halfway through its answer."))
                })?;
            if raw.len() as u64 > MOST {
                return Err(Error::Other(format!("{host} sent more than Fusion reads.")));
            }
            return Ok(Answer {
                status,
                at,
                etag,
                wants,
                can,
                body: String::from_utf8_lossy(&raw).into_owned(),
            });
        }
        Err(Error::Other(format!(
            "{} keeps sending Fusion on to another address.",
            self.host()
        )))
    }

    /// What an answer that isn't a good one means.
    fn wrong(&self, a: &Answer) -> Error {
        let host = a.at.host_str().unwrap_or_default();
        match a.status {
            401 => {
                let digest = a.wants.to_lowercase().starts_with("digest");
                Error::SignIn(match &self.auth {
                    Auth::Bearer(_) => format!("{host} no longer takes this sign-in. Sign in again."),
                    _ if digest => format!(
                        "{host} only takes passwords in an old way (Digest) that Fusion doesn't use. Its settings have Basic."
                    ),
                    _ if host.ends_with("icloud.com") => {
                        "iCloud doesn't take that password. It needs an app-specific one, made at account.apple.com."
                            .into()
                    }
                    _ => format!("{host} doesn't take that name and password."),
                })
            }
            403 => Error::Refused(format!("{host} doesn't allow that.")),
            404 | 410 => Error::Missing,
            412 => Error::Changed,
            429 | 500..=599 if a.status != 501 && a.status != 505 => Error::Offline(format!(
                "{host} is busy or has a problem (HTTP {}).",
                a.status
            )),
            n => Error::Other(format!("{host} refused (HTTP {n}).")),
        }
    }

    /// Whether it writes to the guests of an event by itself (RFC 6638).
    pub fn schedules(&self, home: &str) -> Result<bool> {
        let a = self.ask("OPTIONS", &self.at(home)?, &[], "")?;
        if a.status == 401 {
            return Err(self.wrong(&a));
        }
        Ok(a.can
            .split(',')
            .any(|c| c.trim() == "calendar-auto-schedule"))
    }

    /// Asks for properties, and gives each thing's address and what it said.
    fn dav(&self, method: &str, at: &Url, depth: &str, body: &str) -> Result<(Url, Node)> {
        let heads = [
            ("depth", depth),
            ("content-type", "application/xml; charset=utf-8"),
            ("accept", "application/xml, text/xml"),
        ];
        let a = self.ask(method, at, &heads, body)?;
        if a.status != 207 {
            return Err(if (200..300).contains(&a.status) {
                Error::Missing
            } else {
                self.wrong(&a)
            });
        }
        let n = xml::parse(&a.body)
            .ok_or_else(|| Error::Other(format!("{}'s answer can't be read.", self.host())))?;
        Ok((a.at, n))
    }

    fn props(&self, at: &Url, depth: &str, service: Service) -> Result<(Url, Vec<Thing>)> {
        let body = format!(
            r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:s="{}" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:cs="http://calendarserver.org/ns/" xmlns:a="http://apple.com/ns/ical/"><d:prop><d:resourcetype/><d:displayname/><d:current-user-principal/><s:{}/><c:calendar-user-address-set/><d:current-user-privilege-set/><d:sync-token/><cs:getctag/><a:calendar-color/><c:supported-calendar-component-set/></d:prop></d:propfind>"#,
            service.space(),
            service.home(),
        );
        let (at, n) = self.dav("PROPFIND", at, depth, &body)?;
        let things = n
            .all("response")
            .filter_map(|r| Thing::of(&at, r))
            .collect();
        Ok((at, things))
    }

    /// Finds the calendars or the address books of who's signed in, from any address of theirs or of the server.
    pub fn find(&self, service: Service) -> Result<Found> {
        let known = self.at(service.well_known())?;
        let mut from = vec![self.base.clone(), known];
        if self.base.path().trim_matches('/').is_empty() {
            from.reverse();
        }
        let mut why = Error::Missing;
        for at in from {
            match self.find_from(&at, service) {
                Ok(Some(f)) => return Ok(f),
                Ok(None) => {}
                Err(e @ (Error::SignIn(_) | Error::Offline(_))) => return Err(e),
                Err(e) if why == Error::Missing => why = e,
                Err(_) => {}
            }
        }
        Err(match why {
            Error::Missing => Error::Other(format!(
                "{} has no {} at that address.",
                self.host(),
                match service {
                    Service::Calendars => "calendars",
                    Service::Contacts => "address books",
                }
            )),
            e => e,
        })
    }

    fn find_from(&self, at: &Url, service: Service) -> Result<Option<Found>> {
        let (here, things) = self.props(at, "0", service)?;
        let Some(first) = things.first() else {
            return Ok(None);
        };
        let mut found = Found::default();
        let mut homes = first.homes(service);
        found.me = first.me();
        if let Some(p) = first
            .prop("current-user-principal")
            .and_then(|p| p.hrefs().into_iter().next())
        {
            let p = here.join(&p).map_err(|_| Error::Missing)?;
            let (_, them) = self.props(&p, "0", service)?;
            if let Some(t) = them.first() {
                found.me.extend(t.me());
                homes.extend(t.homes(service));
            }
        }
        if first.is(service) {
            // (the address of one calendar: only that one)
            found.home = first.url.to_string();
            found.collections = vec![first.collection()];
        } else if homes.is_empty() {
            let (_, all) = self.props(&here, "1", service)?;
            found.home = here.to_string();
            found.collections = kept(&all, service);
        }
        homes.dedup();
        for h in homes.iter().filter(|_| !first.is(service)) {
            self.trusted(h)?;
            let (_, all) = self.props(h, "1", service)?;
            if found.home.is_empty() {
                found.home = h.to_string();
            }
            found.collections.extend(kept(&all, service));
        }
        found.me.sort();
        found.me.dedup();
        Ok((!found.collections.is_empty() || !homes.is_empty()).then_some(found))
    }

    /// The calendars or address books at an address [`Client::find`] gave.
    pub fn collections(&self, service: Service, home: &str) -> Result<Vec<Collection>> {
        let at = self.at(home)?;
        let (_, all) = self.props(&at, "1", service)?;
        Ok(kept(&all, service))
    }

    /// What's new, changed and gone in a collection since `token`; everything when there's none, or the server no
    /// longer knows it.
    pub fn changes(&self, collection: &str, token: Option<&str>) -> Result<Changes> {
        let at = self.at(collection)?;
        // (a token that's too old, or a server that keeps none: everything there is)
        for t in [token, None].iter().skip(usize::from(token.is_none())) {
            match self.since(&at, *t) {
                Ok(c) => return Ok(c),
                Err(e @ (Error::SignIn(_) | Error::Offline(_))) => return Err(e),
                Err(_) => {}
            }
        }
        let body = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:"><d:prop><d:getetag/><d:resourcetype/></d:prop></d:propfind>"#;
        let (here, n) = self.dav("PROPFIND", &at, "1", body)?;
        Ok(Changes {
            whole: true,
            changed: n
                .all("response")
                .filter_map(|r| Thing::of(&here, r))
                .filter(|t| t.url.path() != here.path() && !t.is_folder())
                .map(|t| (t.url.path().to_string(), t.etag()))
                .collect(),
            ..Changes::default()
        })
    }

    fn since(&self, at: &Url, token: Option<&str>) -> Result<Changes> {
        let mut out = Changes {
            whole: token.is_none(),
            token: token.map(str::to_string),
            ..Changes::default()
        };
        // (a server may give a long list in parts)
        for _ in 0..500 {
            let body = format!(
                r#"<?xml version="1.0" encoding="utf-8"?><d:sync-collection xmlns:d="DAV:"><d:sync-token>{}</d:sync-token><d:sync-level>1</d:sync-level><d:prop><d:getetag/></d:prop></d:sync-collection>"#,
                xml::esc(out.token.as_deref().unwrap_or_default())
            );
            let (here, n) = self.dav("REPORT", at, "0", &body)?;
            let next = n
                .kid("sync-token")
                .map(|t| t.said().to_string())
                .filter(|t| !t.is_empty())
                .ok_or(Error::Missing)?;
            let mut more = false;
            for r in n.all("response") {
                let status = r.kid("status").and_then(|s| code(s.said()));
                for h in r.hrefs() {
                    let Ok(u) = here.join(&h) else { continue };
                    let path = u.path().to_string();
                    if path.trim_end_matches('/') == here.path().trim_end_matches('/') {
                        more |= status == Some(507);
                        continue;
                    }
                    out.changed.retain(|(p, _)| *p != path);
                    out.gone.retain(|p| *p != path);
                    if matches!(status, Some(404 | 410)) {
                        out.gone.push(path);
                    } else if let Some(t) = Thing::of(&here, r) {
                        out.changed.push((path, t.etag()));
                    }
                }
            }
            let stuck = out.token.as_deref() == Some(next.as_str());
            out.token = Some(next);
            if !more || stuck {
                break;
            }
        }
        Ok(out)
    }

    /// Things' text, by their paths. What isn't there any more is left out.
    pub fn get(&self, service: Service, collection: &str, paths: &[String]) -> Result<Vec<Item>> {
        let at = self.at(collection)?;
        let mut out = Vec::new();
        for some in paths.chunks(AT_ONCE) {
            let hrefs: String = some
                .iter()
                .map(|p| format!("<d:href>{}</d:href>", xml::esc(p)))
                .collect();
            let (what, data) = (service.collection(), service.data());
            let body = format!(
                r#"<?xml version="1.0" encoding="utf-8"?><s:{what}-multiget xmlns:d="DAV:" xmlns:s="{}"><d:prop><d:getetag/><s:{data}/></d:prop>{hrefs}</s:{what}-multiget>"#,
                service.space()
            );
            match self.dav("REPORT", &at, "1", &body) {
                Ok((here, n)) => {
                    for t in n.all("response").filter_map(|r| Thing::of(&here, r)) {
                        if let Some(d) = t.prop(data).filter(|d| !d.text.trim().is_empty()) {
                            out.push(Item {
                                href: t.url.path().to_string(),
                                etag: t.etag(),
                                text: d.text.clone(),
                            });
                        }
                    }
                }
                Err(e @ (Error::SignIn(_) | Error::Offline(_))) => return Err(e),
                Err(_) => {
                    for p in some {
                        match self.one(p) {
                            Ok(i) => out.push(i),
                            Err(Error::Missing) => {}
                            Err(e) => return Err(e),
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    /// One thing's text.
    pub fn one(&self, path: &str) -> Result<Item> {
        let a = self.ask("GET", &self.at(path)?, &[], "")?;
        if a.status != 200 {
            return Err(self.wrong(&a));
        }
        Ok(Item {
            href: path.to_string(),
            etag: a.etag.unwrap_or_default(),
            text: a.body,
        })
    }

    /// Writes one thing, at a path. Its new etag, when the server kept it as it was sent; none: read it again.
    pub fn put(
        &self,
        service: Service,
        path: &str,
        text: &str,
        how: Put,
    ) -> Result<Option<String>> {
        let at = self.at(path)?;
        let guard = match how {
            Put::New => ("if-none-match", "*"),
            Put::Over(e) => ("if-match", e),
        };
        let a = self.ask(
            "PUT",
            &at,
            &[("content-type", service.content()), guard],
            text,
        )?;
        match a.status {
            200..=299 => Ok(a.etag.filter(|e| !e.starts_with("W/"))),
            _ => Err(self.wrong(&a)),
        }
    }

    /// Takes one thing away, if it's still the version with that etag. Gone already is as good.
    pub fn delete(&self, path: &str, etag: &str) -> Result<()> {
        let at = self.at(path)?;
        let guard = [("if-match", etag)];
        let a = self.ask(
            "DELETE",
            &at,
            if etag.is_empty() { &[] } else { &guard },
            "",
        )?;
        match a.status {
            200..=299 | 404 | 410 => Ok(()),
            _ => Err(self.wrong(&a)),
        }
    }

    /// The path for a new thing in a collection.
    pub fn path(&self, collection: &str, name: &str) -> Result<String> {
        let mut at = self.at(collection)?;
        at.path_segments_mut()
            .map_err(|()| Error::Missing)?
            .pop_if_empty()
            .push(name);
        Ok(at.path().to_string())
    }
}

fn kept(all: &[Thing], service: Service) -> Vec<Collection> {
    all.iter()
        .filter(|t| t.is(service))
        .map(Thing::collection)
        .collect()
}

/// `HTTP/1.1 404 Not Found`
fn code(s: &str) -> Option<u16> {
    s.split_whitespace().nth(1)?.parse().ok()
}

/// A thing on the server, and the properties it has.
struct Thing {
    url: Url,
    props: Vec<Node>,
}

impl Thing {
    fn of(here: &Url, r: &Node) -> Option<Thing> {
        let url = here.join(r.kid("href")?.said()).ok()?;
        let props = r
            .all("propstat")
            .filter(|p| {
                p.kid("status")
                    .and_then(|s| code(s.said()))
                    .is_none_or(|c| (200..300).contains(&c))
            })
            .filter_map(|p| p.kid("prop").cloned())
            .collect();
        Some(Thing { url, props })
    }

    fn prop(&self, name: &str) -> Option<&Node> {
        self.props.iter().find_map(|p| p.kid(name))
    }

    fn said(&self, name: &str) -> Option<String> {
        self.prop(name)
            .map(|p| p.said().to_string())
            .filter(|s| !s.is_empty())
    }

    fn etag(&self) -> String {
        self.said("getetag").unwrap_or_default()
    }

    fn is(&self, s: Service) -> bool {
        self.prop("resourcetype")
            .is_some_and(|t| t.has(s.collection()))
    }

    fn is_folder(&self) -> bool {
        self.prop("resourcetype")
            .is_some_and(|t| t.has("collection"))
    }

    fn homes(&self, s: Service) -> Vec<Url> {
        self.prop(s.home())
            .map(|p| p.hrefs())
            .unwrap_or_default()
            .iter()
            .filter_map(|h| self.url.join(h).ok())
            .collect()
    }

    fn me(&self) -> Vec<String> {
        self.prop("calendar-user-address-set")
            .map(|p| p.hrefs())
            .unwrap_or_default()
            .iter()
            .filter_map(|h| h.to_lowercase().strip_prefix("mailto:").map(str::to_string))
            .filter(|h| h.contains('@'))
            .collect()
    }

    fn collection(&self) -> Collection {
        let colour = self.said("calendar-color").unwrap_or_default();
        let hex = |c: &str| {
            c.len() >= 7 && c.starts_with('#') && c[1..].chars().all(|x| x.is_ascii_hexdigit())
        };
        Collection {
            url: self.url.to_string(),
            name: self.said("displayname").unwrap_or_else(|| {
                let last = self.url.path().trim_end_matches('/').rsplit('/').next();
                last.unwrap_or_default().to_string()
            }),
            colour: if hex(&colour) {
                colour[..7].to_lowercase()
            } else {
                String::new()
            },
            writable: self.prop("current-user-privilege-set").is_none_or(|p| {
                ["write", "write-content", "bind", "all"]
                    .iter()
                    .any(|w| p.holds(w))
            }),
            ctag: self.said("getctag"),
            token: self.said("sync-token"),
            takes: self
                .prop("supported-calendar-component-set")
                .map(|p| {
                    p.all("comp")
                        .filter_map(|c| c.attr("name"))
                        .map(str::to_uppercase)
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
}
