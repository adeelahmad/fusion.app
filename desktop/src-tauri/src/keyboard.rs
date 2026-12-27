//! Fusion's keyboard for the Mac (ADR-138): an input method (`desktop/keyboard`), which macOS runs as an app of its
//! own from `~/Library/Input Methods`. Fusion.app carries it (`Contents/Library/Fusion Keyboard.app`), copies it
//! there when you choose Set Up Keyboard… in the menu bar, and keeps that copy up to date ([`update`]).

#[cfg(target_os = "macos")]
pub use mac::{set_up, update};

#[cfg(target_os = "macos")]
mod mac {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const APP: &str = "Fusion Keyboard.app";
    const PROGRAM: &str = "Contents/MacOS/fusion-keyboard";

    /// The one inside this app.
    fn carried() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let app = exe.parent()?.parent()?.join("Library").join(APP);
        app.join(PROGRAM).is_file().then_some(app)
    }

    /// The one macOS runs.
    fn installed() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/Input Methods").join(APP))
    }

    fn same(a: &Path, b: &Path) -> bool {
        let read = |p: &Path| std::fs::read(p.join(PROGRAM)).ok();
        read(a).is_some_and(|x| read(b).is_some_and(|y| x == y))
    }

    fn copy(from: &Path, to: &Path) -> Result<(), String> {
        let fail = |e: &dyn std::fmt::Display| format!("The keyboard couldn't be put in ~/Library/Input Methods: {e}");
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir).map_err(|e| fail(&e))?;
        }
        let part = to.with_extension("part");
        for old in [&part, &to.to_path_buf()] {
            if old.is_dir() {
                std::fs::remove_dir_all(old).map_err(|e| fail(&e))?;
            }
        }
        let out = Command::new("/usr/bin/ditto").arg(from).arg(&part).output().map_err(|e| fail(&e))?;
        if !out.status.success() {
            return Err(fail(&String::from_utf8_lossy(&out.stderr).trim()));
        }
        std::fs::rename(&part, to).map_err(|e| fail(&e))?;
        // the one running is the old one: macOS starts the new one at the next key
        let _ = Command::new("/usr/bin/pkill").args(["-x", "fusion-keyboard"]).status();
        Ok(())
    }

    /// Put the keyboard where macOS looks for it and open the settings where it's added.
    pub fn set_up() -> Result<String, String> {
        let from = carried().ok_or("This Fusion.app was built without the keyboard. Build it with `make desktop`.")?;
        let to = installed().ok_or("Your home folder isn't known, so the keyboard can't be set up.")?;
        if !same(&from, &to) {
            copy(&from, &to)?;
        }
        let out = Command::new(to.join(PROGRAM)).arg("--register").output().map_err(|e| format!("The keyboard didn't start: {e}"))?;
        if !out.status.success() {
            return Err(format!("macOS didn't take the keyboard: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        if String::from_utf8_lossy(&out.stdout).trim() == "on" {
            return Ok("The keyboard is ready: choose Fusion Keyboard in the input menu, in the menu bar.".into());
        }
        let _ = Command::new("/usr/bin/open").arg("x-apple.systempreferences:com.apple.Keyboard-Settings.extension").status();
        Ok("Under Text Input, choose Edit, then +, then English, and add Fusion Keyboard. If it isn't listed, log out and in once.".into())
    }

    /// A newer keyboard in this app takes the place of the one set up before.
    pub fn update() {
        std::thread::spawn(|| {
            if let (Some(from), Some(to)) = (carried(), installed()) {
                if to.is_dir() && !same(&from, &to) {
                    match copy(&from, &to) {
                        Ok(()) => log::info!("the keyboard is up to date"),
                        Err(e) => log::warn!("{e}"),
                    }
                }
            }
        });
    }
}

#[cfg(not(target_os = "macos"))]
pub fn set_up() -> Result<String, String> {
    Err("The keyboard is for the Mac.".into())
}

#[cfg(not(target_os = "macos"))]
pub fn update() {}
