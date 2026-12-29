//! Google's MediaPipe models (ADR-135) on the pictures MediaPipe's own tests use, held to the results those tests
//! expect. Runs when `FUSION_MEDIAPIPE_DIR` holds the models (under their `models.rs` file names) and, in `pics`,
//! the pictures and expected results from `https://storage.googleapis.com/mediapipe-assets/`. Skipped otherwise, so
//! CI downloads nothing. Its own process: the picture model runner is registered once per process.

use std::path::PathBuf;
use std::sync::Once;

use fusion_images::image::DynamicImage;
use fusion_images::masks::Mask;
use fusion_images::mediapipe::{body, classes, cutouts, face, hands, track};
use fusion_images::objects::Detector;

/// The folder, with the models ready to run from it.
fn dir() -> Option<PathBuf> {
    static READY: Once = Once::new();
    let dir = std::env::var_os("FUSION_MEDIAPIPE_DIR").map(PathBuf::from)?;
    READY.call_once(|| {
        fusion_ml::vision::set_models_dir(dir.clone());
        fusion_images::infer::set_runner(Box::new(|id, inputs| {
            let named = inputs
                .into_iter()
                .map(|t| (t.name, t.shape, t.data))
                .collect();
            fusion_ml::vision::run(id, named)
                .map(|out| {
                    out.into_iter()
                        .map(|(name, shape, data)| fusion_images::infer::Tensor {
                            name,
                            shape,
                            data,
                        })
                        .collect()
                })
                .map_err(|e| e.0)
        }));
    });
    Some(dir)
}

fn picture(dir: &std::path::Path, name: &str) -> DynamicImage {
    fusion_images::decode::first(&dir.join("pics").join(name), None).unwrap()
}

/// The numbers called `key` in a protobuf text file, in order.
fn numbers(dir: &std::path::Path, name: &str, key: &str) -> Vec<f32> {
    let key = format!("{key}: ");
    std::fs::read_to_string(dir.join("pics").join(name))
        .unwrap()
        .lines()
        .filter_map(|l| l.trim().strip_prefix(&key)?.parse().ok())
        .collect()
}

/// The farthest apart two rows of numbers are.
fn apart(a: impl Iterator<Item = f32>, b: &[f32]) -> f32 {
    let a: Vec<f32> = a.collect();
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max)
}

#[test]
fn hands_and_gestures() {
    let Some(dir) = dir() else { return };
    for (name, gesture) in [
        ("thumb_up", "thumb up"),
        ("victory", "victory"),
        ("fist", "closed fist"),
        ("pointing_up", "pointing up"),
    ] {
        let img = picture(&dir, &format!("{name}.jpg"));
        let found = hands::detect(&img, 0.5, 2, true).unwrap();
        assert_eq!(found.len(), 1, "{name}");
        let h = &found[0];
        println!("{name}: {:?} right {} {}", h.gesture, h.right, h.side_score);
        assert_eq!(hands::GESTURES[h.gesture.unwrap().0], gesture);
        if ["thumb_up", "victory"].contains(&name) {
            let file = format!("{name}_landmarks.pbtxt");
            let (x, y) = (numbers(&dir, &file, "x"), numbers(&dir, &file, "y"));
            let z = numbers(&dir, &file, "z");
            let (w, high) = (img.width() as f32, img.height() as f32);
            let d = (
                apart(h.points.iter().map(|p| p.0 / w), &x[..21]),
                apart(h.points.iter().map(|p| p.1 / high), &y[..21]),
                apart(h.points.iter().map(|p| p.2 / w), &z[..21]),
                apart(h.world.iter().map(|p| p.0), &x[21..]),
                apart(h.world.iter().map(|p| p.1), &y[21..]),
            );
            println!("  apart {d:?}");
            assert!(d.0 < 0.03 && d.1 < 0.03 && d.2 < 0.07 && d.3 < 0.01 && d.4 < 0.01);
        }
    }
    for (name, right) in [("left_hands.jpg", false), ("right_hands.jpg", true)] {
        let found = hands::detect(&picture(&dir, name), 0.5, 4, false).unwrap();
        println!(
            "{name}: {:?}",
            found
                .iter()
                .map(|h| (h.right, h.side_score))
                .collect::<Vec<_>>()
        );
        assert_eq!(found.len(), 2, "{name}");
        assert!(found.iter().all(|h| h.right == right), "{name}");
    }
}

#[test]
fn faces() {
    let Some(dir) = dir() else { return };
    let img = picture(&dir, "portrait.jpg");
    let (w, h) = (img.width() as f32, img.height() as f32);
    let file = "portrait_expected_detection.pbtxt";
    for range in [
        face::Range::Short,
        face::Range::Full,
        face::Range::FullSparse,
    ] {
        let found = face::find(&img, range, 0.5, 5).unwrap();
        println!("{range:?} {found:?}");
        assert_eq!(found.len(), 1);
        let (x, y) = (numbers(&dir, file, "x"), numbers(&dir, file, "y"));
        let near = apart(found[0].points.iter().map(|p| p.0 / w), &x)
            .max(apart(found[0].points.iter().map(|p| p.1 / h), &y));
        println!("  apart {near}");
        assert!(
            near < if range == face::Range::Short {
                0.01
            } else {
                0.05
            }
        );
    }
    let found = face::meshes(&img, face::Range::Short, 0.5, 5, true).unwrap();
    assert_eq!(found.len(), 1);
    let m = &found[0];
    let file = "portrait_expected_face_landmarks.pbtxt";
    let (x, y) = (numbers(&dir, file, "x"), numbers(&dir, file, "y"));
    let d = (
        apart(m.points.iter().take(x.len()).map(|p| p.0 / w), &x),
        apart(m.points.iter().take(y.len()).map(|p| p.1 / h), &y),
    );
    println!("mesh of {} apart {d:?}; turn {:?}", x.len(), m.turn());
    assert!(d.0 < 0.03 && d.1 < 0.03);
    let want = numbers(&dir, "portrait_expected_blendshapes.pbtxt", "score");
    let near = apart(m.movements.clone().unwrap().into_iter(), &want);
    println!("movements apart {near}");
    assert!(near < 0.12);
    let want = numbers(&dir, "portrait_expected_face_geometry.pbtxt", "packed_data");
    let got = (0..16).map(|i| m.place[i % 4][i / 4]);
    println!("{:?}\n{want:?}", got.clone().collect::<Vec<_>>());
    assert!(apart(got, &want) < 1.0);
}

#[test]
fn bodies() {
    let Some(dir) = dir() else { return };
    let img = picture(&dir, "pose.jpg");
    let (w, h) = (img.width() as f32, img.height() as f32);
    let file = "pose_landmarks.pbtxt";
    let (x, y) = (numbers(&dir, file, "x"), numbers(&dir, file, "y"));
    for size in [body::Size::Lite, body::Size::Full, body::Size::Heavy] {
        let found = body::detect(&img, size, 0.5, 3, true).unwrap();
        assert_eq!(found.len(), 1, "{size:?}");
        let b = &found[0];
        let d = (
            apart(b.points.iter().map(|p| p.x / w), &x[..33]),
            apart(b.points.iter().map(|p| p.y / h), &y[..33]),
        );
        let mask = b.mask.as_ref().unwrap();
        println!(
            "{size:?} {} apart {d:?} of {}; mask {} {:?}",
            b.score,
            x.len(),
            mask.area,
            mask.bbox
        );
        assert!(d.0 < 0.1 && d.1 < 0.1);
        assert!(mask.area > 0.05 && mask.area < 0.5);
    }
}

#[test]
fn what_a_picture_shows_and_looks_like() {
    let Some(dir) = dir() else { return };
    let burger = picture(&dir, "burger.jpg");
    let got = classes::classify(&burger, classes::Classifier::Lite0, 0.0, 3).unwrap();
    println!("{got:?}");
    assert_eq!(got[0].0, "cheeseburger");
    assert!((got[0].1 - 0.98).abs() < 0.15);
    let got = classes::classify(&burger, classes::Classifier::Lite2, 0.0, 3).unwrap();
    println!("{got:?}");
    assert_eq!(got[0].0, "cheeseburger");
    for model in [classes::Embedder::Small, classes::Embedder::Large] {
        let v = |name: &str| classes::embed(&picture(&dir, name), model).unwrap();
        let near = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>();
        let (a, b, c) = (
            v("burger.jpg"),
            v("burger_crop.jpg"),
            v("cats_and_dogs.jpg"),
        );
        println!("{model:?} crop {} other {}", near(&a, &b), near(&a, &c));
        assert!(near(&a, &b) > 0.85 && near(&a, &c) < 0.4);
    }
}

/// How much two masks share, of all either covers.
fn shared(a: &[bool], b: &[bool]) -> f32 {
    let both = a.iter().zip(b).filter(|(a, b)| **a && **b).count();
    let any = a.iter().zip(b).filter(|(a, b)| **a || **b).count();
    both as f32 / any.max(1) as f32
}

/// The expected mask, at a size: on where its picture is `on`.
fn expected(
    dir: &std::path::Path,
    name: &str,
    size: (usize, usize),
    on: fn(u8) -> bool,
) -> Vec<bool> {
    let img = picture(dir, name).to_luma8();
    (0..size.1)
        .flat_map(|y| (0..size.0).map(move |x| (x, y)))
        .map(|(x, y)| {
            let px = |v: usize, n: usize, of: u32| ((v as f32 + 0.5) / n as f32 * of as f32) as u32;
            on(img
                .get_pixel(px(x, size.0, img.width()), px(y, size.1, img.height()))
                .0[0])
        })
        .collect()
}

#[test]
fn cut_outs() {
    let Some(dir) = dir() else { return };
    let img = picture(&dir, "portrait.jpg");
    for (scene, file) in [
        (
            cutouts::Scene::People,
            "portrait_selfie_segmentation_expected_category_mask.jpg",
        ),
        (
            cutouts::Scene::PeopleWide,
            "portrait_selfie_segmentation_expected_category_mask.jpg",
        ),
        (cutouts::Scene::Hair, "portrait_hair_expected_mask.jpg"),
    ] {
        let got = cutouts::scene(&img, scene, 0.01).unwrap();
        assert_eq!(got.len(), 1, "{scene:?}");
        let on = expected(&dir, file, got[0].size, |v| v > 127);
        let off: Vec<bool> = on.iter().map(|v| !v).collect();
        let rows = got[0].decode();
        // (MediaPipe's mask of people is of what is behind them)
        let near = shared(
            &rows,
            if scene == cutouts::Scene::Hair {
                &on
            } else {
                &off
            },
        );
        println!("{scene:?} {} {:?} shared {near}", got[0].area, got[0].bbox);
        assert!(near > 0.92, "{scene:?}");
    }
    let got = cutouts::scene(&img, cutouts::Scene::Parts, 0.001).unwrap();
    println!(
        "{:?}",
        got.iter()
            .map(|m| (&m.label, m.area, m.score, m.bbox))
            .collect::<Vec<_>>()
    );
    let got = cutouts::scene(
        &picture(&dir, "cats_and_dogs.jpg"),
        cutouts::Scene::Things,
        0.01,
    )
    .unwrap();
    println!(
        "{:?}",
        got.iter()
            .map(|m| (&m.label, m.area, m.score, m.bbox))
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_thing_under_a_stroke() {
    let Some(dir) = dir() else { return };
    let img = picture(&dir, "cats_and_dogs.jpg");
    for (place, file) in [
        ((0.44, 0.70), "cats_and_dogs_mask_dog1.png"),
        ((0.66, 0.66), "cats_and_dogs_mask_dog2.png"),
    ] {
        let s = [cutouts::Stroke {
            on: true,
            places: vec![place],
        }];
        let m = cutouts::touched(&img, &s, "dog").unwrap().unwrap();
        let near = shared(&m.decode(), &expected(&dir, file, m.size, |v| v > 0));
        println!("{file} area {} {} shared {near}", m.area, m.score);
        assert!(near > 0.93);
    }
}

/// Follows one of the dogs while the camera pans along the row of animals and closes in; gives how much of the
/// expected cut-out each frame's shares.
fn follow(
    dir: &std::path::Path,
    file: &str,
    by_mask: bool,
    size: track::Size,
) -> (track::Followed, Vec<f32>) {
    let img = picture(dir, "cats_and_dogs.jpg");
    let truth = DynamicImage::ImageLuma8(picture(dir, file).to_luma8());
    let mut thing = None;
    let mut near = Vec::new();
    for n in 0..12u32 {
        let (x, y, w, h) = (n * 20, n * 6, 1000 - n * 16, 590 - n * 10);
        let frame = img.crop_imm(x, y, w, h);
        let want = truth.crop_imm(x, y, w, h).to_luma8();
        let rows: Vec<bool> = want.pixels().map(|p| p.0[0] > 0).collect();
        let cut = Mask::of("dog", 1.0, &rows, (w as usize, h as usize)).unwrap();
        let got = match &mut thing {
            None => {
                let [bx, by, bw, bh] = cut.bbox;
                let (fw, fh) = (w as f32, h as f32);
                let shown = if by_mask {
                    track::Shown::Mask(cut.clone())
                } else {
                    track::Shown::Box(bx * fw, by * fh, bw * fw, bh * fh)
                };
                let (t, m) = track::Followed::start(
                    &track::Frame::sized(&frame, size).unwrap(),
                    &shown,
                    "dog",
                )
                .unwrap()
                .unwrap();
                thing = Some(t);
                m
            }
            Some(t) => t
                .next(&track::Frame::sized(&frame, size).unwrap())
                .unwrap()
                .expect("the dog was lost"),
        };
        near.push(shared(&got.decode(), &cut.decode()));
    }
    println!("{file} by mask {by_mask} {size:?}: {near:?}");
    (thing.unwrap(), near)
}

#[test]
fn a_dog_followed_through_a_moving_picture() {
    let Some(dir) = dir() else { return };
    let (mut t, near) = follow(&dir, "cats_and_dogs_mask_dog1.png", true, track::Size::Fine);
    assert!(near.iter().all(|v| *v > 0.95));
    let gone = t
        .next(&track::Frame::see(&picture(&dir, "burger.jpg")).unwrap())
        .unwrap();
    assert!(gone.is_none(), "a burger taken for the dog");
    let (_, near) = follow(
        &dir,
        "cats_and_dogs_mask_dog2.png",
        false,
        track::Size::Fine,
    );
    assert!(near.iter().all(|v| *v > 0.95));
    // the quick size, for a live camera
    let (_, near) = follow(
        &dir,
        "cats_and_dogs_mask_dog1.png",
        false,
        track::Size::Quick,
    );
    assert!(near.iter().all(|v| *v > 0.85));
}

/// A place on a second animal adds it to what is followed, and a place on it as not part of it takes it away again.
#[test]
fn a_followed_thing_is_put_right_by_places() {
    let Some(dir) = dir() else { return };
    let img = picture(&dir, "cats_and_dogs.jpg");
    let (w, h) = (img.width() as f32, img.height() as f32);
    let cut = |file: &str| {
        let rows: Vec<bool> = picture(&dir, file)
            .to_luma8()
            .pixels()
            .map(|p| p.0[0] > 0)
            .collect();
        Mask::of(
            "dog",
            1.0,
            &rows,
            (img.width() as usize, img.height() as usize),
        )
        .unwrap()
    };
    let (one, two) = (
        cut("cats_and_dogs_mask_dog1.png"),
        cut("cats_and_dogs_mask_dog2.png"),
    );
    let middle = |m: &Mask| {
        (
            (m.bbox[0] + m.bbox[2] / 2.0) * w,
            (m.bbox[1] + m.bbox[3] / 2.0) * h,
        )
    };
    for size in [track::Size::Quick, track::Size::Fine] {
        let t = std::time::Instant::now();
        let frame = track::Frame::sized(&img, size).unwrap();
        println!("{size:?} frame {:?}", t.elapsed());
        let (mut thing, first) =
            track::Followed::start(&frame, &track::Shown::Mask(one.clone()), "dogs")
                .unwrap()
                .unwrap();
        let t = std::time::Instant::now();
        let (x, y) = middle(&two);
        let both = thing.better(&frame, &[(x, y, true)]).unwrap().unwrap();
        println!(
            "{size:?} better {:?}: {} then {} (dog 2 is {})",
            t.elapsed(),
            first.area,
            both.area,
            two.area
        );
        let less = thing.better(&frame, &[(x, y, false)]).unwrap().unwrap();
        println!("less {}", less.area);
        let t = std::time::Instant::now();
        let next = thing.next(&frame).unwrap().unwrap();
        println!("next {} {:?}", next.area, t.elapsed());
        // (one place on a dog may be only a part of it)
        assert!(both.area > first.area * 1.1 && less.area < both.area * 0.95);
    }
}

/// The objects each model finds beside YOLOX's: RF-DETR and EfficientDet name the four animals and box each where the
/// expected cut-outs are.
#[test]
fn objects_two_more_ways() {
    let Some(dir) = dir() else { return };
    let img = picture(&dir, "cats_and_dogs.jpg");
    for (model, at) in [(Detector::RfDetr, 0.5), (Detector::EfficientDet, 0.35)] {
        let found = model.detect(&img, at).unwrap();
        println!("{model:?}: {found:?}");
        // (RF-DETR takes the poodle for a teddy bear, and it has a point)
        let count = |l: &[&str]| {
            found
                .iter()
                .filter(|o| l.contains(&o.label.as_str()))
                .count()
        };
        assert_eq!(
            (count(&["cat"]), count(&["dog", "teddy bear"]), found.len()),
            (2, 2, 4)
        );
        for file in ["cats_and_dogs_mask_dog1.png", "cats_and_dogs_mask_dog2.png"] {
            let m = picture(&dir, file).to_luma8();
            let rows: Vec<bool> = m.pixels().map(|p| p.0[0] > 0).collect();
            let size = (m.width() as usize, m.height() as usize);
            let [x, y, w, h] = Mask::of("dog", 1.0, &rows, size).unwrap().bbox;
            let (pw, ph) = (img.width() as f32, img.height() as f32);
            let near = found.iter().any(|o| {
                [
                    (o.x / pw, x),
                    (o.y / ph, y),
                    (o.width / pw, w),
                    (o.height / ph, h),
                ]
                .iter()
                .all(|(a, b)| (a - b).abs() < 0.04)
            });
            assert!(near, "{model:?} has no box at {file}: {:?}", [x, y, w, h]);
        }
    }
    let table = Detector::RfDetr
        .detect(&picture(&dir, "multi_objects.jpg"), 0.5)
        .unwrap();
    println!("{table:?}");
}

/// Google's own test portrait (a person smiling before flags, the hair at the picture's edge) held to what a
/// passport and a badge ask for: as it is, blurred, dark, and on a larger sheet.
#[test]
fn a_photo_for_a_passport() {
    let Some(dir) = dir() else { return };
    let wrong = |img: &DynamicImage, kind: &str| -> Vec<&'static str> {
        let (checks, _) = fusion_steps::checks::look(img, kind).unwrap();
        checks
            .iter()
            .filter(|c| c.fix.is_some())
            .map(|c| c.id)
            .collect()
    };
    let portrait = picture(&dir, "portrait.jpg");
    assert_eq!(
        wrong(&portrait, "passport"),
        ["room", "size", "mouth", "behind"]
    );
    assert!(wrong(&portrait.blur(6.0), "passport").contains(&"sharp"));
    assert!(wrong(&portrait.brighten(-170), "passport").contains(&"light"));
    assert_eq!(wrong(&portrait, "badge"), ["room"]);
    let mut sheet = DynamicImage::new_rgb8(portrait.width() + 400, portrait.height() + 200);
    fusion_images::image::imageops::overlay(&mut sheet, &portrait, 200, 200);
    assert!(wrong(&sheet, "badge").is_empty());
    assert_eq!(wrong(&picture(&dir, "burger.jpg"), "badge"), ["one"]);
}
