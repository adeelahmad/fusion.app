//! What a computer has to offer for steps to be done on it: look, do, and say what's at a point. [`crate::mac`] is a
//! real one; [`fake`] is an invented one for tests and for measuring models.

use crate::screen::{Screen, Target};
use crate::step::Step;

pub mod fake;

/// Where a password would go, as the computer itself says it (not the page's words or title).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    /// The app's bundle identifier.
    pub app: String,
    /// In a browser: the whole address of the page, or of the frame in it, that holds the field.
    pub site: String,
}

/// What's at a point of the screen.
#[derive(Debug, Clone, PartialEq)]
pub struct At {
    pub on: Target,
    /// A password field: nothing typed there may be kept.
    pub secret: bool,
}

pub trait Desk {
    /// The screen now.
    fn look(&mut self) -> Result<Screen, String>;
    /// Do a step. It waits until the screen has settled. The error says what to do about it.
    fn act(&mut self, step: &Step) -> Result<(), String>;
    /// Type a password into `on`, and nowhere else: if the keys don't go there, nothing is typed. `text` isn't kept.
    fn type_secret(&mut self, on: &Target, text: &str) -> Result<(), String>;
    /// What's at a point, named as [`Screen::target_of`] names it.
    fn target_at(&mut self, x: f64, y: f64) -> Result<Option<At>, String> {
        let s = self.look()?;
        // the smallest thing around the point is the one that was meant
        let i = (0..s.elements.len())
            .filter(|i| {
                let [l, t, w, h] = s.elements[*i].frame;
                x >= l && y >= t && x < l + w && y < t + h
            })
            .min_by(|a, b| {
                let area = |i: &usize| s.elements[*i].frame[2] * s.elements[*i].frame[3];
                area(a).total_cmp(&area(b))
            });
        Ok(i.and_then(|i| {
            s.target_of(i).map(|on| At {
                on,
                secret: s.elements[i].secret,
            })
        }))
    }
    /// What the keys go to now, and what it holds (nothing for a password field).
    fn focused(&mut self) -> Result<Option<(At, String)>, String> {
        let s = self.look()?;
        let i = s.elements.iter().position(|e| e.focused);
        Ok(i.and_then(|i| {
            let e = &s.elements[i];
            let held = if e.secret {
                String::new()
            } else {
                e.value.clone()
            };
            s.target_of(i).map(|on| {
                (
                    At {
                        on,
                        secret: e.secret,
                    },
                    held,
                )
            })
        }))
    }
    /// Where a password typed into `on` would go, as the computer says it: for a page, the address of the part of it
    /// that holds the field. Nothing in `site` when that isn't known.
    fn place(&mut self, on: &Target) -> Place;
    /// The apps there are to open.
    fn apps(&mut self) -> Vec<String>;
}
