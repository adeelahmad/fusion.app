//! The demo's dataset: questions and answers about the demo's invented meetings (`rust/demo/meeting-qa.json`, 60 rows
//! split 42 train, 9 validation, 9 test), put into the demo home and frozen as version 1, so a fresh demo can go
//! straight to Datasets › Fine-tune › Chat model. It is made through the same calls as any dataset (made, rows staged
//! as kept, frozen), never written as tables by hand. Nothing here touches a home that has the dataset already.

use std::path::Path;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use serde::Deserialize;

use crate::rows::{At, Example, Row, Trace};
use crate::store::{self, Freeze, KEPT, Origin};

/// The dataset's slug and title.
pub const SLUG: &str = "demo-meeting-qa";
pub const TITLE: &str = "Demo: meeting Q&A";
const DESCRIPTION: &str = "Invented questions and answers about the demo's meetings (the renovation budget, the \
     launch party, the call from Lahore), for trying a chat fine-tune. Nothing in it is yours.";

/// The rows: `[{split, input, output}]`.
const ROWS: &str = include_str!("../../demo/meeting-qa.json");

#[derive(Deserialize)]
struct Pair {
    split: String,
    input: String,
    output: String,
}

/// The demo's examples, each with its split.
pub fn examples() -> Result<Vec<Example>> {
    let pairs: Vec<Pair> = serde_json::from_str(ROWS)
        .map_err(|e| PyError::new("ValueError", format!("the demo's dataset: {e}")))?;
    Ok(pairs
        .into_iter()
        .map(|p| {
            let mut e = Example::new(
                Row::new("qa", p.input, p.output),
                At::default(),
                Trace::default(),
                Some(SLUG.to_string()),
            );
            e.split = Some(p.split);
            e
        })
        .collect())
}

/// The demo dataset made and frozen in `st` (left alone when it's there already): its frozen version's number.
pub fn seed_store(st: &Store) -> Result<i64> {
    if let Some(d) = store::find(st, SLUG)?
        && let Some(v) = crate::evalset::latest_frozen(st, &d)?
    {
        return Ok(v.version);
    }
    // the rows' members point at resources (none here), so the resources' tables are there first
    fusion_resources::schema::ensure(st)?;
    if store::find(st, SLUG)?.is_none() {
        store::create(
            st,
            SLUG,
            TITLE,
            Some(DESCRIPTION),
            Some("sft"),
            Some("CC0-1.0"),
        )?;
    }
    let origin = Origin {
        flow: Some("demo".into()),
        ..Origin::default()
    };
    let staged = store::stage(st, SLUG, &examples()?, &origin, KEPT)?;
    let d = store::find(st, SLUG)?
        .ok_or_else(|| PyError::new("RuntimeError", "the demo's dataset wasn't made"))?;
    let v = store::version(st, d.id, staged.version)?
        .ok_or_else(|| PyError::new("RuntimeError", "the demo dataset's draft wasn't made"))?;
    match store::freeze(st, &v, false)? {
        Freeze::Frozen { .. } => Ok(v.version),
        Freeze::Waiting(n) => Err(PyError::new(
            "RuntimeError",
            format!("the demo's dataset has {n} rows waiting for review"),
        )),
    }
}

/// [`seed_store`] for a home (a demo seeder: `rust/app/src/demo.rs` SEEDERS).
pub fn seed(home: &Path) -> Result<()> {
    let db = home.join("pytts.db");
    let st = Store::new(&db.to_string_lossy())?.open()?;
    let out = seed_store(&st).map(|_| ());
    let _ = st.close();
    out
}
