//! The servers of an email address, found from the address (ADR-204): the providers most people have, then what the
//! domain says of itself (the autoconfig file Thunderbird began), then Thunderbird's own list, then who takes the
//! domain's mail (a company's address at Google or Microsoft). Only the domain is ever asked about, never the address.

use std::time::Duration;

use quick_xml::Reader;
use quick_xml::events::Event;
use serde_json::{Value, json};

/// The providers whose servers are known: their domains, how their MX ends, IMAP, SMTP, and what they're called.
struct Known {
    name: &'static str,
    domains: &'static [&'static str],
    mx: &'static [&'static str],
    imap: &'static str,
    smtp: &'static str,
}

const KNOWN: [Known; 9] = [
    Known {
        name: "Google",
        domains: &["gmail.com", "googlemail.com"],
        mx: &["google.com", "googlemail.com"],
        imap: "imap.gmail.com",
        smtp: "smtp.gmail.com:465",
    },
    Known {
        name: "Microsoft",
        domains: &["outlook.com", "hotmail.com", "live.com", "msn.com"],
        mx: &["outlook.com"],
        imap: "outlook.office365.com",
        smtp: "smtp.office365.com:587",
    },
    Known {
        name: "iCloud",
        domains: &["icloud.com", "me.com", "mac.com"],
        mx: &["icloud.com"],
        imap: "imap.mail.me.com",
        smtp: "smtp.mail.me.com:587",
    },
    Known {
        name: "Yahoo",
        domains: &["yahoo.com", "ymail.com"],
        mx: &["yahoodns.net"],
        imap: "imap.mail.yahoo.com",
        smtp: "smtp.mail.yahoo.com:465",
    },
    Known {
        name: "Fastmail",
        domains: &["fastmail.com", "fastmail.fm"],
        mx: &["messagingengine.com"],
        imap: "imap.fastmail.com",
        smtp: "smtp.fastmail.com:465",
    },
    Known {
        name: "Zoho",
        domains: &["zohomail.com"],
        mx: &["zoho.com"],
        imap: "imap.zoho.com",
        smtp: "smtp.zoho.com:465",
    },
    Known {
        name: "Zoho",
        domains: &["zohomail.eu"],
        mx: &["zoho.eu"],
        imap: "imap.zoho.eu",
        smtp: "smtp.zoho.eu:465",
    },
    Known {
        name: "GMX",
        domains: &["gmx.com"],
        mx: &[],
        imap: "imap.gmx.com",
        smtp: "mail.gmx.com:587",
    },
    Known {
        name: "AOL",
        domains: &["aol.com"],
        mx: &[],
        imap: "imap.aol.com",
        smtp: "smtp.aol.com:465",
    },
];

/// The most read of an answer, in bytes.
const MOST: u64 = 256 << 10;
/// How long each place is given to answer.
const WAIT: Duration = Duration::from_secs(5);

impl Known {
    fn said(&self, by: &str) -> Value {
        json!({"provider": self.name, "host": self.imap, "port": 993, "tls": "implicit", "smtp": self.smtp,
               "by": by})
    }
}

/// `{domain, provider, host, port, tls, smtp, by}`. `by`: `known`, `domain` (it says so itself), `thunderbird`,
/// `mx` (who takes its mail) or `guess`.
pub fn find(address: &str) -> Result<Value, String> {
    find_with(address, &fetch, &mx)
}

fn find_with(
    address: &str,
    fetch: &dyn Fn(&str) -> Option<String>,
    mx: &dyn Fn(&str) -> Vec<String>,
) -> Result<Value, String> {
    let address = address.trim();
    let (local, domain) = address
        .rsplit_once('@')
        .ok_or("Give the whole address, such as ada@example.org.")?;
    let domain = domain.trim_end_matches('.').to_ascii_lowercase();
    if local.is_empty() || !is_domain(&domain) {
        return Err(format!("{domain:?} isn't a domain's name."));
    }
    let mut v = look(&domain, fetch, mx);
    v["domain"] = json!(domain);
    Ok(v)
}

fn look(
    domain: &str,
    fetch: &dyn Fn(&str) -> Option<String>,
    mx: &dyn Fn(&str) -> Vec<String>,
) -> Value {
    if let Some(k) = KNOWN.iter().find(|k| k.domains.contains(&domain)) {
        return k.said("known");
    }
    let own = [
        format!("https://autoconfig.{domain}/mail/config-v1.1.xml"),
        format!("https://{domain}/.well-known/autoconfig/mail/config-v1.1.xml"),
    ];
    let list = |d: &str| format!("https://autoconfig.thunderbird.net/v1.1/{d}");
    let ask = |url: &str, by: &str| {
        fetch(url).and_then(|x| read(&x)).map(|mut v| {
            v["by"] = json!(by);
            v
        })
    };
    if let Some(v) = own.iter().find_map(|u| ask(u, "domain")) {
        return v;
    }
    if let Some(v) = ask(&list(domain), "thunderbird") {
        return v;
    }
    let hosts = mx(domain);
    for h in &hosts {
        let ends = |s: &&str| h == *s || h.ends_with(&format!(".{s}"));
        if let Some(k) = KNOWN.iter().find(|k| k.mx.iter().any(ends)) {
            return k.said("mx");
        }
    }
    // (a host's name without its first part, as Thunderbird asks: mx1.mail.example.net, mail.example.net, example.net)
    if let Some(h) = hosts.first() {
        let mut rest = h.as_str();
        while let Some((_, d)) = rest.split_once('.') {
            if d == domain || !is_domain(d) {
                break;
            }
            if let Some(v) = ask(&list(d), "mx") {
                return v;
            }
            rest = d;
        }
    }
    json!({"provider": null, "host": format!("imap.{domain}"), "port": 993, "tls": "implicit", "smtp": "",
           "by": "guess"})
}

/// A domain on the internet: not a number's address, nor a name of this computer or this network.
fn is_domain(d: &str) -> bool {
    let labels: Vec<&str> = d.split('.').collect();
    let ends = labels.last().copied().unwrap_or_default();
    labels.len() >= 2
        && d.len() <= 253
        && labels.iter().all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        && ends.bytes().any(|b| b.is_ascii_alphabetic())
        && !matches!(
            ends,
            "localhost" | "local" | "internal" | "lan" | "home" | "arpa"
        )
}

#[derive(Default)]
struct Server {
    kind: String,
    host: String,
    port: u16,
    socket: String,
}

/// What an autoconfig file says, when it has an IMAP server over TLS.
fn read(xml: &str) -> Option<Value> {
    let mut r = Reader::from_str(xml);
    let (mut servers, mut now): (Vec<Server>, Option<Server>) = (Vec::new(), None);
    let (mut tag, mut provider) = (String::new(), String::new());
    loop {
        match r.read_event().ok()? {
            Event::Start(e) => {
                tag = e.local_name().as_ref().to_string();
                if matches!(tag.as_str(), "incomingServer" | "outgoingServer") {
                    let kind = e
                        .attributes()
                        .flatten()
                        .find(|a| a.key.as_ref() == "type")
                        .map(|a| a.value.to_lowercase());
                    now = Some(Server {
                        kind: kind.unwrap_or_default(),
                        ..Server::default()
                    });
                }
            }
            Event::Text(t) => {
                let said = t.trim().to_string();
                if said.is_empty() {
                    continue;
                }
                match (now.as_mut(), tag.as_str()) {
                    (Some(s), "hostname") => s.host = said.to_ascii_lowercase(),
                    (Some(s), "port") => s.port = said.parse().unwrap_or(0),
                    (Some(s), "socketType") => s.socket = said.to_uppercase(),
                    (None, "displayName") if provider.is_empty() => provider = said,
                    _ => {}
                }
            }
            Event::End(e) => {
                if matches!(e.local_name().as_ref(), "incomingServer" | "outgoingServer") {
                    servers.extend(now.take());
                }
                tag.clear();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    // (never one that would have the password sent in the open)
    let pick = |kind: &str| {
        servers
            .iter()
            .filter(|s| s.kind == kind && s.port > 0 && is_domain(&s.host))
            .filter(|s| matches!(s.socket.as_str(), "SSL" | "STARTTLS"))
            .min_by_key(|s| s.socket != "SSL")
    };
    let imap = pick("imap")?;
    // (465 is TLS from the start, and any other port STARTTLS: how mail is sent from here)
    let smtp = servers
        .iter()
        .filter(|s| s.kind == "smtp" && s.port > 0 && is_domain(&s.host))
        .filter(|s| (s.port == 465) == (s.socket == "SSL") && s.socket != "PLAIN")
        .min_by_key(|s| s.port != 465)
        .map(|s| format!("{}:{}", s.host, s.port));
    Some(json!({
        "provider": (!provider.is_empty()).then(|| provider.chars().take(80).collect::<String>()),
        "host": imap.host,
        "port": imap.port,
        "tls": if imap.socket == "SSL" { "implicit" } else { "starttls" },
        "smtp": smtp.unwrap_or_default(),
    }))
}

fn fetch(url: &str) -> Option<String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(3)
        .timeout_global(Some(WAIT))
        .build()
        .into();
    agent
        .get(url)
        .call()
        .ok()?
        .body_mut()
        .with_config()
        .limit(MOST)
        .read_to_string()
        .ok()
}

/// Who takes a domain's mail, first choice first.
fn mx(domain: &str) -> Vec<String> {
    use hickory_resolver::Resolver;
    use hickory_resolver::config::{ResolverConfig, ResolverOpts};
    let mut opts = ResolverOpts::default();
    opts.timeout = WAIT;
    opts.attempts = 1;
    let config = hickory_resolver::system_conf::read_system_conf()
        .map_or_else(|_| ResolverConfig::default(), |(c, _)| c);
    let Ok(found) = Resolver::new(config, opts).and_then(|r| {
        r.mx_lookup(format!("{domain}."))
            .map_err(std::io::Error::from)
    }) else {
        return Vec::new();
    };
    let mut all: Vec<(u16, String)> = found
        .iter()
        .map(|m| {
            let host = m.exchange().to_ascii().to_ascii_lowercase();
            (m.preference(), host.trim_end_matches('.').to_string())
        })
        .collect();
    all.sort();
    all.into_iter().map(|(_, h)| h).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"<?xml version="1.0"?><clientConfig version="1.1"><emailProvider id="example.org">
        <displayName>Example Mail</displayName>
        <incomingServer type="pop3"><hostname>pop.example.org</hostname><port>995</port><socketType>SSL</socketType></incomingServer>
        <incomingServer type="imap"><hostname>plain.example.org</hostname><port>143</port><socketType>plain</socketType></incomingServer>
        <incomingServer type="imap"><hostname>Mail.example.org</hostname><port>143</port><socketType>STARTTLS</socketType>
          <username>%EMAILLOCALPART%</username></incomingServer>
        <outgoingServer type="smtp"><hostname>out.example.org</hostname><port>587</port><socketType>STARTTLS</socketType></outgoingServer>
      </emailProvider></clientConfig>"#;

    #[test]
    fn servers_are_found_in_order() {
        let none = |_: &str| None;
        let no_mx = |_: &str| Vec::new();
        let v = find_with("ada@gmail.com", &none, &no_mx).unwrap();
        assert_eq!(
            (&v["host"], &v["by"]),
            (&json!("imap.gmail.com"), &json!("known"))
        );
        // what the domain says itself; never the plain one, and never the address in what's asked
        let own = |u: &str| {
            assert!(!u.contains("ada"), "{u}");
            u.starts_with("https://autoconfig.example.org/")
                .then(|| FILE.to_string())
        };
        let v = find_with("ada@Example.org", &own, &no_mx).unwrap();
        assert_eq!(
            v,
            json!({"provider": "Example Mail", "host": "mail.example.org", "port": 143, "tls": "starttls",
                   "smtp": "out.example.org:587", "by": "domain", "domain": "example.org"})
        );
        // a company's address at Google
        let google = |_: &str| vec!["aspmx.l.google.com".to_string()];
        let v = find_with("ada@example.org", &none, &google).unwrap();
        assert_eq!(
            (&v["host"], &v["by"]),
            (&json!("imap.gmail.com"), &json!("mx"))
        );
        // a host's customers
        let host = |_: &str| vec!["mx1.mail.host.example".to_string()];
        let theirs = |u: &str| u.ends_with("/v1.1/host.example").then(|| FILE.to_string());
        let v = find_with("ada@example.org", &theirs, &host).unwrap();
        assert_eq!(
            (&v["host"], &v["by"]),
            (&json!("mail.example.org"), &json!("mx"))
        );
        let v = find_with("ada@example.org", &none, &no_mx).unwrap();
        assert_eq!(
            (&v["host"], &v["by"]),
            (&json!("imap.example.org"), &json!("guess"))
        );
        for a in [
            "ada",
            "@example.org",
            "ada@localhost",
            "ada@127.0.0.1",
            "ada@nas.local",
            "ada@x.org/y",
        ] {
            assert!(find_with(a, &none, &no_mx).is_err(), "{a}");
        }
    }
}
