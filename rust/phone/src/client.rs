//! Calls to the owner's Fusion. Each goes to the address that answered last, then the others in Fusion's order.

use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::link::{Pair, address_ok};
use crate::text::encode;

/// One HTTP call, as the platform's own networking sends it.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub method: &'static str,
    pub url: String,
    pub token: Option<String>,
    pub body: Option<Vec<u8>>,
    /// What the body is.
    pub kind: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
}

/// The platform's networking (URLSession on iOS). Blocking: never called on the main thread.
pub trait Http: Send + Sync {
    /// Err: the address couldn't be reached, in the system's words.
    fn send(&self, call: &Call) -> Result<Answer, String>;
}

/// Why a call didn't work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// No address answered.
    Unreachable,
    /// The token isn't taken any more.
    Unpaired,
    /// Fusion's own words.
    Said(String),
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Problem::Unreachable => f.write_str(
                "Your Fusion can't be reached. Check that your computer is awake, Fusion is running and its tunnel or mesh is on.",
            ),
            Problem::Unpaired => f.write_str(
                "This device isn't paired with Fusion any more. Open the Fusion app to pair it again.",
            ),
            Problem::Said(s) => f.write_str(s),
        }
    }
}

/// The paired Fusion, as kept on the phone (the token is in the keychain).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub addresses: Vec<String>,
    /// The owner lets this phone read the clipboard history.
    #[serde(default)]
    pub clips: bool,
    /// It may search and open the library.
    #[serde(default)]
    pub library: bool,
    /// It may add files, name people and answer what's waiting.
    #[serde(default)]
    pub change: bool,
    /// The namespace this Fusion has open, when it has several.
    #[serde(default)]
    pub space: Option<Space>,
    /// Where the whole Fusion opens in a browser, behind its own sign-in; "": it doesn't.
    #[serde(default)]
    pub web: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Space {
    pub name: String,
    pub color: String,
}

/// Something found in the archive, ready to insert.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Found {
    pub text: String,
    pub title: String,
    pub kind: String,
}

/// A clip from the Mac's clipboard history.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Clip {
    pub id: String,
    pub kind: String,
    pub text: String,
    pub app_name: String,
    pub cut: bool,
}

pub struct Client<'a> {
    http: &'a dyn Http,
    addresses: Vec<String>,
    token: Option<String>,
    /// The index of the address that answered last.
    good: Mutex<usize>,
}

fn addresses_of(v: &Value) -> Vec<String> {
    v["addresses"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a["url"].as_str())
        .filter(|a| address_ok(a))
        .map(str::to_string)
        .collect()
}

impl<'a> Client<'a> {
    pub fn new(http: &'a dyn Http, account: &Account, token: &str) -> Client<'a> {
        Client {
            http,
            addresses: account.addresses.clone(),
            token: Some(token.to_string()),
            good: Mutex::new(0),
        }
    }

    /// Start with the address that answered another time: one that's away costs a wait each time it's asked.
    pub fn starting_at(self, address: usize) -> Client<'a> {
        if address < self.addresses.len() {
            *self
                .good
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = address;
        }
        self
    }

    /// The address that answered last.
    pub fn answering(&self) -> usize {
        *self
            .good
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn raw(
        &self,
        method: &'static str,
        path: &str,
        body: Option<(&[u8], &'static str)>,
    ) -> Result<Vec<u8>, Problem> {
        let n = self.addresses.len();
        let first = self.answering();
        for i in (0..n).map(|i| (first + i) % n) {
            let call = Call {
                method,
                url: format!("{}/phone/v1/{path}", self.addresses[i]),
                token: self.token.clone(),
                body: body.map(|(b, _)| b.to_vec()),
                kind: body.map_or("", |(_, k)| k),
            };
            let Ok(a) = self.http.send(&call) else {
                continue;
            };
            let said = serde_json::from_slice::<Value>(&a.body)
                .ok()
                .and_then(|v| v["error"].as_str().map(str::to_string));
            // a tunnel whose computer is off answers for it (Cloudflare's 502, 530…), with a page of its own
            if a.status >= 500 && said.is_none() {
                continue;
            }
            *self
                .good
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = i;
            return match a.status {
                200..=299 => Ok(a.body),
                401 => Err(Problem::Unpaired),
                s => Err(Problem::Said(said.unwrap_or_else(|| {
                    format!("Fusion answered with an error ({s}).")
                }))),
            };
        }
        Err(Problem::Unreachable)
    }

    pub(crate) fn json(
        &self,
        method: &'static str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, Problem> {
        let text = body.map(Value::to_string);
        let body = text.as_deref().map(|t| (t.as_bytes(), "application/json"));
        serde_json::from_slice(&self.raw(method, path, body)?).map_err(|_| {
            Problem::Said("Fusion's answer couldn't be read. Update Fusion and this app.".into())
        })
    }

    /// The account as Fusion has it now. Its addresses stay as they were when Fusion names none.
    pub fn hello(&self, account: &Account) -> Result<Account, Problem> {
        let v = self.json("GET", "hello", None)?;
        let addresses = addresses_of(&v);
        Ok(Account {
            id: account.id.clone(),
            name: v["name"].as_str().unwrap_or(&account.name).to_string(),
            addresses: if addresses.is_empty() {
                account.addresses.clone()
            } else {
                addresses
            },
            clips: v["clips"].as_bool().unwrap_or(false),
            library: v["library"].as_bool().unwrap_or(false),
            change: v["change"].as_bool().unwrap_or(false),
            space: serde_json::from_value(v["space"].clone()).unwrap_or(None),
            web: v["web"]
                .as_str()
                .filter(|w| w.starts_with("https://"))
                .unwrap_or_default()
                .trim_end_matches('/')
                .to_string(),
        })
    }

    /// What Fusion answers a call with, as it is: a picture, a file.
    pub fn bytes(&self, path: &str) -> Result<Vec<u8>, Problem> {
        self.raw("GET", path, None)
    }

    /// Where a call is answered, for a player that asks by itself: the address that answered last.
    pub fn address(&self, path: &str) -> Option<String> {
        Some(format!(
            "{}/phone/v1/{path}",
            self.addresses.get(self.answering())?
        ))
    }

    /// A piece of a file being added, starting at `from`; `last`: Fusion has it whole and takes it in.
    pub fn add_piece(
        &self,
        up: &str,
        name: &str,
        from: u64,
        piece: &[u8],
        last: bool,
    ) -> Result<(), Problem> {
        let path = format!(
            "add?up={up}&from={from}&name={}{}",
            encode(name),
            if last { "&last=1" } else { "" }
        );
        self.raw("POST", &path, Some((piece, "application/octet-stream")))
            .map(|_| ())
    }

    /// Tell Fusion to forget this phone.
    pub fn leave(&self) -> Result<(), Problem> {
        self.json("DELETE", "me", None).map(|_| ())
    }

    pub fn archive(&self, words: &str, limit: usize) -> Result<Vec<Found>, Problem> {
        let v = self.json(
            "GET",
            &format!("archive?q={}&limit={limit}", encode(words)),
            None,
        )?;
        Ok(items(&v))
    }

    /// The newest clips, or those with `words`.
    pub fn clips(&self, words: &str, limit: usize) -> Result<Vec<Clip>, Problem> {
        let v = self.json(
            "GET",
            &format!("clips?q={}&limit={limit}", encode(words)),
            None,
        )?;
        Ok(items(&v))
    }

    /// A long clip's whole text.
    pub fn clip_text(&self, id: &str) -> Result<String, Problem> {
        let b = self.raw("GET", &format!("clip?id={}", encode(id)), None)?;
        String::from_utf8(b).map_err(|_| Problem::Said("This clip isn't text.".into()))
    }
}

/// The items that read as `T`; one that doesn't is left out rather than losing the rest.
fn items<T: serde::de::DeserializeOwned>(v: &Value) -> Vec<T> {
    v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| serde_json::from_value(i.clone()).ok())
        .collect()
}

/// Pair with the code from a link: the account and its token.
pub fn pair(
    http: &dyn Http,
    link: &Pair,
    name: &str,
    model: &str,
) -> Result<(Account, String), Problem> {
    let c = Client {
        http,
        addresses: link.addresses.clone(),
        token: None,
        good: Mutex::new(0),
    };
    let v = c.json(
        "POST",
        "pair",
        Some(&json!({"code": link.code, "name": name, "model": model})),
    )?;
    let token = v["token"].as_str().unwrap_or_default().to_string();
    if token.is_empty() {
        return Err(Problem::Said(
            "Fusion's answer couldn't be read. Update Fusion and this app.".into(),
        ));
    }
    let named = addresses_of(&v);
    Ok((
        Account {
            id: v["id"].as_str().unwrap_or_default().to_string(),
            name: v["name"].as_str().unwrap_or_default().to_string(),
            addresses: if named.is_empty() {
                link.addresses.clone()
            } else {
                named
            },
            clips: false,
            // (what it may do comes with the first hello)
            ..Account::default()
        },
        token,
    ))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Answers by a function, and keeps what was asked.
    pub struct Fake<F: Fn(&Call) -> Result<Answer, String> + Send + Sync>(
        pub F,
        pub Mutex<Vec<Call>>,
    );

    impl<F: Fn(&Call) -> Result<Answer, String> + Send + Sync> Http for Fake<F> {
        fn send(&self, c: &Call) -> Result<Answer, String> {
            self.1.lock().unwrap().push(c.clone());
            (self.0)(c)
        }
    }

    pub fn fake<F: Fn(&Call) -> Result<Answer, String> + Send + Sync>(f: F) -> Fake<F> {
        Fake(f, Mutex::new(Vec::new()))
    }

    pub fn say(status: u16, v: &Value) -> Result<Answer, String> {
        Ok(Answer {
            status,
            body: v.to_string().into_bytes(),
        })
    }

    pub fn account() -> Account {
        Account {
            id: "p1".into(),
            name: "Phone".into(),
            addresses: vec!["https://a.example".into(), "http://10.73.0.1:8765".into()],
            library: true,
            change: true,
            ..Account::default()
        }
    }

    #[test]
    fn goes_to_the_next_address_and_stays_there() {
        let h = fake(|c| {
            if c.url.starts_with("https://a.") {
                // Cloudflare's own page while the computer is off
                Ok(Answer {
                    status: 530,
                    body: b"<html>".to_vec(),
                })
            } else {
                say(200, &json!({"items": [{"text": "x", "title": "T"}, 5]}))
            }
        });
        let a = account();
        let c = Client::new(&h, &a, "fph_t");
        assert_eq!(c.archive("a b", 5).unwrap().len(), 1);
        assert_eq!(c.archive("a b", 5).unwrap()[0].title, "T");
        let asked = h.1.lock().unwrap();
        assert_eq!(asked.len(), 3, "the second search went straight there");
        assert_eq!(
            asked[2].url,
            "http://10.73.0.1:8765/phone/v1/archive?q=a%20b&limit=5"
        );
        assert_eq!(asked[2].token.as_deref(), Some("fph_t"));
    }

    #[test]
    fn says_what_went_wrong() {
        let a = account();
        let h = fake(|_| Err("no route".into()));
        assert_eq!(
            Client::new(&h, &a, "t").archive("x", 1),
            Err(Problem::Unreachable)
        );
        let h = fake(|_| say(401, &json!({"error": "no"})));
        assert_eq!(
            Client::new(&h, &a, "t").archive("x", 1),
            Err(Problem::Unpaired)
        );
        let h = fake(|_| say(500, &json!({"error": "The catalogue is busy."})));
        assert_eq!(
            Client::new(&h, &a, "t").archive("x", 1),
            Err(Problem::Said("The catalogue is busy.".into()))
        );
    }

    #[test]
    fn pairs_and_follows_fusions_addresses() {
        let link = Pair {
            code: "c".into(),
            addresses: vec!["https://old.example".into()],
        };
        let h = fake(|c| {
            assert!(c.token.is_none());
            say(
                200,
                &json!({"id": "p", "name": "N", "token": "fph_x", "addresses":
                [{"kind": "tunnel", "url": "https://new.example"}, {"kind": "x", "url": "http://evil.example"}]}),
            )
        });
        let (a, token) = pair(&h, &link, "N", "m").unwrap();
        assert_eq!(token, "fph_x");
        assert_eq!(a.addresses, ["https://new.example"]);
        let h = fake(|_| say(200, &json!({"addresses": [], "clips": true})));
        let after = Client::new(&h, &a, &token).hello(&a).unwrap();
        assert_eq!(after.addresses, a.addresses, "none named: kept");
        assert!(after.clips);
    }
}
