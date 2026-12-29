//! The library as tables: what's in it under plain names, and nothing else of the catalogue.
//!
//! A query sees only these. Hidden numbers on papers, the clipboard, passwords and keys aren't in them, and text goes
//! through the mask the person's hidden values are kept out of everything else with. The text of documents and email
//! isn't here either: search finds that.
//!
//! These names are ones saved queries are written with (ADR-189): add tables and columns, and never rename one.

use std::collections::HashSet;

use rusqlite::Connection;
use rusqlite::functions::FunctionFlags;

use crate::source::{Column, Table};
use crate::{Error, Result, quoted};

struct View {
    name: &'static str,
    about: &'static str,
    /// The catalogue's tables it's made of: left out when one isn't there yet.
    needs: &'static [&'static str],
    /// Its columns: name, type, and the table and column its values are found in.
    columns: &'static [(&'static str, &'static str, &'static str)],
    /// No `(SELECT …)` in its FROM: SQLite would name that as what reads, and the guard would say no.
    sql: &'static str,
}

/// A moment as a day and a time here.
macro_rules! when {
    ($c:literal) => {
        concat!("datetime(", $c, ", 'unixepoch', 'localtime')")
    };
}

/// Where a note's facts are.
const NOTE: &str = "f.source = 'sidecar' AND f.producer = 'notes.import@1'";

const VIEWS: &[View] = &[
    View {
        name: "recordings",
        about: "Sound and video with speech in it, one row each",
        needs: &["media", "results", "segments", "speakers"],
        columns: &[
            ("id", "INTEGER", "key"),
            ("name", "TEXT", ""),
            ("folder", "TEXT", ""),
            ("recorded", "TEXT", ""),
            ("minutes", "REAL", ""),
            ("video", "INTEGER", ""),
            ("language", "TEXT", ""),
            ("lines", "INTEGER", ""),
            ("speakers", "INTEGER", ""),
            ("bytes", "INTEGER", ""),
            ("added", "TEXT", ""),
        ],
        sql: concat!(
            "SELECT m.id, m.name, m.dir, coalesce(m.created, ",
            when!("m.birthtime"),
            "), round(m.duration / 60.0, 1), coalesce(m.has_video, 0), r.language, \
             (SELECT count(*) FROM segments s WHERE s.media_id = m.id), \
             (SELECT count(*) FROM main.speakers p WHERE p.media_id = m.id), m.size, ",
            when!("m.first_seen"),
            " FROM media m LEFT JOIN results r ON r.media_id = m.id"
        ),
    },
    View {
        name: "lines",
        about: "Every line said, with who said it and when",
        needs: &["media", "segments", "speakers", "voices"],
        columns: &[
            ("id", "INTEGER", "key"),
            ("recording_id", "INTEGER", "recordings.id"),
            ("recording", "TEXT", ""),
            ("seconds", "REAL", ""),
            ("person_id", "INTEGER", "people.id"),
            ("speaker", "TEXT", ""),
            ("text", "TEXT", ""),
            ("translation", "TEXT", ""),
            ("language", "TEXT", ""),
        ],
        sql: "SELECT s.id, s.media_id, m.name, s.t0, p.voice_id, coalesce(v.name, s.speaker), hidden(s.text), \
              hidden(s.translation), s.language FROM segments s JOIN media m ON m.id = s.media_id \
              LEFT JOIN main.speakers p ON p.media_id = s.media_id AND p.label = s.speaker \
              LEFT JOIN voices v ON v.id = p.voice_id",
    },
    View {
        name: "notes",
        about: "Notes brought in from Apple Notes, Notion, Trilium and others, with their folders, dates and text",
        needs: &["resources", "resource_facts", "resource_text"],
        columns: &[
            ("id", "INTEGER", "key"),
            ("title", "TEXT", ""),
            ("app", "TEXT", ""),
            ("folder", "TEXT", ""),
            ("created", "TEXT", ""),
            ("updated", "TEXT", ""),
            ("body", "TEXT", ""),
            ("path", "TEXT", ""),
        ],
        sql: "NOTES",
    },
    View {
        name: "recording_notes",
        about: "Notes you wrote at a moment of a recording",
        needs: &["notes", "media"],
        columns: &[
            ("id", "INTEGER", "key"),
            ("recording_id", "INTEGER", "recordings.id"),
            ("seconds", "REAL", ""),
            ("text", "TEXT", ""),
            ("written", "TEXT", ""),
        ],
        sql: concat!(
            "SELECT n.id, n.media_id, n.t, hidden(n.text), ",
            when!("n.created"),
            " FROM main.notes n"
        ),
    },
    View {
        name: "pages",
        about: "Note pages you wrote in Fusion",
        needs: &["pages"],
        columns: &[
            ("id", "TEXT", "key"),
            ("title", "TEXT", ""),
            ("text", "TEXT", ""),
            ("created", "TEXT", ""),
            ("updated", "TEXT", ""),
        ],
        sql: concat!(
            "SELECT p.target, hidden(p.title), hidden(p.text), ",
            when!("p.created"),
            ", ",
            when!("p.updated"),
            " FROM main.pages p"
        ),
    },
    View {
        name: "files",
        about: "Documents, pictures, email, web pages and everything else that isn't a recording",
        needs: &["resources"],
        columns: &[
            ("id", "INTEGER", "key"),
            ("kind", "TEXT", ""),
            ("name", "TEXT", ""),
            ("title", "TEXT", ""),
            ("author", "TEXT", ""),
            ("dated", "TEXT", ""),
            ("language", "TEXT", ""),
            ("pages", "INTEGER", ""),
            ("bytes", "INTEGER", ""),
            ("latitude", "REAL", ""),
            ("longitude", "REAL", ""),
            ("part_of", "INTEGER", "files.id"),
            ("path", "TEXT", ""),
            ("url", "TEXT", ""),
            ("state", "TEXT", ""),
            ("added", "TEXT", ""),
        ],
        sql: concat!(
            "SELECT r.id, r.kind, hidden(r.name), hidden(r.title), r.author, ",
            when!("r.dated"),
            ", r.language, r.pages, r.size, r.lat, r.lon, r.parent_id, hidden(r.path), r.url, r.state, ",
            when!("r.first_seen"),
            " FROM resources r WHERE r.media_id IS NULL AND r.state != 'trashed'"
        ),
    },
    View {
        name: "people",
        about: "People with a name, and how much of them there is",
        needs: &["voices", "speakers"],
        columns: &[
            ("id", "INTEGER", "key"),
            ("name", "TEXT", ""),
            ("recordings", "INTEGER", ""),
            ("minutes_spoken", "REAL", ""),
            ("named_by_you", "INTEGER", ""),
            ("added", "TEXT", ""),
        ],
        sql: concat!(
            "SELECT v.id, v.name, (SELECT count(DISTINCT p.media_id) FROM main.speakers p WHERE p.voice_id = v.id), \
             (SELECT round(sum(p.seconds) / 60.0, 1) FROM main.speakers p WHERE p.voice_id = v.id), \
             CASE WHEN v.auto = 1 THEN 0 ELSE 1 END, ",
            when!("v.created"),
            " FROM voices v"
        ),
    },
    View {
        name: "emails",
        about: "Emails in the library: who, when and about what",
        needs: &["resources", "mail_people", "mail_addresses"],
        columns: &[
            ("id", "INTEGER", "files.id"),
            ("subject", "TEXT", ""),
            ("sent", "TEXT", ""),
            ("sender", "TEXT", ""),
            ("sender_address", "TEXT", ""),
            ("recipients", "INTEGER", ""),
            ("person_id", "INTEGER", "people.id"),
        ],
        sql: concat!(
            "SELECT r.id, hidden(coalesce(r.title, r.name)), ",
            when!("r.dated"),
            ", a.name, p.address, (SELECT count(*) FROM mail_people t WHERE t.resource_id = r.id AND t.role IN ('to', 'cc')), \
             a.voice_id FROM resources r LEFT JOIN mail_people p ON p.resource_id = r.id AND p.role = 'from' \
             LEFT JOIN mail_addresses a ON a.address = p.address WHERE r.kind = 'email'"
        ),
    },
    View {
        name: "topics",
        about: "People, places, organisations and things that are talked about",
        needs: &["kg_entities", "kg_evidence"],
        columns: &[
            ("id", "INTEGER", "key"),
            ("name", "TEXT", ""),
            ("type", "TEXT", ""),
            ("description", "TEXT", ""),
            ("mentions", "INTEGER", ""),
            ("recordings", "INTEGER", ""),
            ("person_id", "INTEGER", "people.id"),
            ("uri", "TEXT", ""),
        ],
        sql: "SELECT e.id, e.name, e.type, e.description, \
              (SELECT count(*) FROM kg_evidence x WHERE x.entity_id = e.id), \
              (SELECT count(DISTINCT x.media_id) FROM kg_evidence x WHERE x.entity_id = e.id), e.voice_id, e.uri \
              FROM kg_entities e WHERE coalesce(e.hidden, 0) = 0",
    },
    View {
        name: "links",
        about: "How topics are connected",
        needs: &["kg_entities", "kg_relations"],
        columns: &[
            ("id", "INTEGER", "key"),
            ("from_id", "INTEGER", "topics.id"),
            ("from_name", "TEXT", ""),
            ("type", "TEXT", ""),
            ("to_id", "INTEGER", "topics.id"),
            ("to_name", "TEXT", ""),
            ("description", "TEXT", ""),
        ],
        sql: "SELECT l.id, l.src, a.name, l.type, l.dst, b.name, l.description FROM kg_relations l \
              JOIN kg_entities a ON a.id = l.src JOIN kg_entities b ON b.id = l.dst \
              WHERE coalesce(l.hidden, 0) = 0 AND coalesce(a.hidden, 0) = 0 AND coalesce(b.hidden, 0) = 0",
    },
    View {
        name: "claims",
        about: "Decisions, promises and facts found in what was said",
        needs: &["kg_claims"],
        columns: &[
            ("id", "INTEGER", "key"),
            ("recording_id", "INTEGER", "recordings.id"),
            ("seconds", "REAL", ""),
            ("type", "TEXT", ""),
            ("subject", "TEXT", ""),
            ("claim", "TEXT", ""),
            ("said_by", "TEXT", ""),
            ("date", "TEXT", ""),
            ("status", "TEXT", ""),
        ],
        sql: "SELECT c.id, c.media_id, c.t, c.type, c.subject, hidden(c.claim), c.said_by, c.date, c.status FROM kg_claims c",
    },
    View {
        name: "tags",
        about: "The tags you gave files",
        needs: &["resource_facts"],
        columns: &[("file_id", "INTEGER", "files.id"), ("tag", "TEXT", "")],
        sql: "SELECT f.resource_id, t.value FROM resource_facts f, json_each(CASE WHEN json_valid(f.data) THEN f.data \
              ELSE '{}' END, '$.tags') t WHERE f.source = 'user' AND f.producer = 'user' AND t.type = 'text'",
    },
    View {
        name: "collections",
        about: "Your collections",
        needs: &["collections", "collection_members", "collection_resources"],
        columns: &[
            ("id", "INTEGER", "key"),
            ("name", "TEXT", ""),
            ("description", "TEXT", ""),
            ("recordings", "INTEGER", ""),
            ("files", "INTEGER", ""),
            ("updated", "TEXT", ""),
        ],
        sql: concat!(
            "SELECT c.id, c.name, c.description, (SELECT count(*) FROM collection_members i WHERE i.collection_id = c.id), \
             (SELECT count(*) FROM collection_resources i WHERE i.collection_id = c.id AND i.how <> 'excluded'), ",
            when!("coalesce(c.updated, c.created)"),
            " FROM main.collections c"
        ),
    },
    View {
        name: "projects",
        about: "Your projects, areas and resources",
        needs: &["homes"],
        columns: &[
            ("id", "INTEGER", "key"),
            ("kind", "TEXT", ""),
            ("name", "TEXT", ""),
            ("part_of", "INTEGER", "projects.id"),
            ("status", "TEXT", ""),
            ("archived", "INTEGER", ""),
        ],
        sql: "SELECT h.id, h.kind, h.name, h.parent_id, h.status, h.archived FROM homes h",
    },
    View {
        name: "todos",
        about: "To-dos you wrote",
        needs: &["todos"],
        columns: &[
            ("id", "INTEGER", "key"),
            ("text", "TEXT", ""),
            ("project_id", "INTEGER", "projects.id"),
            ("due", "TEXT", ""),
            ("done", "TEXT", ""),
            ("added", "TEXT", ""),
        ],
        sql: concat!(
            "SELECT t.id, hidden(t.text), t.home_id, t.due, ",
            when!("t.done"),
            ", ",
            when!("t.created"),
            " FROM main.todos t WHERE t.deleted IS NULL"
        ),
    },
    View {
        name: "speakers",
        about: "Who is heard in which recording, a row for each voice",
        needs: &["speakers", "voices", "segments"],
        columns: &[
            ("recording_id", "INTEGER", "recordings.id"),
            ("speaker", "TEXT", ""),
            ("person_id", "INTEGER", "people.id"),
            ("name", "TEXT", ""),
            ("minutes", "REAL", ""),
            ("lines", "INTEGER", ""),
        ],
        sql: "SELECT p.media_id, p.label, p.voice_id, v.name, round(p.seconds / 60.0, 1), \
              (SELECT count(*) FROM segments s WHERE s.media_id = p.media_id AND s.speaker = p.label) \
              FROM main.speakers p LEFT JOIN voices v ON v.id = p.voice_id",
    },
    View {
        name: "email_people",
        about: "Who each email is from and to",
        needs: &["mail_people", "mail_addresses"],
        columns: &[
            ("email_id", "INTEGER", "emails.id"),
            ("role", "TEXT", ""),
            ("address", "TEXT", ""),
            ("name", "TEXT", ""),
            ("person_id", "INTEGER", "people.id"),
        ],
        sql: "SELECT p.resource_id, p.role, p.address, a.name, a.voice_id FROM mail_people p LEFT JOIN mail_addresses a ON a.address = p.address",
    },
    View {
        name: "file_people",
        about: "Who a file is about, as you or a step said",
        needs: &["resource_people"],
        columns: &[
            ("file_id", "INTEGER", "files.id"),
            ("person_id", "INTEGER", "people.id"),
            ("how", "TEXT", ""),
        ],
        sql: "SELECT r.resource_id, r.voice_id, r.relation FROM resource_people r",
    },
    View {
        name: "mentions",
        about: "Which recordings and files each topic is in, and how often",
        needs: &["kg_evidence", "kg_resource_evidence", "kg_entities"],
        columns: &[
            ("topic_id", "INTEGER", "topics.id"),
            ("recording_id", "INTEGER", "recordings.id"),
            ("file_id", "INTEGER", "files.id"),
            ("times", "INTEGER", ""),
        ],
        sql: "SELECT x.entity_id, x.media_id, NULL, count(*) FROM kg_evidence x JOIN kg_entities e ON e.id = x.entity_id \
              WHERE coalesce(e.hidden, 0) = 0 GROUP BY x.entity_id, x.media_id \
              UNION ALL SELECT e.id, NULL, x.resource_id, count(*) FROM kg_resource_evidence x \
              JOIN kg_entities e ON e.key = x.entity_key AND e.type = x.entity_type \
              WHERE coalesce(e.hidden, 0) = 0 GROUP BY e.id, x.resource_id",
    },
    View {
        name: "collection_files",
        about: "What is in each collection",
        needs: &["collection_members", "collection_resources"],
        columns: &[
            ("collection_id", "INTEGER", "collections.id"),
            ("recording_id", "INTEGER", "recordings.id"),
            ("file_id", "INTEGER", "files.id"),
        ],
        sql: "SELECT m.collection_id, m.media_id, NULL FROM collection_members m UNION ALL \
              SELECT r.collection_id, NULL, r.resource_id FROM collection_resources r WHERE r.how <> 'excluded'",
    },
];

fn sql_of(v: &View) -> String {
    if v.sql != "NOTES" {
        return v.sql.to_string();
    }
    // (one note is one row, however many pieces its text was kept in)
    format!(
        "SELECT r.id, hidden(coalesce(r.title, r.name)), json_extract(f.data, '$.note.from'), \
         json_extract(f.data, '$.note.folder'), json_extract(f.data, '$.created'), json_extract(f.data, '$.modified'), \
         hidden((SELECT group_concat(t.text, char(10)) FROM resource_text t WHERE t.resource_id = r.id AND t.kind IN ('page', 'body'))), \
         r.path FROM resource_facts f JOIN resources r ON r.id = f.resource_id \
         WHERE {NOTE} AND json_valid(f.data) AND r.kind IN ('document', 'webpage')"
    )
}

/// The catalogue's tables these are made of.
pub(crate) fn under() -> HashSet<String> {
    VIEWS
        .iter()
        .flat_map(|v| v.needs)
        .map(|t| (*t).to_string())
        .collect()
}

/// Makes the tables on a connection to the catalogue: each a view people see, over one with a name nobody can guess, which
/// is the only thing the guard lets read the catalogue.
pub(crate) fn shown(
    conn: &Connection,
    mask: fn(&str) -> Option<String>,
) -> Result<(Vec<Table>, HashSet<String>)> {
    conn.create_scalar_function(
        "hidden",
        1,
        FunctionFlags::SQLITE_UTF8
            | FunctionFlags::SQLITE_DETERMINISTIC
            | FunctionFlags::SQLITE_INNOCUOUS,
        move |c| {
            let t: Option<String> = c.get(0)?;
            Ok(t.map(|t| mask(&t).unwrap_or(t)))
        },
    )?;
    let mut key = [0u8; 16];
    getrandom::fill(&mut key).map_err(|e| Error(e.to_string()))?;
    let key: String = key.iter().map(|b| format!("{b:02x}")).collect();
    let (mut known, mut behind) = (Vec::new(), HashSet::new());
    for v in VIEWS {
        let mut st = conn.prepare("SELECT count(*) FROM main.sqlite_master WHERE name = ?")?;
        let mut here = true;
        for t in v.needs {
            here &= st.query_row([t], |r| r.get::<_, i64>(0))? > 0;
        }
        if !here {
            continue;
        }
        let names: Vec<String> = v.columns.iter().map(|c| quoted(c.0)).collect();
        let names = names.join(", ");
        let inner = format!("{}_{key}", v.name);
        conn.execute_batch(&format!(
            "CREATE TEMP VIEW {0} ({names}) AS {1}; CREATE TEMP VIEW {2} AS SELECT {names} FROM temp.{0};",
            quoted(&inner),
            sql_of(v),
            quoted(v.name),
        ))?;
        behind.insert(inner);
        known.push(Table {
            name: v.name.into(),
            about: v.about.into(),
            columns: v
                .columns
                .iter()
                .map(|(name, kind, to)| Column {
                    name: (*name).into(),
                    kind: (*kind).into(),
                    key: *to == "key",
                    links: to.split_once('.').map(|(t, c)| (t.into(), c.into())),
                })
                .collect(),
        });
    }
    if known.is_empty() {
        return Err(Error("There's nothing in the library yet.".into()));
    }
    Ok((known, behind))
}
