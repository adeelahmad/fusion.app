//! Trilium's own export: a zip of HTML or Markdown with `!!!meta.json`, which says what each file is, its labels and
//! relations, and where else in the tree a note is (its clones). `.trilium` is the same zip under another name.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::Value;

use crate::files::Files;
use crate::plain::{folder, join, parts};
use crate::{About, Item, Looked, Plan, Reader, Trouble, Words, md, when};

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Meta {
    files: Vec<Note>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Note {
    is_clone: bool,
    note_id: Option<String>,
    title: Option<String>,
    prefix: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    mime: Option<String>,
    format: Option<String>,
    data_file_name: Option<String>,
    dir_file_name: Option<String>,
    attributes: Vec<Attribute>,
    attachments: Vec<Attachment>,
    children: Vec<Note>,
    no_import: bool,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Attribute {
    #[serde(rename = "type")]
    kind: String,
    name: String,
    value: Value,
    is_inheritable: bool,
}

impl Attribute {
    fn text(&self) -> String {
        match &self.value {
            Value::Null => String::new(),
            Value::String(s) => s.trim().to_string(),
            v => v.to_string(),
        }
    }
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Attachment {
    attachment_id: Option<String>,
    title: Option<String>,
    data_file_name: Option<String>,
}

/// Labels that tell Trilium how to show a note, and say nothing of it.
const LOOKS: [&str; 62] = [
    "iconClass",
    "cssClass",
    "color",
    "viewType",
    "expanded",
    "sorted",
    "sortDirection",
    "sortFoldersFirst",
    "sortNatural",
    "sortLocale",
    "top",
    "bottom",
    "hidePromotedAttributes",
    "readOnly",
    "autoReadOnlyDisabled",
    "appCss",
    "appTheme",
    "appThemeBase",
    "run",
    "runOnInstance",
    "runAtHour",
    "customRequestHandler",
    "customResourceProvider",
    "widget",
    "workspace",
    "workspaceIconClass",
    "workspaceTabBackgroundColor",
    "workspaceCalendarRoot",
    "workspaceTemplate",
    "workspaceSearchHome",
    "workspaceInbox",
    "searchHome",
    "inbox",
    "sqlConsoleHome",
    "calendarRoot",
    "archived",
    "excludeFromExport",
    "excludeFromNoteMap",
    "disableVersioning",
    "disableInclusion",
    "versioningLimit",
    "bookmarkFolder",
    "bookmarked",
    "fullContentWidth",
    "keyboardShortcut",
    "keepCurrentHoisting",
    "titleTemplate",
    "template",
    "toc",
    "highlightsList",
    "hideChildrenOverview",
    "hideHighlightWidget",
    "includeNoteMapLinks",
    "mapType",
    "mapRootNoteId",
    "newNotesOnTop",
    "pageSize",
    "printLandscape",
    "printPageSize",
    "displayRelations",
    "hideRelations",
    "webViewSrc",
];
const OWN_LINKS: [&str; 9] = [
    "internalLink",
    "imageLink",
    "includeNoteLink",
    "relationMapLink",
    "includeMapLink",
    "template",
    "inherit",
    "renderNote",
    "childTemplate",
];

pub struct Trilium {
    titles: HashMap<String, String>,
}

pub fn plan(f: &mut Files) -> Result<(Trilium, Plan), Trouble> {
    let metas: Vec<usize> = (0..f.all.len())
        .filter(|i| f.all[*i].path.rsplit('/').next() == Some("!!!meta.json"))
        .collect();
    let mut b = Building {
        plan: Plan::default(),
        clones: Vec::new(),
        types: HashMap::new(),
        titles: HashMap::new(),
        seen: std::collections::HashSet::new(),
    };
    for i in metas {
        let text = match f.text(i, 1 << 30) {
            Ok(t) => t,
            Err(Trouble::This(e)) => {
                return Err(Trouble::End(format!("Trilium's list of notes: {e}.")));
            }
            Err(e) => return Err(e),
        };
        // (as deep as the tree goes)
        let mut read = serde_json::Deserializer::from_str(&text);
        let meta = Meta::deserialize(&mut read).map_err(|e| {
            Trouble::End(format!(
                "Trilium's list of notes (!!!meta.json) can't be read: {e}. Export the notes again."
            ))
        })?;
        let dir = f.all[i].path.trim_end_matches("!!!meta.json").to_string();
        for n in &meta.files {
            b.note(f, n, &dir, None, &[]);
        }
    }
    let Building {
        mut plan,
        clones,
        types,
        titles,
        ..
    } = b;
    let at: HashMap<String, usize> = plan
        .items
        .iter()
        .enumerate()
        .map(|(i, x)| (x.key.clone(), i))
        .collect();
    for (key, parent) in clones {
        if let (Some(i), Some(p)) = (at.get(&key), parent) {
            let it = &mut plan.items[*i];
            if it.parent.as_ref() != Some(&p) && !it.also.contains(&p) {
                it.also.push(p);
            }
        }
    }
    for it in &mut plan.items {
        let names: Vec<String> = it.about.fields.keys().cloned().collect();
        for n in names {
            let Some(t) = types.get(&n) else { continue };
            it.about.types.insert(n.clone(), t.clone().into());
            if let Some(v) = it.about.fields.get_mut(&n)
                && let Some(s) = v.as_str().map(str::to_string)
            {
                match t.as_str() {
                    "number" => {
                        if let Ok(x) = s.parse::<f64>() {
                            *v = number(x);
                        }
                    }
                    "boolean" => *v = (s == "true").into(),
                    _ => {}
                }
            }
        }
    }
    Ok((Trilium { titles }, plan))
}

pub fn number(x: f64) -> Value {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        (x as i64).into()
    } else {
        x.into()
    }
}

struct Building {
    plan: Plan,
    clones: Vec<(String, Option<String>)>,
    types: HashMap<String, String>,
    titles: HashMap<String, String>,
    seen: std::collections::HashSet<String>,
}

impl Building {
    fn note(
        &mut self,
        f: &Files,
        n: &Note,
        dir: &str,
        parent: Option<&str>,
        from_above: &[Attribute],
    ) {
        if n.no_import {
            return;
        }
        let below = n.dir_file_name.as_ref().map(|d| format!("{dir}{d}/"));
        let id = n.note_id.clone().unwrap_or_default();
        // the root and Trilium's own notes
        if id == "root" || id.starts_with('_') {
            if id == "root" {
                for c in &n.children {
                    self.note(f, c, below.as_deref().unwrap_or(dir), None, from_above);
                }
            }
            return;
        }
        let path = n.data_file_name.as_ref().map(|d| format!("{dir}{d}"));
        let key = if id.is_empty() {
            format!(
                "trilium:{}",
                path.as_deref().or(below.as_deref()).unwrap_or(dir)
            )
        } else {
            format!("trilium:{id}")
        };
        if let Some(p) = &path {
            self.plan.paths.insert(p.clone(), key.clone());
        }
        if n.is_clone {
            self.clones.push((key, parent.map(str::to_string)));
            return;
        }
        if !self.seen.insert(key.clone()) {
            return;
        }
        let title = n
            .title
            .clone()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| "Untitled".into());
        self.titles.insert(id.clone(), title.clone());
        let at = path.as_deref().and_then(|p| f.at(p));
        if title == "[protected]" {
            self.plan.left.push((
                "A protected note".into(),
                "Trilium keeps it locked. Unlock protected notes in Trilium, then export again."
                    .into(),
            ));
            return;
        }
        let (about, pass) = self.about(n, from_above);
        let mut it = Item {
            key: key.clone(),
            at,
            words: None,
            title: match n.prefix.as_deref().map(str::trim) {
                Some(p) if !p.is_empty() => format!("{p} - {title}"),
                _ => title,
            },
            ext: String::new(),
            parent: parent.map(str::to_string),
            also: Vec::new(),
            about: About {
                changed: at.and_then(|i| f.all[i].changed),
                ..about
            },
            table: false,
        };
        let mime = n.mime.as_deref().unwrap_or_default();
        let ending = path.as_deref().map(|p| parts(p).2).unwrap_or_default();
        let mut raw = None;
        match n.kind.as_deref().unwrap_or("text") {
            "text" => {
                let markdown = n.format.as_deref() == Some("markdown") || ending == ".md";
                it.words = Some(match at {
                    None => Words::None,
                    Some(_) if markdown => Words::Markdown,
                    Some(_) => Words::Html,
                });
            }
            "code" => it.words = Some(Words::Code(md::language(mime))),
            "mermaid" => it.words = Some(Words::Code("mermaid".into())),
            "file" | "image" if at.is_some() => {
                it.ext = if ending.is_empty() {
                    of_mime(mime).into()
                } else {
                    ending
                };
                if !it.ext.is_empty() && it.title.to_lowercase().ends_with(&it.ext) {
                    let n = it.title.len() - it.ext.len();
                    it.title.truncate(n);
                }
            }
            kind => {
                it.words = Some(Words::None);
                // a drawing or a map: its own data is kept beside a note of it
                if let Some(i) = at.filter(|i| f.all[*i].size > 2)
                    && !matches!(kind, "book" | "search" | "webView" | "render" | "launcher")
                {
                    raw = Some((
                        i,
                        if ending.is_empty() {
                            ".json".into()
                        } else {
                            ending
                        },
                    ));
                }
                it.at = None;
            }
        }
        // a note that only holds others is a folder
        let bare = it.about
            == About {
                changed: it.about.changed,
                ..About::default()
            };
        let empty = at.is_none_or(|i| f.all[i].size == 0);
        if bare && empty && raw.is_none() && n.attachments.is_empty() && !n.children.is_empty() {
            it = folder(&key, &it.title, it.parent);
        }
        self.plan.items.push(it);
        if let Some((i, ext)) = raw {
            self.file(f, format!("{key}/data"), i, "Drawing".into(), ext, &key);
        }
        for a in &n.attachments {
            let Some(name) = &a.data_file_name else {
                continue;
            };
            let found = [
                Some(format!("{dir}{name}")),
                below.as_ref().map(|b| format!("{b}{name}")),
            ]
            .into_iter()
            .flatten()
            .find_map(|p| f.at(&p).map(|i| (p, i)));
            let label = a.title.clone().unwrap_or_else(|| name.clone());
            let Some((p, i)) = found else {
                self.plan
                    .left
                    .push((label, "it's in Trilium's list and not in the export".into()));
                continue;
            };
            let k = match &a.attachment_id {
                Some(id) => format!("trilium:{id}"),
                None => format!("{key}/{name}"),
            };
            let (_, stem, own) = parts(&label);
            let ext = if own.is_empty() { parts(&p).2 } else { own };
            let stem = stem.to_string();
            self.plan.paths.insert(p, k.clone());
            self.file(f, k, i, stem, ext, &key);
        }
        for c in &n.children {
            self.note(f, c, below.as_deref().unwrap_or(dir), Some(&key), &pass);
        }
    }

    fn file(&mut self, f: &Files, key: String, i: usize, title: String, ext: String, of: &str) {
        self.plan.items.push(Item {
            key,
            at: Some(i),
            words: None,
            title,
            ext,
            parent: Some(of.into()),
            also: Vec::new(),
            about: About {
                changed: f.all[i].changed,
                ..About::default()
            },
            table: false,
        });
    }

    /// What its labels and relations say of it, and those that go on to the notes under it.
    fn about(&mut self, n: &Note, from_above: &[Attribute]) -> (About, Vec<Attribute>) {
        let mut about = About::default();
        let mut pass: Vec<Attribute> = Vec::new();
        for a in &n.attributes {
            if a.is_inheritable {
                pass.push(a.clone());
            }
        }
        let own = |name: &str| n.attributes.iter().any(|a| a.name == name);
        for a in from_above {
            if !own(&a.name) {
                pass.push(a.clone());
            }
        }
        for a in n
            .attributes
            .iter()
            .chain(from_above.iter().filter(|a| !own(&a.name)))
        {
            let text = a.text();
            match a.kind.as_str() {
                "label" => {
                    if let Some(name) = a.name.strip_prefix("label:") {
                        let t = text.split(',').map(str::trim).find_map(|w| match w {
                            "text" | "color" | "time" => Some("text"),
                            "textarea" => Some("longtext"),
                            "number" => Some("number"),
                            "boolean" => Some("boolean"),
                            "date" | "datetime" => Some("date"),
                            "url" => Some("url"),
                            _ => None,
                        });
                        if let Some(t) = t {
                            self.types.insert(name.into(), t.into());
                        }
                    } else if a.name.starts_with("relation:")
                        || a.name.contains(':')
                        || LOOKS.contains(&a.name.as_str())
                    {
                    } else if a.name == "dateNote" {
                        about.created = when::of_iso(&text);
                    } else if text.is_empty() {
                        if !about.tags.contains(&a.name) {
                            about.tags.push(a.name.clone());
                        }
                    } else {
                        about.field(&a.name, text.into());
                    }
                }
                "relation"
                    if !a.name.contains(':')
                        && !OWN_LINKS.contains(&a.name.as_str())
                        && !text.is_empty()
                        && !text.starts_with('_') =>
                {
                    about
                        .relations
                        .push((a.name.clone(), format!("trilium:{text}")));
                }
                _ => {}
            }
        }
        (about, pass)
    }
}

fn of_mime(mime: &str) -> &'static str {
    match mime {
        "application/pdf" => ".pdf",
        "image/png" => ".png",
        "image/jpeg" | "image/jpg" => ".jpg",
        "image/gif" => ".gif",
        "image/webp" => ".webp",
        "image/svg+xml" => ".svg",
        "text/plain" => ".txt",
        "application/zip" => ".zip",
        "audio/mpeg" => ".mp3",
        "video/mp4" => ".mp4",
        _ => ".bin",
    }
}

impl Reader for Trilium {
    fn look(&self, item: &Item, text: String, _: &mut About) -> Looked {
        if item.words != Some(Words::Html) {
            return Looked { title: None, text };
        }
        let text = self.included(&text);
        let page = scraper::Html::parse_document(&text);
        let pick = |s: &str| md::select(s).and_then(|s| page.select(&s).next());
        let body = pick("div.ck-content")
            .or_else(|| pick("div.content"))
            .or_else(|| pick("body"));
        let mut words = body.map(|b| b.inner_html()).unwrap_or_default();
        // the title Trilium puts above the words
        if let Some(h) = pick("h1[data-trilium-h1]") {
            words = words.replacen(&h.html(), "", 1);
        }
        Looked {
            title: None,
            text: words,
        }
    }

    fn find(&self, plan: &Plan, from: &str, link: &str) -> Option<String> {
        let known = |id: &str| {
            let id = id.split(['?', '/', '#']).next().unwrap_or_default();
            let key = format!("trilium:{id}");
            plan.has(&key).then_some(key)
        };
        if let Some(id) = link.strip_prefix("trilium:") {
            return known(id);
        }
        if let Some((_, p)) = link.split_once("#root") {
            return known(p.split('?').next()?.rsplit('/').next()?);
        }
        for api in ["api/images/", "api/attachments/", "api/notes/"] {
            if let Some((_, id)) = link.split_once(api) {
                return known(id);
            }
        }
        plan.paths.get(&join(from, link)?).cloned()
    }
}

impl Trilium {
    /// A note shown inside another is a link to it: its own words come once.
    fn included(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(a) = rest.find("<section") {
            let tag = &rest[a..];
            let Some(z) = tag.find("</section>") else {
                break;
            };
            let id = tag[..z]
                .contains("include-note")
                .then(|| tag[..z].split_once("data-note-id=\""))
                .flatten()
                .and_then(|(_, r)| r.split('"').next());
            out.push_str(&rest[..a]);
            match id {
                Some(id) => {
                    let t = self.titles.get(id).map_or("Another note", String::as_str);
                    let t = t.replace('&', "&amp;").replace('<', "&lt;");
                    out.push_str(&format!("<p><a href=\"#root/{id}\">{t}</a></p>"));
                }
                None => out.push_str(&tag[..z + 10]),
            }
            rest = &tag[z + 10..];
        }
        out.push_str(rest);
        out
    }
}
