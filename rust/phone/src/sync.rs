//! The dictionary both ways. This phone's edits go first, then Fusion's come; the newest edit of an entry wins on
//! either side (fusion-dictionary's rule), so the order they arrive in doesn't matter and a step done twice changes
//! nothing. The files aren't locked while the network is waited for: the keyboard may add a word meanwhile.

use fusion_dictionary::{Changes, Entry};
use serde_json::{Value, json};

use crate::client::{Client, Problem};
use crate::now_ms;
use crate::store::{Folder, KEPT_CLIPS, Secrets};

/// A push's size: Fusion takes 1 MB at once.
const BATCH_BYTES: usize = 400_000;

/// What a sync did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Done {
    /// Entries Fusion sent.
    pub came: usize,
    /// Entries Fusion wouldn't take, with why.
    pub refused: Vec<(String, String)>,
}

fn batches(entries: &[Entry]) -> Vec<Vec<Value>> {
    let mut out: Vec<Vec<Value>> = Vec::new();
    let mut size = usize::MAX;
    for e in entries {
        let v = json!(e);
        let n = v.to_string().len();
        if size.saturating_add(n) > BATCH_BYTES {
            out.push(Vec::new());
            size = 0;
        }
        size += n;
        if let Some(b) = out.last_mut() {
            b.push(v);
        }
    }
    out
}

fn said(e: String) -> Problem {
    Problem::Said(e)
}

/// Bring the phone and Fusion in step: the account, the dictionary, the newest clips.
pub fn sync(
    folder: &Folder,
    secrets: &dyn Secrets,
    http: &dyn crate::client::Http,
) -> Result<Done, Problem> {
    let (Some(account), Some(token)) = (folder.account(), secrets.token()) else {
        return Err(Problem::Unpaired);
    };
    let client = Client::new(http, &account, &token);
    let done = run(folder, &client, &account);
    if done == Err(Problem::Unpaired) {
        folder.unpaired().map_err(said)?;
        secrets.set_token(None).map_err(said)?;
    }
    done
}

fn run(
    folder: &Folder,
    client: &Client<'_>,
    account: &crate::client::Account,
) -> Result<Done, Problem> {
    let now = client.hello(account)?;
    if now != *account {
        folder.set_account(&now).map_err(said)?;
    }
    let synced = folder.synced();
    let mine = folder
        .dictionary(|s| Ok(s.changes(&synced.phone)))
        .map_err(said)?;
    let mut done = Done::default();
    for b in batches(&mine.entries) {
        let v = client.json("POST", "push", Some(&json!({"entries": b})))?;
        if let Ok(r) = serde_json::from_value::<Vec<(String, String)>>(v["refused"].clone()) {
            done.refused.extend(r);
        }
    }
    let v = client.json(
        "GET",
        &format!("changes?since={}", crate::text::encode(&synced.fusion)),
        None,
    )?;
    let theirs: Changes = serde_json::from_value(v).map_err(|_| {
        Problem::Said("Fusion's dictionary couldn't be read. Update Fusion and this app.".into())
    })?;
    done.came = theirs.entries.len();
    folder
        .step(|store, synced| {
            let at = now_ms();
            // what was added here while the network was waited for
            let since = store.changes(&mine.cursor);
            let took =
                |s: &mut fusion_dictionary::Store, e| s.push(e, at).map_err(|e| e.to_string());
            if theirs.reset {
                let mut fresh = folder.fresh()?;
                took(&mut fresh, theirs.entries)?;
                synced.phone = fresh.cursor();
                took(&mut fresh, since.entries)?;
            } else {
                took(store, theirs.entries)?;
                synced.phone = if since.entries.is_empty() {
                    store.cursor()
                } else {
                    // still to be told; Fusion's own entries go back with it once, changing nothing
                    mine.cursor.clone()
                };
            }
            synced.fusion = theirs.cursor;
            synced.at = at;
            Ok(())
        })
        .map_err(said)?;
    if now.library {
        // (an older Fusion has none: the ones that come with this app stay)
        if let Ok(t) = client.templates() {
            folder.set_templates(&t).map_err(said)?;
        }
    }
    if now.clips {
        // a dictionary in step isn't undone by a clip list that didn't come
        if let Ok(c) = client.clips("", KEPT_CLIPS) {
            folder.set_clips(&c).map_err(said)?;
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{account, fake, say};
    use crate::client::{Answer, Call};
    use fusion_dictionary::{Kind, Store};
    use std::sync::Mutex;

    struct Keys(Mutex<Option<String>>);
    impl Secrets for Keys {
        fn token(&self) -> Option<String> {
            self.0.lock().unwrap().clone()
        }
        fn set_token(&self, t: Option<&str>) -> Result<(), String> {
            *self.0.lock().unwrap() = t.map(str::to_string);
            Ok(())
        }
    }

    /// Fusion, as its dictionary routes answer.
    fn fusion(store: &Mutex<Store>, c: &Call) -> Result<Answer, String> {
        let call = c.url.split("/phone/v1/").nth(1).unwrap();
        let mut s = store.lock().unwrap();
        match call.split('?').next().unwrap() {
            "hello" => say(200, &json!({"name": "Phone", "addresses": []})),
            "push" => {
                let v: Value = serde_json::from_slice(c.body.as_ref().unwrap()).unwrap();
                let e = serde_json::from_value(v["entries"].clone()).unwrap();
                say(200, &json!(s.push(e, now_ms()).unwrap()))
            }
            "changes" => {
                let since = crate::text::decode(call.split_once("since=").unwrap().1);
                say(200, &json!(s.changes(&since)))
            }
            _ => say(404, &json!({"error": "no"})),
        }
    }

    fn texts(s: &Store) -> Vec<String> {
        let mut t: Vec<String> = s.entries().map(|e| e.text.clone()).collect();
        t.sort();
        t
    }

    fn word(id: &str, text: &str) -> Entry {
        Entry::new(id, Kind::Word, text, now_ms())
    }

    fn paired() -> (tempfile::TempDir, Folder, Keys, Mutex<Store>) {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("phone")).unwrap();
        let f = Folder::new(&d.path().join("phone"));
        f.joined(&account()).unwrap();
        let mac = Mutex::new(Store::open(&d.path().join("mac.json")).unwrap());
        (d, f, Keys(Mutex::new(Some("t".into()))), mac)
    }

    #[test]
    fn both_sides_end_the_same() {
        let (_d, f, k, mac) = paired();
        mac.lock().unwrap().add(word("m1", "Postgres")).unwrap();
        f.dictionary(|s| s.add(word("p1", "Sana")).map_err(|e| e.to_string()))
            .unwrap();
        let h = fake(|c| fusion(&mac, c));
        sync(&f, &k, &h).unwrap();
        assert_eq!(texts(&f.look().unwrap()), ["Postgres", "Sana"]);
        assert_eq!(texts(&mac.lock().unwrap()), ["Postgres", "Sana"]);
        // a delete on each side crosses over
        mac.lock().unwrap().delete("p1", now_ms()).unwrap();
        f.dictionary(|s| s.delete("m1", now_ms()).map_err(|e| e.to_string()))
            .unwrap();
        sync(&f, &k, &h).unwrap();
        assert!(texts(&f.look().unwrap()).is_empty());
        assert!(texts(&mac.lock().unwrap()).is_empty());
        // in step: nothing more is sent
        h.1.lock().unwrap().clear();
        assert_eq!(sync(&f, &k, &h).unwrap(), Done::default());
        assert!(h.1.lock().unwrap().iter().all(|c| !c.url.ends_with("push")));
    }

    #[test]
    fn a_word_added_while_syncing_is_kept_and_sent_next() {
        for reset in [true, false] {
            let (_d, f, k, mac) = paired();
            mac.lock().unwrap().add(word("m1", "Postgres")).unwrap();
            if !reset {
                sync(&f, &k, &fake(|c| fusion(&mac, c))).unwrap();
                mac.lock().unwrap().add(word("m2", "Lahore")).unwrap();
            }
            let h = fake(|c| {
                if c.url.contains("changes") {
                    f.dictionary(|s| s.add(word("p9", "Meanwhile")).map_err(|e| e.to_string()))
                        .unwrap();
                }
                fusion(&mac, c)
            });
            sync(&f, &k, &h).unwrap();
            assert!(texts(&f.look().unwrap()).contains(&"Meanwhile".to_string()));
            assert!(!texts(&mac.lock().unwrap()).contains(&"Meanwhile".to_string()));
            sync(&f, &k, &fake(|c| fusion(&mac, c))).unwrap();
            assert_eq!(texts(&f.look().unwrap()), texts(&mac.lock().unwrap()));
            assert!(texts(&mac.lock().unwrap()).contains(&"Meanwhile".to_string()));
        }
    }

    #[test]
    fn an_unpaired_phone_keeps_its_words_and_forgets_the_rest() {
        let (_d, f, k, _mac) = paired();
        f.dictionary(|s| s.add(word("p1", "Sana")).map_err(|e| e.to_string()))
            .unwrap();
        let h = fake(|_| say(401, &json!({"error": "no"})));
        assert_eq!(sync(&f, &k, &h), Err(Problem::Unpaired));
        assert!(f.account().is_none() && k.token().is_none());
        assert_eq!(texts(&f.look().unwrap()), ["Sana"]);
        // offline: everything stays
        let (_d, f, k, _mac) = paired();
        assert_eq!(
            sync(&f, &k, &fake(|_| Err("off".into()))),
            Err(Problem::Unreachable)
        );
        assert!(f.account().is_some() && k.token().is_some());
    }

    #[test]
    fn a_big_dictionary_goes_in_parts() {
        let e: Vec<Entry> = (0..30)
            .map(|i| Entry::new(&format!("e{i}"), Kind::Snippet, &"x".repeat(20_000), 1))
            .collect();
        let b = batches(&e);
        assert!(b.len() > 1);
        assert_eq!(b.iter().map(Vec::len).sum::<usize>(), 30);
        assert!(b.iter().all(|b| json!(b).to_string().len() < 1_000_000));
        assert!(batches(&[]).is_empty());
    }
}
