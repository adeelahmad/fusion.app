//! Where a login may be used. A saved address decides, never how a page looks or what it says: a page that looks like
//! the bank and isn't gets nothing.

use serde::Serialize;
use url::{Host, Url};

/// Where a secret would go, as the computer itself says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// The app's bundle identifier.
    pub app: String,
    /// In a browser: the address of the page, or of the frame, that has the field. Empty when it couldn't be told.
    pub site: String,
}

/// How an address saved with a login is compared (Bitwarden lets the person choose).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum How {
    /// The host, and what's under it.
    Under,
    /// The host itself.
    Host,
    /// Addresses that start with it.
    Starts,
    /// This address only.
    Exact,
}

/// An address saved with a login.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Site {
    /// As it's shown: `example.com`.
    pub host: String,
    #[serde(skip)]
    pub url: Url,
    #[serde(skip)]
    pub how: How,
}

impl Site {
    /// An address as people save it, with or without its `https://`. None: not a web address.
    pub fn read(saved: &str, how: How) -> Option<Site> {
        let saved = saved.trim();
        let url = if saved.contains("://") {
            Url::parse(saved).ok()?
        } else {
            Url::parse(&format!("https://{saved}")).ok()?
        };
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        let host = shown(&url)?;
        Some(Site { host, url, how })
    }
}

/// `example.com`, or `example.com:8443`.
fn shown(url: &Url) -> Option<String> {
    let host = url.host_str()?.trim_end_matches('.');
    (!host.is_empty()).then(|| match url.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.to_string(),
    })
}

/// The browsers: an address is asked of these, always.
const BROWSERS: [&str; 20] = [
    "com.apple.safari",
    "com.apple.safaritechnologypreview",
    "com.google.chrome",
    "org.chromium.chromium",
    "org.mozilla.firefox",
    "org.mozilla.firefoxdeveloperedition",
    "org.mozilla.nightly",
    "com.microsoft.edgemac",
    "com.brave.browser",
    "com.vivaldi.vivaldi",
    "com.operasoftware.opera",
    "com.operasoftware.operagx",
    "company.thebrowser.browser",
    "company.thebrowser.dia",
    "com.kagi.kagimacos",
    "com.duckduckgo.macos.browser",
    "app.zen-browser.zen",
    "org.torproject.torbrowser",
    "net.waterfox.waterfox",
    "io.gitlab.librewolf-community",
];

fn is_browser(app: &str) -> bool {
    let app = app.to_ascii_lowercase();
    BROWSERS
        .iter()
        .any(|b| app == *b || app.strip_prefix(b).is_some_and(|r| r.starts_with('.')))
}

/// Where it is, worked out: what a permission is tied to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Spot {
    Web(Url),
    App(String),
}

impl Spot {
    /// The place, or why nothing can be used there.
    pub fn of(p: &Place) -> Result<Spot, String> {
        let site = p.site.trim();
        if site.is_empty() {
            let app = p.app.trim();
            if app.is_empty() {
                return Err("Fusion couldn't tell which app this is, so it typed nothing.".into());
            }
            if is_browser(app) {
                return Err("The browser didn't say which site this is, so Fusion typed nothing. Sign in there yourself.".into());
            }
            return Ok(Spot::App(app.to_string()));
        }
        let url = Url::parse(site).map_err(|_| {
            "Fusion couldn't read this page's address, so it typed nothing.".to_string()
        })?;
        match url.scheme() {
            "https" | "http" if url.host_str().is_some_and(|h| !h.is_empty()) => Ok(Spot::Web(url)),
            _ => Err("This page isn't a website, so Fusion typed nothing.".into()),
        }
    }

    /// What a permission is kept under: the site's scheme, host and port, or the app.
    pub fn key(&self) -> String {
        match self {
            Spot::Web(u) => u.origin().ascii_serialization(),
            Spot::App(a) => format!("app:{a}"),
        }
    }

    /// As the person knows it.
    pub fn said(&self) -> String {
        match self {
            Spot::Web(u) => shown(u).unwrap_or_default(),
            Spot::App(a) => a.clone(),
        }
    }

    pub fn is_app(&self) -> bool {
        matches!(self, Spot::App(_))
    }

    /// Whether a login with these addresses may be used here. An app has no address, so there it's the person who says.
    pub fn takes(&self, sites: &[Site]) -> bool {
        match self {
            Spot::App(_) => true,
            Spot::Web(page) => sites.iter().any(|s| fits(s, page)),
        }
    }

    /// Whether these addresses don't fit only because the page came without https.
    pub fn only_wants_https(&self, sites: &[Site]) -> bool {
        let Spot::Web(page) = self else {
            return false;
        };
        let mut safe = page.clone();
        page.scheme() == "http"
            && safe.set_scheme("https").is_ok()
            && sites.iter().any(|s| fits(s, &safe))
    }
}

fn loopback(u: &Url) -> bool {
    match u.host() {
        Some(Host::Domain(d)) => d == "localhost" || d.ends_with(".localhost"),
        Some(Host::Ipv4(a)) => a.is_loopback(),
        Some(Host::Ipv6(a)) => a.is_loopback(),
        None => false,
    }
}

fn fits(site: &Site, page: &Url) -> bool {
    let saved = &site.url;
    // Without https anybody on the way can read it. Saved as http it's the person's own router or server, and then
    // only that very host; saved without a scheme it counts as https.
    let plain = page.scheme() == "http";
    if plain && saved.scheme() != "http" && !loopback(page) {
        return false;
    }
    // A port that was saved is part of the address; one that wasn't means the usual one.
    if page.port_or_known_default() != saved.port_or_known_default()
        && !(saved.port().is_none() && page.port().is_none())
    {
        return false;
    }
    match site.how {
        How::Exact => page == saved,
        How::Starts => same_host(saved, page) && page.as_str().starts_with(saved.as_str()),
        How::Host => same_host(saved, page),
        How::Under => same_host(saved, page) || (!plain && under(saved, page)),
    }
}

fn name(u: &Url) -> Option<String> {
    u.host_str()
        .map(|h| h.trim_end_matches('.').to_ascii_lowercase())
}

fn same_host(a: &Url, b: &Url) -> bool {
    a.host().is_some() && name(a) == name(b)
}

/// `accounts.example.com` for a login saved for `example.com` or `www.example.com`. Never across a suffix that
/// strangers share (`github.io`, `co.uk`).
fn under(saved: &Url, page: &Url) -> bool {
    let (Some(Host::Domain(_)), Some(Host::Domain(_))) = (saved.host(), page.host()) else {
        return false;
    };
    let (Some(saved), Some(page)) = (name(saved), name(page)) else {
        return false;
    };
    let base = saved.strip_prefix("www.").unwrap_or(&saved);
    // (the registrable domain of the saved one: None when it is itself a public suffix)
    if psl::domain_str(base).is_none() {
        return false;
    }
    page == base
        || page
            .strip_suffix(base)
            .is_some_and(|rest| rest.ends_with('.'))
}
