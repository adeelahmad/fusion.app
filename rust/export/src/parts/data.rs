//! What was made with the library rather than put in it: chats, datasets, models, words, workflows; and the databases.

use std::path::{Path, PathBuf};

use fusion_crypt::door;
use fusion_stores::offsite::Here;
use serde_json::Value;

use crate::files::tame;
use crate::out::{Go, Stop, slashed};
use crate::parts::people::slash;
use crate::{Ctx, PARTS, Wanted, sql};

pub fn chats(c: &mut Ctx) -> Go<usize> {
    let Some(from) = c.from.chats.clone() else {
        return Ok(0);
    };
    let all = from.list()?;
    if all.is_empty() {
        return Ok(0);
    }
    for (id, title) in &all {
        c.go()?;
        let name: String = if title.trim().is_empty() {
            format!("Chat {id}")
        } else {
            title.chars().take(80).collect()
        };
        let mut said = match from.markdown(*id) {
            Ok(b) => b,
            Err(e) => {
                c.out.miss(format!("The chat {name}"), e);
                continue;
            }
        };
        let name = tame(&slash(&name));
        let rel = c.out.free(&Path::new("Chats").join(format!("{name}.md")));
        said.extend(attached(c, *id, &rel)?.into_bytes());
        let mut m = c.out.start(&rel)?;
        m.add(&said)?;
        c.out.finish(m)?;
    }
    c.out.put("Chats/chats.jsonl", from.jsonl()?)?;
    Ok(all.len())
}

/// The files a chat has (pictures brought with it, what was attached), in a folder named after it. Says where they are,
/// for the end of its Markdown.
fn attached(c: &mut Ctx, id: i64, chat: &Path) -> Go<String> {
    let from = c.home.join("ask-chats").join(id.to_string()).join("files");
    let mut all: Vec<_> = std::fs::read_dir(&from)
        .into_iter()
        .flatten()
        .flatten()
        // (a name with a dot first is Fusion's own note)
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .collect();
    all.sort_by_key(std::fs::DirEntry::file_name);
    let dir = PathBuf::from(format!("{} files", chat.with_extension("").display()));
    let mut links = String::new();
    for e in all {
        c.go()?;
        let name = e.file_name().to_string_lossy().into_owned();
        let mut data = match door::open(&e.path()).and_then(|d| d.len().map(|n| (d, n))) {
            Ok(d) => d,
            Err(why) => {
                c.out.miss(
                    e.path().to_string_lossy(),
                    format!("It couldn't be opened: {why}"),
                );
                continue;
            }
        };
        let rel = c.out.free(&dir.join(tame(&name)));
        let when = e.metadata().and_then(|m| m.modified()).ok();
        let meter = c.meter.clone();
        if c.out
            .copy(&rel, &mut data.0, data.1, when, &|_| meter.watch.go_on())?
        {
            let to = slashed(rel.strip_prefix("Chats").unwrap_or(&rel));
            links.push_str(&format!("- [{name}](<{to}>)\n"));
        }
    }
    Ok(if links.is_empty() {
        links
    } else {
        format!("\n## Files\n\n{links}")
    })
}

pub fn datasets(c: &mut Ctx) -> Go<usize> {
    let all = fusion_datasets::store::list(&c.st)?;
    for d in &all {
        let Some(id) = d["id"].as_i64() else {
            continue;
        };
        let title = d["title"].as_str().unwrap_or("Dataset");
        let dir = Path::new("Datasets").join(tame(&slash(title)));
        let mut about = d.clone();
        // (how Fusion counts it, not what it is)
        if let Some(o) = about.as_object_mut() {
            o.retain(|k, _| {
                [
                    "slug",
                    "title",
                    "description",
                    "task",
                    "schema",
                    "license",
                    "card",
                ]
                .contains(&k.as_str())
            });
        }
        c.out.put(dir.join("about.json"), format!("{about:#}\n"))?;
        for v in fusion_datasets::store::versions(&c.st, id)? {
            c.go()?;
            let text = fusion_datasets::edit::jsonl(
                &c.st,
                v.id,
                &fusion_datasets::edit::Filter::default(),
            )?;
            c.out
                .put(dir.join(format!("version {}.jsonl", v.version)), text)?;
        }
    }
    Ok(all.len())
}

/// The files of the models taught here, and where each goes. What they were taught from the internet with (the base
/// models), and what a training leaves behind, isn't here.
pub fn model_files(home: &Path) -> Vec<(PathBuf, PathBuf)> {
    let tune = home.join("tune");
    let mut out = Vec::new();
    for (from, to) in [
        ("mine", "Chat"),
        ("agent", "Agent"),
        ("adapters", "Search"),
        ("speech/models", "Speech"),
    ] {
        let root = tune.join(from);
        let mut dirs = vec![root.clone()];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if e.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                match e.file_type() {
                    Ok(t) if t.is_dir() => dirs.push(p),
                    Ok(t) if t.is_file() => {
                        let rel = p.strip_prefix(&root).unwrap_or(&p);
                        let rel: PathBuf = rel.iter().map(|n| tame(&n.to_string_lossy())).collect();
                        out.push((p.clone(), Path::new("Models").join(to).join(rel)));
                    }
                    _ => {}
                }
            }
        }
    }
    out.sort();
    out
}

pub fn models(c: &mut Ctx) -> Go<usize> {
    let mut each = std::collections::HashSet::new();
    for (from, rel) in model_files(&c.home) {
        c.go()?;
        let mut data = match door::open(&from).and_then(|d| d.len().map(|n| (d, n))) {
            Ok(d) => d,
            Err(e) => {
                c.out.miss(
                    from.to_string_lossy(),
                    format!("It couldn't be opened: {e}"),
                );
                continue;
            }
        };
        let meter = c.meter.clone();
        let when = std::fs::metadata(&from).and_then(|m| m.modified()).ok();
        c.out.copy(&rel, &mut data.0, data.1, when, &|n| {
            meter.step(n);
            meter.watch.go_on()
        })?;
        each.insert(rel.iter().take(3).collect::<PathBuf>());
    }
    Ok(each.len())
}

/// Seconds since 1970, from milliseconds, as a date.
fn at(ms: i64) -> String {
    fusion_xmp::iso_utc((ms / 1000) as f64)
}

pub fn words(c: &mut Ctx) -> Go<usize> {
    let path = c.home.join(fusion_dictionary::FILE);
    if !path.is_file() {
        return Ok(0);
    }
    // (locked when the library is)
    let disk = fusion_dictionary::Disk {
        read: |p| door::read(p),
        write: |p, b| door::put(p, b),
    };
    let store =
        fusion_dictionary::Store::open_with(&path, disk).map_err(|e| Stop::Part(e.to_string()))?;
    let mut rows = vec![sql::row([
        "text", "shortcut", "kind", "language", "note", "added", "changed",
    ])];
    for e in store.entries() {
        let kind = serde_json::to_value(e.kind).unwrap_or_default();
        rows.push(vec![
            e.text.clone(),
            e.shortcut.clone(),
            kind.as_str().unwrap_or_default().into(),
            e.lang.clone(),
            e.note.clone(),
            at(e.made),
            at(e.updated),
        ]);
    }
    if rows.len() > 1 {
        c.out.put("Words/dictionary.csv", sql::csv(&rows))?;
    }
    Ok(rows.len() - 1)
}

pub fn clipboard(c: &mut Ctx) -> Go<usize> {
    if !c.home.join(fusion_clips::DIR).join("clips.db").is_file() {
        return Ok(0);
    }
    let said = Stop::Part;
    let clips = fusion_clips::Clips::open(&c.home).map_err(said)?;
    let mut rows = vec![sql::row(["copied", "app", "kind", "text", "picture"])];
    let mut before = None;
    loop {
        c.go()?;
        let page = clips
            .list(&fusion_clips::Ask {
                q: "",
                kind: None,
                app: "",
                before,
                limit: 200,
            })
            .map_err(said)?;
        for i in &page.items {
            let content = clips.content(&i.id).map_err(said)?;
            let (mut text, mut picture) = (i.text.clone(), String::new());
            match content {
                Some((mime, b)) if mime.starts_with("image/") => {
                    let ext = mime.trim_start_matches("image/").replace("jpeg", "jpg");
                    let name = format!(
                        "{}.{}",
                        tame(&at(i.last).replace(':', ".")),
                        tame(&slash(&ext))
                    );
                    picture = slashed(&c.out.put(Path::new("Clipboard/Pictures").join(name), b)?);
                }
                Some((_, b)) => text = String::from_utf8_lossy(&b).into_owned(),
                None => {}
            }
            rows.push(vec![
                at(i.last),
                i.app_name.clone(),
                i.kind.name().into(),
                text,
                picture,
            ]);
        }
        before = page.next;
        if before.is_none() {
            break;
        }
    }
    if rows.len() > 1 {
        c.out.put("Clipboard/clipboard.csv", sql::csv(&rows))?;
    }
    Ok(rows.len() - 1)
}

/// Words inside an XML attribute.
fn attr(t: &str) -> String {
    t.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace(['\n', '\r', '\t'], " ")
}

/// The feeds followed, as OPML 2.0.
fn opml(feeds: &[Value]) -> (String, usize) {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">\n<head><title>Feeds from Fusion</title></head>\n<body>\n",
    );
    let mut n = 0;
    for f in feeds {
        let text = |k: &str| attr(f[k].as_str().unwrap_or_default());
        if text("url").is_empty() {
            continue;
        }
        let name = if text("title").is_empty() {
            text("url")
        } else {
            text("title")
        };
        out.push_str(&format!(
            "<outline type=\"rss\" text=\"{name}\" title=\"{name}\" xmlUrl=\"{}\" htmlUrl=\"{}\"/>\n",
            text("url"),
            text("site")
        ));
        n += 1;
    }
    out.push_str("</body>\n</opml>\n");
    (out, n)
}

/// What was recorded in Train your own agent (ADR-216).
pub fn tasks(c: &mut Ctx) -> Go<usize> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(c.home.join("routines"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "json"))
        .collect();
    all.sort();
    let mut n = 0;
    for p in all {
        c.go()?;
        let id = p.file_stem().unwrap_or_default().to_string_lossy();
        let read = door::read(&p).map_err(|e| e.to_string()).and_then(|b| {
            serde_json::from_slice::<fusion_routines::routine::Routine>(&b)
                .map(|r| (b, r))
                .map_err(|e| e.to_string())
        });
        let (b, r) = match read {
            Ok(x) => x,
            Err(e) => {
                c.out.miss(format!("The task {id}"), e);
                continue;
            }
        };
        let mut words = format!("# {}\n\n", r.title);
        if !r.goal.is_empty() && r.goal != r.title {
            words.push_str(&format!("{}\n\n", r.goal));
        }
        for (i, l) in r.steps.iter().enumerate() {
            words.push_str(&format!("{}. {}\n", i + 1, l.step.said()));
        }
        let title: String = r.title.chars().take(80).collect();
        let name = tame(&slash(if title.trim().is_empty() { &id } else { &title }));
        c.out
            .put(Path::new("Tasks").join(format!("{name}.md")), words)?;
        c.out
            .put(Path::new("Tasks").join(format!("{name}.json")), b)?;
        n += 1;
    }
    Ok(n)
}

pub fn flows(c: &mut Ctx) -> Go<usize> {
    let mut n = 0;
    let mut all: Vec<PathBuf> = std::fs::read_dir(c.home.join("flows"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "json"))
        .collect();
    all.sort();
    for p in all {
        let name = p
            .file_name()
            .map(|n| tame(&n.to_string_lossy()))
            .unwrap_or_default();
        match door::read(&p) {
            Ok(b) => {
                c.out.put(Path::new("Workflows").join(name), b)?;
                n += 1;
            }
            Err(e) => c.out.miss(format!("The workflow {name}"), e.to_string()),
        }
    }
    if let Ok(b) = door::read(c.home.join("feeds.json")) {
        let v: Value = serde_json::from_slice(&b).unwrap_or(Value::Null);
        let feeds = v["feeds"].as_array().cloned().unwrap_or_default();
        let (text, feeds) = opml(&feeds);
        if feeds > 0 {
            c.out.put("Workflows/feeds.opml", text)?;
            n += feeds;
        }
    }
    if c.has_table("feed_posts") {
        let mut rows = vec![sql::row(["title", "address", "site", "author", "date"])];
        for r in sql::all(
            &c.st,
            "SELECT title, COALESCE(link, episode, '') AS link, site, COALESCE(author, '') AS author, \
             strftime('%Y-%m-%dT%H:%M:%SZ', dated, 'unixepoch') AS day FROM feed_posts WHERE starred IS NOT NULL ORDER BY dated",
            &[],
        )? {
            rows.push(
                ["title", "link", "site", "author", "day"]
                    .map(|k| sql::text(&r, k))
                    .to_vec(),
            );
        }
        if rows.len() > 1 {
            c.out.put("Workflows/starred posts.csv", sql::csv(&rows))?;
        }
    }
    Ok(n)
}

/// The databases that go in the export: not the clipboard's, unless the clipboard does.
pub fn database_files(h: &Here, want: &Wanted) -> Vec<PathBuf> {
    let clipboard = PARTS.iter().any(|p| p.id == "clipboard" && want.has(p));
    fusion_stores::locked::databases(h)
        .into_iter()
        .filter(|p| clipboard || p.file_name().is_none_or(|n| n != "clips.db"))
        .collect()
}

pub fn databases(c: &mut Ctx) -> Go<usize> {
    let mut n = 0;
    for from in database_files(&c.here, c.want) {
        c.go()?;
        let name = from
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        // (two are called index.db: each has its folder's name in front)
        let name = match from.parent().and_then(Path::file_name) {
            Some(d) if name == "index.db" => format!("{}-{name}", d.to_string_lossy()),
            _ => name,
        };
        let size = std::fs::metadata(&from).map_or(0, |m| m.len());
        let rel = Path::new("Databases").join(tame(&name));
        let made = c.out.made(&rel, |to| {
            fusion_db::copy_readable(&from, to).map_err(|e| e.to_string())?;
            scrub(to)
        })?;
        if let Err(e) = made {
            c.out.miss(format!("The database {name}"), e);
        } else {
            n += 1;
        }
        c.step(size);
    }
    Ok(n)
}

/// Links anyone who has them can open, with their passwords' hashes: not something to walk around with.
fn scrub(p: &Path) -> Result<(), String> {
    let c = fusion_db::open_plain(p).map_err(|e| e.to_string())?;
    let there: bool = c
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'files_links')",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if there {
        // (secure_delete: the bytes go too, not only the rows)
        c.execute_batch("PRAGMA secure_delete = ON; DELETE FROM files_links;")
            .map_err(|e| e.to_string())?;
    }
    c.close().map_err(|(_, e)| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn feeds_as_opml() {
        let (t, n) = opml(&[
            json!({"url": "https://example.org/a?b=1&c=2", "title": "Tom & \"Jo\"", "site": null}),
            json!({"title": "no address"}),
        ]);
        assert_eq!(n, 1);
        assert!(t.contains("text=\"Tom &amp; &quot;Jo&quot;\""));
        assert!(t.contains("xmlUrl=\"https://example.org/a?b=1&amp;c=2\" htmlUrl=\"\""));
    }
}
