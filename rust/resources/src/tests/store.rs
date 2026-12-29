//! The derived store (by memo key, written under a temporary name and renamed, paths a row can't steer, the janitor)
//! and the model's own rules (references, facts and the canonical columns, parts, uids).

use std::time::Duration;

use fusion_catalogue::Store;
use fusion_config::{Env, Result};
use pycompat::Py;

use super::{dir, fail, int, os, s, scalar};
use crate::derived::DerivedStore;
use crate::memo::{self, MemoKey};
use crate::model::{self, Kind, NewDerivative, Origin, Ref, Source};

/// A key of the engine's recipe (fusion_flow::memo), for a resource whose bytes are `[n]`.
pub fn key(n: u8) -> Result<MemoKey> {
    let inputs = std::collections::BTreeMap::from([(
        "@resource".to_string(),
        format!("sha256:{}", memo::sha256_hex(&[n])),
    )]);
    Ok(memo::key(
        "test.step",
        1,
        &serde_json::json!({}),
        &inputs,
        "",
    ))
}

#[test]
fn files_go_in_by_memo_key_whole_or_not_at_all() -> Result<()> {
    let d = dir("derived")?;
    let store = DerivedStore::new(d.0.join("derived"));
    let k = key(1)?;
    let put = store.put(&k, "thumb.jpg", b"\xff\xd8\xffjpeg")?;
    assert_eq!(
        put.file,
        format!("{}/{}/thumb.jpg", &k.as_str()[..2], k.as_str())
    );
    assert_eq!(
        put.path,
        store
            .root
            .join(&k.as_str()[..2])
            .join(k.as_str())
            .join("thumb.jpg")
    );
    assert_eq!(
        fusion_crypt::door::read(&put.path).map_err(os)?,
        b"\xff\xd8\xffjpeg"
    );
    assert_eq!(put.size, 7);
    assert_eq!(put.digest, crate::memo::sha256_hex(b"\xff\xd8\xffjpeg"));
    // nothing temporary left beside it
    let left: Vec<String> = std::fs::read_dir(store.dir_for(&k)?)
        .map_err(os)?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, vec!["thumb.jpg".to_string()]);
    // a work folder's file adopted: moved in, the source gone
    let work = d.0.join("work");
    std::fs::create_dir_all(&work).map_err(os)?;
    std::fs::write(work.join("frame.png"), b"png!").map_err(os)?;
    let adopted = store.adopt(&k, "frame-0001.png", &work.join("frame.png"))?;
    assert!(!work.join("frame.png").exists());
    assert_eq!(
        fusion_crypt::door::read(&adopted.path).map_err(os)?,
        b"png!"
    );
    assert_eq!(adopted.digest, crate::memo::sha256_hex(b"png!"));
    // a row's file resolves only below the root, as <2 hex>/<memo>/<name>
    assert_eq!(store.path_of(&put.file)?, put.path);
    let bad = [
        "../../etc/passwd".to_string(),
        format!("{}/{}/../x", &k.as_str()[..2], k.as_str()),
        format!("/{}/{}/thumb.jpg", &k.as_str()[..2], k.as_str()),
        format!("zz/{}/thumb.jpg", k.as_str()),
        format!("{}/{}/thumb.jpg", "00", k.as_str()),
        format!("{}/{}/.hidden", &k.as_str()[..2], k.as_str()),
        format!("{}/{}", &k.as_str()[..2], k.as_str()),
    ];
    for b in &bad {
        let e = store
            .path_of(b)
            .err()
            .ok_or_else(|| fail(format!("{b} taken")))?;
        assert_eq!(e.kind, "ValueError", "{b}");
    }
    for name in ["", "../x", "a/b", ".x", "a\\b"] {
        assert!(store.put(&k, name, b"x").is_err(), "{name:?} taken");
    }
    Ok(())
}

#[test]
fn the_store_is_under_the_home_or_where_flows_json_says() -> Result<()> {
    let d = dir("where")?;
    let home = d.0.join("home");
    std::fs::create_dir_all(&home).map_err(os)?;
    let env = Env::default();
    assert_eq!(
        DerivedStore::for_home(&home, &env).root,
        home.join("derived")
    );
    std::fs::write(
        home.join("flows.json"),
        r#"{"derived_dir": "elsewhere/derived"}"#,
    )
    .map_err(os)?;
    assert_eq!(
        DerivedStore::for_home(&home, &env).root,
        home.join("elsewhere/derived")
    );
    let abs = d.0.join("big disk");
    std::fs::write(
        home.join("flows.json"),
        format!(
            r#"{{"derived_dir": {}}}"#,
            serde_json::Value::String(abs.to_string_lossy().into_owned())
        ),
    )
    .map_err(os)?;
    assert_eq!(DerivedStore::for_home(&home, &env).root, abs);
    std::fs::write(home.join("flows.json"), "not json").map_err(os)?;
    assert_eq!(
        DerivedStore::for_home(&home, &env).root,
        home.join("derived")
    );
    Ok(())
}

#[test]
fn the_janitor_takes_only_folders_no_row_names() -> Result<()> {
    let d = dir("janitor")?;
    let st = Store::new(&d.0.join("pytts.db").to_string_lossy())?.open()?;
    let store = DerivedStore::new(d.0.join("derived"));
    let (named, loose) = (key(1)?, key(2)?);
    store.put(&named, "a.jpg", b"a")?;
    store.put(&loose, "b.jpg", b"bb")?;
    std::fs::write(store.root.join("README"), "not a memo").map_err(os)?;
    // no extension in this catalogue yet: nothing could name them, so nothing goes
    assert_eq!(store.janitor(&st, Duration::ZERO)?.removed, 0);
    assert!(store.dir_for(&loose)?.is_dir());
    let (pic, _) = model::add(&st, &model::NewResource::new(Kind::Image, Origin::Made))?;
    let mut x = NewDerivative::new(pic, "thumb", "", "image.thumb@1");
    x.memo = Some(named.as_str().to_string());
    x.file = Some(DerivedStore::relative(&named, "a.jpg")?);
    model::add_derivative(&st, &x)?;
    // within the grace period both stay
    let young = store.janitor(&st, Duration::from_secs(3600))?;
    assert_eq!((young.removed, young.kept), (0, 2));
    let on_disk: u64 = fusion_crypt::door::below(&store.dir_for(&loose)?)
        .iter()
        .filter_map(|p| p.metadata().ok())
        .map(|m| m.len())
        .sum();
    let swept = store.janitor(&st, Duration::ZERO)?;
    assert_eq!((swept.removed, swept.bytes, swept.kept), (1, on_disk, 1));
    assert!(store.dir_for(&named)?.is_dir());
    assert!(!store.dir_for(&loose)?.exists());
    assert!(!store.root.join(memo::fan(&loose)).exists() || memo::fan(&loose) == memo::fan(&named));
    assert!(store.root.join("README").is_file());
    Ok(())
}

#[test]
fn references_and_what_they_refuse() -> Result<()> {
    assert_eq!(Ref::parse("x12")?, Ref::Resource(12));
    assert_eq!(Ref::parse("12")?, Ref::Resource(12));
    assert_eq!(Ref::parse(" m7 ")?, Ref::Media(7));
    assert_eq!(Ref::of_py(&int(9))?, Ref::Resource(9));
    assert_eq!(Ref::of_py(&s("m9"))?, Ref::Media(9));
    for bad in [
        "",
        "x",
        "m",
        "r12",
        "x-1",
        "x0",
        "12a",
        "m1.5",
        "x99999999999999999999",
    ] {
        let e = Ref::parse(bad)
            .err()
            .ok_or_else(|| fail(format!("{bad:?} taken")))?;
        assert_eq!(e.kind, "ValueError");
    }
    assert!(Ref::of_py(&Py::Float(1.0)).is_err());
    assert_eq!(Ref::Media(3).to_string(), "m3");
    assert_eq!(Ref::Resource(3).to_string(), "x3");
    let uid = model::new_uid();
    assert_eq!(uid.len(), 16);
    assert!(
        uid.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    assert_ne!(uid, model::new_uid());
    Ok(())
}

#[test]
fn facts_decide_the_canonical_columns_best_source_first() -> Result<()> {
    let d = dir("facts")?;
    let st = Store::new(&d.0.join("pytts.db").to_string_lossy())?.open()?;
    let (pic, new) = model::add(&st, &{
        let mut r = model::NewResource::new(Kind::Image, Origin::Found);
        r.path = Some("/p/IMG_1.HEIC".into());
        r.size = Some(10);
        r
    })?;
    assert!(new);
    // a model's guess alone: taken (no source has the key)
    model::write_facts(
        &st,
        pic,
        Source::Model,
        "image.caption@1",
        &super::json(r#"{"title": "A cat", "description": "a cat on a mat"}"#)?,
        Some(0.6),
    )?;
    let col = |c: &str| {
        scalar(
            &st,
            &format!("SELECT {c} FROM resources WHERE id = ?"),
            &[int(pic)],
        )
    };
    assert_eq!(col("title")?, s("A cat"));
    // what the file says beats the model; the file system's date, wrong kinds of value ignored
    model::write_facts(
        &st,
        pic,
        Source::Embedded,
        "image.meta@1",
        &super::json(
            r#"{"title": "Lahore, 2019", "dated": 1555555555.5, "lat": 31.5, "lon": 74.3, "width": 4032, "height": "3024", "exif": {"Make": "Apple"}}"#,
        )?,
        None,
    )?;
    model::write_facts(
        &st,
        pic,
        Source::Fs,
        "scan",
        &super::json(r#"{"dated": 1600000000, "width": 1}"#)?,
        None,
    )?;
    assert_eq!(col("title")?, s("Lahore, 2019"));
    assert_eq!(col("description")?, s("a cat on a mat"));
    assert_eq!(col("dated")?, Py::Float(1555555555.5));
    assert_eq!(col("width")?, int(4032));
    assert_eq!(col("height")?, Py::None);
    assert_eq!(col("lat")?, Py::Float(31.5));
    // what the user says beats everything; the same source and producer again replaces its facts
    model::write_facts(
        &st,
        pic,
        Source::User,
        "user",
        &super::json(r#"{"title": "Hina in Lahore"}"#)?,
        None,
    )?;
    assert_eq!(col("title")?, s("Hina in Lahore"));
    model::write_facts(
        &st,
        pic,
        Source::User,
        "user",
        &super::json(r#"{"description": "Launch day"}"#)?,
        None,
    )?;
    assert_eq!(col("title")?, s("Lahore, 2019"));
    assert_eq!(col("description")?, s("Launch day"));
    let facts = model::facts(&st, pic)?;
    let sources: Vec<String> = facts
        .iter()
        .map(|f| super::get(f, "source").to_str())
        .collect();
    assert_eq!(sources, vec!["user", "embedded", "fs", "model"]);
    assert_eq!(super::get(&facts[3], "confidence"), &Py::Float(0.6));
    // refused: not an object, no producer, no such resource
    assert!(model::write_facts(&st, pic, Source::User, "user", &s("x"), None).is_err());
    assert!(model::write_facts(&st, pic, Source::User, "", &super::json("{}")?, None).is_err());
    let e = model::write_facts(&st, 999, Source::User, "user", &super::json("{}")?, None)
        .err()
        .ok_or_else(|| fail("x999 taken"))?;
    assert_eq!(e.kind, "KeyError");
    // a resource found again by its path: brought up to date, not doubled
    let (again, new) = model::add(&st, &{
        let mut r = model::NewResource::new(Kind::Image, Origin::Found);
        r.path = Some("/p/IMG_1.HEIC".into());
        r.size = Some(11);
        r
    })?;
    assert_eq!((again, new), (pic, false));
    assert_eq!(col("size")?, int(11));
    // parts: once each
    let p1 = model::add_part(&st, pic, "page:1", Kind::Image, None)?;
    assert_eq!(model::add_part(&st, pic, "page:1", Kind::Image, None)?, p1);
    assert_ne!(model::add_part(&st, pic, "page:2", Kind::Image, None)?, p1);
    assert_eq!(
        scalar(&st, "SELECT origin FROM resources WHERE id = ?", &[int(p1)])?,
        s("part")
    );
    assert!(model::add_part(&st, 999, "page:1", Kind::Image, None).is_err());
    Ok(())
}

/// Pictures say `taken`, `latitude` and `longitude`: the list's date and place come from them (ADR-151).
#[test]
fn a_pictures_own_date_and_place() -> Result<()> {
    let d = dir("pictures-dated")?;
    let st = Store::new(&d.0.join("pytts.db").to_string_lossy())?.open()?;
    let (pic, _) = model::add(&st, &{
        let mut r = model::NewResource::new(Kind::Image, Origin::Found);
        r.path = Some("/p/IMG_2.HEIC".into());
        r
    })?;
    let col = |c: &str| {
        scalar(
            &st,
            &format!("SELECT {c} FROM resources WHERE id = ?"),
            &[int(pic)],
        )
    };
    let say = |source: Source, producer: &str, facts: &str| {
        model::write_facts(&st, pic, source, producer, &super::json(facts)?, None)
    };
    say(
        Source::Embedded,
        "image.meta@1",
        r#"{"taken": "2016-10-08T19:54:00+02:00", "latitude": -37.81, "longitude": 144.96}"#,
    )?;
    assert_eq!(col("dated")?, Py::Float(1_475_949_240.0));
    assert_eq!(
        (col("lat")?, col("lon")?),
        (Py::Float(-37.81), Py::Float(144.96))
    );
    // a note beside it puts the camera's date right, and says nothing of the place
    say(
        Source::Sidecar,
        "meta.sidecar@1",
        r#"{"taken": "1987-06-12T12:00:00Z"}"#,
    )?;
    assert_eq!(col("dated")?, Py::Float(550_497_600.0));
    assert_eq!(col("lat")?, Py::Float(-37.81));
    // the person's own word before both; nonsense is no date
    say(Source::User, "user", r#"{"dated": 100.0}"#)?;
    assert_eq!(col("dated")?, Py::Float(100.0));
    say(Source::User, "user", r#"{"taken": "last summer"}"#)?;
    assert_eq!(col("dated")?, Py::Float(550_497_600.0));
    // one taken in before this was read: once
    st.with(|db| {
        db.execute("UPDATE resources SET dated = NULL, lat = NULL", &[])?;
        db.commit()
    })?;
    assert_eq!(model::date_pictures(&st)?, 1);
    assert_eq!(col("dated")?, Py::Float(550_497_600.0));
    assert_eq!(model::date_pictures(&st)?, 0);
    Ok(())
}
