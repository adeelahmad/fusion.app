//! Each person whole: the body's 33 points, the 21 of each hand and the mesh of the face, put together. (Google's own
//! holistic model follows one person; this finds each part of everyone and gives it to whoever it belongs to.)

use image::DynamicImage;
use serde_json::Value as Json;

use super::body::{self, Body, Size};
use super::face::{self, Mesh, Range};
use super::hands::{self, Hand};
use crate::Result;

/// The name the results are stored under.
pub const MODEL_NAME: &str = "mediapipe-whole-body";

// places in the body's points
const NOSE: usize = 0;
const SHOULDERS: (usize, usize) = (11, 12);
const WRISTS: (usize, usize) = (15, 16);

/// A person: the body, and the hands (their own left and right) and face found on it.
#[derive(Debug, Clone, PartialEq)]
pub struct Person {
    pub body: Body,
    pub left: Option<Hand>,
    pub right: Option<Hand>,
    pub face: Option<Mesh>,
}

impl Person {
    /// The person as a result item (ADR-044): the body's, with `left_hand`, `right_hand` and `face` in it.
    pub fn item(&self, width: u32, height: u32, at: f32, mesh: bool) -> Json {
        let mut item = self.body.item(width, height, at);
        for (name, hand) in [("left_hand", &self.left), ("right_hand", &self.right)] {
            if let Some(h) = hand {
                item[name] = h.item(width, height);
            }
        }
        if let Some(f) = &self.face {
            item["face"] = f.item(width, height, mesh);
        }
        item
    }
}

/// What is looked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub size: Size,
    /// How sure to be of a person, a hand and a face.
    pub at: f32,
    pub most: usize,
    pub masks: bool,
    pub gestures: bool,
}

/// Everyone in a picture.
pub fn detect(img: &DynamicImage, look: Look) -> Result<Vec<Person>> {
    let bodies = body::detect(img, look.size, look.at, look.most, look.masks)?;
    if bodies.is_empty() {
        return Ok(Vec::new());
    }
    let hands = hands::detect(img, look.at, 2 * look.most, look.gestures)?;
    let faces = face::meshes(img, Range::Full, look.at, look.most, false)?;
    Ok(together(bodies, hands, faces))
}

/// Each hand and face given to the nearest wrist and nose that has none nearer, no further off than half the width of
/// the shoulders (or, seen from the side, a tenth of the body's height).
fn together(bodies: Vec<Body>, hands: Vec<Hand>, faces: Vec<Mesh>) -> Vec<Person> {
    let reach: Vec<f32> = bodies
        .iter()
        .map(|b| {
            let (l, r) = (&b.points[SHOULDERS.0], &b.points[SHOULDERS.1]);
            let ys = || b.points.iter().map(|p| p.y);
            let tall = ys().fold(f32::MIN, f32::max) - ys().fold(f32::MAX, f32::min);
            ((l.x - r.x).hypot(l.y - r.y) / 2.0).max(tall / 10.0)
        })
        .collect();
    let places = |of: &[usize]| {
        let mut all = Vec::new();
        for (i, b) in bodies.iter().enumerate() {
            for (side, p) in of.iter().enumerate() {
                all.push((i, side, b.points[*p].x, b.points[*p].y));
            }
        }
        all
    };
    let wrists = nearest(
        &places(&[WRISTS.0, WRISTS.1]),
        &hands
            .iter()
            .map(|h| (h.points[0].0, h.points[0].1))
            .collect::<Vec<_>>(),
        &reach,
    );
    // (point 1 of the mesh is the tip of the nose)
    let noses = nearest(
        &places(&[NOSE]),
        &faces
            .iter()
            .map(|f| f.points.get(1).map_or((f32::MAX, f32::MAX), |p| (p.0, p.1)))
            .collect::<Vec<_>>(),
        &reach,
    );
    let mut out: Vec<Person> = bodies
        .into_iter()
        .map(|body| Person {
            body,
            left: None,
            right: None,
            face: None,
        })
        .collect();
    for (hand, place) in hands.into_iter().zip(wrists) {
        match place {
            Some((i, 0)) => out[i].left = Some(hand),
            Some((i, _)) => out[i].right = Some(hand),
            None => {}
        }
    }
    for (face, place) in faces.into_iter().zip(noses) {
        if let Some((i, _)) = place {
            out[i].face = Some(face);
        }
    }
    out
}

/// For each thing found, the (person, side) it belongs to: the nearest pairs first, each used once.
fn nearest(
    places: &[(usize, usize, f32, f32)],
    found: &[(f32, f32)],
    reach: &[f32],
) -> Vec<Option<(usize, usize)>> {
    let mut pairs: Vec<(f32, usize, usize)> = Vec::new();
    for (f, (x, y)) in found.iter().enumerate() {
        for (p, (who, _, px, py)) in places.iter().enumerate() {
            let far = (x - px).hypot(y - py);
            if far <= reach[*who] {
                pairs.push((far, f, p));
            }
        }
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = vec![None; found.len()];
    let mut used = vec![false; places.len()];
    for (_, f, p) in pairs {
        if out[f].is_none() && !used[p] {
            used[p] = true;
            out[f] = Some((places[p].0, places[p].1));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hand_goes_to_the_nearest_wrist_once() {
        let wrists = [
            (0, 0, 10.0, 0.0),
            (0, 1, 30.0, 0.0),
            (1, 0, 100.0, 0.0),
            (1, 1, 120.0, 0.0),
        ];
        let hands = [(98.0, 0.0), (12.0, 0.0), (11.0, 0.0), (60.0, 0.0)];
        let got = nearest(&wrists, &hands, &[20.0, 20.0]);
        assert_eq!(got, [Some((1, 0)), Some((0, 1)), Some((0, 0)), None]);
    }
}
