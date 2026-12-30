//! Someone invented doing a task on an invented computer: for tests, and for trying the whole app where there's no
//! Mac. What they do is reported the way a Mac reports it, as points and keys.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::Duration;

use fusion_pilot::step::Side;
use fusion_pilot::{Desk, Screen, Step, Target, Way};

use super::Ears;
use crate::listen::{Came, Raw};

pub struct Invented {
    stop: Arc<AtomicBool>,
}

impl Ears for Invented {
    fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for Invented {
    fn drop(&mut self) {
        self.stop();
    }
}

fn middle(s: &Screen, on: &Target) -> Option<(f64, f64)> {
    let [x, y, w, h] = s.elements[s.find(on)?].frame;
    Some((x + w / 2.0, y + h / 2.0))
}

/// Does `steps` on `desk`, reporting them to `to`, with a pause of `each` after every one.
pub fn person(
    mut desk: impl Desk + Send + 'static,
    steps: Vec<Step>,
    each: Duration,
    to: Sender<Came>,
) -> Invented {
    let stop = Arc::new(AtomicBool::new(false));
    let told = stop.clone();
    std::thread::spawn(move || {
        for s in steps {
            if told.load(Ordering::Relaxed) {
                return;
            }
            perform(&mut desk, &s, &to);
            std::thread::sleep(each);
        }
        // (listening goes on until it's stopped, as on a real one)
        while !told.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(to);
    });
    Invented { stop }
}

/// Long enough for what was reported to be looked at before the screen changes, as a hand is slower than a computer.
const HAND: Duration = Duration::from_millis(8);

fn perform(desk: &mut dyn Desk, s: &Step, to: &Sender<Came>) {
    let say = |raw| {
        let _ = to.send(Came::now(raw));
        std::thread::sleep(HAND);
    };
    let press = |desk: &mut dyn Desk, on: &Target, right: bool, times: u8| {
        let Some((x, y)) = desk.look().ok().and_then(|s| middle(&s, on)) else {
            return;
        };
        for t in 1..=times {
            say(Raw::Down {
                x,
                y,
                right,
                times: t,
            });
        }
    };
    match s {
        Step::Press { on, button, times } => press(desk, on, *button == Side::Right, *times),
        Step::Type {
            on, text, secret, ..
        } => {
            if let Some(on) = on {
                press(desk, on, false, 1);
                let _ = desk.act(&Step::press(on.clone()));
            }
            // a letter at a time, so that what's in the field grows as it's typed
            let mut so_far = String::new();
            for c in text.chars() {
                so_far.push(c);
                say(match c {
                    _ if *secret => Raw::Private,
                    '\n' => Raw::Pressed("return".into()),
                    c => Raw::Wrote(c.to_string()),
                });
                if c != '\n' {
                    let _ = desk.act(&Step::Type {
                        on: on.clone(),
                        text: so_far.clone(),
                        secret: false,
                        from: None,
                    });
                }
            }
            return;
        }
        Step::Keys { keys } => say(Raw::Pressed(keys.clone())),
        Step::Scroll { way, .. } => say(Raw::Scroll {
            up: *way == Way::Up,
        }),
        // (from the Dock or Spotlight: what's seen is that it came to the front)
        Step::Open { .. } | Step::Menu { .. } => {}
        Step::Wait { seconds } => std::thread::sleep(Duration::from_secs_f64(seconds.min(5.0))),
    }
    let _ = desk.act(s);
}
