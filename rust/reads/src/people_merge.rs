//! Merge people and Unmerge (ADR-093): the graph's half. The catalogue moves speakers, faces, prints, tags, addresses
//! and graph entities from the person merged in to the person kept, and writes down what it moved
//! (`fusion_catalogue::people`). Here the entity the person merged in had joins the kept person's entity through the
//! graph's own merge, so their names become aliases and their mentions the kept person's; Unmerge undoes that merge
//! first, then the catalogue's.

use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_catalogue::people as P;
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::db::{self, at};
use crate::graph_edit as GE;
use crate::py::{int, s};

fn voice_id(st: &Store, name: &str) -> Result<Option<i64>> {
    Ok(db::one(
        st,
        "SELECT id FROM voices WHERE name = ?",
        &[s(name.to_string())],
    )?
    .and_then(|r| db::i(at(&r, "id"))))
}

/// After merge `merge_id` into the person named `into`: each graph entity it moved over joins the entity the kept
/// person already had (the one with their name first, else the oldest). How many joined.
pub fn join_graph(st: &Store, merge_id: i64, into: &str) -> Result<i64> {
    let Some(vid) = voice_id(st, into)? else {
        return Ok(0);
    };
    let moved = P::moved(st, merge_id, "kg_entities")?;
    if moved.is_empty() {
        return Ok(0);
    }
    let theirs = db::all(
        st,
        "SELECT id FROM kg_entities WHERE voice_id = ? ORDER BY (lower(name) = lower(?)) DESC, id",
        &[int(vid), s(into.to_string())],
    )?;
    let Some(keep) = theirs
        .iter()
        .filter_map(|r| db::i(at(r, "id")))
        .find(|id| !moved.contains(id))
    else {
        return Ok(0);
    };
    let mut n = 0;
    for oid in moved {
        let still = db::one(
            st,
            "SELECT 1 AS x FROM kg_entities WHERE id = ? AND voice_id = ?",
            &[int(oid), int(vid)],
        )?;
        if still.is_none() {
            continue;
        }
        if GE::merge(st, keep, &[oid], "person")?.is_empty() {
            continue;
        }
        if let Some(kg) = db::one(
            st,
            "SELECT MAX(id) AS id FROM kg_merges WHERE kept = ?",
            &[int(keep)],
        )?
        .and_then(|r| db::i(at(&r, "id")))
        {
            P::note_graph(st, merge_id, kg)?;
            n += 1;
        }
    }
    Ok(n)
}

/// Before Unmerge `merge_id`: the graph merges it made are undone, newest first (one already undone by hand is
/// left). How many.
pub fn unjoin_graph(st: &Store, merge_id: i64) -> Result<i64> {
    let mut n = 0;
    for kg in P::moved(st, merge_id, P::GRAPH)?.into_iter().rev() {
        let open = db::one(
            st,
            "SELECT 1 AS x FROM kg_merges WHERE id = ? AND undone IS NULL",
            &[int(kg)],
        )?;
        if open.is_some() {
            GE::undo_merge(st, kg)?;
            n += 1;
        }
    }
    Ok(n)
}

/// `POST /api/people/merge {into, names}`: each of `names` merged into the person `into` (made by the first rename
/// when nobody has that name yet). The merges, each one to be undone with `POST /api/merges/{id}/undo`.
pub fn merge(st: &Arc<Store>, into: &str, names: &[String]) -> Result<(Vec<Py>, Vec<i64>)> {
    let mut merges = Vec::new();
    let mut gone = Vec::new();
    for name in names {
        if name == into {
            continue;
        }
        *st.last_merge.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let res = st.rename_voice(name, into)?;
        if res != "merged" {
            continue;
        }
        let Some(mid) = *st.last_merge.lock().unwrap_or_else(|e| e.into_inner()) else {
            continue;
        };
        let joined = join_graph(st, mid, into)?;
        let mut d = Dict::new();
        d.insert(s("id"), int(mid));
        d.insert(s("name"), s(name.clone()));
        d.insert(s("graph"), int(joined));
        merges.push(Py::Dict(d));
        gone.push(mid);
    }
    Ok((merges, gone))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mention of someone merged into another person opens that person, and theirs again after Unmerge (ADR-197).
    #[test]
    fn mentions_and_links_follow_the_person() {
        let st = fixture("mentions");
        let id = |name: &str| {
            voice_id(&st, name)
                .unwrap_or_else(|e| panic!("{}", e.message))
                .unwrap_or_else(|| panic!("no {name}"))
        };
        let (ali, hina) = (id("Ali"), id("Hina"));
        let run = |sql: &str, args: &[Py]| {
            db::exec(&st, sql, args).unwrap_or_else(|e| panic!("{}", e.message));
            db::commit(&st).unwrap_or_else(|e| panic!("{}", e.message));
        };
        let said =
            |v: i64| format!("Ask [@Ali](/graph/node/v{v}) and [@Hina](/graph/node/v{hina})");
        run(
            "INSERT INTO notes(id, media_id, text) VALUES (901, 1, ?), (902, 1, ?)",
            &[s(said(ali)), s(said(ali))],
        );
        run(
            "INSERT INTO page_links(target, ref, how) VALUES ('m2', ?, 'link')",
            &[s(format!("v{ali}"))],
        );
        let text = |n: i64| {
            db::one(&st, "SELECT text FROM notes WHERE id = ?", &[int(n)])
                .unwrap_or_else(|e| panic!("{}", e.message))
                .map(|r| at(&r, "text").to_str())
                .unwrap_or_default()
        };
        let linked = || {
            db::one(
                &st,
                "SELECT ref FROM page_links WHERE target = 'm2' AND how = 'link'",
                &[],
            )
            .unwrap_or_else(|e| panic!("{}", e.message))
            .map(|r| at(&r, "ref").to_str())
            .unwrap_or_default()
        };
        let (_, merges) =
            merge(&st, "Hina", &["Ali".into()]).unwrap_or_else(|e| panic!("{}", e.message));
        assert_eq!((text(901), linked()), (said(hina), format!("v{hina}")));
        // changed since: it stays as the owner left it
        run("UPDATE notes SET text = 'Asked' WHERE id = 902", &[]);
        st.unmerge(&int(merges[0]), &Py::None)
            .unwrap_or_else(|e| panic!("{}", e.message));
        let back = id("Ali");
        assert_eq!((text(901), linked()), (said(back), format!("v{back}")));
        assert_eq!(text(902), "Asked");
        // forgotten: the name stays in the words, and leads to nobody
        st.delete_voice("Ali")
            .unwrap_or_else(|e| panic!("{}", e.message));
        assert_eq!(
            text(901),
            format!("Ask @Ali and [@Hina](/graph/node/v{hina})")
        );
    }

    /// A copy of the HTTP fixture's catalogue (invented people: Hina, Ali, Sara, Unknown 1), never the fixture itself.
    fn fixture(name: &str) -> Arc<Store> {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixture/home");
        let base = std::env::var("TMPDIR").unwrap_or_else(|_| {
            format!("{}/scratch/tmp", std::env::var("HOME").unwrap_or_default())
        });
        let dir =
            std::path::Path::new(&base).join(format!("people-merge-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        for f in ["pytts.db", "pytts.db-wal", "pytts.db-shm"] {
            if src.join(f).exists() {
                std::fs::copy(src.join(f), dir.join(f)).unwrap_or_else(|e| panic!("{e}"));
            }
        }
        let path = dir.join("pytts.db").to_string_lossy().into_owned();
        Arc::new(
            Store::new(&path)
                .and_then(Store::open)
                .unwrap_or_else(|e| panic!("{e}")),
        )
    }

    fn n(st: &Store, sql: &str, args: &[Py]) -> i64 {
        db::one(st, sql, args)
            .unwrap_or_else(|e| panic!("{e}"))
            .and_then(|r| db::i(at(&r, "n")))
            .unwrap_or(-1)
    }

    fn vid(st: &Store, name: &str) -> i64 {
        voice_id(st, name)
            .unwrap_or_else(|e| panic!("{e}"))
            .unwrap_or(-1)
    }

    fn links(st: &Store) {
        st.with(|db| {
            db.executescript(
                "CREATE TABLE face_prints (id INTEGER PRIMARY KEY, resource_id INTEGER, face TEXT, \
                   voice_id INTEGER REFERENCES voices(id) ON DELETE SET NULL, how TEXT);
                 CREATE TABLE tagged_people (resource_id INTEGER NOT NULL, \
                   voice_id INTEGER NOT NULL REFERENCES voices(id) ON DELETE CASCADE, source TEXT NOT NULL, name TEXT, \
                   created REAL, PRIMARY KEY (resource_id, voice_id, source));
                 CREATE TABLE mail_addresses (address TEXT PRIMARY KEY, name TEXT, \
                   voice_id INTEGER REFERENCES voices(id) ON DELETE SET NULL, how TEXT);",
            )
        })
        .unwrap_or_else(|e| panic!("{e}"));
        let (ali, sara) = (vid(st, "Ali"), vid(st, "Sara"));
        for (sql, args) in [
            (
                "INSERT INTO face_prints(resource_id, face, voice_id, how) VALUES (1, 'face=000', ?, 'named')",
                vec![int(sara)],
            ),
            (
                "INSERT INTO face_prints(resource_id, face, voice_id, how) VALUES (2, 'face=001', ?, 'matched')",
                vec![int(sara)],
            ),
            (
                "INSERT INTO face_prints(resource_id, face, voice_id, how) VALUES (3, 'face=000', ?, 'named')",
                vec![int(ali)],
            ),
            (
                "INSERT INTO tagged_people VALUES (7, ?, 'sidecar', 'Ali', 1)",
                vec![int(ali)],
            ),
            (
                "INSERT INTO tagged_people VALUES (7, ?, 'sidecar', 'Sara', 1)",
                vec![int(sara)],
            ),
            (
                "INSERT INTO tagged_people VALUES (8, ?, 'sidecar', 'Sara', 1)",
                vec![int(sara)],
            ),
            (
                "INSERT INTO mail_addresses VALUES ('sara@example.com', 'Sara', ?, 'named')",
                vec![int(sara)],
            ),
        ] {
            db::exec(st, sql, &args).unwrap_or_else(|e| panic!("{e}"));
        }
        db::commit(st).unwrap_or_else(|e| panic!("{e}"));
    }

    #[test]
    fn merge_keeps_faces_tags_mail_and_graph_and_unmerge_restores_them() {
        let st = fixture("full");
        links(&st);
        let (ali, sara) = (vid(&st, "Ali"), vid(&st, "Sara"));
        let sara_entity = n(
            &st,
            "SELECT id AS n FROM kg_entities WHERE voice_id = ?",
            &[int(sara)],
        );
        let ali_entity = n(
            &st,
            "SELECT id AS n FROM kg_entities WHERE voice_id = ?",
            &[int(ali)],
        );
        let sara_mentions = n(
            &st,
            "SELECT COUNT(*) AS n FROM kg_evidence WHERE entity_id = ?",
            &[int(sara_entity)],
        );
        let ali_mentions = n(
            &st,
            "SELECT COUNT(*) AS n FROM kg_evidence WHERE entity_id = ?",
            &[int(ali_entity)],
        );
        let speakers = n(
            &st,
            "SELECT COUNT(*) AS n FROM speakers WHERE voice_id IN (?, ?)",
            &[int(ali), int(sara)],
        );

        let (merges, ids) = merge(&st, "Ali", &["Sara".into()]).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(ids.len(), 1, "{merges:?}");
        assert_eq!(vid(&st, "Sara"), -1);
        assert_eq!(
            n(
                &st,
                "SELECT COUNT(*) AS n FROM speakers WHERE voice_id = ?",
                &[int(ali)]
            ),
            speakers
        );
        // nothing lost: faces, tags (the picture both were tagged in keeps one), the address
        assert_eq!(
            n(
                &st,
                "SELECT COUNT(*) AS n FROM face_prints WHERE voice_id = ?",
                &[int(ali)]
            ),
            3
        );
        assert_eq!(
            n(
                &st,
                "SELECT COUNT(*) AS n FROM face_prints WHERE voice_id IS NULL",
                &[]
            ),
            0
        );
        assert_eq!(
            n(
                &st,
                "SELECT COUNT(*) AS n FROM tagged_people WHERE voice_id = ?",
                &[int(ali)]
            ),
            2
        );
        assert_eq!(
            n(
                &st,
                "SELECT COUNT(*) AS n FROM mail_addresses WHERE voice_id = ?",
                &[int(ali)]
            ),
            1
        );
        // one person in the graph: Sara's entity joined Ali's, her name an alias, her mentions his
        assert_eq!(
            n(
                &st,
                "SELECT COUNT(*) AS n FROM kg_entities WHERE id = ?",
                &[int(sara_entity)]
            ),
            0
        );
        assert_eq!(
            n(
                &st,
                "SELECT COUNT(*) AS n FROM kg_entities WHERE voice_id = ?",
                &[int(ali)]
            ),
            1
        );
        assert_eq!(
            n(
                &st,
                "SELECT COUNT(*) AS n FROM kg_aliases WHERE entity_id = ? AND lower(alias) = 'sara'",
                &[int(ali_entity)]
            ),
            1
        );
        assert_eq!(
            n(
                &st,
                "SELECT COUNT(*) AS n FROM kg_evidence WHERE entity_id = ?",
                &[int(ali_entity)]
            ),
            ali_mentions + sara_mentions
        );
        let listed = st
            .merges(&Py::None, false)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(at(&listed[0], "links"), &int(6), "{listed:?}");

        // Unmerge: Sara is back with everything she brought
        let mid = ids[0];
        assert_eq!(unjoin_graph(&st, mid).unwrap_or_else(|e| panic!("{e}")), 1);
        let back = st
            .unmerge(&int(mid), &Py::None)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(at(&back, "name"), &s("Sara"));
        let sara2 = vid(&st, "Sara");
        assert!(sara2 > 0);
        assert_eq!(
            n(
                &st,
                "SELECT COUNT(*) AS n FROM face_prints WHERE voice_id = ?",
                &[int(sara2)]
            ),
            2
        );
        assert_eq!(
            n(
                &st,
                "SELECT COUNT(*) AS n FROM face_prints WHERE voice_id = ?",
                &[int(ali)]
            ),
            1
        );
        assert_eq!(
            n(
                &st,
                "SELECT COUNT(*) AS n FROM tagged_people WHERE voice_id = ?",
                &[int(sara2)]
            ),
            2
        );
        assert_eq!(
            n(
                &st,
                "SELECT COUNT(*) AS n FROM tagged_people WHERE voice_id = ?",
                &[int(ali)]
            ),
            1
        );
        assert_eq!(
            n(
                &st,
                "SELECT COUNT(*) AS n FROM mail_addresses WHERE voice_id = ?",
                &[int(sara2)]
            ),
            1
        );
        assert_eq!(
            n(
                &st,
                "SELECT voice_id AS n FROM kg_entities WHERE id = ?",
                &[int(sara_entity)]
            ),
            sara2
        );
        assert_eq!(
            n(
                &st,
                "SELECT COUNT(*) AS n FROM kg_evidence WHERE entity_id = ?",
                &[int(sara_entity)]
            ),
            sara_mentions
        );
        assert_eq!(
            n(
                &st,
                "SELECT COUNT(*) AS n FROM kg_evidence WHERE entity_id = ?",
                &[int(ali_entity)]
            ),
            ali_mentions
        );
        // and only once
        assert!(st.unmerge(&int(mid), &Py::None).is_err());
    }

    #[test]
    fn a_merge_with_only_speakers_adds_no_table() {
        let st = fixture("plain");
        let (_, ids) = merge(&st, "Hina", &["Unknown 1".into()]).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(ids.len(), 1);
        assert_eq!(
            n(
                &st,
                "SELECT COUNT(*) AS n FROM sqlite_master WHERE name = 'person_merge_links'",
                &[]
            ),
            0,
            "parity: a catalogue without faces, prints or a graph entity keeps its tables"
        );
        let back = st
            .unmerge(&int(ids[0]), &Py::None)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(at(&back, "name"), &s("Unknown 1"));
    }

    #[test]
    fn merge_needs_someone_else() {
        let st = fixture("none");
        let (_, ids) = merge(&st, "Ali", &["Ali".into()]).unwrap_or_else(|e| panic!("{e}"));
        assert!(ids.is_empty());
    }
}
