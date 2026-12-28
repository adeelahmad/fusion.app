//! "Send to Fusion" in the right-click menus of Windows and Linux (ADR-152): `fusion menus [on|off]`, the switch in
//! Settings, and turned on once by an installed Fusion. Each entry runs `fusion send` or `fusion known` (`sending.rs`),
//! so it works while Fusion is closed. On a Mac the entries belong to Fusion.app itself (a service, a Share and a
//! Finder extension), and System Settings turns them on and off.
//!
//! Only files under your own account are written: the registry's `HKEY_CURRENT_USER`, and `~/.local/share`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fusion_config::Env;
use serde_json::{Value, json};

/// Whether they're on, and the program they run: in Fusion's top home.
const FILE: &str = "right-click.json";

/// The entries, in the menu's order: an id, its words, and what it runs before the files.
const ENTRIES: [(&str, &str, &[&str]); 3] = [
    (
        "send",
        "Send to Fusion",
        &["send", "--by", "menu", "--tell"],
    ),
    (
        "note",
        "Send to Fusion with a note",
        &["send", "--by", "menu", "--tell", "--ask"],
    ),
    (
        "show",
        "Show in Fusion",
        &["known", "--by", "menu", "--tell", "--open"],
    ),
];

const USAGE: &str = "usage: fusion menus [on|off]

\"Send to Fusion\", \"Send to Fusion with a note\" and \"Show in Fusion\" when you right-click a file or folder. Without a
word: whether they're on, and in which file managers.";

fn file() -> PathBuf {
    PathBuf::from(fusion_config::brand::root_home(&Env::process()).to_string()).join(FILE)
}

fn kept() -> Value {
    std::fs::read(file())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null)
}

fn program() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| format!("Fusion's own program: {e}"))
}

/// Whether this Fusion was installed: not one just built in a checkout, and not one given a home of its own (a test's).
fn installed(own_home: bool, exe: &Path) -> bool {
    !own_home && !exe.components().any(|c| c.as_os_str() == "target")
}

/// With the server: on the first time, and again when the program has moved.
pub fn start(env: &Env) {
    if cfg!(target_os = "macos") {
        return;
    }
    let Ok(exe) = program() else { return };
    let kept = kept();
    let as_it_was = kept["program"].as_str() == Some(&*exe.to_string_lossy());
    let off = kept["on"] == false;
    let own_home = ["FUSION_HOME", "PYTTS_HOME"]
        .iter()
        .any(|k| env.non_empty(k).is_some());
    if off || (as_it_was && kept["on"] == true) || !installed(own_home, &exe) {
        return;
    }
    if let Err(e) = turn(true) {
        fusion_reads::logs::warning(&format!("the right-click menu: {e}"));
    }
}

/// On or off.
pub fn turn(on: bool) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        return Err(
            "On a Mac, System Settings turns these on and off: search it for Extensions.".into(),
        );
    }
    let exe = program()?;
    if on {
        system::put(&exe)?;
    } else {
        system::take_away()?;
    }
    let to = file();
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    std::fs::write(&to, json!({"on": on, "program": exe}).to_string())
        .map_err(|e| format!("{}: {e}", to.display()))
}

/// For Settings: whether they're on, and where they show.
pub fn view() -> Value {
    json!({
        "on": kept()["on"] == true,
        "system": std::env::consts::OS,
        "places": system::places(),
    })
}

/// `fusion menus …`
pub fn command(words: &[String]) -> ExitCode {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let done = match words.as_slice() {
        [] | ["on"] | ["off"] => match words.first() {
            Some(w) => turn(*w == "on"),
            None => Ok(()),
        },
        ["-h" | "--help" | "help"] => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if let Err(e) = done {
        eprintln!("fusion menus: {e}");
        return ExitCode::FAILURE;
    }
    if cfg!(target_os = "macos") {
        println!(
            "Fusion.app adds these itself. System Settings turns them on and off: search it for Extensions."
        );
        return ExitCode::SUCCESS;
    }
    let v = view();
    let places: Vec<&str> = v["places"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    println!(
        "The right-click menu is {}.",
        if v["on"] == true { "on" } else { "off" }
    );
    if v["on"] == true && !places.is_empty() {
        println!("It shows in: {}.", places.join(", "));
    }
    let n = crate::sending::waiting();
    if n > 0 {
        println!("{n} sent, waiting for Fusion to open.");
    }
    ExitCode::SUCCESS
}

#[cfg(windows)]
mod system {
    //! Entries under `HKEY_CURRENT_USER\Software\Classes`, for files and for folders. Windows 11 lists them under "Show
    //! more options": its short menu only takes apps from a signed package.

    use super::ENTRIES;
    use std::path::Path;
    use std::process::{Command, Stdio};

    const CLASSES: [&str; 2] = [
        r"HKCU\Software\Classes\*\shell",
        r"HKCU\Software\Classes\Directory\shell",
    ];

    fn reg(args: &[&str]) -> Result<(), String> {
        let out = Command::new("reg")
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("Windows' registry: {e}"))?;
        if out.status.success() {
            return Ok(());
        }
        Err(format!(
            "Windows' registry: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }

    pub fn put(exe: &Path) -> Result<(), String> {
        let exe = exe.to_string_lossy();
        for class in CLASSES {
            for (id, name, args) in ENTRIES {
                if id == "show" && class.contains("Directory") {
                    continue;
                }
                let key = format!(r"{class}\Fusion.{id}");
                // (conhost --headless: no black window for the moment it takes)
                let run = format!(
                    r#""%SystemRoot%\System32\conhost.exe" --headless "{exe}" {} -- "%1""#,
                    args.join(" ")
                );
                reg(&["add", &key, "/ve", "/d", name, "/f"])?;
                reg(&["add", &key, "/v", "Icon", "/d", &format!("\"{exe}\""), "/f"])?;
                reg(&[
                    "add",
                    &format!(r"{key}\command"),
                    "/ve",
                    "/t",
                    "REG_EXPAND_SZ",
                    "/d",
                    &run,
                    "/f",
                ])?;
            }
        }
        Ok(())
    }

    pub fn take_away() -> Result<(), String> {
        for class in CLASSES {
            for (id, _, _) in ENTRIES {
                // (one that isn't there is as good as gone)
                let _ = reg(&["delete", &format!(r"{class}\Fusion.{id}"), "/f"]);
            }
        }
        Ok(())
    }

    pub fn places() -> Vec<&'static str> {
        vec!["File Explorer"]
    }
}

#[cfg(not(windows))]
mod system {
    //! Each file manager's own way, for the ones that are here, and "Open with" for all of them.

    use super::ENTRIES;
    use std::path::{Path, PathBuf};

    /// `$XDG_DATA_HOME`, else `~/.local/share`.
    fn data() -> Result<PathBuf, String> {
        if let Some(d) = std::env::var_os("XDG_DATA_HOME").filter(|d| Path::new(d).is_absolute()) {
            return Ok(PathBuf::from(d));
        }
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join(".local/share"))
            .ok_or_else(|| "There's no home folder to write the menu in.".into())
    }

    fn config() -> Option<PathBuf> {
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|d| Path::new(d).is_absolute())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    }

    fn here(program: &str) -> bool {
        std::env::var_os("PATH")
            .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()))
    }

    pub fn places() -> Vec<&'static str> {
        [
            ("nautilus", "Files"),
            ("dolphin", "Dolphin"),
            ("nemo", "Nemo"),
            ("caja", "Caja"),
            ("thunar", "Thunar"),
        ]
        .into_iter()
        .filter(|(p, _)| here(p))
        .map(|(_, n)| n)
        .collect()
    }

    /// A program in a `.desktop` file's `Exec` line: quoted, with its own signs taken literally.
    pub(super) fn exec(exe: &Path, args: &[&str], files: &str) -> String {
        let mut quoted = String::new();
        for c in exe.to_string_lossy().chars() {
            match c {
                '"' | '`' | '$' => quoted.extend(['\\', '\\', c]),
                '\\' => quoted.push_str("\\\\\\\\"),
                '%' => quoted.push_str("%%"),
                c => quoted.push(c),
            }
        }
        format!("\"{quoted}\" {} -- {files}", args.join(" "))
    }

    /// A small shell program, for the file managers whose scripts these are.
    pub(super) fn script(exe: &Path, args: &[&str]) -> String {
        let exe = exe.to_string_lossy().replace('\'', r"'\''");
        format!(
            "#!/bin/sh\n# Written by Fusion (fusion menus off takes it away).\nexec '{exe}' {} -- \"$@\"\n",
            args.join(" ")
        )
    }

    /// Every file there may be, with what's in it, and whether its file manager is here.
    fn all(exe: &Path) -> Result<Vec<(PathBuf, String, bool)>, String> {
        let data = data()?;
        let mut out = Vec::new();
        let mut services = format!(
            "[Desktop Entry]\nType=Service\nMimeType=application/octet-stream;inode/directory;all/allfiles;\n\
             X-KDE-ServiceTypes=KonqPopupMenu/Plugin\nX-KDE-Priority=TopLevel\nActions={}\n",
            ENTRIES.map(|(id, _, _)| id).join(";")
        );
        for (id, name, args) in ENTRIES {
            let sh = script(exe, args);
            out.push((
                data.join("nautilus/scripts").join(name),
                sh.clone(),
                here("nautilus"),
            ));
            if let Some(c) = config() {
                out.push((c.join("caja/scripts").join(name), sh, here("caja")));
            }
            out.push((
                data.join(format!("nemo/actions/fusion-{id}.nemo_action")),
                format!(
                    "[Nemo Action]\nName={name}\nExec={}\nIcon-Name=document-send\nSelection={}\nExtensions={}\nQuote=double\n",
                    exec(exe, args, "%F"),
                    if id == "show" { "s" } else { "notnone" },
                    if id == "show" { "nodirs;" } else { "any;" }
                ),
                here("nemo"),
            ));
            services.push_str(&format!(
                "\n[Desktop Action {id}]\nName={name}\nIcon=document-send\nExec={}\n",
                exec(exe, args, "%F")
            ));
        }
        out.push((
            data.join("kio/servicemenus/fusion.desktop"),
            services,
            here("dolphin"),
        ));
        let app = |hidden: bool| {
            format!(
                "[Desktop Entry]\nType=Application\nName=Send to Fusion\nComment=Puts a copy in Fusion\nIcon=document-send\n\
                 Exec={}\nTerminal=false\nNoDisplay={hidden}\n\
                 MimeType=application/pdf;text/plain;text/html;text/markdown;image/jpeg;image/png;image/heic;image/webp;\
                 audio/mpeg;audio/mp4;audio/x-wav;audio/flac;audio/ogg;video/mp4;video/quicktime;video/x-matroska;\
                 message/rfc822;application/epub+zip;\
                 application/vnd.openxmlformats-officedocument.wordprocessingml.document;inode/directory;\n",
                exec(exe, ENTRIES[0].2, "%F")
            )
        };
        out.push((
            data.join("Thunar/sendto/fusion.desktop"),
            app(false),
            here("thunar"),
        ));
        out.push((
            data.join("applications/fusion-send.desktop"),
            app(true),
            true,
        ));
        Ok(out)
    }

    pub fn put(exe: &Path) -> Result<(), String> {
        for (path, text, wanted) in all(exe)? {
            if !wanted {
                continue;
            }
            let failed = |e: std::io::Error| format!("{}: {e}", path.display());
            if let Some(d) = path.parent() {
                std::fs::create_dir_all(d).map_err(failed)?;
            }
            std::fs::write(&path, text).map_err(failed)?;
            #[cfg(unix)]
            {
                // (scripts have to be, and Dolphin asks it of its menus)
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                    .map_err(failed)?;
            }
        }
        Ok(())
    }

    pub fn take_away() -> Result<(), String> {
        for (path, _, _) in all(Path::new("fusion"))? {
            // only the ones Fusion wrote
            let ours = std::fs::read_to_string(&path).is_ok_and(|t| t.contains("--by menu"));
            if ours {
                std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_installed_fusion_writes_menus_by_itself() {
        let bin = Path::new("/home/me/.local/share/fusion/fusion");
        assert!(installed(false, bin));
        assert!(!installed(true, bin));
        assert!(!installed(
            false,
            Path::new("/src/rust/app/target/release/fusion")
        ));
    }

    #[cfg(not(windows))]
    #[test]
    fn a_program_in_an_odd_folder_is_quoted() {
        let exe = Path::new("/home/me/it's 100% \"$mine\"/fusion");
        assert_eq!(
            system::exec(exe, &["send"], "%F"),
            r#""/home/me/it's 100%% \\"\\$mine\\"/fusion" send -- %F"#
        );
        assert!(
            system::script(exe, &["send"])
                .contains(r#"exec '/home/me/it'\''s 100% "$mine"/fusion' send -- "$@""#)
        );
    }
}
