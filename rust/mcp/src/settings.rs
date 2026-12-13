//! The MCP server's own settings (mcp.json in pytts's home, as Ask keeps ask.json and the notifications
//! notify.json) and its secrets, kept where pytts keeps its secrets: secrets.yml, readable by the owner only,
//! beside the AI key (the app's `SecretStore`). They are the MCP token, the Cloudflare API token and the named
//! tunnel's token. The web app sees whether the Cloudflare token is set, never the token itself.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

/// The MCP server's port when none is set: beside the web app's (8765) and the API's (8767), clear of the
/// nodes' (8790).
pub const DEFAULT_PORT: u16 = 8769;
/// The named tunnel made in the user's Cloudflare account for a new set-up (ADR-026; the names are
/// fusion_config::brand's, spelled out here: this crate doesn't depend on it).
pub const TUNNEL_NAME: &str = "fusion-mcp";
/// The names it had before: a tunnel set up under one of them is found and kept (renaming it would
/// orphan its DNS route).
pub const LEGACY_TUNNEL_NAMES: &[&str] = &["pytts-mcp"];
/// The MCP server's name (`serverInfo.name`).
pub const SERVER_NAME: &str = "fusion";

/// The secrets' names in secrets.yml.
pub const MCP_TOKEN: &str = "mcp_token";
pub const CLOUDFLARE_API_TOKEN: &str = "cloudflare_api_token";
/// The named tunnel's token (base64 of its account, id and secret, as Cloudflare makes them).
pub const TUNNEL_TOKEN: &str = "cloudflare_tunnel_token";

/// Which tunnel exposes the MCP server.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum TunnelMode {
    /// None: the MCP server is on this computer only.
    #[default]
    Off,
    /// A quick tunnel (https://<random>.trycloudflare.com), started and stopped by hand.
    Quick,
    /// The user's own tunnel and hostname, kept connected while pytts runs.
    Named,
}

/// What connects either tunnel to Cloudflare's edge.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Connector {
    /// pytts itself (cloudflare-quick-tunnel's edge connection), in its own process.
    #[default]
    Builtin,
    /// The cloudflared program, when it's installed.
    Cloudflared,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct McpSettings {
    pub enabled: bool,
    pub port: u16,
    pub tunnel: TunnelMode,
    pub connector: Connector,
    pub named: NamedSettings,
}

impl Default for McpSettings {
    fn default() -> Self {
        McpSettings {
            enabled: false,
            port: DEFAULT_PORT,
            tunnel: TunnelMode::Off,
            connector: Connector::Builtin,
            named: NamedSettings::default(),
        }
    }
}

/// The named tunnel: the user's Cloudflare account, their domain (a zone in that account) and the hostname the
/// MCP server answers at.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct NamedSettings {
    pub account_id: String,
    pub zone: String,
    pub hostname: String,
}

/// Where the secrets are kept (the app: secrets.yml).
pub trait SecretStore: Send + Sync {
    /// The secret's value ("" when it isn't set); an error when the store can't be read.
    fn get(&self, name: &str) -> Result<String, String>;
    /// Each one set, or removed when its value is ""; the rest kept.
    fn set(&self, values: &[(&str, &str)]) -> Result<(), String>;
}

/// Secrets kept in memory (tests).
#[derive(Default)]
pub struct MemorySecrets(pub Mutex<BTreeMap<String, String>>);

impl SecretStore for MemorySecrets {
    fn get(&self, name: &str) -> Result<String, String> {
        Ok(self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .cloned()
            .unwrap_or_default())
    }

    fn set(&self, values: &[(&str, &str)]) -> Result<(), String> {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for (k, v) in values {
            if v.is_empty() {
                m.remove(*k);
            } else {
                m.insert((*k).to_string(), (*v).to_string());
            }
        }
        Ok(())
    }
}

/// The secrets as they are now.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Secrets {
    /// What every MCP request must carry (Authorization: Bearer ...).
    pub token: String,
    pub cloudflare_api_token: String,
    /// The named tunnel's credentials, once made or found.
    pub tunnel: Option<TunnelCredentials>,
}

/// What a connection to Cloudflare's edge needs (the parts of a tunnel token).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TunnelCredentials {
    pub account_tag: String,
    pub tunnel_id: String,
    /// The tunnel's secret, base64.
    pub secret: String,
}

/// Where the MCP server keeps its settings and secrets.
#[derive(Clone)]
pub struct Files {
    pub home: PathBuf,
    pub secrets: Arc<dyn SecretStore>,
}

impl Files {
    pub fn settings(&self) -> PathBuf {
        self.home.join("mcp.json")
    }

    /// The settings as saved (the defaults where nothing is), and why the file couldn't be read.
    pub fn load(&self) -> (McpSettings, Option<String>) {
        match std::fs::read_to_string(self.settings()) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (McpSettings::default(), None),
            Err(e) => (
                McpSettings::default(),
                Some(format!("can't read {}: {e}", self.settings().display())),
            ),
            Ok(text) => match serde_json::from_str::<McpSettings>(&text) {
                Ok(s) => (s, None),
                Err(e) => (
                    McpSettings::default(),
                    Some(format!("{} isn't valid: {e}", self.settings().display())),
                ),
            },
        }
    }

    pub fn save(&self, s: &McpSettings) -> Result<(), String> {
        let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
        write_atomic(&self.settings(), &text, false)
    }

    /// The secrets now. A store that can't be read is an error (nothing is written over it).
    pub fn secrets_now(&self) -> Result<Secrets, String> {
        let tunnel = self.secrets.get(TUNNEL_TOKEN)?;
        Ok(Secrets {
            token: self.secrets.get(MCP_TOKEN)?,
            cloudflare_api_token: self.secrets.get(CLOUDFLARE_API_TOKEN)?,
            // a tunnel token that doesn't read is as none: the tunnel is found again and its token asked for
            tunnel: if tunnel.is_empty() {
                None
            } else {
                crate::named::parse_token(&tunnel).ok()
            },
        })
    }

    /// The MCP token: the saved one, or a new one made and saved now (on first use).
    pub fn token(&self) -> Result<String, String> {
        let token = self.secrets.get(MCP_TOKEN)?;
        if !token.is_empty() {
            return Ok(token);
        }
        self.new_token()
    }

    /// A new MCP token in place of the old one (which stops working at once).
    pub fn new_token(&self) -> Result<String, String> {
        let token = new_token()?;
        self.secrets.set(&[(MCP_TOKEN, &token)])?;
        Ok(token)
    }

    /// The Cloudflare API token ("" removes it); whether it changed.
    pub fn set_cloudflare_token(&self, token: &str) -> Result<bool, String> {
        if self.secrets.get(CLOUDFLARE_API_TOKEN)? == token {
            return Ok(false);
        }
        self.secrets.set(&[(CLOUDFLARE_API_TOKEN, token)])?;
        Ok(true)
    }

    /// The named tunnel's credentials, once made or found (as its token).
    pub fn save_tunnel(&self, c: &TunnelCredentials) -> Result<(), String> {
        self.secrets
            .set(&[(TUNNEL_TOKEN, &crate::named::make_token(c)?)])
    }
}

/// 32 random bytes, URL-safe base64 (as web.token's, which has 24).
pub fn new_token() -> Result<String, String> {
    random_b64(32, base64::engine::general_purpose::URL_SAFE_NO_PAD)
}

/// `n` random bytes in base64 of that engine.
pub fn random_b64(n: usize, engine: base64::engine::GeneralPurpose) -> Result<String, String> {
    use base64::Engine;
    let mut buf = vec![0u8; n];
    getrandom::fill(&mut buf).map_err(|e| format!("no random bytes: {e}"))?;
    Ok(engine.encode(buf))
}

/// Write a file whole or not at all (a temporary file renamed over it), as Ask's settings are written;
/// `private`: readable by the owner only.
pub fn write_atomic(path: &Path, text: &str, private: bool) -> Result<(), String> {
    use std::io::Write;
    let dir = path.parent().ok_or("no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("can't make {}: {e}", dir.display()))?;
    let tmp = dir.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default(),
        std::process::id()
    ));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut f = opts
        .open(&tmp)
        .map_err(|e| format!("can't write {}: {e}", tmp.display()))?;
    f.write_all(text.as_bytes())
        .and_then(|()| f.write_all(b"\n"))
        .and_then(|()| f.sync_all())
        .map_err(|e| format!("can't write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("can't save {}: {e}", path.display()))
}

/// A DNS name as Cloudflare takes it: lower case, labels of letters, digits and hyphens, at least two.
pub fn dns_name(text: &str) -> Option<String> {
    let name = text.trim().trim_end_matches('.').to_ascii_lowercase();
    let labels: Vec<&str> = name.split('.').collect();
    let good = |l: &&str| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    (labels.len() >= 2 && name.len() <= 253 && labels.iter().all(good)).then_some(name)
}

impl McpSettings {
    /// The settings made tidy (names in lower case), or what's wrong with them.
    pub fn checked(mut self) -> Result<McpSettings, String> {
        if self.port == 0 {
            return Err("the MCP server's port: 1 to 65535".into());
        }
        let n = &mut self.named;
        n.account_id = n.account_id.trim().to_ascii_lowercase();
        n.zone = n.zone.trim().to_ascii_lowercase();
        n.hostname = n.hostname.trim().to_ascii_lowercase();
        if !n.account_id.is_empty()
            && (n.account_id.len() != 32 || !n.account_id.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("the account ID is 32 letters and digits (Cloudflare's dashboard shows it on the domain's \
                        overview)"
                .into());
        }
        if !n.zone.is_empty() {
            n.zone = dns_name(&n.zone).ok_or("the domain: a name like example.com")?;
        }
        if !n.hostname.is_empty() {
            n.hostname =
                dns_name(&n.hostname).ok_or("the hostname: a name like mcp.example.com")?;
            if !n.zone.is_empty() && !in_zone(&n.hostname, &n.zone) {
                return Err(format!(
                    "{} isn't in {}: the hostname must be in your domain",
                    n.hostname, n.zone
                ));
            }
        }
        Ok(self)
    }

    /// What's missing for the named tunnel (empty when it can be set up).
    pub fn named_missing(&self, secrets: &Secrets) -> Vec<&'static str> {
        let n = &self.named;
        let mut out = Vec::new();
        if secrets.cloudflare_api_token.trim().is_empty() {
            out.push("a Cloudflare API token");
        }
        if n.account_id.is_empty() {
            out.push("the account ID");
        }
        if n.zone.is_empty() {
            out.push("the domain");
        }
        if n.hostname.is_empty() {
            out.push("the hostname");
        }
        out
    }
}

/// `host` is the zone itself or a name under it.
pub fn in_zone(host: &str, zone: &str) -> bool {
    host == zone
        || host
            .strip_suffix(zone)
            .is_some_and(|rest| rest.ends_with('.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("pytts-mcp-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn files(home: &Path) -> Files {
        Files {
            home: home.to_path_buf(),
            secrets: Arc::new(MemorySecrets::default()),
        }
    }

    #[test]
    fn settings_start_off_and_round_trip() {
        let home = temp_home("round");
        let files = files(&home);
        let (s, problem) = files.load();
        assert_eq!(s, McpSettings::default());
        assert!(!s.enabled);
        assert_eq!(s.port, DEFAULT_PORT);
        assert!(problem.is_none());
        let mut s = s;
        s.enabled = true;
        s.tunnel = TunnelMode::Named;
        s.connector = Connector::Cloudflared;
        s.named.hostname = "mcp.example.com".into();
        files.save(&s).unwrap();
        assert_eq!(files.load().0, s);
        let text = std::fs::read_to_string(files.settings()).unwrap();
        assert!(
            text.contains("\"tunnel\": \"named\"")
                && text.contains("\"connector\": \"cloudflared\""),
            "{text}"
        );
        assert!(
            !text.contains("token"),
            "no secret is ever in mcp.json: {text}"
        );
        std::fs::write(files.settings(), "{not json").unwrap();
        let (s, problem) = files.load();
        assert_eq!(s, McpSettings::default());
        assert!(problem.unwrap().contains("isn't valid"));
        std::fs::remove_dir_all(home).unwrap();
    }

    /// A store that can't be read.
    struct Broken;

    impl SecretStore for Broken {
        fn get(&self, _name: &str) -> Result<String, String> {
            Err("secrets.yml isn't a mapping".into())
        }
        fn set(&self, _values: &[(&str, &str)]) -> Result<(), String> {
            Err("not written".into())
        }
    }

    #[test]
    fn the_token_is_made_once_and_replaced_on_demand() {
        let store = Arc::new(MemorySecrets::default());
        let files = Files {
            home: PathBuf::from("/nonexistent"),
            secrets: store.clone(),
        };
        let first = files.token().unwrap();
        assert_eq!(first.len(), 43);
        assert!(
            first
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
        assert_eq!(files.token().unwrap(), first);
        assert_eq!(store.get(MCP_TOKEN).unwrap(), first);
        let second = files.new_token().unwrap();
        assert_ne!(second, first);
        assert_eq!(files.token().unwrap(), second);
        // the other secrets stay when the token changes
        assert!(files.set_cloudflare_token("fake-cf-token").unwrap());
        assert!(
            !files.set_cloudflare_token("fake-cf-token").unwrap(),
            "the same token isn't a change"
        );
        files.new_token().unwrap();
        assert_eq!(
            files.secrets_now().unwrap().cloudflare_api_token,
            "fake-cf-token"
        );
        let creds = TunnelCredentials {
            account_tag: "acc".into(),
            tunnel_id: "tid".into(),
            secret: "c2VjcmV0".into(),
        };
        files.save_tunnel(&creds).unwrap();
        assert_eq!(files.secrets_now().unwrap().tunnel, Some(creds));
        store.set(&[(TUNNEL_TOKEN, "not a token")]).unwrap();
        assert_eq!(
            files.secrets_now().unwrap().tunnel,
            None,
            "a token that doesn't read is as none"
        );
        // a store that can't be read: nothing is made in its place
        let files = Files {
            home: PathBuf::from("/nonexistent"),
            secrets: Arc::new(Broken),
        };
        assert!(files.token().is_err());
        assert!(files.secrets_now().is_err());
    }

    #[test]
    fn names_are_checked_and_tidied() {
        let mut s = McpSettings::default();
        s.named.account_id = " 0123456789ABCDEF0123456789abcdef ".into();
        s.named.zone = "Example.COM.".into();
        s.named.hostname = "MCP.example.com".into();
        let s = s.checked().unwrap();
        assert_eq!(s.named.account_id, "0123456789abcdef0123456789abcdef");
        assert_eq!(s.named.zone, "example.com");
        assert_eq!(s.named.hostname, "mcp.example.com");

        let mut bad = s.clone();
        bad.named.hostname = "mcp.other.org".into();
        assert!(bad.checked().unwrap_err().contains("isn't in example.com"));
        let mut bad = s.clone();
        bad.named.hostname = "notexample.com".into();
        assert!(
            bad.checked().is_err(),
            "a name that only ends the same isn't in the zone"
        );
        let mut bad = s.clone();
        bad.named.account_id = "abc".into();
        assert!(bad.checked().is_err());
        let mut bad = s.clone();
        bad.named.hostname = "bad_name.example.com".into();
        assert!(bad.checked().is_err());
        let mut bad = s.clone();
        bad.port = 0;
        assert!(bad.checked().is_err());

        assert!(in_zone("example.com", "example.com"));
        assert!(in_zone("a.b.example.com", "example.com"));
        assert!(!in_zone("badexample.com", "example.com"));
        let missing = McpSettings::default().named_missing(&Secrets::default());
        assert_eq!(missing.len(), 4);
        assert!(
            s.named_missing(&Secrets {
                cloudflare_api_token: "t".into(),
                ..Secrets::default()
            })
            .is_empty()
        );
    }
}
