//! Bitwarden (and a server of the person's own, such as Vaultwarden), through Bitwarden's program `bw`. The person has
//! signed in with it once. The master password goes in by a pipe; what comes back is a session key, which opens the
//! vault as well as the password does: it's held in memory, given to `bw` in that one run's surroundings, and wiped.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde::de::IgnoredAny;

use crate::place::{How, Site};
use crate::{Closed, Login, Open, Secret, What, program};

pub const PROGRAM: &str = "bw";
const WAIT: Duration = Duration::from_secs(60);

pub struct Bitwarden {
    program: PathBuf,
    session: Secret,
}

#[derive(Deserialize)]
struct Status {
    status: String,
    #[serde(default, rename = "userEmail")]
    user: Option<String>,
}

/// Whose vault `bw` is signed in to.
pub fn account(program: &Path) -> Result<String, String> {
    let s = program::run(program, &["status", "--nointeraction"], &[], None, WAIT)?;
    let status: Status = serde_json::from_slice(&s.out)
        .map_err(|_| "Bitwarden's program didn't say whether you're signed in. Run bw status in a terminal to see why.")?;
    if status.status == "unauthenticated" {
        return Err(
            "Sign in to Bitwarden's program once: run bw login in a terminal, then try again here."
                .into(),
        );
    }
    Ok(status.user.unwrap_or_default())
}

/// How `bw` is told the master password, with nothing in its arguments and no file.
#[cfg(unix)]
const UNLOCK: [&str; 5] = [
    "unlock",
    "--raw",
    "--nointeraction",
    "--passwordfile",
    "/dev/stdin",
];

fn unlock(program: &Path, master: &Secret) -> Result<program::Said, String> {
    #[cfg(unix)]
    return program::run(program, &UNLOCK, &[], Some(master.text()), WAIT);
    // (Windows has no /dev/stdin; there a run's surroundings are the owner's alone to read)
    #[cfg(not(unix))]
    program::run(
        program,
        &[
            "unlock",
            "--raw",
            "--nointeraction",
            "--passwordenv",
            "FUSION_ONCE",
        ],
        &[("FUSION_ONCE", master.text())],
        None,
        WAIT,
    )
}

pub fn open(program: &Path, master: &Secret) -> Result<Bitwarden, Closed> {
    if master.is_empty() {
        return Err(Closed::Wrong);
    }
    account(program)?;
    let s = unlock(program, master)?;
    let session = Secret::new(s.text().unwrap_or_default().to_string());
    if !s.ok || session.is_empty() {
        return Err(
            if s.complains("invalid master password") || s.complains("decryption") {
                Closed::Wrong
            } else {
                Closed::Why(
                    "Bitwarden's program didn't unlock. Run bw unlock in a terminal to see why."
                        .into(),
                )
            },
        );
    }
    let b = Bitwarden {
        program: program.to_path_buf(),
        session,
    };
    // the newest from the server; without a connection the copy that's here does
    let _ = b.run(&["sync"]);
    Ok(b)
}

impl Bitwarden {
    fn run(&self, args: &[&str]) -> Result<program::Said, String> {
        let mut all = args.to_vec();
        all.push("--nointeraction");
        program::run(
            &self.program,
            &all,
            &[("BW_SESSION", self.session.text())],
            None,
            WAIT,
        )
    }
}

impl Drop for Bitwarden {
    fn drop(&mut self) {
        let _ = self.run(&["lock"]);
    }
}

/// An item, without its secrets: only whether they're there.
#[derive(Deserialize)]
struct Item {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    reprompt: u8,
    #[serde(default)]
    login: Option<Inside>,
}

#[derive(Deserialize)]
struct Inside {
    #[serde(default)]
    username: Option<String>,
    #[serde(default)]
    password: Option<IgnoredAny>,
    #[serde(default)]
    totp: Option<IgnoredAny>,
    #[serde(default)]
    uris: Option<Vec<Uri>>,
}

#[derive(Deserialize)]
struct Uri {
    #[serde(default)]
    uri: Option<String>,
    #[serde(default, rename = "match")]
    how: Option<u8>,
}

/// Bitwarden's own words for how an address is compared: 0 domain, 1 host, 2 starts with, 3 exact, 4 a pattern, 5
/// never. A pattern can be written to fit more than was meant, so those are left out.
fn site(u: &Uri) -> Option<Site> {
    let how = match u.how {
        None | Some(0) => How::Under,
        Some(1) => How::Host,
        Some(2) => How::Starts,
        Some(3) => How::Exact,
        _ => return None,
    };
    Site::read(u.uri.as_deref()?, how)
}

pub(crate) fn items(json: &[u8]) -> Result<Vec<Login>, String> {
    let all: Vec<Item> = serde_json::from_slice(json)
        .map_err(|_| "Bitwarden's program answered in a way Fusion doesn't know.".to_string())?;
    Ok(all
        .into_iter()
        .filter_map(|i| {
            let l = i.login?;
            Some(Login {
                id: i.id,
                name: i.name.unwrap_or_default(),
                user: l.username.unwrap_or_default(),
                sites: l.uris.iter().flatten().filter_map(site).collect(),
                has_password: l.password.is_some(),
                has_code: Some(l.totp.is_some()),
                asks_each_time: i.reprompt != 0,
            })
        })
        .collect())
}

impl Open for Bitwarden {
    fn logins(&self) -> Result<Vec<Login>, String> {
        let s = self.run(&["list", "items"])?;
        if !s.ok {
            return Err(
                "Bitwarden's program didn't give its list. Lock it here and unlock it again."
                    .into(),
            );
        }
        items(&s.out)
    }

    fn read(&self, login: &str, what: What) -> Result<Secret, String> {
        let word = match what {
            What::Username => "username",
            What::Password => "password",
            What::Code => "totp",
        };
        let s = self.run(&["get", word, login])?;
        match s.text() {
            Some(t) if s.ok => Ok(Secret::new(t.to_string())),
            _ => Err(format!(
                "Bitwarden didn't give the {} of that login. It may be gone, or have none.",
                what.said()
            )),
        }
    }
}
