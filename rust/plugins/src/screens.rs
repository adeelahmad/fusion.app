//! A plugin's own screens and theme (ADR-027's UI, ADR-162).
//!
//! - `ui.pages` and `ui.panels` name HTML files in the plugin's folder. Fusion shows one in a frame with an origin
//!   of its own (`sandbox="allow-scripts allow-forms"`, never `allow-same-origin`), so it reads nothing of the app:
//!   not its page, its storage or its sign-in.
//! - Fusion answers a screen as one document: the scripts, styles and pictures it names in its own folder are put
//!   in it, and the [`CSP`] lets it load nothing else, from Fusion or from anywhere.
//! - It asks Fusion for data through `fusion.api(method, path, body)`, a message to the app around it, which
//!   makes the call as this plugin: only the calls its `permissions.api` names and the owner allowed
//!   ([`crate::access`]).
//! - `ui.theme` is a style sheet for the app itself: checked, never run ([`clean_css`]).

use std::path::Path;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::folder::{Plugin, inside};

/// What a screen may load: only what is inside it.
pub const CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
                       img-src data: blob:; media-src data: blob:; font-src data:; form-action 'none'; \
                       base-uri 'none'";

const MAX_FILE: u64 = 4 << 20;
const MAX_SCREEN: usize = 16 << 20;
const MAX_CSS: u64 = 512 << 10;

/// The script every screen starts with: `window.fusion`.
const CLIENT: &str = include_str!("screen_client.js");

/// One page or panel.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Screen {
    pub id: String,
    pub title: String,
    /// An HTML file in the plugin's folder.
    pub file: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub doc: String,
    /// A panel: the kinds of file it's shown beside (`audio`, `document`); none: every kind.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<String>,
}

/// A plugin's screens and theme.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ui {
    /// Pages of their own, under Automate › Plugin pages.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<Screen>,
    /// Panels beside a file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub panels: Vec<Screen>,
    /// A style sheet for the app, used when the owner picks it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
}

impl Ui {
    pub fn is_empty(&self) -> bool {
        self.pages.is_empty() && self.panels.is_empty() && self.theme.is_none()
    }

    /// The page or panel called `id`.
    pub fn screen(&self, id: &str) -> Option<&Screen> {
        self.pages.iter().chain(&self.panels).find(|s| s.id == id)
    }

    /// What's wrong with it, as (where, what).
    pub fn check(&self, dir: &Path) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for (what, list) in [("pages", &self.pages), ("panels", &self.panels)] {
            for (i, s) in list.iter().enumerate() {
                let at = format!("ui.{what}[{i}]");
                let plain = !s.id.is_empty()
                    && s.id.len() <= 64
                    && s.id
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-_".contains(c));
                if !plain {
                    out.push((
                        at.clone(),
                        format!(
                            "`{}` isn't an id (lower-case letters, digits, `_` and `-`)",
                            s.id
                        ),
                    ));
                }
                if !seen.insert(&s.id) {
                    out.push((at.clone(), format!("two screens are called `{}`", s.id)));
                }
                if s.title.trim().is_empty() {
                    out.push((at.clone(), "it has no title".into()));
                }
                if let Err(e) = inside(dir, &s.file) {
                    out.push((at, e));
                }
            }
        }
        if let Some(t) = &self.theme
            && let Err(e) = inside(dir, t)
                .and_then(|p| read(&p, MAX_CSS))
                .and_then(|css| clean_css(&css))
        {
            out.push(("ui.theme".into(), e));
        }
        out
    }
}

fn read(p: &Path, cap: u64) -> Result<String, String> {
    let size = std::fs::metadata(p)
        .map_err(|e| format!("{}: {e}", p.display()))?
        .len();
    if size > cap {
        return Err(format!("{} is over {} KB", p.display(), cap >> 10));
    }
    std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))
}

/// A theme's CSS, without its comments; Err when it could load something or hide what it does. A style sheet can
/// read nothing back unless it may load an address, so every way to name one is refused (but `url(data:…)`).
pub fn clean_css(css: &str) -> Result<String, String> {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(i) = rest.find("/*") {
        out.push_str(&rest[..i]);
        out.push(' ');
        rest = match rest[i + 2..].find("*/") {
            Some(j) => &rest[i + 2 + j + 2..],
            None => "",
        };
    }
    out.push_str(rest);
    let low = out.to_ascii_lowercase();
    if low.contains('\\') {
        return Err("a theme can't use `\\` escapes".into());
    }
    if low.contains('<') {
        return Err("a theme can't hold `<`".into());
    }
    for bad in [
        "@import",
        "@namespace",
        "@document",
        "image-set(",
        "image(",
        "src(",
        "expression(",
        "-moz-binding",
        "behavior:",
    ] {
        if low.contains(bad) {
            return Err(format!("a theme can't use `{bad}`"));
        }
    }
    let mut at = 0;
    while let Some(i) = low[at..].find("url(") {
        let from = at + i + 4;
        let inner = low[from..].trim_start().trim_start_matches(['"', '\'']);
        if !inner.starts_with("data:image/") && !inner.starts_with("data:font/") {
            return Err("a theme can only use url() with data:image/ or data:font/".into());
        }
        at = from;
    }
    Ok(out)
}

/// The plugin's theme, checked.
pub fn theme(p: &Plugin) -> Result<String, String> {
    let file =
        p.ui.theme
            .as_deref()
            .ok_or_else(|| format!("`{}` has no theme", p.id))?;
    clean_css(&read(&inside(&p.dir, file)?, MAX_CSS)?)
}

/// One attribute of a tag's text (`src="a.js"`).
fn attr(tag: &str, name: &str) -> Option<String> {
    let low = tag.to_ascii_lowercase();
    let mut at = 0;
    while let Some(i) = low[at..].find(name) {
        let start = at + i;
        at = start + name.len();
        let alone =
            low[..start].ends_with(|c: char| c.is_ascii_whitespace() || c == '"' || c == '\'');
        let after = tag[at..].trim_start();
        let Some(v) = after.strip_prefix('=').filter(|_| alone) else {
            continue;
        };
        let v = v.trim_start();
        let quoted = ['"', '\'']
            .iter()
            .find_map(|q| v.strip_prefix(*q)?.split_once(*q));
        return Some(match quoted {
            Some((v, _)) => v.to_string(),
            None => v
                .split(|c: char| c.is_ascii_whitespace() || c == '>')
                .next()
                .unwrap_or("")
                .trim_end_matches('/')
                .to_string(),
        });
    }
    None
}

/// Whether an address names a file beside the screen.
fn is_local(a: &str) -> bool {
    !a.is_empty() && !a.contains(':') && !a.starts_with(['/', '#', '?'])
}

fn mime_of(name: &str) -> Option<&'static str> {
    let ext = name.rsplit('.').next()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        _ => return None,
    })
}

/// A screen as one document: what it names in the plugin's folder put in it, and `window.fusion` first.
pub fn document(p: &Plugin, id: &str) -> Result<String, String> {
    let s =
        p.ui.screen(id)
            .ok_or_else(|| format!("`{}` has no screen `{id}`", p.id))?;
    let file = inside(&p.dir, &s.file)?;
    let html = read(&file, MAX_FILE)?;
    let base = Path::new(&s.file)
        .parent()
        .unwrap_or(Path::new(""))
        .to_path_buf();
    let beside = |name: &str| -> Result<std::path::PathBuf, String> {
        let name = name.split(['?', '#']).next().unwrap_or(name);
        inside(
            &p.dir,
            &base.join(name.trim_start_matches("./")).to_string_lossy(),
        )
    };
    // (ASCII only: every byte keeps its place)
    let low = html.to_ascii_lowercase();
    let mut out = format!(
        "<!doctype html>\n<meta charset=\"utf-8\">\n<meta http-equiv=\"Content-Security-Policy\" content=\"{CSP}\">\n\
         <script>{CLIENT}</script>\n"
    );
    let mut at = 0;
    while let Some(i) = low[at..].find('<') {
        let start = at + i;
        out.push_str(&html[at..start]);
        let end = low[start..].find('>').map_or(html.len(), |e| start + e + 1);
        let tag = &html[start..end];
        let is = |n: &str| {
            low[start + 1..].starts_with(n)
                && !low[start + 1 + n.len()..]
                    .starts_with(|c: char| c.is_ascii_alphanumeric() || c == '-')
        };
        at = end;
        if is("script") {
            let close = low[end..].find("</script").map_or(html.len(), |c| end + c);
            let after = low[close..].find('>').map_or(html.len(), |c| close + c + 1);
            match attr(tag, "src").filter(|a| is_local(a)) {
                Some(src) => {
                    let js = read(&beside(&src)?, MAX_FILE)?
                        .replace("</script", "<\\/script")
                        .replace("<!--", "<\\!--");
                    let module =
                        attr(tag, "type").is_some_and(|t| t.eq_ignore_ascii_case("module"));
                    out.push_str(if module {
                        "<script type=\"module\">"
                    } else {
                        "<script>"
                    });
                    out.push_str(&js);
                    out.push_str("</script>");
                }
                None => out.push_str(&html[start..after]),
            }
            at = after;
        } else if is("link")
            && attr(tag, "rel").is_some_and(|r| r.eq_ignore_ascii_case("stylesheet"))
        {
            if let Some(href) = attr(tag, "href").filter(|a| is_local(a)) {
                let css = read(&beside(&href)?, MAX_FILE)?.replace("</style", "<\\/style");
                out.push_str("<style>");
                out.push_str(&css);
                out.push_str("</style>");
            }
        } else if is("img")
            && let Some(src) = attr(tag, "src").filter(|a| is_local(a))
            && let Some(mime) = mime_of(&src)
        {
            let f = beside(&src)?;
            let bytes = std::fs::read(&f).map_err(|e| format!("{}: {e}", f.display()))?;
            let data = base64::engine::general_purpose::STANDARD.encode(bytes);
            out.push_str(&tag.replacen(&src, &format!("data:{mime};base64,{data}"), 1));
        } else if !is("!doctype") {
            out.push_str(tag);
        }
        if out.len() > MAX_SCREEN {
            return Err(format!("the screen `{id}` is over {} MB", MAX_SCREEN >> 20));
        }
    }
    out.push_str(&html[at..]);
    Ok(out)
}

/// The screens of every plugin, for the app's menus.
pub fn listed(plugins: &[Plugin]) -> Value {
    let of = |pick: fn(&Ui) -> &Vec<Screen>| -> Vec<Value> {
        plugins
            .iter()
            .flat_map(|p| {
                pick(&p.ui).iter().map(move |s| {
                    json!({"plugin": p.id, "plugin_name": if p.name.is_empty() { &p.id } else { &p.name },
                           "id": s.id, "title": s.title, "doc": s.doc, "kinds": s.kinds})
                })
            })
            .collect()
    };
    let themes: Vec<Value> = plugins
        .iter()
        .filter(|p| p.ui.theme.is_some())
        .map(|p| json!({"plugin": p.id, "name": if p.name.is_empty() { &p.id } else { &p.name }}))
        .collect();
    json!({"pages": of(|u| &u.pages), "panels": of(|u| &u.panels), "themes": themes})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_theme_can_load_nothing() {
        assert_eq!(
            clean_css("/* hi */ :root { --a: #fff }")
                .as_deref()
                .map(str::trim),
            Ok(":root { --a: #fff }")
        );
        assert!(clean_css("a { background: url(\"data:image/png;base64,AA\") }").is_ok());
        for bad in [
            "@import 'https://x.org/a.css';",
            "a { background: url(https://x.org/?q) }",
            "a { background: url( 'https://x.org/?q' ) }",
            "a { background: image-set('https://x.org/?q' 1x) }",
            "a { background: u\\72l(https://x.org) }",
            "@imp/**/ort 'x'; a { b: u/**/rl(https://x.org) } @IMPORT 'y'",
            "</style><script>",
            "a { background: url(data:text/html,x) }",
        ] {
            assert!(clean_css(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_tags_attributes() {
        assert_eq!(
            attr("<script defer src=\"a.js\">", "src").as_deref(),
            Some("a.js")
        );
        assert_eq!(
            attr("<img data-src='x' src=b.png/>", "src").as_deref(),
            Some("b.png")
        );
        assert_eq!(attr("<script>", "src"), None);
        assert!(
            is_local("js/a.js") && !is_local("https://x.org/a.js") && !is_local("//x.org/a.js")
        );
    }
}
