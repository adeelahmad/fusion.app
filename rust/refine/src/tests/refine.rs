//! Refining in a copy of the fixture's catalogue: a version opened in (a stand-in) OpenRefine, edited, brought back
//! as a new version with its history; replayed; fixed by a Python script in the real sandbox.

use std::path::PathBuf;
use std::sync::OnceLock;

use fusion_datasets::rows::{At, Example, Row, Trace};
use fusion_datasets::store::{self, Decision, Freeze, Origin};
use fusion_plugins::python::{PythonExec, Runtime};
use serde_json::{Value, json};

use super::table::mask;
use super::{FakeRefine, fixture};
use crate::client::Client;
use crate::work;

const SLUG: &str = "work-tech-qa";

/// Three kept rows in version 1 (frozen) of the work-tech dataset.
fn dataset(h: &super::Home) -> Vec<String> {
    let st = h.api.store().unwrap();
    let rows = [
        ("Who has the quote?", "Khan has it, ask Khan.", 80),
        ("Which card pays the cloud bill?", "The work card.", 70),
        ("Where is the office now?", "On the third floor.", 90),
    ];
    let ex: Vec<Example> = rows
        .iter()
        .enumerate()
        .map(|(i, (q, a, score))| {
            let mut r = Row::new("pair", q.to_string(), a.to_string());
            r.data = json!({"score": score, "topic": "work", "context": {"lines": [i]}});
            Example::new(
                r,
                At {
                    idx0: Some(i as i64),
                    idx1: Some(i as i64 + 1),
                    ..At::default()
                },
                Trace::default(),
                Some(SLUG.into()),
            )
        })
        .collect();
    let resource = fusion_resources::model::for_media(&st, 2).unwrap();
    let origin = Origin {
        resource_id: resource,
        media_id: Some(2),
        run: Some("run-1".into()),
        flow: None,
    };
    let staged = store::stage(&st, SLUG, &ex, &origin, store::REVIEW).unwrap();
    let d = store::find(&st, SLUG).unwrap().unwrap();
    let v = store::version(&st, d.id, staged.version).unwrap().unwrap();
    let ds: Vec<Decision> = ex
        .iter()
        .map(|e| Decision {
            row: e.digest.clone(),
            keep: true,
            note: None,
        })
        .collect();
    store::decide(&st, &v, &ds, None, "owner").unwrap();
    assert!(matches!(
        store::freeze(&st, &v, false).unwrap(),
        Freeze::Frozen { .. }
    ));
    ex.iter().map(|e| e.digest.clone()).collect()
}

/// The owner's work in OpenRefine: the first answer gets a phone number typed in, the second row is removed, a new
/// row is added at the end.
fn owner_edits(table: &str) -> String {
    let mut r = csv::ReaderBuilder::new().from_reader(table.as_bytes());
    let header = r.headers().unwrap().clone();
    let out_col = header.iter().position(|h| h == "output").unwrap();
    let mut w = csv::Writer::from_writer(Vec::new());
    w.write_record(&header).unwrap();
    for (i, rec) in r.records().enumerate() {
        let rec = rec.unwrap();
        if i == 1 {
            continue;
        }
        let mut cells: Vec<String> = rec.iter().map(str::to_string).collect();
        if i == 0 {
            cells[out_col] = format!("{} Or call 0412 345 678.", cells[out_col]);
        }
        w.write_record(&cells).unwrap();
    }
    let mut new: Vec<String> = vec![String::new(); header.len()];
    new[header.iter().position(|h| h == "kind").unwrap()] = "pair".into();
    new[header.iter().position(|h| h == "input").unwrap()] = "Is the server patched?".into();
    new[out_col] = "Yes, since Monday.".into();
    w.write_record(&new).unwrap();
    String::from_utf8(w.into_inner().unwrap()).unwrap()
}

#[test]
fn a_version_opened_in_openrefine_comes_back_as_a_new_version_with_its_history() {
    let h = fixture("back");
    let digests = dataset(&h);
    let fake = FakeRefine::start(owner_edits);
    let st = h.api.store().unwrap();
    let c = Client::new(&fake.url);
    assert_eq!(c.version().unwrap(), "3.10.1");

    let opened = work::open(&st, &h.home(), &c, SLUG, 1).unwrap();
    assert_eq!(opened["rows"], 3);
    let project = opened["project"].as_i64().unwrap();
    assert!(
        opened["url"]
            .as_str()
            .unwrap()
            .ends_with(&format!("/project?project={project}"))
    );
    {
        let seen = fake.seen.lock().unwrap();
        assert_eq!(seen.names, vec!["Fusion: work-tech-qa v1".to_string()]);
        let table = &seen.uploaded[0];
        assert!(
            table.starts_with("row,kind,split,state,input,output,data.score,data.topic,data\n"),
            "{table}"
        );
        for d in &digests {
            assert!(table.contains(d.as_str()));
        }
    }
    assert_eq!(work::sessions(&h.home()).len(), 1);

    let out = work::bring_back(&st, &h.home(), &c, project, &mask, false).unwrap();
    assert_eq!(
        out["counts"],
        json!({"same": 1, "changed": 1, "added": 1, "removed": 1}),
        "{out}"
    );
    assert_eq!(out["masked"], 1);
    assert_eq!(
        out["operations"], 2,
        "the entry that can't be replayed is left out"
    );
    assert_eq!(out["version"]["version"], 2);
    assert_eq!(out["version"]["state"], "draft");

    let d = store::find(&st, SLUG).unwrap().unwrap();
    let v2 = store::version(&st, d.id, 2).unwrap().unwrap();
    let rows = store::members(&st, v2.id, None, None, 0, 100).unwrap();
    assert_eq!(rows.len(), 3);
    let changed = rows
        .iter()
        .find(|r| r["input"] == "Who has the quote?")
        .unwrap();
    assert!(
        changed["output"]
            .as_str()
            .unwrap()
            .ends_with("Or call [PHONE]."),
        "{changed}"
    );
    assert!(
        !changed.to_string().contains("0412"),
        "nothing unmasked is stored"
    );
    assert_eq!(changed["data"]["score"], 80, "numbers stay numbers");
    assert_eq!(changed["data"]["context"], json!({"lines": [0]}));
    assert_eq!(
        changed["source"]["recording"], "m2",
        "the edited row keeps where it came from"
    );
    assert_eq!(changed["source"]["idx0"], 0);
    let new = rows
        .iter()
        .find(|r| r["input"] == "Is the server patched?")
        .unwrap();
    assert_eq!(
        (new["state"].as_str(), new["split"].as_str()),
        (Some("kept"), Some("train"))
    );

    // the history, for replay
    let ops = work::saved_operations(&v2);
    assert_eq!(ops.len(), 2);
    assert_eq!(ops[0]["op"], "core/text-transform");
    let hist = work::history(&v2);
    assert_eq!(hist[0]["tool"], "openrefine");
    assert_eq!(hist[0]["from"], 1);
    // the version left out is a decision
    let decisions = store::decisions(&st, d.id, 0, 50).unwrap();
    assert!(
        decisions
            .iter()
            .any(|x| x["note"] == "left out in OpenRefine" && x["decision"] == "drop"),
        "{decisions:?}"
    );

    let seen = fake.seen.lock().unwrap();
    assert_eq!(
        seen.deleted,
        vec![project],
        "the project is gone from OpenRefine"
    );
    assert_eq!(seen.without_token, 0, "every POST carried the CSRF token");
    assert!(work::sessions(&h.home()).is_empty());
    drop(seen);

    // version 1 is as it was
    let v1 = store::version(&st, d.id, 1).unwrap().unwrap();
    assert_eq!(
        store::members(&st, v1.id, None, None, 0, 100)
            .unwrap()
            .len(),
        3
    );
    assert!(v1.frozen());
}

#[test]
fn a_history_is_replayed_and_a_second_draft_is_refused() {
    let h = fixture("replay");
    dataset(&h);
    let fake = FakeRefine::start(owner_edits);
    let st = h.api.store().unwrap();
    let c = Client::new(&fake.url);
    let p = work::open(&st, &h.home(), &c, SLUG, 1).unwrap()["project"]
        .as_i64()
        .unwrap();
    work::bring_back(&st, &h.home(), &c, p, &mask, false).unwrap();
    let d = store::find(&st, SLUG).unwrap().unwrap();
    let v2 = store::version(&st, d.id, 2).unwrap().unwrap();
    let ops = work::saved_operations(&v2);

    // version 2 is a draft: refining version 1 again is refused, nothing is left in OpenRefine
    let e = work::replay(&st, &h.home(), &c, SLUG, 1, &ops, &mask).unwrap_err();
    assert_eq!(e.status, 409, "{e:?}");
    assert!(e.message.contains("draft"));

    // refining the draft itself replaces its rows
    let again = work::replay(&st, &h.home(), &c, SLUG, 2, &ops, &mask).unwrap();
    assert_eq!(again["version"]["version"], 2);
    assert_eq!(
        fake.seen
            .lock()
            .unwrap()
            .applied
            .last()
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let v2 = store::version(&st, d.id, 2).unwrap().unwrap();
    assert_eq!(
        work::history(&v2).len(),
        2,
        "both refines are in the recipe"
    );
    assert_eq!(work::history(&v2)[1]["replayed"], true);
    assert!(work::sessions(&h.home()).is_empty());
    assert!(work::replay(&st, &h.home(), &c, SLUG, 2, &[], &mask).is_err());
}

#[test]
fn rows_added_to_a_draft_while_it_was_open_are_kept() {
    let h = fixture("open-draft");
    dataset(&h);
    let st = h.api.store().unwrap();
    let d = store::find(&st, SLUG).unwrap().unwrap();
    store::new_version(&st, d.id, Some(1), None).unwrap();
    let fake = FakeRefine::start(|t| t.to_string());
    let c = Client::new(&fake.url);
    let p = work::open(&st, &h.home(), &c, SLUG, 2).unwrap()["project"]
        .as_i64()
        .unwrap();
    // a flow puts a row in meanwhile
    let late = Example::new(
        Row::new("pair", "Late?".into(), "Yes.".into()),
        At::default(),
        Trace::default(),
        None,
    );
    store::stage(
        &st,
        SLUG,
        &[late],
        &Origin {
            resource_id: fusion_resources::model::for_media(&st, 2).unwrap(),
            ..Origin::default()
        },
        store::REVIEW,
    )
    .unwrap();
    let out = work::bring_back(&st, &h.home(), &c, p, &mask, true).unwrap();
    assert_eq!(out["kept_as_they_were"], 1);
    assert_eq!(out["counts"]["same"], 4, "{out}");
    assert!(
        fake.seen.lock().unwrap().deleted.is_empty(),
        "keep: the project stays"
    );
    // an unknown project
    assert_eq!(
        work::bring_back(&st, &h.home(), &c, 999, &mask, false)
            .unwrap_err()
            .status,
        404
    );
}

#[test]
fn openrefine_not_answering_is_a_503() {
    let h = fixture("down");
    dataset(&h);
    let st = h.api.store().unwrap();
    let c = Client::new("http://127.0.0.1:9");
    assert!(!c.alive());
    let e = work::open(&st, &h.home(), &c, SLUG, 1).unwrap_err();
    assert_eq!(e.status, 503);
    assert!(e.message.contains("isn't answering"), "{e:?}");
    assert_eq!(
        work::open(&st, &h.home(), &c, SLUG, 7).unwrap_err().status,
        404
    );
}

#[test]
fn the_release_is_checked_before_it_is_unpacked() {
    let h = fixture("release");
    let bogus = h.dir.0.join("bogus.tgz");
    std::fs::write(&bogus, b"not openrefine").unwrap();
    let e = crate::host::fetch(&h.home(), &format!("file://{}", bogus.display())).unwrap_err();
    assert!(e.contains("isn't the one Fusion pins"), "{e}");
    assert!(crate::host::release(&h.home()).is_none());
    let cmd = crate::host::command(2048);
    assert!(
        cmd.contains("-Xmx1536M") && cmd.contains("-Drefine.host=127.0.0.1"),
        "{cmd}"
    );
}

/// The Python runtime every test shares (downloaded once into the target folder, checked).
fn runtime() -> Runtime {
    static RT: OnceLock<Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        let rt = Runtime {
            dir: std::env::var_os("CARGO_TARGET_DIR")
                .map_or_else(
                    || PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/target")),
                    PathBuf::from,
                )
                .join("tmp")
                .join("fusion-python-runtime"),
        };
        rt.fetch()
            .unwrap_or_else(|e| panic!("the Python runtime couldn't be downloaded: {e}"));
        rt
    })
    .clone()
}

const FIX: &str = r#"
def run(job):
    rows = job['inputs']['input']['rows']
    out = []
    for r in rows:
        if 'office' in r['input']:
            continue                      # dropped
        r['output'] = r['output'].strip() + ' (checked)'
        if 'Khan' in r['output']:
            r['output'] += ' Ring 0412 345 678.'
        r['data']['checked'] = True
        out.append(r)
    out.append({'kind': 'pair', 'input': 'Added by the script?', 'output': 'Yes.'})
    return {'rows': out}
"#;

#[tokio::test(flavor = "multi_thread")]
async fn a_python_script_fixes_a_version() {
    let h = fixture("python");
    dataset(&h);
    let st = h.api.store().unwrap();
    let exec = PythonExec::with_runtime(&h.home(), runtime());
    let out = work::python_with(exec, &st, SLUG, 1, FIX, json!({}), &mask)
        .await
        .unwrap();
    assert_eq!(
        out["counts"],
        json!({"same": 0, "changed": 2, "added": 1, "removed": 1}),
        "{out}"
    );
    assert_eq!(out["masked"], 1);
    let d = store::find(&st, SLUG).unwrap().unwrap();
    let v2 = store::version(&st, d.id, 2).unwrap().unwrap();
    let rows = store::members(&st, v2.id, None, None, 0, 100).unwrap();
    assert!(rows.iter().all(|r| !r.to_string().contains("0412")));
    assert!(
        rows.iter()
            .any(|r| r["output"] == "Khan has it, ask Khan. (checked) Ring [PHONE]."),
        "{rows:?}"
    );
    assert!(
        rows.iter()
            .filter(|r| r["input"] != "Added by the script?")
            .all(|r| r["data"]["checked"] == true)
    );
    let hist = work::history(&v2);
    assert_eq!(hist[0]["tool"], "python");
    assert_eq!(hist[0]["code"], FIX);
    assert_eq!(work::saved_scripts(&v2), vec![FIX.to_string()]);

    // a script that returns something else
    let bad = "def run(job):\n    return 3\n";
    let exec = PythonExec::with_runtime(&h.home(), runtime());
    let e = work::python_with(exec, &st, SLUG, 2, bad, json!({}), &mask)
        .await
        .unwrap_err();
    assert_eq!(e.status, 400);
    assert!(e.message.contains("returns the rows"), "{e:?}");
    let exec = PythonExec::with_runtime(&h.home(), runtime());
    let e = work::python_with(
        exec,
        &st,
        SLUG,
        2,
        "def run(job):\n    raise ValueError('nope')\n",
        json!({}),
        &mask,
    )
    .await
    .unwrap_err();
    assert!(e.message.contains("nope"), "{e:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_nodes_refine_examples() {
    use crate::steps::{members, refined};
    let ex: Vec<Example> = ["A 0412 345 678", "B"]
        .iter()
        .map(|o| {
            let (out, pii) = mask("output", o);
            let mut r = Row::new("pair", "Q".into(), out);
            r.pii = pii;
            Example::new(r, At::default(), Trace::default(), Some(SLUG.into()))
        })
        .collect();
    let ms = members(&ex);
    let csv = crate::table::to_csv(&ms).unwrap();
    let edited = csv.replace(",B,", ",B 0398 765 432,");
    let originals = ms.iter().map(|m| (m.digest.clone(), m.clone())).collect();
    let mut back = crate::table::from_csv(&edited, &originals).unwrap();
    back[0].state = "dropped".into();
    let (kept, dropped) = refined(&ex, &back, &mask, "data.openrefine@1");
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].row.output, "B [PHONE]");
    assert_eq!(kept[0].dataset.as_deref(), Some(SLUG));
    assert!(
        kept[0]
            .trace
            .steps
            .contains(&"data.openrefine@1".to_string())
    );
    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0]["why"], "dropped by data.openrefine@1");
    // the operations a node replays: its own, else the dataset's
    let ops = crate::steps::operations_for(
        None,
        &json!({"operations": super::history().to_string()}),
        SLUG,
    )
    .unwrap();
    assert_eq!(ops.len(), 2);
    assert!(crate::steps::operations_for(None, &json!({"operations": "nope"}), SLUG).is_err());
    let _: Value = json!(null);
}

#[test]
fn the_default_flow_compiles_with_the_nodes() {
    let h = fixture("flow");
    let mut cat = fusion_steps::catalog().unwrap();
    for s in crate::steps::steps(&h.home()) {
        cat.register(s).unwrap();
    }
    let flows = crate::flows::flows();
    assert_eq!(flows.len(), 1);
    let f = &flows[0];
    assert_eq!(f.id, crate::flows::DATASET_REFINE);
    let plan = f.compile(&cat).unwrap_or_else(|p| panic!("{p:?}"));
    assert!(plan.node("refine").is_some());
    assert!(!fusion_steps::builtin::is_builtin(&f.id));
    let j = crate::flows::dataset_refine_json();
    let edges = j["edges"].as_array().unwrap();
    assert!(
        edges
            .iter()
            .any(|e| e["from"] == "filter.examples" && e["to"] == "refine.examples")
    );
    assert!(
        edges
            .iter()
            .any(|e| e["from"] == "refine.examples" && e["to"] == "split.examples")
    );
    assert!(
        !edges
            .iter()
            .any(|e| e["from"] == "filter.examples" && e["to"] == "split.examples")
    );
}

/// A stand-in Label Studio: the project made, the tasks put in, and the owner's answers on the way back.
struct FakeStudio {
    made: std::sync::Mutex<Vec<(String, String)>>,
    tasks: std::sync::Mutex<Vec<Value>>,
    answers: fn(&[Value]) -> Value,
}

impl crate::labelstudio::Studio for FakeStudio {
    fn create_project(&self, title: &str, _: &str, config: &str) -> Result<i64, String> {
        self.made
            .lock()
            .unwrap()
            .push((title.into(), config.into()));
        Ok(7)
    }
    fn import_tasks(&self, _: i64, tasks: &[Value]) -> Result<usize, String> {
        self.tasks.lock().unwrap().extend(tasks.iter().cloned());
        Ok(tasks.len())
    }
    fn export(&self, _: i64) -> Result<Value, String> {
        Ok((self.answers)(&self.tasks.lock().unwrap()))
    }
    fn project_url(&self, p: i64) -> String {
        format!("http://127.0.0.1:1/projects/{p}/data")
    }
}

/// The owner's labels: the first row kept with a better answer (a phone number typed in) and rated, the second
/// dropped, the third labelled; a fourth task's answer was cancelled.
fn labels(tasks: &[Value]) -> Value {
    let row = |i: usize| tasks[i]["data"]["row"].clone();
    json!([
        {"id": 1, "data": {"row": row(0)}, "annotations": [{"id": 3, "was_cancelled": false, "result": [
            {"from_name": "keep", "type": "choices", "value": {"choices": ["Keep"]}},
            {"from_name": "fixed_output", "type": "textarea", "value": {"text": ["Call Khan on 0412 345 678."]}},
            {"from_name": "rating", "type": "rating", "value": {"rating": 4}}]}]},
        {"id": 2, "data": {"row": row(1)}, "annotations": [{"id": 4, "result": [
            {"from_name": "keep", "type": "choices", "value": {"choices": ["Drop"]}}]}]},
        {"id": 3, "data": {"row": row(2)}, "annotations": [
            {"id": 5, "result": [{"from_name": "label", "type": "choices", "value": {"choices": ["Good"]}}]},
            {"id": 6, "was_cancelled": true, "result": [{"from_name": "label", "type": "choices", "value": {"choices": ["Off topic"]}}]}]},
    ])
}

#[test]
fn a_version_labelled_in_label_studio_comes_back_as_a_new_version() {
    use crate::labelstudio;
    let h = fixture("labelstudio");
    let digests = dataset(&h);
    let st = h.api.store().unwrap();
    let studio = FakeStudio {
        made: Default::default(),
        tasks: Default::default(),
        answers: labels,
    };
    // the templates: four, the label one with the owner's labels; the owner's own screen wins; nonsense refused
    let ts = labelstudio::templates(&["Good".into(), "Off topic".into()]);
    assert_eq!(
        ts.iter().map(|t| t.key).collect::<Vec<_>>(),
        ["review", "fix", "rate", "label"]
    );
    assert!(ts[3].config.contains("<Choice value=\"Off topic\"/>"));
    assert!(labelstudio::config_for("nope", &[], None).is_err());
    assert!(labelstudio::config_for("review", &[], Some("<p>no</p>")).is_err());
    let config = labelstudio::config_for(
        "review",
        &[],
        Some("<View><Text name=\"input\" value=\"$input\"/></View>"),
    )
    .unwrap();

    let opened = labelstudio::open(&st, &h.home(), &studio, SLUG, 1, "custom", &config).unwrap();
    assert_eq!(opened["rows"], 3);
    assert_eq!(opened["project"], 7);
    assert_eq!(
        studio.made.lock().unwrap()[0],
        ("Fusion: work-tech-qa v1".to_string(), config.clone())
    );
    let tasks = studio.tasks.lock().unwrap().clone();
    assert_eq!(tasks.len(), 3);
    assert_eq!(tasks[0]["data"]["row"], digests[0].as_str());
    assert_eq!(
        tasks[0]["data"]["d_score"], 80,
        "data's plain values go along"
    );
    assert!(tasks[0]["data"].get("d_context").is_none());
    assert_eq!(labelstudio::answered(&studio, 7).unwrap(), 3);

    let out = labelstudio::bring_back(&st, &h.home(), &studio, 7, &mask).unwrap();
    assert_eq!(out["answered"], 3);
    assert_eq!(
        out["version"]["version"], 2,
        "a frozen version comes back as a new draft: {out}"
    );
    assert_eq!(out["masked"], 1, "the typed phone number is masked again");
    assert!(labelstudio::sessions(&h.home()).is_empty());
    let d = store::find(&st, SLUG).unwrap().unwrap();
    let v = store::version(&st, d.id, 2).unwrap().unwrap();
    let ms = store::members(&st, v.id, None, None, 0, 100).unwrap();
    let kept: Vec<&Value> = ms.iter().filter(|m| m["state"] == "kept").collect();
    let dropped: Vec<&Value> = ms.iter().filter(|m| m["state"] == "dropped").collect();
    assert_eq!(kept.len(), 2, "{ms:?}");
    assert_eq!(dropped.len(), 1);
    let fixed = kept
        .iter()
        .find(|m| m["output"].as_str().unwrap().starts_with("Call Khan"))
        .unwrap();
    assert!(
        fixed["output"].as_str().unwrap().contains("[PHONE]"),
        "{fixed}"
    );
    assert_eq!(fixed["data"]["rating"], 4);
    let labelled = kept
        .iter()
        .find(|m| m["data"].get("label").is_some())
        .unwrap();
    assert_eq!(
        labelled["data"]["label"], "Good",
        "the cancelled answer isn't used"
    );
    let hist = work::history(&v);
    assert_eq!(hist.last().unwrap()["tool"], "labelstudio", "{hist:?}");

    // nothing left to bring back
    assert_eq!(
        labelstudio::bring_back(&st, &h.home(), &studio, 7, &mask)
            .unwrap_err()
            .status,
        404
    );
}
