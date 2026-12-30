//! Transcripts, photos, collections with tags and links, and the graph.

use std::path::{Path, PathBuf};

use fusion_reads::export::{record, render};
use fusion_reads::graph as g;

use crate::files::tame;
use crate::out::{Go, slashed};
use crate::parts::people::slash;
use crate::{Ctx, sql};

/// What was said in each recording, three ways.
pub fn recordings(c: &mut Ctx) -> Go<usize> {
    let all = sql::all(
        &c.st,
        "SELECT m.id, m.name, m.title, m.dated, m.duration, r.language, {day:m.dated} AS day FROM media m \
         JOIN results r ON r.media_id = m.id WHERE EXISTS (SELECT 1 FROM segments s WHERE s.media_id = m.id) \
         ORDER BY m.dated, m.id",
        &[],
    )?;
    let mut rows = vec![sql::row([
        "title",
        "date",
        "seconds",
        "language",
        "transcript",
        "recording",
    ])];
    for r in &all {
        c.go()?;
        let Some(id) = sql::int(r, "id") else {
            continue;
        };
        let named = [sql::text(r, "title"), sql::text(r, "name")]
            .into_iter()
            .find(|t| !t.trim().is_empty())
            .unwrap_or_else(|| "Recording".into());
        let day = sql::text(r, "day");
        let short: String = named.chars().take(80).collect();
        let base = match day.get(..10) {
            Some(d) if !named.starts_with(d) => format!("{d} {short}"),
            _ => short,
        };
        let base = tame(&slash(&base));
        let made = record(&c.st, id).and_then(|rec| {
            Ok([
                ("md", render(&rec, "md")?),
                ("vtt", render(&rec, "vtt")?),
                ("json", render(&rec, "json")?),
            ])
        });
        let made = match made {
            Ok(m) => m,
            Err(e) => {
                c.out.miss(format!("The transcript of {named}"), e.message);
                continue;
            }
        };
        let mut at = String::new();
        for (ext, text) in made {
            let rel = c
                .out
                .put(Path::new("Transcripts").join(format!("{base}.{ext}")), text)?;
            if ext == "md" {
                at = slashed(&rel);
            }
        }
        rows.push(vec![
            named,
            day,
            sql::text(r, "duration"),
            sql::text(r, "language"),
            at,
            c.place(&format!("m{id}")),
        ]);
    }
    if rows.len() > 1 {
        c.out.put("Transcripts/transcripts.csv", sql::csv(&rows))?;
    }
    if c.has_table("moments") {
        sql::table(
            c,
            "Transcripts/clips.csv",
            "SELECT k.title, k.note, COALESCE(NULLIF(m.title, ''), m.name) AS recording, k.t0 AS from_seconds, \
             k.t1 AS to_seconds, {day:k.created} AS made, 'm' || m.id AS file FROM moments k \
             JOIN media m ON m.id = k.media_id ORDER BY m.dated, m.id, k.t0",
            &[],
        )?;
    }
    Ok(rows.len() - 1)
}

/// When, where and who, for each photo and video.
pub fn photos(c: &mut Ctx) -> Go<usize> {
    if !c.has_table("resources_all") {
        return Ok(0);
    }
    let star = if c.has_table("files_star") {
        "CASE WHEN EXISTS (SELECT 1 FROM files_star s WHERE s.ref IN ('m' || a.media_id, 'x' || a.resource_id)) THEN 'yes' \
         ELSE '' END"
    } else {
        "''"
    };
    let archived = if c.has_table("gallery_items") {
        "CASE WHEN EXISTS (SELECT 1 FROM gallery_items s WHERE s.ref IN ('m' || a.media_id, 'x' || a.resource_id) \
         AND s.archived IS NOT NULL) THEN 'yes' ELSE '' END"
    } else {
        "''"
    };
    let mut who = Vec::new();
    for t in ["face_prints", "tagged_people"] {
        if c.has_table(t) {
            who.push(format!(
                "SELECT v.name AS name FROM {t} p JOIN voices v ON v.id = p.voice_id WHERE p.resource_id = a.resource_id"
            ));
        }
    }
    let who = if who.is_empty() {
        "''".to_string()
    } else {
        format!(
            "(SELECT group_concat(name, '; ') FROM ({}))",
            who.join(" UNION ")
        )
    };
    sql::table(
        c,
        "Photos/photos.csv",
        &format!(
            "SELECT COALESCE('m' || a.media_id, 'x' || a.resource_id) AS file, a.kind, {{day:a.dated}} AS taken, \
             r.lat AS latitude, r.lon AS longitude, r.width, r.height, COALESCE(a.title, '') AS title, \
             COALESCE(r.description, '') AS description, {who} AS people, {star} AS favourite, {archived} AS archived \
             FROM resources_all a LEFT JOIN resources r ON r.id = a.resource_id WHERE a.kind IN ('image', 'video') \
             AND a.parent_id IS NULL AND COALESCE(a.state, 'ok') NOT IN ('trashed', 'gone') AND a.path IS NOT NULL \
             AND COALESCE(a.origin, 'found') != 'part' ORDER BY a.dated, a.path"
        ),
        &[],
    )
}

/// A name for something that isn't a file (`p3`, `g:place:oslo`), or a file's title.
const NAMED: &str = "CASE substr({}, 1, 1) \
    WHEN 'm' THEN (SELECT COALESCE(title, name) FROM media WHERE id = CAST(substr({}, 2) AS INTEGER)) \
    WHEN 'x' THEN (SELECT COALESCE(title, name) FROM resources WHERE id = CAST(substr({}, 2) AS INTEGER)) \
    WHEN 'v' THEN (SELECT name FROM voices WHERE id = CAST(substr({}, 2) AS INTEGER)) \
    WHEN 'p' THEN (SELECT name FROM voices WHERE id = CAST(substr({}, 2) AS INTEGER)) END";

pub fn collections(c: &mut Ctx) -> Go<usize> {
    let resources = c.has_table("resources");
    let named = |col: &str| {
        if resources {
            NAMED.replace("{}", col)
        } else {
            "NULL".into()
        }
    };
    let mut n = 0;
    if c.has_table("collections") {
        sql::table(
            c,
            "Collections/collections.csv",
            "SELECT name, description, rules, {day:created} AS created FROM collections ORDER BY name",
            &[],
        )?;
        let mut all = vec![
            "SELECT c.name AS collection, 'm' || m.id AS ref, COALESCE(m.title, m.name) AS title FROM collection_members x \
             JOIN collections c ON c.id = x.collection_id JOIN media m ON m.id = x.media_id"
                .to_string(),
        ];
        if c.has_table("collection_resources") {
            all.push(
                "SELECT c.name, 'x' || r.id, COALESCE(r.title, r.name) FROM collection_resources x JOIN collections c ON \
                 c.id = x.collection_id JOIN resources r ON r.id = x.resource_id WHERE x.how != 'excluded'"
                    .into(),
            );
        }
        if c.has_table("collection_things") {
            all.push(format!(
                "SELECT c.name, x.target, {} FROM collection_things x JOIN collections c ON c.id = x.collection_id",
                named("x.target")
            ));
        }
        n += sql::table(
            c,
            "Collections/in collections.csv",
            &format!(
                "SELECT collection, title, ref AS file, ref AS id FROM ({}) ORDER BY collection, title",
                all.join(" UNION ALL ")
            ),
            &[],
        )?;
    }
    if c.has_table("homes") {
        n += sql::table(
            c,
            "Collections/projects and areas.csv",
            "SELECT h.kind, h.name, p.name AS inside, h.status, CASE h.archived WHEN 1 THEN 'yes' ELSE '' END AS archived, \
             h.note, {day:h.created} AS created FROM homes h LEFT JOIN homes p ON p.id = h.parent_id ORDER BY h.kind, h.name",
            &[],
        )?;
        if c.has_table("filings") {
            sql::table(
                c,
                "Collections/in projects and areas.csv",
                &format!(
                    "SELECT h.kind, h.name AS project_or_area, {} AS title, f.target AS file, f.target AS id, \
                     CASE f.confirmed WHEN 1 THEN '' ELSE 'suggested' END AS suggested FROM filings f JOIN homes h ON \
                     h.id = f.home_id ORDER BY h.kind, h.name",
                    named("f.target")
                ),
                &[],
            )?;
        }
    }
    if c.has_table("resource_facts") {
        n += sql::table(
            c,
            "Collections/tags.csv",
            "SELECT t.value AS tag, COALESCE(r.title, r.name) AS title, COALESCE('m' || r.media_id, 'x' || r.id) AS file \
             FROM resource_facts f JOIN resources r ON r.id = f.resource_id, json_each(CASE WHEN json_valid(f.data) THEN \
             f.data ELSE '{}' END, '$.tags') t WHERE f.source = 'user' AND f.producer = 'user' AND t.type = 'text' \
             ORDER BY tag, title",
            &[],
        )?;
    }
    if c.has_table("media_tag_edits") {
        sql::table(
            c,
            "Collections/details you changed.csv",
            "SELECT 'm' || e.media_id AS file, e.key AS detail, e.value FROM media_tag_edits e ORDER BY e.media_id, e.key",
            &[],
        )?;
    }
    if c.has_table("files_star") {
        n += sql::table(
            c,
            "Collections/starred.csv",
            &format!(
                "SELECT {} AS title, ref AS file, {{day:at}} AS starred FROM files_star ORDER BY at",
                named("ref")
            ),
            &[],
        )?;
    }
    if c.has_table("thing_links") {
        n += sql::table(
            c,
            "Collections/links.csv",
            &format!(
                "SELECT l.a AS one, {} AS one_title, l.b AS other, {} AS other_title, {{day:l.created}} AS linked \
                 FROM thing_links l ORDER BY l.id",
                named("l.a"),
                named("l.b")
            ),
            &[],
        )?;
    }
    // what was marked and said on a recording or a page
    if c.has_table("highlights") {
        n += sql::table(
            c,
            "Collections/highlights in recordings.csv",
            "SELECT m.title, 'm' || m.id AS file, h.t0 AS from_second, h.t1 AS to_second, h.quote, h.color FROM highlights h \
             JOIN media m ON m.id = h.media_id ORDER BY m.id, h.t0",
            &[],
        )?;
    }
    if c.has_table("notes") {
        n += sql::table(
            c,
            "Collections/notes on recordings.csv",
            "SELECT m.title, 'm' || m.id AS file, n.t AS second, n.text, {day:n.created} AS written FROM notes n \
             JOIN media m ON m.id = n.media_id ORDER BY m.id, n.t",
            &[],
        )?;
    }
    if c.has_table("resource_highlights") {
        n += sql::table(
            c,
            "Collections/highlights in documents.csv",
            "SELECT COALESCE(r.title, r.name) AS title, 'x' || r.id AS file, h.page, h.quote, h.color, \
             (SELECT group_concat(t.text, ' / ') FROM resource_comments t WHERE t.highlight_id = h.id) AS comments \
             FROM resource_highlights h JOIN resources r ON r.id = h.resource_id ORDER BY r.id, h.page, h.id",
            &[],
        )?;
    }
    Ok(n)
}

/// Everything in the graph, the small things too.
pub fn graph(c: &mut Ctx) -> Go<usize> {
    if !c.has_table("kg_entities") {
        return Ok(0);
    }
    let all = g::view(
        &c.st,
        &g::ViewOpts {
            limit: 1_000_000_000,
            min_links: Some(1),
            min_recs: Some(1),
            ..g::ViewOpts::default()
        },
    )?;
    if all.nodes.is_empty() {
        return Ok(0);
    }
    let folder = PathBuf::from("Graph");
    c.out.put(folder.join("graph.graphml"), g::graphml(&all))?;
    c.out.put(
        folder.join("nodes.csv"),
        format!("\u{feff}{}", fusion_reads::graph_api::nodes_csv(&all)),
    )?;
    c.out.put(
        folder.join("edges.csv"),
        format!("\u{feff}{}", fusion_reads::graph_api::edges_csv(&all)),
    )?;
    Ok(all.nodes.len())
}
