//! What's kept: the servers connected (`<home>/mattermost.json`), how far each channel was read
//! (`<home>/mattermost-state.json`), and the tokens (the app's secrets).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use fusion_chatapp::keep::{Pairing, SecretStore, write_atomic};
use serde::{Deserialize, Serialize};

pub const FILE: &str = "mattermost.json";
pub const STATE: &str = "mattermost-state.json";
/// The folder that keeps what the channels bring.
pub const FOLDER: &str = "mattermost";

/// Somebody on a server.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Person {
    pub id: String,
    pub username: String,
    pub name: String,
}

/// A channel read.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Chosen {
    pub id: String,
    pub name: String,
    pub team: String,
    /// O, P, D or G.
    pub kind: String,
    /// Its folder's name.
    pub folder: String,
    /// Messages from this moment on (milliseconds since 1970; 0: all of them).
    pub from: i64,
    /// Files sent there come in too.
    pub files: bool,
    /// Read as the bot, not as the owner's own account.
    pub bot: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Server {
    pub id: String,
    pub url: String,
    pub name: String,
    pub on: bool,
    /// The owner's own account, when it's connected.
    pub account: Option<Person>,
    /// The account's token came from a name and a password: it ends one day.
    pub session: bool,
    pub bot: Option<Person>,
    /// Who the bot answers: the owner...
    pub owner: Option<Person>,
    /// ...and the people they let in.
    pub allowed: Vec<Person>,
    /// It answers in channels too, when it's mentioned.
    pub mentions: bool,
    pub pairing: Option<Pairing>,
    pub channels: Vec<Chosen>,
    /// The Ask conversation of each person in each place.
    pub chats: BTreeMap<String, i64>,
}

impl Default for Server {
    fn default() -> Server {
        Server {
            id: String::new(),
            url: String::new(),
            name: String::new(),
            on: true,
            account: None,
            session: false,
            bot: None,
            owner: None,
            allowed: Vec::new(),
            mentions: false,
            pairing: None,
            channels: Vec::new(),
            chats: BTreeMap::new(),
        }
    }
}

impl Server {
    /// Whether the bot answers this user.
    pub fn answers(&self, user: &str) -> bool {
        self.owner.iter().chain(&self.allowed).any(|p| p.id == user)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Servers {
    pub servers: Vec<Server>,
}

/// How far a channel was read.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Read {
    /// The last change seen (the server's clock); None: never looked at.
    pub upto: Option<i64>,
    /// Its past is still coming in: the messages before this one are next.
    pub before: Option<String>,
    /// Its past is all here.
    pub filled: bool,
    /// The newest message at the last look (the server's clock), and when that was (ours).
    pub newest: i64,
    pub looked: i64,
    /// Messages taken in, and when the last came.
    pub taken: u64,
    pub last: i64,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Heard {
    /// The newest message to the bot that was dealt with.
    pub heard: i64,
    pub channels: BTreeMap<String, Read>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub servers: BTreeMap<String, Heard>,
}

/// Whose token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Whose {
    Account,
    Bot,
}

#[derive(Clone)]
pub struct Files {
    pub home: PathBuf,
    pub secrets: Arc<dyn SecretStore>,
}

impl Files {
    pub fn load<T: Default + for<'a> Deserialize<'a>>(&self, file: &str) -> Result<T, String> {
        match std::fs::read_to_string(self.home.join(file)) {
            Ok(t) => serde_json::from_str(&t)
                .map_err(|e| format!("{file} in Fusion's folder can't be read: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
            Err(e) => Err(format!("{file} in Fusion's folder can't be read: {e}")),
        }
    }

    pub fn save<T: Serialize>(&self, file: &str, v: &T) -> Result<(), String> {
        let text = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
        write_atomic(&self.home.join(file), &text, true)
    }

    fn name(server: &str, whose: Whose) -> String {
        match whose {
            Whose::Account => format!("mattermost_{server}_token"),
            Whose::Bot => format!("mattermost_{server}_bot_token"),
        }
    }

    pub fn token(&self, server: &str, whose: Whose) -> Result<String, String> {
        Ok(self
            .secrets
            .get(&Files::name(server, whose))?
            .trim()
            .to_string())
    }

    /// The token kept ("" forgets it).
    pub fn set_token(&self, server: &str, whose: Whose, token: &str) -> Result<(), String> {
        self.secrets.set(&[(&Files::name(server, whose), token)])
    }
}
