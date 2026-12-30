//! What an app doesn't name. First the words beside a thing name it, by rules; then, where Fusion gives this crate
//! eyes, the words on its picture, and last what its picture shows. On a computer without them the rules still work.

use std::sync::Mutex;

use crate::screen::{Element, Frame, Role, Screen};

/// Eyes on the screen. Each is given a place on the screen, in points.
pub trait Eyes: Send {
    /// The words that can be read there, and where each line is.
    fn words(&mut self, at: Frame) -> Result<Vec<(String, Frame)>, String>;
    /// What the button there shows, in a word or two ("magnifying glass"), when it's sure enough.
    fn icon(&mut self, app: &str, at: Frame) -> Option<String>;
}

static EYES: Mutex<Option<Box<dyn Eyes>>> = Mutex::new(None);

/// The eyes to use from now on (None: names from the apps and the words beside things only).
pub fn use_eyes(eyes: Option<Box<dyn Eyes>>) {
    *EYES.lock().unwrap_or_else(|e| e.into_inner()) = eyes;
}

/// Whether there are eyes already.
pub fn has_eyes() -> bool {
    EYES.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// The most pictures looked at for one screen: a small model takes a moment for each.
const MOST_ICONS: usize = 12;

/// Name what has no name.
#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "only a real Mac's desk asks")
)]
pub(crate) fn fill(s: &mut Screen) {
    beside(&mut s.elements);
    let mut eyes = EYES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(eyes) = eyes.as_mut() {
        with(s, eyes.as_mut());
    }
}

fn nameless(e: &Element) -> bool {
    e.name.is_empty() && e.role.acts() && !matches!(e.role, Role::Row | Role::MenuItem) && !e.secret
}

/// How much two lines share of their height, 0 to 1.
fn level(a: &Frame, b: &Frame) -> f64 {
    let shared = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
    shared / a[3].min(b[3]).max(1.0)
}

/// A label stands left of a field, a switch or a choice (or right above it), and right of a checkbox or a radio.
pub fn beside(all: &mut [Element]) {
    let words: Vec<(String, Frame)> = all
        .iter()
        .filter(|e| e.role == Role::Text && e.frame[2] > 0.0)
        .map(|e| (e.name.clone(), e.frame))
        .collect();
    for e in all.iter_mut() {
        if !(nameless(e) || e.secret && e.name.is_empty()) || e.frame[2] <= 0.0 {
            continue;
        }
        let f = e.frame;
        let left = |t: &Frame| {
            (level(t, &f) > 0.5 && t[0] + t[2] <= f[0] + 4.0).then(|| f[0] - t[0] - t[2])
        };
        let right = |t: &Frame| {
            (level(t, &f) > 0.5 && t[0] >= f[0] + f[2] - 4.0).then(|| t[0] - f[0] - f[2])
        };
        let above = |t: &Frame| {
            let gap = f[1] - t[1] - t[3];
            ((-2.0..24.0).contains(&gap) && t[0] < f[0] + f[2] && t[0] + t[2] > f[0]).then_some(gap)
        };
        let nearest = |far: &dyn Fn(&Frame) -> Option<f64>, most: f64| {
            words
                .iter()
                .filter_map(|(w, t)| far(t).filter(|d| *d < most).map(|d| (d, w)))
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, w)| w.trim_end_matches(':').to_string())
        };
        let found = match e.role {
            Role::Checkbox | Role::Radio => nearest(&right, 40.0).or_else(|| nearest(&left, 600.0)),
            Role::Switch | Role::Choice | Role::Slider => nearest(&left, 900.0),
            Role::Field => nearest(&left, 200.0).or_else(|| nearest(&above, 24.0)),
            _ => None,
        };
        if let Some(n) = found {
            e.name = n;
        }
    }
}

fn holds(out: &Frame, x: f64, y: f64) -> bool {
    x >= out[0] && y >= out[1] && x < out[0] + out[2] && y < out[1] + out[3]
}

/// Name with eyes: read the window once if something has no name or the app says next to nothing, then look at what
/// is still nameless.
pub fn with(s: &mut Screen, eyes: &mut dyn Eyes) {
    let without = s.elements.iter().filter(|e| nameless(e)).count();
    let acts = s.elements.iter().filter(|e| e.role.acts()).count();
    let around = s
        .elements
        .iter()
        .map(|e| e.frame)
        .filter(|f| f[2] > 0.0)
        .reduce(|a, b| {
            let (l, t) = (a[0].min(b[0]), a[1].min(b[1]));
            let (r, d) = (
                (a[0] + a[2]).max(b[0] + b[2]),
                (a[1] + a[3]).max(b[1] + b[3]),
            );
            [l, t, r - l, d - t]
        });
    let window = if s.frame[2] > 0.0 {
        Some(s.frame)
    } else {
        around
    };
    let Some(window) = window.filter(|_| without > 0 || acts < 3) else {
        return;
    };
    let read = eyes.words(window).unwrap_or_default();
    for e in s.elements.iter_mut().filter(|e| nameless(e)) {
        let on: Vec<&str> = read
            .iter()
            .filter(|(_, f)| holds(&e.frame, f[0] + f[2] / 2.0, f[1] + f[3] / 2.0))
            .map(|(w, _)| w.as_str())
            .collect();
        if !on.is_empty() {
            e.name = on.join(" ");
            e.read = true;
        }
    }
    // an app that names nothing: every line that can be read can be pressed where it is
    if acts < 3 {
        for (w, f) in &read {
            let (x, y) = (f[0] + f[2] / 2.0, f[1] + f[3] / 2.0);
            let known = s
                .elements
                .iter()
                .any(|e| !e.name.is_empty() && e.role != Role::Other && holds(&e.frame, x, y));
            // (what's in a password field is never read off its picture)
            let hidden = s.elements.iter().any(|e| e.secret && holds(&e.frame, x, y));
            if !known && !hidden {
                let mut e = Element::new(Role::Button, w);
                e.read = true;
                e.frame = *f;
                s.elements.push(e);
            }
        }
    }
    let app = s.id.clone();
    let mut left = MOST_ICONS;
    for e in s.elements.iter_mut().filter(|e| nameless(e)) {
        let small = e.frame[2] > 4.0 && e.frame[2] < 160.0 && e.frame[3] < 160.0;
        if !matches!(
            e.role,
            Role::Button | Role::Link | Role::Picture | Role::Choice | Role::Tab
        ) || !small
        {
            continue;
        }
        if left == 0 {
            break;
        }
        left -= 1;
        if let Some(n) = eyes.icon(&app, e.frame) {
            e.name = n;
            e.read = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(role: Role, name: &str, frame: Frame) -> Element {
        let mut e = Element::new(role, name);
        e.frame = frame;
        e
    }

    struct Read;
    impl Eyes for Read {
        fn words(&mut self, _: Frame) -> Result<Vec<(String, Frame)>, String> {
            Ok(vec![
                ("Export".into(), [105.0, 205.0, 50.0, 12.0]),
                ("hunter2".into(), [105.0, 305.0, 50.0, 12.0]),
            ])
        }
        fn icon(&mut self, _: &str, _: Frame) -> Option<String> {
            Some("gear".into())
        }
    }

    #[test]
    fn the_words_beside_a_thing_name_it() {
        let mut all = vec![
            at(Role::Text, "Bluetooth", [20.0, 10.0, 80.0, 16.0]),
            at(Role::Switch, "", [400.0, 8.0, 40.0, 20.0]),
            at(Role::Text, "Wi-Fi", [20.0, 50.0, 80.0, 16.0]),
            at(Role::Switch, "", [400.0, 48.0, 40.0, 20.0]),
            at(Role::Checkbox, "", [20.0, 90.0, 14.0, 14.0]),
            at(Role::Text, "Remember me", [38.0, 90.0, 90.0, 14.0]),
            at(Role::Text, "First name:", [20.0, 120.0, 90.0, 14.0]),
            at(Role::Field, "", [20.0, 138.0, 200.0, 22.0]),
            at(Role::Button, "", [300.0, 138.0, 20.0, 20.0]),
        ];
        beside(&mut all);
        let names: Vec<&str> = [1, 3, 4, 7, 8]
            .iter()
            .map(|i| all[*i].name.as_str())
            .collect();
        assert_eq!(
            names,
            ["Bluetooth", "Wi-Fi", "Remember me", "First name", ""]
        );
    }

    #[test]
    fn what_can_be_read_and_seen_names_the_rest() {
        let mut secret = at(Role::Field, "Password", [100.0, 300.0, 90.0, 22.0]);
        secret.secret = true;
        let mut s = Screen {
            elements: vec![
                at(Role::Button, "", [100.0, 200.0, 70.0, 22.0]),
                at(Role::Button, "", [200.0, 200.0, 22.0, 22.0]),
                secret,
            ],
            ..Screen::default()
        };
        with(&mut s, &mut Read);
        assert_eq!(s.elements[0].name, "Export");
        assert_eq!(s.elements[1].name, "gear");
        assert!(s.elements[0].read && s.elements[1].read);
        assert!(!s.elements.iter().any(|e| e.name.contains("hunter2")));
        assert_eq!(s.elements.len(), 3);
    }
}
