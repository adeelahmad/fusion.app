//! Fusion uses the apps on a Mac when told to in plain words (ADR-218), after the owner's own MacPilot: the screen is
//! read as text through Accessibility, a small model on this computer writes one step at a time, and rules in code
//! ask before anything is sent, bought or deleted. No large model, and no picture of the screen, is needed.

mod care;
pub mod desk;
pub mod eyes;
pub mod guard;
mod look;
#[cfg(target_os = "macos")]
pub mod mac;
pub mod run;
pub mod screen;
pub mod step;
pub mod tasks;
mod turn;

pub use desk::{At, Desk};
pub use eyes::{Eyes, use_eyes};
pub use screen::{Element, Role, Screen, Target};
pub use step::{Said, Step, Way};
pub use turn::{Turn, stop, taken, turn};

/// Set (to anything) in tests that run the whole app: steps are done on one invented Mac everyone shares.
pub const INVENTED: &str = "FUSION_INVENTED_DESKTOP";

/// This computer, to do steps on. The error says what's missing.
pub fn here() -> Result<Box<dyn Desk>, String> {
    if std::env::var_os(INVENTED).is_some() {
        return Ok(Box::new(desk::fake::Shared));
    }
    #[cfg(target_os = "macos")]
    return Ok(Box::new(mac::Mac::here()?));
    #[cfg(not(target_os = "macos"))]
    Err("Using apps works on a Mac only.".into())
}

#[cfg(test)]
mod tests;
