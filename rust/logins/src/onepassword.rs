//! 1Password, through its own program `op`, joined to the 1Password app (its Settings › Developer › Integrate with
//! 1Password CLI). The app asks for Touch ID or the password itself, so Fusion never sees a master password.

use std::path::{Path, PathBuf};
use std::time::Duration;

use fusion_secret::Zeroizing;
use serde::Deserialize;

use crate::place::{How, Site};
use crate::{Closed, Login, Open, Secret, What, program};

pub const PROGRAM: &str = "op";
/// The person may have to find their finger, or type a password.
const WAIT: Duration = Duration::from_secs(120);

pub struct OnePassword {
    program: PathBuf,
    account: String,
}

/// An account of the 1Password app.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, serde::Serialize)]
pub struct Account {
    #[serde(rename = "account_uuid")]
    pub id: String,
    #[serde(default)]
    pub email: String,
}

const JOIN: &str = "1Password's program has no account. In the 1Password app open Settings › Developer and turn on \
                    Integrate with 1Password CLI, then try again here.";

pub fn accounts(program: &Path) -> Result<Vec<Account>, String> {
    let s = program::run(
        program,
        &["account", "list", "--format", "json"],
        &[],
        None,
        WAIT,
    )?;
    let all: Vec<Account> = serde_json::from_slice(&s.out).unwrap_or_default();
    if all.is_empty() {
        Err(JOIN.into())
    } else {
        Ok(all)
    }
}

/// Asks the app, which asks the person.
pub fn open(program: &Path, account: &str) -> Result<OnePassword, Closed> {
    let o = OnePassword {
        program: program.to_path_buf(),
        account: account.to_string(),
    };
    o.logins()?;
    Ok(o)
}

impl OnePassword {
    fn run(&self, args: &[&str]) -> Result<program::Said, String> {
        let mut all = args.to_vec();
        all.extend(["--account", &self.account]);
        program::run(&self.program, &all, &[], None, WAIT)
    }
}

#[derive(Deserialize)]
struct Item {
    id: String,
    #[serde(default)]
    title: String,
    /// The user name, in the list.
    #[serde(default)]
    additional_information: Option<String>,
    #[serde(default)]
    urls: Vec<Href>,
}

#[derive(Deserialize)]
struct Href {
    #[serde(default)]
    href: String,
}

pub(crate) fn items(json: &[u8]) -> Result<Vec<Login>, String> {
    let all: Vec<Item> = serde_json::from_slice(json)
        .map_err(|_| "1Password's program answered in a way Fusion doesn't know.".to_string())?;
    Ok(all
        .into_iter()
        .map(|i| Login {
            id: i.id,
            name: i.title,
            user: i
                .additional_information
                .filter(|u| u != "—")
                .unwrap_or_default(),
            sites: i
                .urls
                .iter()
                .filter_map(|u| Site::read(&u.href, How::Under))
                .collect(),
            has_password: true,
            has_code: None,
            asks_each_time: false,
        })
        .collect())
}

#[derive(Deserialize)]
struct Whole {
    #[serde(default)]
    fields: Vec<Field>,
}

#[derive(Deserialize)]
struct Field {
    #[serde(default)]
    purpose: String,
    #[serde(default)]
    value: Zeroizing<String>,
}

pub(crate) fn field(json: &[u8], what: What) -> Option<Secret> {
    let purpose = match what {
        What::Username => "USERNAME",
        What::Password => "PASSWORD",
        What::Code => return None,
    };
    let mut all: Whole = serde_json::from_slice(json).ok()?;
    let f = all.fields.iter_mut().find(|f| f.purpose == purpose)?;
    Some(Secret::from(std::mem::take(&mut f.value)))
}

impl Open for OnePassword {
    fn logins(&self) -> Result<Vec<Login>, String> {
        let s = self.run(&["item", "list", "--categories", "Login", "--format", "json"])?;
        if !s.ok {
            return Err("1Password wasn't opened. Say yes when it asks, then try again.".into());
        }
        items(&s.out)
    }

    fn read(&self, login: &str, what: What) -> Result<Secret, String> {
        let got = if what == What::Code {
            let s = self.run(&["item", "get", login, "--otp"])?;
            s.text()
                .filter(|_| s.ok)
                .map(|t| Secret::new(t.to_string()))
        } else {
            let s = self.run(&["item", "get", login, "--format", "json", "--reveal"])?;
            if s.ok { field(&s.out, what) } else { None }
        };
        got.ok_or_else(|| {
            format!(
                "1Password didn't give the {} of that login. It may be gone, have none, or 1Password wasn't opened.",
                what.said()
            )
        })
    }
}
