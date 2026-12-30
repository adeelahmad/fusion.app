//! Notes as Markdown in the folders they're in, and what was written on other things' pages.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use fusion_pages::{files, tree};

use crate::out::{Go, slashed};
use crate::{Ctx, PARTS, sql};

const FOLDER: &str = "Notes";

/// Every note with where it goes, before anything points to it.
pub fn plan(c: &mut Ctx) -> Go<()> {
    if !tree::present(&c.st)? {
        return Ok(());
    }
    let mut all = Vec::new();
    for top in tree::under(&c.st, None)? {
        all.extend(tree::whole(&c.st, top.id, None)?);
    }
    if PARTS.iter().any(|p| p.id == "notes" && c.want.has(p)) {
        for (r, to) in files::go_to(&all) {
            c.went.insert(format!("x{r}"), Path::new(FOLDER).join(to));
        }
        c.notes = all;
    } else {
        for n in all {
            if let Some(r) = n.resource {
                c.files.elsewhere.insert(format!("x{r}"), n.path);
            }
        }
    }
    Ok(())
}

pub fn notes(c: &mut Ctx) -> Go<usize> {
    let mut have: HashSet<PathBuf> = HashSet::new();
    let mut put = |c: &mut Ctx, all: Vec<(PathBuf, Vec<u8>)>| -> Go<()> {
        for (to, bytes) in all {
            // (a picture on two pages is one file)
            if have.insert(to.clone()) {
                c.out.put(to, bytes)?;
            }
        }
        Ok(())
    };
    let kept = Path::new(FOLDER).join("Attachments");
    let picture = |p: &Path| {
        let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase());
        ext.is_some_and(|e| {
            ["jpg", "jpeg", "png", "gif", "webp", "heic", "svg", "bmp"].contains(&e.as_str())
        })
    };
    let mut n = 0;
    for x in std::mem::take(&mut c.notes) {
        let Some(to) = x
            .resource
            .and_then(|r| c.went.get(&format!("x{r}")))
            .cloned()
        else {
            continue;
        };
        c.go()?;
        let went = |r: &str| c.went.get(r).map(|p| (p.clone(), picture(p)));
        match files::leaving(&c.st, &c.home, &x, &to, &kept, &went) {
            Ok(all) => {
                put(c, all)?;
                n += 1;
            }
            Err(e) => c.out.miss(slashed(&to), e.message),
        }
    }
    // a page can be written on anything: a person, a recording, a collection
    if c.has_table("pages") {
        let tree = if c.has_table("note_tree") {
            "AND target NOT IN (SELECT 'x' || resource_id FROM note_tree WHERE resource_id IS NOT NULL)"
        } else {
            ""
        };
        for r in sql::all(
            &c.st,
            &format!(
                "SELECT target, title FROM pages WHERE TRIM(COALESCE(text, '')) != '' {tree} ORDER BY target"
            ),
            &[],
        )? {
            c.go()?;
            let target = sql::text(&r, "target");
            let title = title_of(c, &target, &sql::text(&r, "title"));
            let to = Path::new(FOLDER)
                .join("On other pages")
                .join(format!("{} ({target}).md", files::safe(&title)));
            let went = |r: &str| c.went.get(r).map(|p| (p.clone(), picture(p)));
            match files::page_leaving(&c.st, &c.home, &target, &title, &to, &kept, &went) {
                Ok(all) => {
                    n += usize::from(!all.is_empty());
                    put(c, all)?;
                }
                Err(e) => c.out.miss(format!("What you wrote on {title}"), e.message),
            }
        }
    }
    Ok(n)
}

/// What a page is on, by name.
fn title_of(c: &Ctx, target: &str, title: &str) -> String {
    if !title.trim().is_empty() {
        return title.trim().to_string();
    }
    let (kind, id) = target.split_at(target.find(|c: char| c.is_ascii_digit()).unwrap_or(0));
    let q = match kind {
        "m" => "SELECT COALESCE(NULLIF(title, ''), name) AS name FROM media WHERE id = ?",
        "x" => "SELECT COALESCE(NULLIF(title, ''), name) AS name FROM resources WHERE id = ?",
        "v" => "SELECT name FROM voices WHERE id = ?",
        "c" => "SELECT name FROM collections WHERE id = ?",
        "e" => "SELECT name FROM kg_entities WHERE id = ?",
        "h" => "SELECT name FROM homes WHERE id = ?",
        _ => return target.to_string(),
    };
    id.parse()
        .ok()
        .and_then(|id| sql::all(&c.st, q, &[fusion_reads::py::int(id)]).ok())
        .and_then(|r| r.first().map(|r| sql::text(r, "name")))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| target.to_string())
}
