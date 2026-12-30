//! What reports presses and keys while a task is recorded: the computer itself, or, in tests, someone invented who
//! uses an invented computer.

use std::sync::mpsc::Sender;

use fusion_pilot::Desk;

use crate::listen::Came;
#[cfg(any(target_os = "macos", test))]
use crate::listen::Raw;

pub mod invented;
#[cfg(target_os = "macos")]
mod mac;

/// Something listening. It stops, and lets go of its end of the channel, when it's told to or dropped.
pub trait Ears: Send {
    fn stop(&mut self);
}

/// What the person is told where recording can't work.
pub const NEEDS_A_MAC: &str = "Recording a task works on a Mac for now: other systems don't tell Fusion what's on the screen yet.";

/// Starts listening to this computer.
#[cfg(target_os = "macos")]
pub fn listen(to: Sender<Came>) -> Result<Box<dyn Ears>, String> {
    mac::listen(to).map(|e| Box::new(e) as Box<dyn Ears>)
}

/// Starts listening to this computer.
#[cfg(not(target_os = "macos"))]
pub fn listen(to: Sender<Came>) -> Result<Box<dyn Ears>, String> {
    drop(to);
    Err(NEEDS_A_MAC.into())
}

/// A Mac's key, by its code, what it wrote, and whether cmd, ctrl, alt and shift were held.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn key(code: i64, wrote: &str, [cmd, ctrl, alt, shift]: [bool; 4]) -> Option<Raw> {
    let named = match code {
        36 | 76 => "return",
        48 => "tab",
        51 => "delete",
        53 => "escape",
        115 => "home",
        116 => "pageup",
        117 => "forwarddelete",
        119 => "end",
        121 => "pagedown",
        123 => "left",
        124 => "right",
        125 => "down",
        126 => "up",
        _ => "",
    };
    let name = if named.is_empty() {
        if !cmd && !ctrl {
            // (the keys that write nothing come as characters of a private range)
            let w: String = wrote
                .chars()
                .filter(|c| !c.is_control() && !('\u{f700}'..='\u{f8ff}').contains(c))
                .collect();
            return (!w.is_empty()).then_some(Raw::Wrote(w));
        }
        let c = wrote.chars().next()?;
        // (ctrl+a is written as the control character 1)
        match c {
            ' ' => "space".to_string(),
            '\u{1}'..='\u{1a}' => char::from(c as u8 + b'a' - 1).to_string(),
            c if c.is_control() || ('\u{f700}'..='\u{f8ff}').contains(&c) => return None,
            c => c.to_lowercase().to_string(),
        }
    } else {
        named.to_string()
    };
    let mut out: Vec<&str> = [(cmd, "cmd"), (ctrl, "ctrl"), (alt, "alt"), (shift, "shift")]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, n)| *n)
        .collect();
    out.push(&name);
    Some(Raw::Pressed(out.join("+")))
}

/// A desk used from more than one place: the listener reads it while the invented person uses it.
#[derive(Clone)]
pub struct Shared(pub std::sync::Arc<std::sync::Mutex<fusion_pilot::desk::fake::Fake>>);

impl Shared {
    pub fn with<T>(&self, f: impl FnOnce(&mut fusion_pilot::desk::fake::Fake) -> T) -> T {
        f(&mut self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner))
    }
}

impl Desk for Shared {
    fn look(&mut self) -> Result<fusion_pilot::Screen, String> {
        self.with(|f| f.look())
    }
    fn act(&mut self, step: &fusion_pilot::Step) -> Result<(), String> {
        self.with(|f| f.act(step))
    }
    fn type_secret(&mut self, on: &fusion_pilot::Target, text: &str) -> Result<(), String> {
        self.with(|f| f.type_secret(on, text))
    }
    fn place(&mut self, on: &fusion_pilot::Target) -> fusion_pilot::desk::Place {
        self.with(|f| f.place(on))
    }
    fn apps(&mut self) -> Vec<String> {
        self.with(|f| f.apps())
    }
}
