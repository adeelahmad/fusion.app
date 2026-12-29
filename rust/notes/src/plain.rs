//! A folder or a zip of Markdown: an Obsidian vault, Bear's export, Apple Notes' own export to Markdown, this app's own.

use std::collections::HashMap;

use serde_json::Value;

use crate::files::{Files, clean};
use crate::{About, App, Item, Looked, Plan, Reader, Trouble, Words, when};

fn ext(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.len() <= 12 && !e.contains(' ') => {
            format!(".{}", e.to_lowercase())
        }
        _ => String::new(),
    }
}

/// A path as (folder, name without its ending, ending with its dot).
pub fn parts(path: &str) -> (&str, &str, String) {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    let e = ext(name);
    (dir, &name[..name.len() - e.len()], e)
}

pub fn is_markdown(path: &str) -> bool {
    matches!(ext(path).as_str(), ".md" | ".markdown")
}

pub fn is_note(path: &str) -> bool {
    is_markdown(path) || matches!(ext(path).as_str(), ".html" | ".htm" | ".csv" | ".txt")
}

/// The path a relative link in the file `from` means, `None` when it's an address of another kind.
pub fn join(from: &str, link: &str) -> Option<String> {
    let link = link.split(['#', '?']).next().unwrap_or_default();
    if link.is_empty() || scheme(link) || link.starts_with("//") {
        return None;
    }
    let link = crate::md::decode(link);
    let mut at: Vec<&str> = if link.starts_with('/') {
        Vec::new()
    } else {
        from.split('/').collect()
    };
    if !link.starts_with('/') {
        at.pop();
    }
    for p in link.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                at.pop();
            }
            p => at.push(p),
        }
    }
    Some(at.join("/"))
}

/// Whether an address starts with `https:` or the like.
pub fn scheme(link: &str) -> bool {
    link.split_once(':').is_some_and(|(s, _)| {
        s.len() > 1
            && s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    })
}

/// Which app's notes these are.
pub fn sniff(f: &Files) -> Option<App> {
    if f.all
        .iter()
        .any(|e| e.path.rsplit('/').next() == Some("!!!meta.json"))
    {
        return Some(App::Trilium);
    }
    let named = |s: &str| f.names.iter().any(|n| n.to_lowercase().contains(s));
    let notes = || f.all.iter().filter(|e| is_note(&e.path));
    let (all, ids) = notes().fold((0usize, 0usize), |(a, n), e| {
        (
            a + 1,
            n + usize::from(crate::notion::id_of(parts(&e.path).1).1.is_some()),
        )
    });
    if ids > 0 && (ids * 2 >= all || named("export")) {
        return Some(App::Notion);
    }
    if f.all.iter().any(|e| e.path == crate::apple::LIST)
        || ((named("icloud notes") || named("icloud_notes"))
            && notes().any(|e| ext(&e.path) == ".txt"))
        || f.all
            .iter()
            .any(|e| e.path.to_lowercase().starts_with("icloud notes/") && e.path.ends_with(".txt"))
    {
        return Some(App::Apple);
    }
    f.all
        .iter()
        .any(|e| is_markdown(&e.path))
        .then_some(App::Markdown)
}

/// Which app's export a zip is, by the names in it alone: `None` for any other zip, one of plain Markdown too.
pub fn quick(p: &std::path::Path) -> Option<App> {
    let name = p.file_name()?.to_string_lossy().to_lowercase();
    let r = std::io::BufReader::new(std::fs::File::open(p).ok()?);
    let z = zip::ZipArchive::new(r).ok()?;
    let (mut all, mut ids, mut parts_in, mut apple) = (0usize, 0usize, 0usize, false);
    for n in z.file_names().flatten() {
        let n = clean(&n);
        let last = n.rsplit('/').next().unwrap_or(&n);
        if last == "!!!meta.json" {
            return Some(App::Trilium);
        }
        let low = n.to_lowercase();
        apple |= low.ends_with(".txt")
            && (low.starts_with("icloud notes") || name.starts_with("icloud notes"));
        parts_in += usize::from(low.starts_with("exportblock-") && low.ends_with(".zip"));
        if is_note(last) {
            all += 1;
            ids += usize::from(crate::notion::id_of(parts(last).1).1.is_some());
        }
    }
    if parts_in > 0 || (ids > 0 && ids * 2 >= all) {
        return Some(App::Notion);
    }
    apple.then_some(App::Apple)
}

pub struct Plain {
    /// A note's name in small letters: where such notes are, and their keys.
    names: HashMap<String, Vec<(String, String)>>,
    vault: bool,
}

/// Folders as items, made once each as something in them comes.
#[derive(Default)]
pub struct Folders {
    made: HashMap<String, Option<String>>,
}

impl Folders {
    /// The key of the folder at `dir`, with those above it; `own` says when a note stands for it.
    pub fn at(
        &mut self,
        dir: &str,
        plan: &mut Plan,
        prefix: &str,
        top: Option<&str>,
        own: &dyn Fn(&str) -> Option<String>,
    ) -> Option<String> {
        if dir.is_empty() {
            return top.map(str::to_string);
        }
        if let Some(k) = self.made.get(dir) {
            return k.clone();
        }
        if let Some(k) = own(dir) {
            self.made.insert(dir.into(), Some(k.clone()));
            return Some(k);
        }
        let (up, name) = dir.rsplit_once('/').unwrap_or(("", dir));
        let parent = self.at(up, plan, prefix, top, own);
        let key = format!("{prefix}{dir}/");
        plan.items.push(folder(&key, name, parent));
        self.made.insert(dir.into(), Some(key.clone()));
        Some(key)
    }
}

pub fn folder(key: &str, name: &str, parent: Option<String>) -> Item {
    Item {
        key: key.into(),
        at: None,
        words: None,
        title: name.into(),
        ext: String::new(),
        parent,
        also: Vec::new(),
        about: About::default(),
        table: false,
    }
}

/// What was given, by a name that stays the same: `Vault` of `Vault (2).zip`.
pub fn root_name(names: &[String]) -> String {
    let [one] = names else {
        return String::new();
    };
    let n = one
        .strip_suffix(".zip")
        .or_else(|| one.strip_suffix(".ZIP"))
        .unwrap_or(one);
    if is_note(n) {
        return String::new();
    }
    match n
        .trim_end()
        .strip_suffix(')')
        .and_then(|r| r.rsplit_once(" ("))
    {
        Some((s, d)) if !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()) => s.to_string(),
        _ => n.trim().to_string(),
    }
}

pub fn plan(f: &Files) -> Result<(Plain, Plan), Trouble> {
    let mut plan = Plan::default();
    let name = root_name(&f.names);
    let prefix = format!("markdown:{name}/");
    let hidden = |p: &str| p.split('/').any(|s| s.starts_with('.'));
    // (a zip of a vault often holds the vault's folder alone)
    let whole: Vec<usize> = (0..f.all.len())
        .filter(|i| !hidden(&f.all[*i].path))
        .collect();
    let first = whole
        .first()
        .and_then(|i| f.all[*i].path.split_once('/'))
        .map(|(d, _)| format!("{d}/"));
    let inner = first.filter(|d| whole.iter().all(|i| f.all[*i].path.starts_with(d.as_str())));
    let top = match &inner {
        Some(d) => d.trim_end_matches('/').to_string(),
        None => name,
    };
    let cut = inner.as_ref().map_or(0, String::len);
    let top_key = (!top.is_empty()).then(|| {
        plan.items.push(folder(&prefix, &top, None));
        prefix.clone()
    });
    let mut reader = Plain {
        names: HashMap::new(),
        vault: f.all.iter().any(|e| e.path.contains(".obsidian/")),
    };
    let notes: HashMap<String, String> = whole
        .iter()
        .map(|i| f.all[*i].path[cut..].to_string())
        .filter(|p| is_markdown(p))
        .map(|p| {
            let (d, s, _) = parts(&p);
            let whole = if d.is_empty() {
                s.to_string()
            } else {
                format!("{d}/{s}")
            };
            let key = format!("{prefix}{p}");
            (whole, key)
        })
        .collect();
    let own = |dir: &str| notes.get(dir).cloned();
    let mut folders = Folders::default();
    for i in whole {
        let e = &f.all[i];
        let path = &e.path[cut..];
        let (dir, stem, ext) = parts(path);
        let parent = folders.at(dir, &mut plan, &prefix, top_key.as_deref(), &own);
        let key = format!("{prefix}{path}");
        reader
            .names
            .entry(stem.to_lowercase())
            .or_default()
            .push((path.to_lowercase(), key.clone()));
        plan.paths.insert(e.path.clone(), key.clone());
        plan.items.push(Item {
            key,
            at: Some(i),
            words: is_markdown(path).then_some(Words::Markdown),
            title: stem.into(),
            ext,
            parent,
            also: Vec::new(),
            about: About {
                changed: e.changed,
                ..About::default()
            },
            table: false,
        });
    }
    Ok((reader, plan))
}

impl Reader for Plain {
    fn look(&self, _: &Item, text: String, about: &mut About) -> Looked {
        let (front, body) = front(&text);
        let mut title = None;
        for (k, v) in front {
            take(&k, v, about, &mut title);
        }
        if self.vault {
            for t in hashtags(body) {
                if !about.tags.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
                    about.tags.push(t);
                }
            }
        }
        if title.is_none() {
            title = body
                .trim_start()
                .lines()
                .next()
                .and_then(|l| l.strip_prefix("# "))
                .map(|t| t.trim().trim_end_matches('#').trim().replace('\\', ""))
                .filter(|t| !t.is_empty());
        }
        Looked {
            title,
            text: body.to_string(),
        }
    }

    fn find(&self, plan: &Plan, from: &str, link: &str) -> Option<String> {
        let p = join(from, link)?;
        if let Some(k) = plan
            .paths
            .get(&p)
            .or_else(|| plan.paths.get(&format!("{p}.md")))
        {
            return Some(k.clone());
        }
        // `[[Note]]`, `[[Folder/Note#Part]]`, `![[picture.png]]`: by name, wherever it is
        let want = clean(&crate::md::decode(link.split('#').next()?)).to_lowercase();
        let (_, stem, e) = parts(&want);
        let last = want.rsplit('/').next()?;
        self.names
            .get(stem)
            .or_else(|| self.names.get(last))?
            .iter()
            .filter(|(p, _)| {
                let whole = p == &want || p.ends_with(&format!("/{want}"));
                let note = format!("{want}.md");
                whole || p == &note || p.ends_with(&format!("/{note}"))
            })
            .min_by_key(|(p, _)| (e.is_empty() && !is_markdown(p), p.len()))
            .map(|(_, k)| k.clone())
    }
}

fn take(k: &str, v: Value, about: &mut About, title: &mut Option<String>) {
    let text = v.as_str().map(str::to_string);
    match k.to_lowercase().as_str() {
        "title" => *title = text.filter(|t| !t.is_empty()),
        "created" | "date created" | "creation date" | "date" if text.is_some() => {
            match text.as_deref().and_then(when::of_words) {
                Some((n, _)) => about.created = Some(n),
                None => about.field(k, v),
            }
        }
        "updated" | "modified" | "last modified" | "date modified" if text.is_some() => {
            match text.as_deref().and_then(when::of_words) {
                Some((n, _)) => about.changed = Some(n),
                None => about.field(k, v),
            }
        }
        "tags" | "tag" | "keywords" => {
            let all: Vec<String> = match &v {
                Value::Array(a) => a.iter().filter_map(Value::as_str).map(Into::into).collect(),
                Value::String(s) => s.split([',', ' ']).map(Into::into).collect(),
                _ => Vec::new(),
            };
            about.tags.extend(
                all.iter()
                    .map(|t| t.trim().trim_start_matches('#').to_string())
                    .filter(|t| !t.is_empty()),
            );
        }
        "cssclass" | "cssclasses" | "publish" | "position" => {}
        _ if v.is_null() => {}
        _ => about.field(k, v),
    }
}

/// The YAML at the top of a note, its plain values and lists, and what comes after it.
pub fn front(text: &str) -> (Vec<(String, Value)>, &str) {
    let Some(rest) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    else {
        return (Vec::new(), text);
    };
    let mut at = 0;
    let mut end = None;
    for l in rest.split_inclusive('\n') {
        if matches!(l.trim_end(), "---" | "...") {
            end = Some((at, at + l.len()));
            break;
        }
        at += l.len();
    }
    let Some((a, z)) = end else {
        return (Vec::new(), text);
    };
    let one = |v: &str| -> Value {
        let t = v.trim();
        if t.len() >= 2
            && ((t.starts_with('"') && t.ends_with('"'))
                || (t.starts_with('\'') && t.ends_with('\'')))
        {
            return serde_json::from_str(t).unwrap_or_else(|_| t[1..t.len() - 1].into());
        }
        match t {
            "" | "~" | "null" => Value::Null,
            "true" => true.into(),
            "false" => false.into(),
            _ => match t.parse::<i64>() {
                Ok(n) => n.into(),
                Err(_) => match t.parse::<f64>() {
                    Ok(n) if n.is_finite() && t.contains('.') => n.into(),
                    _ => t.into(),
                },
            },
        }
    };
    let mut out: Vec<(String, Value)> = Vec::new();
    let mut open = false;
    for l in rest[..a].lines() {
        let t = l.trim_start();
        if let Some(i) = t.strip_prefix("- ") {
            if open && let Some((_, v)) = out.last_mut() {
                match v {
                    Value::Array(all) => all.push(one(i)),
                    v => *v = Value::Array(vec![one(i)]),
                }
            }
            continue;
        }
        if l.starts_with([' ', '\t', '#']) {
            continue;
        }
        let Some((k, v)) = l.split_once(':') else {
            open = false;
            continue;
        };
        let k = k.trim().trim_matches(['"', '\'']).to_string();
        let v = v.trim();
        open = v.is_empty();
        let v = match v.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
            Some(list) if !v.starts_with("[[") => Value::Array(
                list.split(',')
                    .filter(|p| !p.trim().is_empty())
                    .map(one)
                    .collect(),
            ),
            _ => one(v),
        };
        out.push((k, v));
    }
    (out, rest[z..].trim_start_matches(['\r', '\n']))
}

/// `#tag` in the words, not in code.
fn hashtags(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut fenced = false;
    for l in text.lines() {
        if l.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        if fenced {
            continue;
        }
        let mut code = false;
        let mut before = ' ';
        for (i, c) in l.char_indices() {
            if c == '`' {
                code = !code;
            }
            if c == '#' && !code && before.is_whitespace() {
                let t: String = l[i + 1..]
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || "-_/".contains(*c))
                    .collect();
                let t = t.trim_end_matches('/').to_string();
                if t.chars().any(char::is_alphabetic) && !out.contains(&t) {
                    out.push(t);
                }
            }
            before = c;
        }
    }
    out
}
