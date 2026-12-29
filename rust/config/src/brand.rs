//! Fusion's names, in one place (ADR-026): the product, the program, the prefix of its environment
//! variables, its home's folder, the API's header and sign-in cookie and the ignore file. Each keeps
//! the name it had before (pytts), and the old names go on working, so a later rename is a change to
//! these constants plus a legacy entry.
//!
//! - [`home`]: where the home is. FUSION_HOME, else PYTTS_HOME; else `~/.config/fusion` when it's
//!   there; else `~/.config/pytts` when it's there (the home from before the rename, used where it
//!   is: nothing is moved or copied, so every recording keeps its path); else `~/.config/fusion`,
//!   made now (a new install). [`home_sh`] is the same rule in shell, for a machine set up over SSH.
//! - The environment: [`Env::process`] holds each FUSION_X as PYTTS_X too, last ([`twin`]), so every
//!   reader of PYTTS_X sees it and the settings' "the later variable wins" makes FUSION_X win;
//!   [`var`] is the same for the few reads straight from the process.
//! - [`invoked_as`]: the program's name as it was started (`fusion`, or `pytts` through the link the
//!   old name keeps), for the command line's help: run as `pytts` it reads as it always did.
//!
//! Crates that don't depend on this one carry their own copies of the names they use: the MCP
//! server (rust/mcp: its name `fusion`, its tunnel `fusion-mcp`, else `pytts-mcp`), the Telegram bot
//! (rust/telegram: the header), and the desktop app (desktop/desktop-core `pytts.rs`: the home and
//! the program, with a test that holds them to these).

use std::ffi::{OsStr, OsString};
use std::path::Path;

use crate::Env;
use crate::path::{PurePath, expanduser, is_dir};

/// The product.
pub const PRODUCT: &str = "Fusion";
/// The program (`fusion.exe` on Windows).
pub const BIN: &str = "fusion";
/// The program's names before: links to it keep them working (`make install`, the CI's artifact).
pub const LEGACY_BINS: &[&str] = &["pytts"];
/// The prefix of its environment variables: FUSION_HOME, FUSION_API_PORT, FUSION_<SETTING>...
pub const ENV: &str = "FUSION_";
pub const LEGACY_ENV: &[&str] = &["PYTTS_"];
/// Its home's folder in `~/.config`.
pub const HOME_DIR: &str = "fusion";
pub const LEGACY_HOME_DIRS: &[&str] = &["pytts"];
/// The header a change sent to the API carries (`X-Fusion: 1`): no cross-site forms.
pub const HEADER: &str = "X-Fusion";
pub const LEGACY_HEADERS: &[&str] = &["X-Pytts"];
/// The cookie the web app's sign-in sets. The app still sets the old one (ADR-026: R2 switches it).
pub const COOKIE: &str = "fusion_token";
pub const LEGACY_COOKIES: &[&str] = &["pytts_token"];
/// The file of patterns a watched folder leaves out (read beside the old one).
pub const IGNORE_FILE: &str = ".fusionignore";
pub const LEGACY_IGNORE_FILES: &[&str] = &[".pyttsignore"];
/// A backup's description of itself: the old name is still the one written (backups interchange
/// with older versions and the original); both are read.
pub const BACKUP_FILE: &str = "fusion-backup.json";
pub const LEGACY_BACKUP_FILES: &[&str] = &["pytts-backup.json"];

/// Every name of the variable `name` (without its prefix), the new one first: `HOME` gives
/// FUSION_HOME, PYTTS_HOME.
pub fn var_names(name: &str) -> Vec<String> {
    std::iter::once(ENV)
        .chain(LEGACY_ENV.iter().copied())
        .map(|prefix| format!("{prefix}{name}"))
        .collect()
}

/// The process's variable `name`: FUSION_<name> when it's set (even to nothing, as the environment's
/// readers see it), else PYTTS_<name>.
pub fn var(name: &str) -> Option<String> {
    first_set(name, |k| std::env::var(k).ok())
}

/// [`var`], as the OS has it (a value that isn't UTF-8 is kept).
pub fn var_os(name: &str) -> Option<OsString> {
    first_set(name, |k| std::env::var_os(k))
}

fn first_set<T>(name: &str, get: impl Fn(&str) -> Option<T>) -> Option<T> {
    var_names(name).iter().find_map(|k| get(k))
}

/// The process's FUSION_X under their old names (PYTTS_X), for a child that reads only those (the
/// Python original): what [`Env::process`] holds for this process.
pub fn legacy_twins() -> Vec<(String, OsString)> {
    twins_of(std::env::vars_os())
}

fn twins_of(vars: impl Iterator<Item = (OsString, OsString)>) -> Vec<(String, OsString)> {
    vars.filter_map(|(k, v)| Some((k.into_string().ok()?, v)))
        .filter(|(k, _)| k.starts_with(ENV))
        .flat_map(|(k, v)| twin(&k).into_iter().map(move |t| (t, v.clone())))
        .collect()
}

/// For a variable named the old way (PYTTS_X), its name the new way (FUSION_X); for one named the
/// new way, its old names; nothing for any other.
pub fn twin(key: &str) -> Vec<String> {
    if let Some(rest) = key.strip_prefix(ENV) {
        return LEGACY_ENV.iter().map(|p| format!("{p}{rest}")).collect();
    }
    LEGACY_ENV
        .iter()
        .find_map(|p| key.strip_prefix(p))
        .map(|rest| vec![format!("{ENV}{rest}")])
        .unwrap_or_default()
}

/// The program's name as it was started: argv\[0\]'s stem when it's one of the old names, else
/// [`BIN`] (a renamed copy, a test, an argv\[0\] that's missing).
pub fn invoked_as() -> &'static str {
    bin_for(std::env::args_os().next().as_deref())
}

fn bin_for(arg0: Option<&OsStr>) -> &'static str {
    let stem = arg0
        .map(Path::new)
        .and_then(Path::file_stem)
        .and_then(OsStr::to_str);
    stem.and_then(|s| {
        LEGACY_BINS
            .iter()
            .copied()
            .find(|b| b.eq_ignore_ascii_case(s))
    })
    .unwrap_or(BIN)
}

/// The home (see the module's notes): a variable's value with `~` expanded, else a folder of
/// `~/.config`. The legacy home is used where it is; a new one is made, so the next look (by this
/// process, the desktop app or another program) finds the same.
///
/// With namespaces (ADR-076) this is the home of the namespace the process works in: the top home
/// ([`root_home`]) for `default`, else `<top home>/spaces/<id>` (see [`crate::namespaces::current`]).
pub fn home(env: &Env) -> PurePath {
    let root = root_home(env);
    if !root.is_absolute() {
        return root;
    }
    let top = std::path::PathBuf::from(root.to_string());
    let here = crate::namespaces::home_for(env, &top);
    if here == top {
        root
    } else {
        PurePath::new(&here.to_string_lossy())
    }
}

/// The install's top home, whatever namespace is open (the rule in the module's notes): the namespace
/// list, the shared models and the other namespaces' homes are in it.
pub fn root_home(env: &Env) -> PurePath {
    for name in var_names("HOME") {
        if let Some(h) = env.non_empty(&name) {
            let given = PurePath::new(h);
            return given.expanduser(env).unwrap_or(given);
        }
    }
    let config = PurePath::new(&expanduser("~", env)).join(".config");
    let config = config.expanduser(env).unwrap_or(config);
    for dir in std::iter::once(HOME_DIR).chain(LEGACY_HOME_DIRS.iter().copied()) {
        let at = config.join(dir);
        // (a home that was moved is a link here, even while its drive isn't connected)
        if is_dir(&at.to_string()) || crate::homeplace::held(Path::new(&at.to_string())) {
            return at;
        }
    }
    let fresh = config.join(HOME_DIR);
    // (with no user's home known it stays a name: nothing is made in the working folder; when it
    // can't be made, whatever writes there first says why)
    if fresh.is_absolute() {
        let _ = std::fs::create_dir_all(fresh.to_string());
    }
    fresh
}

/// [`home`]'s rule as POSIX shell, for a machine set up over SSH: sets `$h` to the home (made by
/// whoever writes there first). `~` in a variable's value is left as it is.
pub fn home_sh() -> String {
    let given = var_names("HOME")
        .iter()
        .rev()
        .fold(String::new(), |inner, v| format!("${{{v}:-{inner}}}"));
    let mut out = format!("h=\"{given}\"; [ -n \"$h\" ] || {{ ");
    for (i, dir) in std::iter::once(HOME_DIR)
        .chain(LEGACY_HOME_DIRS.iter().copied())
        .enumerate()
    {
        let word = if i == 0 { "if" } else { "elif" };
        out.push_str(&format!(
            "{word} [ -d \"$HOME/.config/{dir}\" ] || [ -L \"$HOME/.config/{dir}\" ]; then h=\"$HOME/.config/{dir}\"; "
        ));
    }
    out.push_str(&format!("else h=\"$HOME/.config/{HOME_DIR}\"; fi; }}"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PyError, Result};
    use std::path::PathBuf;

    fn io(e: std::io::Error) -> PyError {
        crate::path::os_error(&e, "brand test")
    }

    /// A user's home of its own under the temporary folder, and an environment naming only it.
    fn user(name: &str) -> Result<(PathBuf, Env)> {
        let dir = std::env::temp_dir().join(format!("fusion-brand-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".config")).map_err(io)?;
        let mut env = Env::default();
        env.set("HOME", &dir.to_string_lossy());
        Ok((dir, env))
    }

    fn text(p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn names_old_and_new() {
        assert_eq!(var_names("HOME"), ["FUSION_HOME", "PYTTS_HOME"]);
        assert_eq!(twin("FUSION_API_PORT"), ["PYTTS_API_PORT"]);
        assert_eq!(twin("PYTTS_API_PORT"), ["FUSION_API_PORT"]);
        assert!(twin("WFT__BATCH__X").is_empty() && twin("HOME").is_empty());
        let got = first_set("X", |k| (k == "PYTTS_X").then(|| "old".to_string()));
        assert_eq!(got.as_deref(), Some("old"));
        let got = first_set("X", |k| Some(k.to_string()));
        assert_eq!(got.as_deref(), Some("FUSION_X"));
        // set to nothing still counts: it's what the environment's readers see
        let got = first_set("X", |k| (k == "FUSION_X").then(String::new));
        assert_eq!(got.as_deref(), Some(""));
        assert_eq!(first_set("X", |_| None::<String>), None);
        let vars = [("FUSION_HOME", "/n"), ("PYTTS_X", "1"), ("HOME", "/h")]
            .map(|(k, v)| (OsString::from(k), OsString::from(v)));
        assert_eq!(
            twins_of(vars.into_iter()),
            [("PYTTS_HOME".to_string(), OsString::from("/n"))]
        );
    }

    #[test]
    fn the_program_is_named_as_it_was_started() {
        assert_eq!(bin_for(Some(OsStr::new("/usr/local/bin/pytts"))), "pytts");
        assert_eq!(bin_for(Some(OsStr::new("pytts"))), "pytts");
        assert_eq!(bin_for(Some(OsStr::new("PYTTS.exe"))), "pytts");
        assert_eq!(
            bin_for(Some(OsStr::new("rust/app/target/release/fusion"))),
            "fusion"
        );
        assert_eq!(bin_for(Some(OsStr::new("fusion.exe"))), "fusion");
        assert_eq!(
            bin_for(Some(OsStr::new("fusion_cli-0123456789abcdef"))),
            "fusion"
        );
        assert_eq!(bin_for(None), "fusion");
    }

    #[test]
    fn the_home_from_fusion_home_then_pytts_home() -> Result<()> {
        let (dir, mut env) = user("vars")?;
        std::fs::create_dir_all(dir.join(".config/fusion")).map_err(io)?;
        // (the two as the process could have them, each its own: `put`, not `set`)
        env.put("PYTTS_HOME", "/srv/old");
        assert_eq!(home(&env).to_string(), "/srv/old");
        env.put("FUSION_HOME", "/srv/new");
        assert_eq!(home(&env).to_string(), "/srv/new");
        // empty is unset; `~` is the user's home
        env.put("FUSION_HOME", "");
        assert_eq!(home(&env).to_string(), "/srv/old");
        env.put("FUSION_HOME", "~/elsewhere");
        assert_eq!(home(&env).to_string(), text(&dir.join("elsewhere")));
        // in the process's environment an empty FUSION_HOME is PYTTS_HOME's value too (the later
        // variable wins, even empty): the home is the folder's
        env.put("FUSION_HOME", "");
        assert_eq!(
            home(&env.clone().mirrored()).to_string(),
            text(&dir.join(".config/fusion"))
        );
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    }

    #[test]
    fn the_new_home_when_it_is_there() -> Result<()> {
        let (dir, env) = user("both")?;
        std::fs::create_dir_all(dir.join(".config/pytts")).map_err(io)?;
        std::fs::create_dir_all(dir.join(".config/fusion")).map_err(io)?;
        assert_eq!(home(&env).to_string(), text(&dir.join(".config/fusion")));
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    }

    #[test]
    fn the_old_home_used_where_it_is() -> Result<()> {
        let (dir, env) = user("legacy")?;
        let old = dir.join(".config/pytts");
        std::fs::create_dir_all(&old).map_err(io)?;
        std::fs::write(old.join("config.yml"), "web_port: 8765\n").map_err(io)?;
        assert_eq!(home(&env).to_string(), text(&old));
        assert_eq!(home(&env).to_string(), text(&old));
        // nothing moved, copied or made beside it
        assert!(!dir.join(".config/fusion").exists());
        assert_eq!(
            std::fs::read_to_string(old.join("config.yml")).map_err(io)?,
            "web_port: 8765\n"
        );
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    }

    #[test]
    fn the_old_home_through_a_link() -> Result<()> {
        let (dir, env) = user("link")?;
        let real = dir.join("archive-home");
        std::fs::create_dir_all(&real).map_err(io)?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, dir.join(".config/pytts")).map_err(io)?;
        #[cfg(unix)]
        assert_eq!(home(&env).to_string(), text(&dir.join(".config/pytts")));
        // a file named like the new home isn't a home
        std::fs::write(dir.join(".config/fusion"), "").map_err(io)?;
        #[cfg(unix)]
        assert_eq!(home(&env).to_string(), text(&dir.join(".config/pytts")));
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    }

    #[test]
    fn a_new_install_makes_the_new_home() -> Result<()> {
        let (dir, env) = user("fresh")?;
        let new = dir.join(".config/fusion");
        assert_eq!(home(&env).to_string(), text(&new));
        assert!(new.is_dir());
        assert!(!dir.join(".config/pytts").exists());
        // the next look finds the same, even once an older program has made its own
        std::fs::create_dir_all(dir.join(".config/pytts")).map_err(io)?;
        assert_eq!(home(&env).to_string(), text(&new));
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    }

    #[test]
    fn the_settings_paths_use_it() -> Result<()> {
        let (dir, env) = user("paths")?;
        std::fs::create_dir_all(dir.join(".config/pytts")).map_err(io)?;
        let paths = crate::Paths::from_env(&env);
        assert_eq!(paths.home.to_string(), text(&dir.join(".config/pytts")));
        assert_eq!(
            paths.default_db().to_string(),
            text(&dir.join(".config/pytts/pytts.db"))
        );
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    }

    #[test]
    fn no_users_home_makes_nothing_here() {
        let mut env = Env::default();
        env.set("HOME", "~nobody-has-this-name");
        let got = home(&env);
        assert!(!got.is_absolute());
        assert!(!Path::new(&got.to_string()).exists());
    }

    #[test]
    fn the_shell_text() {
        assert_eq!(
            home_sh(),
            "h=\"${FUSION_HOME:-${PYTTS_HOME:-}}\"; [ -n \"$h\" ] || { \
             if [ -d \"$HOME/.config/fusion\" ] || [ -L \"$HOME/.config/fusion\" ]; then h=\"$HOME/.config/fusion\"; \
             elif [ -d \"$HOME/.config/pytts\" ] || [ -L \"$HOME/.config/pytts\" ]; then h=\"$HOME/.config/pytts\"; \
             else h=\"$HOME/.config/fusion\"; fi; }"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_shell_rule_is_the_same() -> Result<()> {
        let (dir, _) = user("sh")?;
        let script = format!("{}; printf %s \"$h\"", home_sh());
        let run = |vars: &[(&str, &str)]| -> Result<String> {
            let mut c = std::process::Command::new("sh");
            c.args(["-c", &script])
                .env_clear()
                .env("HOME", &dir)
                .env("PATH", "/usr/bin:/bin");
            for (k, v) in vars {
                c.env(k, v);
            }
            let out = c.output().map_err(io)?;
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        };
        let new = text(&dir.join(".config/fusion"));
        assert_eq!(run(&[])?, new);
        std::fs::create_dir_all(dir.join(".config/pytts")).map_err(io)?;
        assert_eq!(run(&[])?, text(&dir.join(".config/pytts")));
        std::fs::create_dir_all(dir.join(".config/fusion")).map_err(io)?;
        assert_eq!(run(&[])?, new);
        assert_eq!(run(&[("PYTTS_HOME", "/srv/old")])?, "/srv/old");
        assert_eq!(
            run(&[("PYTTS_HOME", "/srv/old"), ("FUSION_HOME", "/srv/new")])?,
            "/srv/new"
        );
        assert_eq!(
            run(&[("PYTTS_HOME", "/srv/old"), ("FUSION_HOME", "")])?,
            "/srv/old"
        );
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    }
}
