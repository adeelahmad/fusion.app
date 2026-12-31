//! The web: searches through the backends in the order set (SearXNG, Brave, the model's own search,
//! DuckDuckGo's HTML page), each failing one skipped for a while, and pages read as text. Pages only come
//! from public addresses: the host is looked up first and every address it has must be public, and so
//! must every redirect's (a page can't lead the server to this machine or the local network), unless the
//! host is on the allowlist. Size and time are capped.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use scraper::{ElementRef, Html, Node, Selector};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::llm::{Client, Endpoint};
use crate::retry::{Breakers, Failure, Policy, retry_after, short, with_retries};
use crate::settings::{Backend, Secrets, WebSettings};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct WebHit {
    pub title: String,
    pub url: String,
    pub snippet: String,
    pub backend: String,
}

const UA: &str = "Mozilla/5.0 (compatible; fusion-ask/1.0; +https://github.com/pytts)";

/// Everything a search needs.
pub struct Searcher<'a> {
    pub http: &'a reqwest::Client,
    pub settings: &'a WebSettings,
    pub secrets: &'a Secrets,
    pub breakers: &'a Breakers,
    /// The run's model, for its provider's own search.
    pub model: Option<(&'a Client, &'a Endpoint, &'a str)>,
}

/// Results, and notes on the backends that didn't answer.
pub struct Found {
    pub hits: Vec<WebHit>,
    pub backend: String,
    pub summary: String,
    pub notes: Vec<String>,
}

pub fn label(name: &str) -> &'static str {
    match name {
        "searxng" => "SearXNG",
        "brave" => "Brave",
        "model" => "the model's own search",
        "duckduckgo" => "DuckDuckGo",
        _ => "?",
    }
}

/// A search asked of a SearXNG server, signed in when it has a user name.
pub(crate) fn searxng_request(
    http: &reqwest::Client,
    b: &Backend,
    password: &str,
    q: &str,
) -> reqwest::RequestBuilder {
    let req = http
        .get(format!("{}/search", b.url.trim_end_matches('/')))
        .query(&[("q", q), ("format", "json")])
        .header("user-agent", UA);
    if b.user.is_empty() {
        req
    } else {
        req.basic_auth(&b.user, Some(password))
    }
}

impl Searcher<'_> {
    /// Why a backend can't be used now ('' when it can).
    pub fn unusable(&self, name: &str) -> String {
        let Some(b) = self.settings.backend(name) else {
            return "unknown".into();
        };
        if !b.enabled {
            return "turned off".into();
        }
        match name {
            "searxng" if b.url.is_empty() => "no address set".into(),
            "brave" if self.secrets.brave_key.is_empty() => "no API key set".into(),
            "model" => match self.model {
                None => "no model".into(),
                Some((_, ep, _)) => {
                    if ep.provider == "anthropic"
                        || ep.provider == "openai"
                        || ep.base_url.contains("generativelanguage.googleapis.com")
                    {
                        String::new()
                    } else {
                        format!("{} has no web search of its own", ep.label)
                    }
                }
            },
            _ => String::new(),
        }
    }

    pub async fn search(
        &self,
        query: &str,
        cancel: &CancellationToken,
        note: &(dyn Fn(Value) + Send + Sync),
    ) -> Result<Found, String> {
        let limit = self.settings.results;
        let mut notes = Vec::new();
        for name in &self.settings.order {
            let why = self.unusable(name);
            if !why.is_empty() {
                continue;
            }
            if let Some(rest) = self.breakers.resting(name) {
                notes.push(format!(
                    "{} skipped: it kept failing (tried again in {} s)",
                    label(name),
                    rest.as_secs()
                ));
                continue;
            }
            let got = match name.as_str() {
                "searxng" => self.searxng(query, limit, cancel, note).await,
                "brave" => self.brave(query, limit, cancel, note).await,
                "duckduckgo" => self.duckduckgo(query, limit, cancel, note).await,
                "model" => match self.model {
                    Some((client, ep, model)) => {
                        client
                            .web_search(ep, model, query, limit, cancel, note)
                            .await
                    }
                    None => continue,
                },
                _ => continue,
            };
            match got {
                Err(e) if e.cancelled => return Err("stopped".into()),
                Err(e) => {
                    self.breakers.failed(name);
                    let n = format!("{} didn't answer: {}", label(name), short(&e.message, 200));
                    note(json!({"type": "note", "text": n}));
                    notes.push(n);
                }
                Ok((hits, _)) if hits.is_empty() => {
                    self.breakers.ok(name);
                    notes.push(format!("{} found nothing", label(name)));
                }
                Ok((hits, summary)) => {
                    self.breakers.ok(name);
                    let hits = hits
                        .into_iter()
                        .map(|h| WebHit {
                            backend: name.clone(),
                            ..h
                        })
                        .take(limit)
                        .collect();
                    return Ok(Found {
                        hits,
                        backend: name.clone(),
                        summary,
                        notes,
                    });
                }
            }
        }
        if notes.is_empty() {
            return Err("no web search is set up: Settings › Search and chats (SearXNG's address, a Brave key, or DuckDuckGo on)".into());
        }
        Ok(Found {
            hits: Vec::new(),
            backend: String::new(),
            summary: String::new(),
            notes,
        })
    }

    async fn get_json(&self, who: &str, req: reqwest::RequestBuilder) -> Result<Value, Failure> {
        let r = req
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| Failure::network(who, &e))?;
        let status = r.status().as_u16();
        let after = retry_after(r.headers().get("retry-after").and_then(|v| v.to_str().ok()));
        let text = r.text().await.map_err(|e| Failure::network(who, &e))?;
        if !(200..300).contains(&status) {
            let mut f = Failure::http(who, status, &text, after);
            if who == "SearXNG" && status == 403 {
                f.message.push_str(" (SearXNG answers JSON only with `json` under search: formats: in its settings.yml)");
            }
            return Err(f);
        }
        serde_json::from_str(&text)
            .map_err(|_| Failure::transient(format!("{who}: the answer isn't JSON")))
    }

    async fn searxng(
        &self,
        q: &str,
        limit: usize,
        cancel: &CancellationToken,
        note: &(dyn Fn(Value) + Send + Sync),
    ) -> Result<(Vec<WebHit>, String), Failure> {
        let b = &self.settings.searxng;
        with_retries(&Policy::quick(), cancel, note, |_| async move {
            let req = searxng_request(self.http, b, &self.secrets.searxng_password, q);
            let doc = self.get_json("SearXNG", req).await?;
            let hits = doc
                .get("results")
                .and_then(Value::as_array)
                .map(|rs| {
                    rs.iter()
                        .filter_map(|r| {
                            Some(WebHit {
                                title: r.get("title")?.as_str()?.trim().into(),
                                url: r.get("url")?.as_str()?.into(),
                                snippet: short(
                                    r.get("content").and_then(Value::as_str).unwrap_or_default(),
                                    400,
                                ),
                                backend: String::new(),
                            })
                        })
                        .take(limit)
                        .collect()
                })
                .unwrap_or_default();
            Ok((hits, String::new()))
        })
        .await
    }

    async fn brave(
        &self,
        q: &str,
        limit: usize,
        cancel: &CancellationToken,
        note: &(dyn Fn(Value) + Send + Sync),
    ) -> Result<(Vec<WebHit>, String), Failure> {
        let url = self.settings.brave.url.clone();
        let key = self.secrets.brave_key.clone();
        with_retries(&Policy::quick(), cancel, note, |_| {
            let (url, key) = (url.clone(), key.clone());
            async move {
                let req = self
                    .http
                    .get(url)
                    .query(&[("q", q.to_string()), ("count", limit.min(20).to_string())])
                    .header("accept", "application/json")
                    .header("x-subscription-token", key);
                let doc = self.get_json("Brave", req).await?;
                let hits = doc
                    .pointer("/web/results")
                    .and_then(Value::as_array)
                    .map(|rs| {
                        rs.iter()
                            .filter_map(|r| {
                                Some(WebHit {
                                    title: r.get("title")?.as_str()?.trim().into(),
                                    url: r.get("url")?.as_str()?.into(),
                                    snippet: short(
                                        &strip_tags(
                                            r.get("description")
                                                .and_then(Value::as_str)
                                                .unwrap_or_default(),
                                        ),
                                        400,
                                    ),
                                    backend: String::new(),
                                })
                            })
                            .take(limit)
                            .collect()
                    })
                    .unwrap_or_default();
                Ok((hits, String::new()))
            }
        })
        .await
    }

    async fn duckduckgo(
        &self,
        q: &str,
        limit: usize,
        cancel: &CancellationToken,
        note: &(dyn Fn(Value) + Send + Sync),
    ) -> Result<(Vec<WebHit>, String), Failure> {
        let url = self.settings.duckduckgo.url.clone();
        with_retries(&Policy::quick(), cancel, note, |_| {
            let url = url.clone();
            async move {
                let r = self
                    .http
                    .post(url)
                    .form(&[("q", q), ("kl", "wt-wt")])
                    .header("user-agent", UA)
                    .timeout(Duration::from_secs(15))
                    .send()
                    .await
                    .map_err(|e| Failure::network("DuckDuckGo", &e))?;
                let status = r.status().as_u16();
                let text = r
                    .text()
                    .await
                    .map_err(|e| Failure::network("DuckDuckGo", &e))?;
                if !(200..300).contains(&status) {
                    return Err(Failure::http(
                        "DuckDuckGo",
                        status,
                        &strip_tags(&text),
                        None,
                    ));
                }
                duckduckgo_results(&text, limit).map(|h| (h, String::new()))
            }
        })
        .await
    }
}

/// Results from DuckDuckGo's HTML page; its "are you a robot" page is a failure, not "nothing found".
pub fn duckduckgo_results(html: &str, limit: usize) -> Result<Vec<WebHit>, Failure> {
    let doc = Html::parse_document(html);
    let sel = |s: &str| Selector::parse(s).map_err(|_| Failure::fatal("bad selector"));
    let result = sel(".result")?;
    let link = sel("a.result__a")?;
    let snip = sel(".result__snippet")?;
    let mut hits = Vec::new();
    for r in doc.select(&result) {
        if r.value().classes().any(|c| c == "result--ad") {
            continue;
        }
        let Some(a) = r.select(&link).next() else {
            continue;
        };
        let href = a.value().attr("href").unwrap_or_default();
        let url = unwrap_redirect(href);
        if url.is_empty() || url.contains("duckduckgo.com/y.js") {
            continue;
        }
        hits.push(WebHit {
            title: collapse(&a.text().collect::<String>()),
            url,
            snippet: short(
                &collapse(
                    &r.select(&snip)
                        .next()
                        .map(|s| s.text().collect::<String>())
                        .unwrap_or_default(),
                ),
                400,
            ),
            backend: String::new(),
        });
        if hits.len() >= limit {
            break;
        }
    }
    if hits.is_empty()
        && (html.contains("anomaly") || html.contains("captcha") || html.contains("challenge-form"))
    {
        return Err(Failure::fatal(
            "DuckDuckGo asked to prove this isn't a robot: try another backend",
        ));
    }
    Ok(hits)
}

/// DuckDuckGo's links go through //duckduckgo.com/l/?uddg=<the address>.
fn unwrap_redirect(href: &str) -> String {
    let full = if href.starts_with("//") {
        format!("https:{href}")
    } else {
        href.to_string()
    };
    if let Ok(u) = url::Url::parse(&full) {
        if u.host_str().is_some_and(|h| h.ends_with("duckduckgo.com"))
            && u.path().starts_with("/l/")
            && let Some((_, v)) = u.query_pairs().find(|(k, _)| k == "uddg")
        {
            return v.into_owned();
        }
        if matches!(u.scheme(), "http" | "https") {
            return full;
        }
    }
    String::new()
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for c in s.chars() {
        match c {
            '<' => inside = true,
            '>' => inside = false,
            _ if !inside => out.push(c),
            _ => {}
        }
    }
    collapse(
        &out.replace("&amp;", "&")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&lt;", "<")
            .replace("&gt;", ">"),
    )
}

/// Whether an address is on the public internet (not this machine, a private or link-local network,
/// shared address space, multicast, documentation or reserved ranges).
pub fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || v.is_broadcast()
                || v.is_multicast()
                || v.is_unspecified()
                || v.is_documentation()
                || o[0] == 0
                || (o[0] == 100 && (64..=127).contains(&o[1]))
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || (o[0] == 198 && (18..=19).contains(&o[1]))
                || o[0] >= 240)
        }
        IpAddr::V6(v) => {
            if let Some(m) = v.to_ipv4_mapped() {
                return public(IpAddr::V4(m));
            }
            let s = v.segments();
            !(v.is_loopback()
                || v.is_unspecified()
                || v.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
                || (s[0] == 0x2001 && s[1] == 0x0db8)
                || (s[0] == 0x64 && s[1] == 0xff9b))
        }
    }
}

/// A page read as text.
#[derive(Debug, Clone, Serialize)]
pub struct Page {
    pub url: String,
    pub title: String,
    pub text: String,
    pub truncated: bool,
}

/// What an address answered with, as it came.
#[derive(Debug, Clone)]
pub struct Fetched {
    /// Where it was in the end, after redirects.
    pub url: url::Url,
    /// The content type, in lower case.
    pub kind: String,
    pub body: Vec<u8>,
    /// There was more than `max_bytes`.
    pub cut: bool,
}

/// Whether a content type is text a page can be read from.
fn textual(kind: &str) -> bool {
    kind.contains("html")
        || kind.starts_with("text/")
        || kind.contains("json")
        || kind.contains("xml")
}

/// Read a page as text: what [`fetch`] brings, at most `max_page_kb`.
pub async fn read_page(
    settings: &WebSettings,
    address: &str,
    max_chars: usize,
    cancel: &CancellationToken,
) -> Result<Page, String> {
    let max_bytes = (settings.max_page_kb as usize) * 1024;
    let got = fetch(settings, address, max_bytes, textual, cancel).await?;
    let raw = String::from_utf8_lossy(&got.body).into_owned();
    let (title, text) = if got.kind.contains("html") {
        html_text(&raw)
    } else {
        (String::new(), raw)
    };
    let truncated = got.cut || text.chars().count() > max_chars;
    let text: String = text.chars().take(max_chars).collect();
    Ok(Page {
        url: got.url.to_string(),
        title,
        text,
        truncated,
    })
}

/// Fetch an address: http(s) only, public addresses only (checked after DNS, on every redirect, and pinned so
/// the connection goes where the check looked), at most `max_bytes`, 20 s and a second for each MB; `wanted` says which content
/// types are read.
pub async fn fetch(
    settings: &WebSettings,
    address: &str,
    max_bytes: usize,
    wanted: fn(&str) -> bool,
    cancel: &CancellationToken,
) -> Result<Fetched, String> {
    let mut url =
        url::Url::parse(address.trim()).map_err(|_| format!("{address} isn't a web address"))?;
    for _hop in 0..6 {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(format!(
                "only http and https pages are read ({})",
                url.scheme()
            ));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err("addresses with a user name or password aren't read".into());
        }
        let host = url
            .host_str()
            .ok_or("no host")?
            .trim_matches(['[', ']'])
            .to_lowercase();
        let port = url.port_or_known_default().unwrap_or(443);
        let allowed = settings.allow_hosts.contains(&host);
        let addrs: Vec<SocketAddr> = match host.parse::<IpAddr>() {
            Ok(ip) => vec![SocketAddr::new(ip, port)],
            Err(_) => tokio::net::lookup_host((host.as_str(), port))
                .await
                .map_err(|_| {
                    format!(
                        "can't find {host}: check the address, and that this computer is online"
                    )
                })?
                .collect(),
        };
        if addrs.is_empty() {
            return Err(format!("can't find {host}"));
        }
        if !allowed && let Some(bad) = addrs.iter().find(|a| !public(a.ip())) {
            return Err(format!(
                "{host} is on this machine or a private network ({}): pages are read only from the public web (Settings › Search and chats lists hosts allowed anyway)",
                bad.ip()
            ));
        }
        let mut b = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20 + (max_bytes as u64 >> 20)))
            .user_agent(UA);
        if host.parse::<IpAddr>().is_err() {
            b = b.resolve_to_addrs(&host, &addrs);
        }
        let client = b.build().map_err(|e| e.to_string())?;
        let send = client
            .get(url.clone())
            .header(
                "accept",
                "text/html,application/xhtml+xml,text/plain,application/json;q=0.9,*/*;q=0.5",
            )
            .send();
        let r = tokio::select! {
            r = send => r.map_err(|e| format!("can't read {url}: {e}"))?,
            () = cancel.cancelled() => return Err("stopped".into()),
        };
        if r.status().is_redirection() {
            let to = r
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or("a redirect without a place")?;
            url = url.join(to).map_err(|_| format!("a bad redirect: {to}"))?;
            continue;
        }
        if !r.status().is_success() {
            return Err(format!("{url} answered {}", r.status()));
        }
        let kind = r
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("text/html")
            .to_lowercase();
        if !wanted(&kind) {
            return Err(format!("{url} is {kind}, not a page with text"));
        }
        let mut body = Vec::new();
        let mut stream = r.bytes_stream();
        let mut cut = false;
        use futures_util::StreamExt;
        while let Some(chunk) = tokio::select! {
            c = stream.next() => c,
            () = cancel.cancelled() => return Err("stopped".into()),
        } {
            let chunk = chunk.map_err(|e| format!("reading {url}: {e}"))?;
            body.extend_from_slice(&chunk);
            if body.len() >= max_bytes {
                body.truncate(max_bytes);
                cut = true;
                break;
            }
        }
        return Ok(Fetched {
            url,
            kind,
            body,
            cut,
        });
    }
    Err("too many redirects".into())
}

const SKIP: [&str; 13] = [
    "script", "style", "noscript", "template", "svg", "iframe", "nav", "footer", "header", "aside",
    "form", "button", "select",
];
const BLOCK: [&str; 22] = [
    "p",
    "div",
    "br",
    "li",
    "ul",
    "ol",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "tr",
    "table",
    "section",
    "article",
    "pre",
    "blockquote",
    "main",
    "dd",
    "dt",
    "figcaption",
];

/// A page's title and its readable text: the article or main part when there is one, without scripts,
/// menus and footers, a line per block.
pub fn html_text(html: &str) -> (String, String) {
    let doc = Html::parse_document(html);
    let title = Selector::parse("title")
        .ok()
        .and_then(|s| doc.select(&s).next())
        .map(|t| collapse(&t.text().collect::<String>()))
        .unwrap_or_default();
    let mut best = doc.root_element();
    for s in ["article", "main", "[role=main]", "body"] {
        if let Ok(sel) = Selector::parse(s)
            && let Some(e) = doc
                .select(&sel)
                .max_by_key(|e| e.text().map(str::len).sum::<usize>())
            && e.text().map(str::len).sum::<usize>() > 200
        {
            best = e;
            break;
        }
    }
    let mut out = String::new();
    walk(best, &mut out);
    let mut lines: Vec<String> = Vec::new();
    for l in out.lines() {
        let c = collapse(l);
        if !c.is_empty() && lines.last() != Some(&c) {
            lines.push(c);
        }
    }
    (title, lines.join("\n"))
}

fn walk(e: ElementRef, out: &mut String) {
    for child in e.children() {
        match child.value() {
            Node::Text(t) => out.push_str(t),
            Node::Element(el) => {
                let name = el.name();
                if SKIP.contains(&name) {
                    continue;
                }
                let block = BLOCK.contains(&name);
                if block {
                    out.push('\n');
                }
                if let Some(c) = ElementRef::wrap(child) {
                    walk(c, out);
                }
                if block {
                    out.push('\n');
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_addresses_are_not_public() {
        for a in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
        ] {
            assert!(!public(a.parse().unwrap()), "{a}");
        }
        for a in ["1.1.1.1", "142.250.70.14", "2606:4700:4700::1111"] {
            assert!(public(a.parse().unwrap()), "{a}");
        }
    }

    #[test]
    fn pages_become_text() {
        let html = "<html><head><title> A  page </title><script>x()</script></head><body><nav>Home | About</nav>
            <article><h1>Lahore</h1><p>Lahore is the capital of Punjab, a city of gardens and old streets, with a long history
            and many stories told about it over the years by those who lived there.</p><p>Second   para.</p></article>
            <footer>c 2026</footer></body></html>";
        let (title, text) = html_text(html);
        assert_eq!(title, "A page");
        assert!(text.starts_with("Lahore\nLahore is the capital"), "{text}");
        assert!(text.ends_with("Second para."));
        assert!(!text.contains("Home") && !text.contains("x()") && !text.contains("2026"));
    }

    #[test]
    fn duckduckgo_links_are_unwrapped() {
        let html = r#"<div class="result results_links"><a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fa%3Fb%3D1&rut=x">Example <b>A</b></a>
            <a class="result__snippet">The <b>first</b> one.</a></div>
            <div class="result result--ad"><a class="result__a" href="https://ads.example/">Ad</a></div>"#;
        let hits = duckduckgo_results(html, 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].url, "https://example.com/a?b=1");
        assert_eq!(
            (hits[0].title.as_str(), hits[0].snippet.as_str()),
            ("Example A", "The first one.")
        );
        assert!(duckduckgo_results("<div class=anomaly-modal>robot?</div>", 5).is_err());
    }

    #[tokio::test]
    async fn pages_on_this_machine_are_refused() {
        let s = WebSettings::default();
        let c = CancellationToken::new();
        let e = read_page(&s, "http://127.0.0.1:18931/x", 1000, &c)
            .await
            .unwrap_err();
        assert!(e.contains("private network"), "{e}");
        let e = read_page(&s, "file:///etc/passwd", 1000, &c)
            .await
            .unwrap_err();
        assert!(e.contains("only http"), "{e}");
        let e = read_page(&s, "http://user:pw@example.com/", 1000, &c)
            .await
            .unwrap_err();
        assert!(e.contains("user name"), "{e}");
    }
}
