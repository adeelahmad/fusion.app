//! The flow engine's side of the catalogue (engine.rs) on a copy of the fixture: what a step that ran leaves (its
//! derivatives' files in the derived store, facts, text, parts it found, things it made, its memo row, all in one
//! transaction), what a memo hit on another copy clones, when a memo stops being a hit, and the pages and heads of
//! every feed.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::Result;
use fusion_flow::predicate::{FactSource, Predicate};
use fusion_flow::step::{NewDerivative, NewFacts, NewMade, NewResource, NewText, StepOutputs};
use fusion_flow::store::{Commit, Committed, Feed, OutputStore, Page, Resources, Scope};
use fusion_flow::{MemoKey, RunId};
use pycompat::Py;
use serde_json::{Value, json};

use super::{fail, int, os, s, scalar};
use crate::derived::DerivedStore;
use crate::engine::{self, CatalogueOutputs, CatalogueResources};
use crate::memo;
use crate::model::{self, Kind, Origin};

fn outputs_for(h: &super::Home) -> Result<(Arc<Store>, CatalogueOutputs)> {
    let st = engine::open(&h.db())?;
    let out = CatalogueOutputs::new(
        st.clone(),
        DerivedStore::new(h.home().join("derived")),
        DerivedStore::new(h.home().join("made")),
    );
    Ok((st, out))
}

fn key_of(text: &str) -> MemoKey {
    let inputs = BTreeMap::from([(
        "@resource".to_string(),
        format!("sha256:{}", memo::sha256_hex(text.as_bytes())),
    )]);
    memo::key("image.ocr", 2, &json!({}), &inputs, "")
}

fn ran(
    resource: i64,
    item: i64,
    key: Option<MemoKey>,
    work: PathBuf,
    outputs: StepOutputs,
) -> Commit {
    Commit {
        resource,
        run: RunId("r-test".into()),
        item,
        node: "ocr".into(),
        step: "image.ocr".into(),
        version: 2,
        shard: String::new(),
        memo: key,
        what: Committed::Ran {
            inputs: json!({"@resource": "sha256:ab"}),
            outputs: Box::new(outputs),
            work_dir: work,
            parts: Vec::new(),
        },
    }
}

fn picture(st: &Store, path: &str) -> Result<i64> {
    let mut r = model::NewResource::new(Kind::Image, Origin::Found);
    r.path = Some(path.into());
    r.digest = Some(memo::sha256_hex(path.as_bytes()));
    Ok(model::add(st, &r)?.0)
}

fn n(st: &Store, sql: &str, args: &[Py]) -> Result<i64> {
    fusion_reads::db::i(&scalar(st, sql, args)?).ok_or_else(|| fail(format!("no number: {sql}")))
}

#[test]
fn a_step_that_ran_leaves_its_outputs_and_its_memo_in_one_go() -> Result<()> {
    let h = super::fixture("engine-ran")?;
    let (st, out) = outputs_for(&h)?;
    let pic = picture(&st, "/photos/a.jpg")?;
    let work = h.dir.0.join("work/r-test/1");
    std::fs::create_dir_all(work.join("sub")).map_err(os)?;
    std::fs::write(work.join("frame.png"), b"png-1").map_err(os)?;
    std::fs::write(work.join("sub/frame.png"), b"png-2").map_err(os)?;
    std::fs::write(work.join("att.pdf"), b"%PDF").map_err(os)?;
    std::fs::write(work.join("made.wav"), b"RIFF").map_err(os)?;
    let key = key_of("a");
    let outputs = StepOutputs {
        values: BTreeMap::from([("text".to_string(), json!("Q3 budget"))]),
        derivatives: vec![
            NewDerivative {
                kind: "frame".into(),
                key: "t=1".into(),
                file: Some("frame.png".into()),
                mime: Some("image/png".into()),
                ..NewDerivative::default()
            },
            NewDerivative {
                kind: "frame".into(),
                key: "t=2".into(),
                file: Some(work.join("sub/frame.png")),
                ..NewDerivative::default()
            },
            NewDerivative {
                kind: "ocr".into(),
                key: "t=1".into(),
                data: Some(json!({"blocks": [{"text": "Q3 budget"}]})),
                parent: Some("t=1".into()),
                r#box: Some([0.0, 0.0, 0.5, 0.5]),
                ..NewDerivative::default()
            },
        ],
        facts: vec![NewFacts {
            source: FactSource::Embedded,
            data: json!({"title": "Whiteboard", "width": 640}),
            confidence: None,
        }],
        texts: vec![NewText {
            kind: "ocr".into(),
            text: "Q3 budget for the roof".into(),
            derivative: Some("t=1".into()),
            ..NewText::default()
        }],
        children: vec![NewResource {
            kind: "document".into(),
            part: Some("att:1".into()),
            path: Some("att.pdf".into()),
            name: Some("quote.pdf".into()),
            mime: Some("application/pdf".into()),
            facts: Some(json!({"title": "Roof quote"})),
        }],
        made: vec![NewMade {
            kind: "audio".into(),
            file: "made.wav".into(),
            executor: "builtin:test".into(),
            seed: Some(7),
            ..NewMade::default()
        }],
        cost: Some(0.25),
        meta: None,
    };
    let children = out
        .commit(&[ran(pic, 1, Some(key.clone()), work.clone(), outputs)])
        .map_err(fail)?;
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].len(), 1);
    let child = children[0][0];
    // the files moved out of the work folder into <derived>/<fan>/<key>/ (a second of a name numbered)
    let dir = DerivedStore::new(h.home().join("derived")).dir_for(&key)?;
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .map_err(os)?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["2-frame.png", "att.pdf", "frame.png"]);
    assert!(!work.join("frame.png").exists());
    // the rows: derivatives (the OCR's parent is its frame), facts, text, the part, the made thing, the memo
    assert_eq!(
        n(
            &st,
            "SELECT COUNT(*) FROM derivatives WHERE resource_id = ? AND memo = ?",
            &[int(pic), s(key.as_str())]
        )?,
        3
    );
    let parent = n(
        &st,
        "SELECT o.parent_id = f.id FROM derivatives o JOIN derivatives f ON f.resource_id = o.resource_id \
         AND f.kind = 'frame' AND f.key = 't=1' WHERE o.resource_id = ? AND o.kind = 'ocr'",
        &[int(pic)],
    )?;
    assert_eq!(parent, 1);
    assert_eq!(
        scalar(&st, "SELECT title FROM resources WHERE id = ?", &[int(pic)])?,
        s("Whiteboard")
    );
    assert_eq!(
        scalar(
            &st,
            "SELECT producer FROM resource_facts WHERE resource_id = ?",
            &[int(pic)]
        )?,
        s("image.ocr@2")
    );
    assert_eq!(
        n(
            &st,
            "SELECT COUNT(*) FROM resource_text WHERE resource_id = ? AND derivative_id IS NOT NULL",
            &[int(pic)]
        )?,
        1
    );
    assert_eq!(
        scalar(
            &st,
            "SELECT part FROM resources WHERE id = ?",
            &[int(child)]
        )?,
        s("att:1")
    );
    assert_eq!(
        scalar(
            &st,
            "SELECT title FROM resources WHERE id = ?",
            &[int(child)]
        )?,
        s("Roof quote")
    );
    assert_eq!(
        scalar(
            &st,
            "SELECT digest FROM resources WHERE id = ?",
            &[int(child)]
        )?,
        s(&memo::sha256_hex(b"%PDF"))
    );
    assert_eq!(
        n(
            &st,
            "SELECT COUNT(*) FROM derivatives WHERE resource_id = ? AND kind = 'content'",
            &[int(child)]
        )?,
        1
    );
    assert_eq!(
        n(
            &st,
            "SELECT COUNT(*) FROM generations g JOIN resources r ON r.id = g.resource_id WHERE r.origin = 'made' AND g.seed = 7",
            &[]
        )?,
        1
    );
    assert!(
        h.home()
            .join("made")
            .join(memo::fan(&key))
            .join(key.as_str())
            .join("made.wav")
            .is_file()
    );
    let kept: Value = serde_json::from_str(
        &scalar(
            &st,
            "SELECT outputs FROM flow_memo WHERE key = ?",
            &[s(key.as_str())],
        )?
        .to_str(),
    )
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(kept["from"], json!(pic));
    assert_eq!(kept["derivatives"], json!(3));
    assert_eq!(kept["cost"], json!(0.25));
    assert_eq!(
        scalar(
            &st,
            "SELECT step || '@' || version FROM flow_memo WHERE key = ?",
            &[s(key.as_str())]
        )?,
        s("image.ocr@2")
    );
    // a hit: the values
    let hit = out
        .lookup(&key)
        .map_err(fail)?
        .ok_or_else(|| fail("no hit"))?;
    assert_eq!(hit.get("text"), Some(&json!("Q3 budget")));
    assert_eq!(out.lookup(&key_of("nothing")).map_err(fail)?, None);
    Ok(())
}

#[test]
fn a_hit_on_another_copy_clones_what_the_memo_stands_for() -> Result<()> {
    let h = super::fixture("engine-cached")?;
    let (st, out) = outputs_for(&h)?;
    let first = picture(&st, "/photos/a.jpg")?;
    let copy = picture(&st, "/backup/a.jpg")?;
    let work = h.dir.0.join("work/r-test/1");
    std::fs::create_dir_all(&work).map_err(os)?;
    std::fs::write(work.join("thumb.jpg"), b"jpg").map_err(os)?;
    let key = key_of("a");
    let outputs = StepOutputs {
        values: BTreeMap::from([("n".to_string(), json!(1))]),
        derivatives: vec![
            NewDerivative {
                kind: "thumb".into(),
                file: Some("thumb.jpg".into()),
                ..NewDerivative::default()
            },
            NewDerivative {
                kind: "ocr".into(),
                key: "o".into(),
                parent: Some(String::new()),
                ..NewDerivative::default()
            },
        ],
        facts: vec![NewFacts {
            source: FactSource::Derived,
            data: json!({"description": "a roof"}),
            confidence: Some(0.9),
        }],
        texts: vec![NewText {
            kind: "ocr".into(),
            text: "roof".into(),
            derivative: Some("o".into()),
            ..NewText::default()
        }],
        children: vec![NewResource {
            kind: "image".into(),
            part: Some("page:1".into()),
            ..NewResource::default()
        }],
        ..StepOutputs::default()
    };
    out.commit(&[ran(first, 1, Some(key.clone()), work, outputs)])
        .map_err(fail)?;
    let cached = Commit {
        resource: copy,
        run: RunId("r-test".into()),
        item: 2,
        node: "ocr".into(),
        step: "image.ocr".into(),
        version: 2,
        shard: String::new(),
        memo: Some(key.clone()),
        what: Committed::Cached,
    };
    let children = out.commit(std::slice::from_ref(&cached)).map_err(fail)?;
    assert_eq!(children[0].len(), 1);
    // the same files, the same rows on the copy, the parent mapped to the copy's own row
    let file = |rid: i64| {
        scalar(
            &st,
            "SELECT file FROM derivatives WHERE resource_id = ? AND kind = 'thumb'",
            &[int(rid)],
        )
    };
    assert_eq!(file(copy)?, file(first)?);
    assert_eq!(
        n(
            &st,
            "SELECT COUNT(*) FROM derivatives o JOIN derivatives t ON t.id = o.parent_id WHERE o.resource_id = ? AND t.resource_id = ?",
            &[int(copy), int(copy)]
        )?,
        1
    );
    assert_eq!(
        scalar(
            &st,
            "SELECT description FROM resources WHERE id = ?",
            &[int(copy)]
        )?,
        s("a roof")
    );
    assert_eq!(
        n(
            &st,
            "SELECT COUNT(*) FROM resource_text WHERE resource_id = ?",
            &[int(copy)]
        )?,
        1
    );
    assert_eq!(
        scalar(
            &st,
            "SELECT part FROM resources WHERE parent_id = ?",
            &[int(copy)]
        )?,
        s("page:1")
    );
    // again: nothing doubled
    out.commit(&[cached]).map_err(fail)?;
    assert_eq!(
        n(
            &st,
            "SELECT COUNT(*) FROM resource_text WHERE resource_id = ?",
            &[int(copy)]
        )?,
        1
    );
    assert_eq!(
        n(
            &st,
            "SELECT COUNT(*) FROM derivatives WHERE resource_id = ?",
            &[int(copy)]
        )?,
        2
    );
    // the resource it was made on forgotten: no longer a hit (it runs again)
    assert!(out.lookup(&key).map_err(fail)?.is_some());
    fusion_reads::db::exec(&st, "DELETE FROM resources WHERE id = ?", &[int(first)])?;
    fusion_reads::db::commit(&st)?;
    assert_eq!(out.lookup(&key).map_err(fail)?, None);
    Ok(())
}

#[test]
fn a_batch_is_all_or_nothing_and_files_survive_a_retry() -> Result<()> {
    let h = super::fixture("engine-batch")?;
    let (st, out) = outputs_for(&h)?;
    let a = picture(&st, "/p/a.jpg")?;
    let b = picture(&st, "/p/b.jpg")?;
    let work = h.dir.0.join("work/r-test/1");
    std::fs::create_dir_all(&work).map_err(os)?;
    std::fs::write(work.join("t.jpg"), b"t").map_err(os)?;
    let good = ran(
        a,
        1,
        Some(key_of("a")),
        work.clone(),
        StepOutputs {
            derivatives: vec![NewDerivative {
                kind: "thumb".into(),
                file: Some("t.jpg".into()),
                ..NewDerivative::default()
            }],
            ..StepOutputs::default()
        },
    );
    let outside = ran(
        b,
        2,
        Some(key_of("b")),
        work.clone(),
        StepOutputs {
            derivatives: vec![NewDerivative {
                kind: "thumb".into(),
                file: Some("../../etc/passwd".into()),
                ..NewDerivative::default()
            }],
            ..StepOutputs::default()
        },
    );
    assert!(out.commit(&[good.clone(), outside]).is_err());
    assert_eq!(n(&st, "SELECT COUNT(*) FROM derivatives", &[])?, 0);
    assert_eq!(n(&st, "SELECT COUNT(*) FROM flow_memo", &[])?, 0);
    // the first's file was moved already; tried again, it's found in the store
    assert!(!work.join("t.jpg").exists());
    out.commit(std::slice::from_ref(&good)).map_err(fail)?;
    assert_eq!(
        n(
            &st,
            "SELECT COUNT(*) FROM derivatives WHERE resource_id = ?",
            &[int(a)]
        )?,
        1
    );
    // a step that isn't memoized: its files under the item's own key, no memo row; a resource gone: nothing kept
    std::fs::write(work.join("u.jpg"), b"u").map_err(os)?;
    let loose = ran(
        a,
        3,
        None,
        work.clone(),
        StepOutputs {
            derivatives: vec![NewDerivative {
                kind: "probe".into(),
                file: Some("u.jpg".into()),
                ..NewDerivative::default()
            }],
            ..StepOutputs::default()
        },
    );
    out.commit(&[
        loose,
        ran(
            999_999,
            4,
            Some(key_of("gone")),
            work,
            StepOutputs::default(),
        ),
    ])
    .map_err(fail)?;
    let item = memo::for_item("r-test", 3, "");
    assert_eq!(
        scalar(
            &st,
            "SELECT memo FROM derivatives WHERE kind = 'probe'",
            &[]
        )?,
        s(item.as_str())
    );
    assert_eq!(n(&st, "SELECT COUNT(*) FROM flow_memo", &[])?, 1);
    Ok(())
}

/// A newer version of a step that looks again takes the place of what the older one found there, and of nothing else.
#[test]
fn a_newer_version_takes_the_older_ones_place() -> Result<()> {
    let h = super::fixture("engine-older")?;
    let (st, out) = outputs_for(&h)?;
    let (a, b) = (
        picture(&st, "/photos/a.jpg")?,
        picture(&st, "/photos/b.jpg")?,
    );
    let look = |resource: i64, item: i64, step: &str, version: u32, label: &str| {
        let outputs = StepOutputs {
            derivatives: vec![NewDerivative {
                kind: "objects".into(),
                key: format!("{step} {label}"),
                data: Some(json!([{"label": label, "confidence": 0.9}])),
                ..NewDerivative::default()
            }],
            facts: vec![NewFacts {
                source: FactSource::Embedded,
                data: json!({"objects": {label: 1}}),
                confidence: None,
            }],
            ..StepOutputs::default()
        };
        let mut c = ran(resource, item, None, h.dir.0.join("work"), outputs);
        c.step = step.into();
        c.version = version;
        out.commit(&[c]).map_err(fail)
    };
    look(a, 1, "image.detect", 1, "kite")?;
    look(b, 2, "image.detect", 1, "kite")?;
    look(a, 3, "vision.faces", 1, "face")?;
    look(a, 4, "vision.faces", 2, "face again")?;
    look(a, 5, "image.detect", 2, "bird")?;
    let keys = |id: i64| -> Result<String> {
        let all = "SELECT group_concat(key, ', ') FROM (SELECT key FROM derivatives WHERE resource_id = ? ORDER BY id)";
        Ok(scalar(&st, all, &[int(id)])?.to_str())
    };
    assert_eq!(
        keys(a)?,
        "vision.faces face, vision.faces face again, image.detect bird"
    );
    assert_eq!(keys(b)?, "image.detect kite", "another file's stay");
    let facts =
        "SELECT COUNT(*) FROM resource_facts WHERE resource_id = ? AND producer = 'image.detect@1'";
    assert_eq!(n(&st, facts, &[int(a)])?, 0);
    assert_eq!(n(&st, facts, &[int(b)])?, 1);
    Ok(())
}

/// Exactly once (ADR-035): a commit the engine makes again for the same run and item (the app stopped after this
/// transaction, before flows.db's) writes nothing twice and returns the same children; the ledger gives the engine
/// the item's values back at start; a memo hit's row has none (the engine looks it up again).
#[test]
fn a_commit_made_again_writes_nothing_twice() -> Result<()> {
    let h = super::fixture("engine-ledger")?;
    let (st, out) = outputs_for(&h)?;
    let pic = picture(&st, "/p/mail.eml")?;
    let work = h.dir.0.join("work/r-test/7");
    let commit = || -> Result<Commit> {
        std::fs::create_dir_all(&work).map_err(os)?;
        std::fs::write(work.join("t.jpg"), b"t").map_err(os)?;
        Ok(ran(
            pic,
            7,
            Some(key_of("mail")),
            work.clone(),
            StepOutputs {
                values: BTreeMap::from([("text".to_string(), json!("hello"))]),
                derivatives: vec![NewDerivative {
                    kind: "thumb".into(),
                    file: Some("t.jpg".into()),
                    ..NewDerivative::default()
                }],
                facts: vec![NewFacts {
                    source: FactSource::Embedded,
                    data: json!({"title": "Hello"}),
                    confidence: None,
                }],
                children: vec![NewResource {
                    kind: "document".into(),
                    part: Some("att:1".into()),
                    ..NewResource::default()
                }],
                ..StepOutputs::default()
            },
        ))
    };
    let counts = |st: &Store| -> Result<Vec<i64>> {
        [
            "SELECT COUNT(*) FROM resources",
            "SELECT COUNT(*) FROM derivatives",
            "SELECT COUNT(*) FROM resource_facts",
            "SELECT COUNT(*) FROM flow_memo",
            "SELECT COUNT(*) FROM flow_commits",
        ]
        .iter()
        .map(|q| n(st, q, &[]))
        .collect()
    };
    let first = out.commit(&[commit()?]).map_err(fail)?;
    assert_eq!(first[0].len(), 1);
    let after_first = counts(&st)?;
    // made again (the step ran again after the stop), alone and in a batch with a new item
    let again = out.commit(&[commit()?]).map_err(fail)?;
    assert_eq!(again, first);
    assert_eq!(counts(&st)?, after_first);
    assert!(
        work.join("t.jpg").exists(),
        "its files left for the engine to clear"
    );
    let mut other = ran(pic, 8, None, work.clone(), StepOutputs::default());
    other.what = Committed::Cached;
    let both = out.commit(&[commit()?, other]).map_err(fail)?;
    assert_eq!(both[0], first[0]);
    assert_eq!(
        n(&st, "SELECT COUNT(*) FROM flow_commits", &[])?,
        after_first[4] + 1
    );
    // what the engine asks at start
    let run = RunId("r-test".into());
    let mut landed = out
        .landed(&[(run.clone(), 7), (run.clone(), 8), (run.clone(), 99)])
        .map_err(fail)?;
    landed.sort_by_key(|l| l.item);
    assert_eq!(landed.len(), 2, "{landed:?}");
    assert_eq!(
        landed[0].values,
        Some(BTreeMap::from([("text".to_string(), json!("hello"))]))
    );
    assert_eq!(landed[0].children, first[0]);
    assert_eq!(landed[0].memo, Some(key_of("mail")));
    assert_eq!((landed[1].item, landed[1].values.clone()), (8, None));
    // another run's item 7 is new work
    let mut next_run = commit()?;
    next_run.run = RunId("r-next".into());
    out.commit(&[next_run]).map_err(fail)?;
    assert_eq!(
        n(&st, "SELECT COUNT(*) FROM flow_commits", &[])?,
        after_first[4] + 2
    );
    // the ledger keeps 30 days
    st.with(|db| {
        db.execute(
            "UPDATE flow_commits SET at = at - 31 * 86400 WHERE run = 'r-test'",
            &[],
        )?;
        db.commit()
    })?;
    let mut last = ran(pic, 9, None, work.clone(), StepOutputs::default());
    last.what = Committed::Cached;
    out.commit(&[last]).map_err(fail)?;
    assert_eq!(
        n(
            &st,
            "SELECT COUNT(*) FROM flow_commits WHERE run = 'r-test'",
            &[]
        )?,
        1
    );
    Ok(())
}

fn page(
    r: &CatalogueResources,
    feed: &Feed,
    takes: &Predicate,
    cursor: Option<&Value>,
    limit: usize,
) -> Result<Page> {
    r.page(feed, takes, cursor, limit).map_err(fail)
}

/// Every id of a feed, page by page, and the pages it took.
fn all(
    r: &CatalogueResources,
    feed: &Feed,
    takes: &Predicate,
    limit: usize,
) -> Result<(Vec<i64>, usize)> {
    let (mut ids, mut cursor, mut pages) = (Vec::new(), None, 0);
    loop {
        let p = page(r, feed, takes, cursor.as_ref(), limit)?;
        pages += 1;
        ids.extend(p.ids);
        if p.done || pages > 50 {
            return Ok((ids, pages));
        }
        cursor = p.cursor;
    }
}

#[test]
fn views_and_scopes() -> Result<()> {
    let h = super::fixture("engine-scopes")?;
    let st = engine::open(&h.db())?;
    let r = CatalogueResources::new(st.clone());
    let all_ = Feed::Scope { scope: Scope::All };
    // a flow that takes pictures only: no recording is linked for it
    let pics = Predicate::Kind {
        any: vec!["image".into()],
    };
    let (ids, _) = all(&r, &all_, &pics, 4)?;
    assert!(ids.is_empty());
    assert!(
        !crate::schema::here(&st)?.present(),
        "nothing to page made the tables"
    );
    // everything: the six recordings, linked as they're paged in, then resources of their own; each once
    let pic = picture(&st, "/photos/a.jpg")?;
    let (ids, pages) = all(&r, &all_, &Predicate::Always, 4)?;
    assert_eq!(ids.len(), 7);
    assert_eq!(pages, 2);
    let mut unique = ids.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), 7);
    assert_eq!(ids.last(), Some(&pic));
    assert_eq!(
        n(
            &st,
            "SELECT COUNT(*) FROM resources WHERE media_id IS NOT NULL",
            &[]
        )?,
        6
    );
    // views: a recording's own facts, its collections, its content key
    fusion_reads::db::exec(
        &st,
        "INSERT INTO collections(id, name) VALUES (40, 'Calls')",
        &[],
    )?;
    fusion_reads::db::exec(
        &st,
        "INSERT INTO collection_members(collection_id, media_id) VALUES (40, 3)",
        &[],
    )?;
    fusion_reads::db::commit(&st)?;
    let lahore = model::for_media(&st, 3)?;
    let views = r.views(&[lahore, pic, 999_999]).map_err(fail)?;
    assert_eq!(views.len(), 2);
    let v = &views[0];
    assert_eq!(
        (v.kind.as_str(), v.media_id, v.ext.as_deref()),
        ("audio", Some(3), Some("wav"))
    );
    assert!(v.content_digest().is_some_and(|d| d.starts_with("ck:")));
    assert_eq!(v.collections, vec![40]);
    assert_eq!(
        v.facts.get("duration").map(|f| f.source),
        Some(FactSource::Embedded)
    );
    assert_eq!(
        views[1].digest.as_deref(),
        Some(memo::sha256_hex(b"/photos/a.jpg").as_str())
    );
    // facts: the best source's value for each key
    model::write_facts(
        &st,
        pic,
        model::Source::Model,
        "image.caption@1",
        &super::json(r#"{"title": "guess", "tags": ["x"]}"#)?,
        None,
    )?;
    model::write_facts(
        &st,
        pic,
        model::Source::Embedded,
        "image.meta@1",
        &super::json(r#"{"title": "Roof"}"#)?,
        None,
    )?;
    let v = r.views(&[pic]).map_err(fail)?;
    assert_eq!(
        v[0].facts.get("title").map(|f| (f.value.clone(), f.source)),
        Some((json!("Roof"), FactSource::Embedded))
    );
    assert_eq!(
        v[0].facts.get("tags").map(|f| f.source),
        Some(FactSource::Model)
    );
    // a collection: its recordings, then its own resources (not the excluded)
    let calls = Feed::Scope {
        scope: Scope::Collection { id: 40 },
    };
    assert_eq!(all(&r, &calls, &Predicate::Always, 10)?.0, vec![lahore]);
    fusion_reads::db::exec(
        &st,
        "INSERT INTO collection_resources(collection_id, resource_id, how, at) VALUES (40, ?, 'added', 0)",
        &[int(pic)],
    )?;
    fusion_reads::db::commit(&st)?;
    assert_eq!(
        all(&r, &calls, &Predicate::Always, 10)?.0,
        vec![lahore, pic]
    );
    // a search: what the catalogue's search finds
    let found = all(
        &r,
        &Feed::Scope {
            scope: Scope::Search { q: "lahore".into() },
        },
        &Predicate::Always,
        10,
    )?
    .0;
    assert!(found.contains(&lahore), "{found:?}");
    Ok(())
}

#[test]
fn live_feeds_start_at_their_head() -> Result<()> {
    let h = super::fixture("engine-live")?;
    let st = engine::open(&h.db())?;
    let r = CatalogueResources::new(st.clone());
    let always = Predicate::Always;
    // heads read without making anything
    let media_head = r.head(&Feed::MediaAdded).map_err(fail)?;
    assert_eq!(media_head, Some(json!({"m": 6})));
    assert_eq!(
        r.head(&Feed::ResourceAdded).map_err(fail)?,
        Some(json!({"x": 0}))
    );
    let done_head = r.head(&Feed::MediaTranscribed).map_err(fail)?;
    assert_eq!(done_head.as_ref().and_then(|h| h.get("m")), Some(&json!(5)));
    assert_eq!(
        r.head(&Feed::Scope { scope: Scope::All }).map_err(fail)?,
        None
    );
    assert!(!crate::schema::here(&st)?.present());
    // nothing new yet
    let p = page(&r, &Feed::MediaAdded, &always, media_head.as_ref(), 10)?;
    assert!(p.ids.is_empty() && !p.done);
    // a new recording: there, linked; a resource of its own: on its feed, not on the recordings'
    fusion_reads::db::exec(
        &st,
        "INSERT INTO media(id, path, name, ext, has_video, first_seen) VALUES (7, '/rec/new.mp4', 'new.mp4', '.mp4', 1, 0)",
        &[],
    )?;
    fusion_reads::db::commit(&st)?;
    let p = page(&r, &Feed::MediaAdded, &always, media_head.as_ref(), 10)?;
    let linked = model::link_of(&st, 7)?.ok_or_else(|| fail("no link"))?;
    assert_eq!(p.ids, vec![linked]);
    assert_eq!(p.cursor, Some(json!({"m": 7})));
    assert_eq!(
        scalar(
            &st,
            "SELECT kind FROM resources WHERE id = ?",
            &[int(linked)]
        )?,
        s("video")
    );
    let pic = picture(&st, "/photos/new.jpg")?;
    let p = page(
        &r,
        &Feed::ResourceAdded,
        &always,
        Some(&json!({"x": 0})),
        10,
    )?;
    assert_eq!(p.ids, vec![pic]);
    // a transcription finished: on the transcribed feed (and not again once the cursor passed it)
    fusion_reads::db::exec(
        &st,
        "INSERT INTO results(media_id, kind, status, updated) VALUES (7, 'ok', 'transcribed', 1900000000.0)",
        &[],
    )?;
    fusion_reads::db::exec(
        &st,
        "INSERT INTO segments(media_id, idx, t0, t1, text) VALUES (7, 0, 0, 1, 'hello')",
        &[],
    )?;
    fusion_reads::db::commit(&st)?;
    let p = page(&r, &Feed::MediaTranscribed, &always, done_head.as_ref(), 10)?;
    assert_eq!(p.ids, vec![linked]);
    let next = page(&r, &Feed::MediaTranscribed, &always, p.cursor.as_ref(), 10)?;
    assert!(next.ids.is_empty());
    // the revision unchanged since a look that caught up: the results aren't read again, the cursor stays
    let again = page(
        &r,
        &Feed::MediaTranscribed,
        &always,
        next.cursor.as_ref(),
        10,
    )?;
    assert_eq!(again.cursor, next.cursor);
    // a flow that takes no recordings: the cursor moves on, nothing is linked
    fusion_reads::db::exec(
        &st,
        "INSERT INTO media(id, path, name, ext, first_seen) VALUES (8, '/rec/b.wav', 'b.wav', '.wav', 0)",
        &[],
    )?;
    fusion_reads::db::commit(&st)?;
    let pics = Predicate::Kind {
        any: vec!["image".into()],
    };
    let p = page(&r, &Feed::MediaAdded, &pics, Some(&json!({"m": 7})), 10)?;
    assert!(p.ids.is_empty());
    assert_eq!(p.cursor, Some(json!({"m": 8})));
    assert_eq!(model::link_of(&st, 8)?, None);
    Ok(())
}

#[test]
fn what_a_flow_may_take() {
    let k = |x: &[&str]| Predicate::Kind {
        any: x.iter().map(|s| (*s).to_string()).collect(),
    };
    assert!(engine::may_take(&Predicate::Always, "audio"));
    assert!(!engine::may_take(&k(&["image"]), "audio"));
    assert!(engine::may_take(&k(&["Audio", "video"]), "audio"));
    assert!(!engine::may_take(
        &Predicate::Not {
            of: Box::new(k(&["audio"]))
        },
        "audio"
    ));
    assert!(engine::may_take(
        &Predicate::Size {
            cmp: fusion_flow::Cmp::Gt,
            bytes: 1
        },
        "audio"
    ));
    assert!(!engine::may_take(
        &Predicate::All {
            of: vec![k(&["image"]), Predicate::Always]
        },
        "audio"
    ));
    assert!(engine::may_take(
        &Predicate::Any {
            of: vec![k(&["image"]), Predicate::Path { glob: "**".into() }]
        },
        "audio"
    ));
    assert!(!engine::may_take(&Predicate::Any { of: vec![] }, "audio"));
}

/// The local storage limit's hook is asked for the bytes of a commit's files before they're placed; when it says
/// there's no room, the commit fails with its message and nothing is written.
#[test]
fn a_commit_with_no_room_for_its_files_writes_nothing() -> Result<()> {
    let h = super::fixture("engine-room")?;
    let (st, out) = outputs_for(&h)?;
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = asked.clone();
    let out = out.with_room(Arc::new(move |need: u64| {
        seen.lock()
            .map_err(|_| fusion_config::PyError::new("RuntimeError", "poisoned"))?
            .push(need);
        Err(fusion_config::PyError::new(
            "StorageFull",
            "Local storage is full",
        ))
    }));
    let pic = picture(&st, "/p/room.jpg")?;
    let work = h.dir.0.join("work/r-test/9");
    std::fs::create_dir_all(&work).map_err(os)?;
    std::fs::write(work.join("t.jpg"), b"thumb").map_err(os)?;
    let derivatives = n(&st, "SELECT COUNT(*) FROM derivatives", &[])?;
    let c = ran(
        pic,
        9,
        Some(key_of("room")),
        work.clone(),
        StepOutputs {
            derivatives: vec![NewDerivative {
                kind: "thumb".into(),
                file: Some("t.jpg".into()),
                ..NewDerivative::default()
            }],
            ..StepOutputs::default()
        },
    );
    let e = out
        .commit(&[c])
        .err()
        .map(|e| format!("{e:?}"))
        .unwrap_or_default();
    assert!(e.contains("Local storage is full"), "{e}");
    assert_eq!(
        *asked
            .lock()
            .map_err(|_| fusion_config::PyError::new("RuntimeError", "poisoned"))?,
        vec![5]
    );
    assert_eq!(
        n(&st, "SELECT COUNT(*) FROM derivatives", &[])?,
        derivatives
    );
    assert!(work.join("t.jpg").exists());
    assert!(
        !h.home().join("derived").exists()
            || std::fs::read_dir(h.home().join("derived"))
                .map_err(os)?
                .next()
                .is_none()
    );
    Ok(())
}

#[test]
fn a_parent_another_step_made_is_found_by_kind_and_key() -> Result<()> {
    let h = super::fixture("engine-parent-earlier")?;
    let (st, out) = outputs_for(&h)?;
    let first = picture(&st, "/videos/a.mp4")?;
    let copy = picture(&st, "/backup/a.mp4")?;
    let frame = |rid: i64, item: i64, memo: &str| {
        ran(
            rid,
            item,
            Some(key_of(memo)),
            h.dir.0.join(format!("work/r-test/{item}")),
            StepOutputs {
                derivatives: vec![NewDerivative {
                    kind: "keyframe".into(),
                    key: "t=0000000010.000".into(),
                    ..NewDerivative::default()
                }],
                ..StepOutputs::default()
            },
        )
    };
    // video.keyframes on both copies (each its own run), then the OCR on the first
    out.commit(&[frame(first, 1, "frames-a")]).map_err(fail)?;
    out.commit(&[frame(copy, 2, "frames-b")]).map_err(fail)?;
    let ocr = StepOutputs {
        derivatives: vec![NewDerivative {
            kind: "ocr".into(),
            key: "t=0000000010.000".into(),
            parent: Some("keyframe:t=0000000010.000".into()),
            data: Some(json!({"items": [{"text": "Q3 budget", "box": [0.1, 0.1, 0.5, 0.1]}]})),
            ..NewDerivative::default()
        }],
        texts: vec![NewText {
            kind: "ocr".into(),
            text: "Q3 budget".into(),
            derivative: Some("ocr:t=0000000010.000".into()),
            ..NewText::default()
        }],
        ..StepOutputs::default()
    };
    let key = key_of("ocr-a");
    out.commit(&[ran(
        first,
        3,
        Some(key.clone()),
        h.dir.0.join("work/r-test/3"),
        ocr,
    )])
    .map_err(fail)?;
    let parented = |rid: i64| {
        n(
            &st,
            "SELECT COUNT(*) FROM derivatives o JOIN derivatives f ON f.id = o.parent_id WHERE o.resource_id = ? \
             AND o.kind = 'ocr' AND f.kind = 'keyframe' AND f.resource_id = ?",
            &[int(rid), int(rid)],
        )
    };
    assert_eq!(parented(first)?, 1);
    // a memo hit on the copy points the OCR at the copy's own keyframe
    let cached = Commit {
        resource: copy,
        run: RunId("r-test".into()),
        item: 4,
        node: "ocr".into(),
        step: "image.ocr".into(),
        version: 2,
        shard: String::new(),
        memo: Some(key),
        what: Committed::Cached,
    };
    out.commit(std::slice::from_ref(&cached)).map_err(fail)?;
    assert_eq!(parented(copy)?, 1);
    assert_eq!(
        n(
            &st,
            "SELECT COUNT(*) FROM resource_text t JOIN derivatives d ON d.id = t.derivative_id \
             WHERE t.resource_id = ? AND d.kind = 'ocr'",
            &[int(first)]
        )?,
        1
    );
    Ok(())
}

/// A run with no resource (ADR-113): what its step found becomes a resource of its own, found again by its part the
/// next time; what it said of resource 0 (derivatives, facts, text) is dropped, and nothing is memoized.
#[test]
fn a_run_with_no_resource_keeps_what_it_found_at_the_top() -> Result<()> {
    let h = super::fixture("engine-no-resource")?;
    let (st, out) = outputs_for(&h)?;
    let work = h.dir.0.join("work/r-test/9");
    std::fs::create_dir_all(&work).map_err(os)?;
    std::fs::write(work.join("object.txt"), b"hello").map_err(os)?;
    std::fs::write(work.join("thumb.png"), b"png").map_err(os)?;
    let outputs = || StepOutputs {
        values: BTreeMap::from([("count".to_string(), json!(1))]),
        derivatives: vec![NewDerivative {
            kind: "frame".into(),
            key: "t=1".into(),
            file: Some("thumb.png".into()),
            ..NewDerivative::default()
        }],
        facts: vec![NewFacts {
            source: FactSource::Derived,
            data: json!({"title": "nowhere"}),
            confidence: None,
        }],
        texts: vec![NewText {
            kind: "ocr".into(),
            text: "nowhere".into(),
            ..NewText::default()
        }],
        children: vec![NewResource {
            kind: "document".into(),
            part: Some("s3://bucket/notes/object.txt".into()),
            path: Some("object.txt".into()),
            name: Some("object.txt".into()),
            mime: Some("text/plain".into()),
            facts: None,
        }],
        ..StepOutputs::default()
    };
    let key = key_of("none");
    let children = out
        .commit(&[ran(0, 9, Some(key.clone()), work.clone(), outputs())])
        .map_err(fail)?;
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].len(), 1);
    let found = children[0][0];
    assert!(found > 0);
    assert_eq!(
        scalar(
            &st,
            "SELECT origin || ':' || kind || ':' || COALESCE(parent_id, 'top') FROM resources WHERE id = ?",
            &[int(found)]
        )?,
        s("imported:document:top")
    );
    // its file is its content
    assert_eq!(
        n(
            &st,
            "SELECT COUNT(*) FROM derivatives WHERE resource_id = ? AND kind = 'content' AND file IS NOT NULL",
            &[int(found)]
        )?,
        1
    );
    // nothing about resource 0, no memo
    for table in ["derivatives", "resource_facts", "resource_text"] {
        assert_eq!(
            n(
                &st,
                &format!("SELECT COUNT(*) FROM {table} WHERE resource_id = 0"),
                &[]
            )?,
            0,
            "{table}"
        );
    }
    assert_eq!(
        n(
            &st,
            "SELECT COUNT(*) FROM flow_memo WHERE key = ?",
            &[s(key.as_str())]
        )?,
        0
    );
    // the next run finds the same object again
    let work2 = h.dir.0.join("work/r-test/10");
    std::fs::create_dir_all(&work2).map_err(os)?;
    std::fs::write(work2.join("object.txt"), b"hello").map_err(os)?;
    std::fs::write(work2.join("thumb.png"), b"png").map_err(os)?;
    let again = out
        .commit(&[ran(0, 10, None, work2, outputs())])
        .map_err(fail)?;
    assert_eq!(again, vec![vec![found]]);
    assert_eq!(
        n(
            &st,
            "SELECT COUNT(*) FROM resources WHERE part = 's3://bucket/notes/object.txt'",
            &[]
        )?,
        1
    );
    Ok(())
}
