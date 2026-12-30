//! Listening between Record and Stop: presses and keys as the computer reports them, and what each was on.
//!
//! The computer says only "a press at this point" and "this key" ([`Raw`]); [`Listener`] asks the desk what that was
//! ([`fusion_pilot::Desk`]) and makes [`Heard`] of it. It keeps nothing of a password: the computer says when keys are
//! private, a password field is known by what it is, and where it can't be told where keys went, the words aren't
//! kept either and the person is asked for them.
//!
//! It also keeps the screen as it was before each of these: what an agent learns from.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use fusion_pilot::guard::is_fusion;
use fusion_pilot::step::Side;
use fusion_pilot::{Desk, Role, Screen, Target, Way};

use crate::heard::{Heard, Key};

/// What the computer reports.
#[derive(Debug, Clone, PartialEq)]
pub enum Raw {
    /// The mouse button went down, at a point of the screen. 2: the second press of a double-click.
    Down {
        x: f64,
        y: f64,
        right: bool,
        times: u8,
    },
    /// A key wrote this.
    Wrote(String),
    /// A key, or keys together, that did something (`return`, `cmd+s`).
    Pressed(String),
    /// A key while the computer keeps keys private (a password). Which one isn't said.
    Private,
    Scroll {
        up: bool,
    },
}

/// Something reported, and when.
#[derive(Debug, Clone, PartialEq)]
pub struct Came {
    pub raw: Raw,
    pub at: Instant,
}

impl Came {
    pub fn now(raw: Raw) -> Came {
        Came {
            raw,
            at: Instant::now(),
        }
    }
}

/// The most things kept of one recording. Past it, it's told that the recording is full.
pub const MOST: usize = 20_000;
/// How long the computer is quiet before the screen is looked at again.
const QUIET: Duration = Duration::from_millis(350);
/// And again, while nothing is pressed.
const AGAIN: Duration = Duration::from_secs(2);
/// How long the field the keys go to is taken to stay the same.
const SAME: Duration = Duration::from_secs(1);
/// A key handled this long after it was pressed may have gone elsewhere than where the keys go by then.
const LATE: Duration = Duration::from_millis(1200);
/// The Dock: pressing an app there is opening it, which is heard by itself.
const DOCK: &str = "com.apple.dock";

/// Where the keys go.
#[derive(Debug, Clone, PartialEq)]
enum Into {
    /// Nobody could say.
    Unknown,
    Secret(Target),
    Field(Target),
}

pub struct Listener {
    pub heard: Vec<Heard>,
    /// The screen before what was heard at this place.
    pub screens: BTreeMap<usize, Arc<Screen>>,
    /// Fusion's own apps: nothing in them is part of the task.
    own: Vec<String>,
    /// What was on the screen when it was last looked at.
    last: Arc<Screen>,
    front: String,
    into: Option<(Into, Instant)>,
    /// The field being typed in, and what it held when last seen.
    held: Option<(Target, String)>,
    pub full: bool,
}

impl Listener {
    pub fn new(own: &[&str]) -> Listener {
        Listener {
            heard: Vec::new(),
            screens: BTreeMap::new(),
            own: own.iter().map(|s| (*s).to_string()).collect(),
            last: Arc::default(),
            front: String::new(),
            into: None,
            held: None,
            full: false,
        }
    }

    fn note(&mut self, h: Heard) {
        if self.heard.len() >= MOST {
            self.full = true;
            return;
        }
        // (typing on goes with the first of it, so a screen isn't kept for each letter)
        let going_on = matches!(
            (&h, self.heard.last()),
            (Heard::Key { key: Key::Wrote(_) | Key::Secret, into: a }, Some(Heard::Key { into: b, .. })) if a == b
        );
        if !going_on && !matches!(h, Heard::Holds { .. } | Heard::Front { .. }) {
            self.screens.insert(self.heard.len(), self.last.clone());
        }
        self.heard.push(h);
    }

    fn is_own(&self, id: &str) -> bool {
        self.own.iter().any(|o| o == id)
    }

    /// The screen looked at again. What can't be read is left as it was.
    pub fn look(&mut self, desk: &mut dyn Desk) {
        let Ok(s) = desk.look() else { return };
        if let Some((on, value)) = &mut self.held
            && let Some(i) = s.find(on)
            && !s.elements[i].secret
        {
            value.clone_from(&s.elements[i].value);
        }
        // (its pages in a browser are Fusion too)
        let own = self.is_own(&s.id) || is_fusion(&s);
        let id = self.own.first().filter(|_| own).unwrap_or(&s.id).clone();
        self.came_to(&id, &s.app);
        // (what's in Fusion's own window isn't kept)
        self.last = if own { Arc::default() } else { Arc::new(s) };
    }

    /// The screen kept with what's done to `on` has it: someone quick is ahead of the last look.
    fn see(&mut self, desk: &mut dyn Desk, on: &Target) {
        if self.last.find(on).is_none()
            && let Ok(s) = desk.look()
            && s.find(on).is_some()
            && !is_fusion(&s)
        {
            self.last = Arc::new(s);
        }
    }

    fn came_to(&mut self, id: &str, name: &str) {
        if id.is_empty() || id == self.front {
            return;
        }
        self.leave();
        self.into = None;
        self.front = id.to_string();
        self.note(Heard::Front {
            id: id.to_string(),
            name: name.to_string(),
        });
    }

    /// The field typed in is left: what it holds is what was meant.
    fn leave(&mut self) {
        if let Some((on, value)) = self.held.take() {
            self.note(Heard::Holds { on, value });
        }
    }

    pub fn take(&mut self, desk: &mut dyn Desk, came: &Came) {
        match &came.raw {
            Raw::Down { x, y, right, times } => self.press(desk, (*x, *y), *right, *times),
            Raw::Scroll { up } => {
                if !self.is_own(&self.front) {
                    let way = if *up { Way::Up } else { Way::Down };
                    self.note(Heard::Scroll { way });
                }
            }
            Raw::Private => {
                // (it's a password whatever the desk says, so it's only asked where)
                let into = match self.goes_into(desk) {
                    Into::Secret(t) | Into::Field(t) => Some(t),
                    Into::Unknown => None,
                };
                self.key(Key::Secret, into);
            }
            Raw::Wrote(w) => {
                let late = came.at.elapsed() > LATE && self.into.is_none();
                match self.goes_into(desk) {
                    Into::Field(on) => {
                        // (too late to be sure: what the field holds when it's left says it)
                        let w = if late { String::new() } else { w.clone() };
                        if self.held.as_ref().is_none_or(|(h, _)| *h != on) {
                            self.held = Some((on.clone(), String::new()));
                        }
                        self.key(Key::Wrote(w), Some(on));
                    }
                    Into::Secret(on) => self.key(Key::Secret, Some(on)),
                    Into::Unknown => self.key(Key::Secret, None),
                }
            }
            Raw::Pressed(k) => {
                let into = match self.goes_into(desk) {
                    Into::Field(t) | Into::Secret(t) => Some(t),
                    Into::Unknown => None,
                };
                self.key(Key::Pressed(k.clone()), into);
                // (it may have moved to another field, sent it, or closed it)
                self.into = None;
            }
        }
    }

    fn key(&mut self, key: Key, into: Option<Target>) {
        if !self.is_own(&self.front) {
            self.note(Heard::Key { key, into });
        }
    }

    /// Where the keys go now. Another field than before: that one was left.
    fn goes_into(&mut self, desk: &mut dyn Desk) -> Into {
        if let Some((into, at)) = &self.into
            && at.elapsed() < SAME
        {
            return into.clone();
        }
        let into = match desk.focused() {
            Ok(Some((at, _))) if at.secret || hidden(&at.on) => Into::Secret(at.on),
            Ok(Some((at, value))) => {
                if let Some((on, held)) = &mut self.held
                    && *on == at.on
                {
                    *held = value;
                }
                Into::Field(at.on)
            }
            _ => Into::Unknown,
        };
        let on = match &into {
            Into::Field(t) | Into::Secret(t) => Some(t),
            Into::Unknown => None,
        };
        let moved = self.held.as_ref().is_some_and(|(h, _)| Some(h) != on);
        if moved || on.is_some_and(|t| t.app != self.front) {
            // (one more look says what the field left behind holds, and which app this is)
            self.look(desk);
            if moved {
                self.leave();
            }
        }
        if let Into::Field(t) = &into
            && !self.is_own(&self.front)
        {
            self.see(desk, &t.clone());
        }
        self.into = Some((into.clone(), Instant::now()));
        into
    }

    fn press(&mut self, desk: &mut dyn Desk, (x, y): (f64, f64), right: bool, times: u8) {
        // asked at once: the press itself is about to change the screen
        let at = desk.target_at(x, y).ok().flatten();
        self.into = None;
        let Some(at) = at else {
            self.leave();
            return;
        };
        if at.on.app == DOCK {
            self.leave();
            return;
        }
        if self.is_own(&self.front)
            && desk
                .look()
                .is_ok_and(|s| s.id == at.on.app && is_fusion(&s))
        {
            return;
        }
        if at.on.app != self.front {
            // another app's window: it comes to the front with this press
            let name = (at.on.app == self.last.id).then(|| self.last.app.clone());
            let name = name
                .or_else(|| {
                    let s = desk.look().ok().filter(|s| s.id == at.on.app)?;
                    let name = s.app.clone();
                    self.last = Arc::new(s);
                    Some(name)
                })
                .unwrap_or_else(|| at.on.app.rsplit('.').next().unwrap_or_default().to_string());
            self.came_to(&at.on.app, &name);
        }
        if self.held.as_ref().is_some_and(|(h, _)| *h != at.on) {
            self.leave();
        }
        if !self.is_own(&at.on.app) {
            self.see(desk, &at.on);
            self.note(Heard::Press {
                secret: at.secret || hidden(&at.on),
                on: at.on,
                button: if right { Side::Right } else { Side::Left },
                times: times.max(1),
            });
        }
    }

    /// Listens until the other end stops reporting. `each` is called after everything
    /// heard, and a few times a second when nothing is.
    pub fn listen(
        &mut self,
        desk: &mut dyn Desk,
        from: &Receiver<Came>,
        each: &mut dyn FnMut(&Listener),
    ) {
        self.look(desk);
        each(self);
        let mut quiet = true;
        let mut looked = Instant::now();
        loop {
            match from.recv_timeout(QUIET) {
                Ok(came) => {
                    quiet = false;
                    self.take(desk, &came);
                    each(self);
                }
                Err(RecvTimeoutError::Timeout) => {
                    // (once after things settle, then now and again: a window may open by itself)
                    if !quiet || looked.elapsed() > AGAIN {
                        self.look(desk);
                        looked = Instant::now();
                    }
                    quiet = true;
                    each(self);
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        self.look(desk);
        self.leave();
        each(self);
    }
}

/// A field that holds what only the person should see, by its name, though the app doesn't say so: a card's security
/// code, a code sent to their phone.
pub(crate) fn hidden(on: &Target) -> bool {
    on.role == Role::Field && fusion_pilot::screen::private(&on.name)
}
