//! The Objects tab: a picture's things with how many of each and where, a video's with the moments they're seen, "not
//! looked at" told from "nothing there", and the other files that have the same thing.

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::Py;

use super::{answer, get, json, list, ok, s};
use crate::model::{self, Kind, NewDerivative, NewResource, NewText, Origin, Source};

fn file(st: &Store, kind: Kind, path: &str, dated: f64) -> Result<i64> {
    let mut r = NewResource::new(kind, Origin::Found);
    r.path = Some(path.into());
    r.name = path.rsplit('/').next().map(String::from);
    let (id, _) = model::add(st, &r)?;
    fusion_reads::db::all(
        st,
        "UPDATE resources SET dated = ? WHERE id = ? RETURNING id",
        &[Py::Float(dated), Py::Int(id.into())],
    )?;
    Ok(id)
}

/// What a detector keeps for one picture: its items, and their names as words.
fn seen(
    st: &Store,
    rid: i64,
    (kind, key, by): (&str, &str, &str),
    at: Option<(f64, i64)>,
    items: &str,
    words: &str,
) -> Result<()> {
    let mut d = NewDerivative::new(rid, kind, key, by);
    d.t0 = at.map(|(t, _)| t);
    d.parent_id = at.map(|(_, frame)| frame);
    d.data = Some(json(&format!(r#"{{"items": {items}}}"#))?);
    let did = model::add_derivative(st, &d)?;
    model::add_text(
        st,
        &NewText {
            resource_id: rid,
            derivative_id: Some(did),
            kind: kind.into(),
            t0: at.map(|(t, _)| t),
            page: None,
            lang: None,
            text: words.into(),
        },
    )?;
    Ok(())
}

fn names(page: &Py, key: &str, of: &str) -> Vec<String> {
    list(page, key)
        .iter()
        .map(|o| get(o, of).to_str())
        .collect()
}

#[test]
fn what_is_in_a_file_and_what_else_has_it() -> Result<()> {
    let h = super::fixture("objects")?;
    let st = h.store()?;
    let api = &h.api;
    let of = |id: i64| {
        ok(
            api,
            "GET /api/resources/{id}/objects",
            &[("id", &format!("x{id}"))],
            &[],
        )
    };
    let with = |q: &[(&str, &str)]| ok(api, "GET /api/resources/objects", &[], q);

    let photo = file(&st, Kind::Image, "/photos/park.jpg", 100.0)?;
    // nobody looked yet
    let none = of(photo)?;
    assert_eq!(get(&none, "looked"), &Py::Bool(false));
    assert!(list(&none, "objects").is_empty());
    seen(
        &st,
        photo,
        ("objects", "", "image.detect@1"),
        None,
        r#"[{"label": "dog", "confidence": 0.9, "box": [0.1, 0.2, 0.3, 0.2]},
            {"label": "person", "confidence": 0.8, "box": [0.5, 0.1, 0.2, 0.6]},
            {"label": "dog", "confidence": 0.7, "box": [0.6, 0.6, 0.1, 0.1]}]"#,
        "dog ×2, person",
    )?;
    // another node finds one of the dogs again: still two dogs
    seen(
        &st,
        photo,
        ("found", "", "image.find@1"),
        None,
        r#"[{"label": "Dog", "confidence": 0.6, "box": [0.1, 0.2, 0.3, 0.2]}]"#,
        "Dog",
    )?;
    let p = of(photo)?;
    assert_eq!(get(&p, "looked"), &Py::Bool(true));
    assert_eq!(names(&p, "objects", "label"), ["dog", "person"]);
    assert_eq!(names(&p, "objects", "most"), ["2", "1"]);
    let dog = &list(&p, "objects")[0];
    assert_eq!(get(dog, "confidence"), &Py::Float(0.9));
    let boxes = list(&list(dog, "at")[0], "boxes").to_vec();
    assert_eq!(boxes.len(), 2);
    assert_eq!(get(&boxes[0], "box").to_str(), "[0.1, 0.2, 0.3, 0.2]");

    // a picture with nothing in it was looked at all the same
    let sky = file(&st, Kind::Image, "/photos/sky.jpg", 200.0)?;
    model::write_facts(
        &st,
        sky,
        Source::Derived,
        "image.detect@1",
        &json(r#"{"objects": {}}"#)?,
        None,
    )?;
    let e = of(sky)?;
    assert_eq!(get(&e, "looked"), &Py::Bool(true));
    assert!(list(&e, "objects").is_empty());

    // a video: the moments in order, each on its keyframe
    let video = file(&st, Kind::Video, "/videos/walk.mp4", 300.0)?;
    let mut frames = Vec::new();
    for t in [20.0, 0.0, 10.0] {
        let mut f = NewDerivative::new(video, "keyframe", &format!("{t}"), "video.keyframes@1");
        f.t0 = Some(t);
        f.file = Some(format!("ab/cd/{t}.jpg"));
        frames.push((t, model::add_derivative(&st, &f)?));
    }
    for (t, f) in &frames {
        let (items, words) = if *t == 10.0 {
            (
                r#"[{"label": "car", "confidence": 0.8}, {"label": "car", "confidence": 0.7}]"#,
                "car ×2",
            )
        } else {
            (
                r#"[{"label": "car", "confidence": 0.6}, {"label": "dog", "confidence": 0.6}]"#,
                "car, dog",
            )
        };
        let by = ("objects", format!("{t}"), "image.detect@1");
        seen(
            &st,
            video,
            (by.0, &by.1, by.2),
            Some((*t, *f)),
            items,
            words,
        )?;
    }
    let v = of(video)?;
    assert_eq!(names(&v, "objects", "label"), ["car", "dog"]);
    assert_eq!(names(&v, "objects", "moments"), ["3", "2"]);
    assert_eq!(names(&v, "objects", "most"), ["2", "1"]);
    let at = names(&list(&v, "objects")[0], "at", "t0");
    assert_eq!(at, ["0.0", "10.0", "20.0"]);
    assert_eq!(list(&v, "frames").len(), 3);

    // what else has a dog, the newest first; not the file asked from
    let dogs = with(&[("label", "dog")])?;
    assert_eq!(
        names(&dogs, "files", "ref"),
        [format!("x{video}"), format!("x{photo}")]
    );
    assert_eq!(names(&dogs, "files", "t0"), ["0.0", "None"]);
    assert_eq!(get(&list(&dogs, "files")[0], "moments").to_str(), "2");
    let first = frames.iter().find(|(t, _)| *t == 0.0).map(|(_, f)| *f);
    assert_eq!(
        get(&list(&dogs, "files")[0], "image").to_str(),
        format!(
            "/api/resources/x{video}/derivatives/{}/file",
            first.unwrap_or(0)
        )
    );
    let photo_ref = format!("x{photo}");
    let others = with(&[("label", "dog"), ("not", &photo_ref)])?;
    assert_eq!(names(&others, "files", "ref"), [format!("x{video}")]);
    assert_eq!(get(&others, "total").to_str(), "1");
    // the whole name: a carrot isn't a car, and a cut list still counts them all
    let veg = file(&st, Kind::Image, "/photos/market.jpg", 400.0)?;
    seen(
        &st,
        veg,
        ("objects", "", "image.detect@1"),
        None,
        r#"[{"label": "carrot", "confidence": 0.9}]"#,
        "carrot ×4",
    )?;
    let cars = with(&[("label", "car")])?;
    assert_eq!(names(&cars, "files", "ref"), [format!("x{video}")]);
    let one = with(&[("label", "dog"), ("limit", "1")])?;
    assert_eq!(list(&one, "files").len(), 1);
    assert_eq!(get(&one, "total").to_str(), "2");
    // odd names are only names
    assert_eq!(
        get(&with(&[("label", "50% \"off\"")])?, "total").to_str(),
        "0"
    );
    let (status, _) = answer(api, "GET /api/resources/objects", &[], &[], "");
    assert_eq!(status, 400);
    let (status, _) = answer(
        api,
        "GET /api/resources/{id}/objects",
        &[("id", "x99999")],
        &[],
        "",
    );
    assert_eq!(status, 404);
    // a recording with no picture: nothing, and not looked at
    let m = ok(api, "GET /api/resources/{id}/objects", &[("id", "m1")], &[])?;
    assert_eq!(get(&m, "looked"), &Py::Bool(false));
    assert_eq!(get(&m, "resource"), &s("m1"));
    Ok(())
}
