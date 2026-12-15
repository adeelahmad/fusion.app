//! The demo's dataset, seeded into a copy of the fixture's catalogue: one dataset, frozen as version 1 with its splits,
//! exported with train and validation rows (what the chat fine-tune reads), and seeding again changes nothing.

use fusion_catalogue::Store;
use fusion_config::Result;

use super::{fail, fixture};
use crate::{demo, evalset, export, store};

#[test]
fn the_demo_dataset_is_one_frozen_version_with_train_validation_and_test() -> Result<()> {
    let h = fixture("demo")?;
    let home = h.home();
    demo::seed(&home)?;
    demo::seed(&home)?; // again: nothing new
    let st = Store::new(&home.join("pytts.db").to_string_lossy())?.open()?;
    let all = store::list(&st)?;
    if all.len() != 1 || all[0]["slug"] != demo::SLUG || all[0]["title"] != demo::TITLE {
        return Err(fail(format!("the datasets: {all:?}")));
    }
    let d = store::find(&st, demo::SLUG)?.ok_or_else(|| fail("no demo dataset"))?;
    let versions = store::versions(&st, d.id)?;
    let v = evalset::latest_frozen(&st, &d)?.ok_or_else(|| fail("not frozen"))?;
    if versions.len() != 1 || v.version != 1 {
        return Err(fail(format!("versions: {versions:?}")));
    }
    let counts = store::counts(&st, v.id)?;
    let splits = &counts["splits"];
    if counts["kept"] != 60
        || splits["train"] != 42
        || splits["validation"] != 9
        || splits["test"] != 9
    {
        return Err(fail(format!("counts: {counts}")));
    }
    // what the chat fine-tune reads: the frozen version's JSON Lines export, train and validation
    let e = export::export(&st, &home, &d, &v, "jsonl")?;
    let jsonl = export::exporter("jsonl").ok_or_else(|| fail("no jsonl"))?;
    for (split, n) in [("train", 42), ("validation", 9)] {
        let f = e
            .files
            .iter()
            .find(|f| f.split == split)
            .ok_or_else(|| fail(format!("no {split} file")))?;
        let rows = jsonl.read(&e.dir.join(&f.name)).map_err(fail)?;
        if rows.len() != n
            || rows.iter().any(|r| {
                r["input"].as_str().is_none_or(str::is_empty)
                    || r["output"].as_str().is_none_or(str::is_empty)
            })
        {
            return Err(fail(format!("{split}: {} rows", rows.len())));
        }
    }
    let _ = st.close();
    Ok(())
}
