//! What goes with a thing that's sent: a note, people, tags and a collection, each only if the owner wants (ADR-152).
//! The file never waits for them. They're kept beside it in the outbox and go with its last piece; when it had left
//! already, they follow it.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::json;
use sha1::{Digest, Sha1};

use crate::client::{Client, Problem};
use crate::outbox;
use crate::page::{Choice, Go};
use crate::store::Folder;

/// A name that's new to Fusion is made.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct With {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub collection: String,
    /// The folder on the computer it goes to (ADR-194); "": with what devices sent.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub into: String,
}

impl With {
    pub fn is_empty(&self) -> bool {
        *self == With::default()
    }

    /// What's chosen, in one line: `Sana, #rent, House`.
    pub fn line(&self) -> String {
        let tags = self.tags.iter().map(|t| format!("#{t}"));
        let all: Vec<String> = [&self.note]
            .into_iter()
            .cloned()
            .chain(self.people.iter().cloned())
            .chain(tags)
            .chain([self.collection.clone()])
            .filter(|s| !s.is_empty())
            .collect();
        all.join(", ")
    }
}

/// What goes with a file added on this screen: on somebody's documents, it's theirs; in a
/// folder of the computer, it goes there.
pub fn on(go: &Go) -> With {
    match go {
        Go::Papers { person, .. } if !person.is_empty() => With {
            people: vec![person.clone()],
            ..With::default()
        },
        Go::Folder { path, .. } => With {
            into: path.clone(),
            ..With::default()
        },
        _ => With::default(),
    }
}

/// What there is to choose from, the ones used lately first: kept on the device, for when the computer sleeps.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choices {
    pub people: Vec<String>,
    pub tags: Vec<String>,
    pub collections: Vec<String>,
}

pub(crate) const CHOICES: &str = "sent-choices.json";

pub fn choices(folder: &Folder) -> Choices {
    folder.read(CHOICES).unwrap_or_default()
}

/// Names as a list to pick from.
pub fn pickable(names: &[String]) -> Vec<Choice> {
    names
        .iter()
        .map(|n| Choice {
            label: n.clone(),
            detail: String::new(),
            value: json!(n),
        })
        .collect()
}

/// Ask Fusion for them again. Blocking.
pub fn refresh(folder: &Folder, client: &Client<'_>) -> Result<Choices, Problem> {
    let v = client.json("GET", "choices", None)?;
    let new: Choices = serde_json::from_value(v).unwrap_or_default();
    folder
        .edit(CHOICES, |c: &mut Choices| *c = new.clone())
        .map_err(Problem::Said)?;
    Ok(new)
}

/// A thing Fusion has now. `kept`: where it put it, by which what follows finds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gone {
    pub id: String,
    pub kept: String,
}

/// Beside the outbox's files, as `.<id>.with`.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    with: With,
    /// Where Fusion has the file already; "": it goes with it.
    at: String,
}

const END: &str = ".with";

fn place(folder: &Folder, id: &str) -> PathBuf {
    folder.outbox().join(format!(".{id}{END}"))
}

fn read(folder: &Folder, id: &str) -> Option<Kept> {
    serde_json::from_slice(&fs::read(place(folder, id)).ok()?).ok()
}

fn write(folder: &Folder, id: &str, k: &Kept) -> Result<(), String> {
    let fail = |e: &dyn std::fmt::Display| format!("This wasn't kept on the device: {e}");
    let to = place(folder, id);
    let part = to.with_extension("part");
    fs::write(&part, serde_json::to_vec(k).map_err(|e| fail(&e))?).map_err(|e| fail(&e))?;
    fs::rename(&part, &to).map_err(|e| fail(&e))
}

/// Give these things `with`; `gone`: those that Fusion has by now. Send afterwards ([`outbox::send`]).
pub fn put(folder: &Folder, ids: &[String], gone: &[Gone], with: &With) -> Result<(), String> {
    fs::create_dir_all(folder.outbox()).map_err(|e| e.to_string())?;
    for id in ids {
        let id: String = id.chars().filter(char::is_ascii_alphanumeric).collect();
        let at = gone.iter().find(|g| g.id == id);
        let k = Kept {
            with: with.clone(),
            at: at.map(|g| g.kept.clone()).unwrap_or_default(),
        };
        write(folder, &id, &k)?;
    }
    Ok(())
}

/// What goes with this one, as the call says it; None: nothing.
pub(crate) fn beside(folder: &Folder, id: &str) -> Option<String> {
    let k = read(folder, id).filter(|k| !k.with.is_empty())?;
    serde_json::to_string(&k.with).ok()
}

/// Fusion has the file, and `told` with it. What was written meanwhile follows by itself.
pub(crate) fn went(folder: &Folder, g: &Gone, told: Option<&str>) {
    if beside(folder, &g.id).as_deref() == told {
        let _ = fs::remove_file(place(folder, &g.id));
    } else if let Some(mut k) = read(folder, &g.id) {
        k.at.clone_from(&g.kept);
        let _ = write(folder, &g.id, &k);
    }
}

pub(crate) fn forget(folder: &Folder, id: &str) {
    let _ = fs::remove_file(place(folder, id));
}

fn ids(folder: &Folder) -> Vec<String> {
    let of = |f: fs::DirEntry| {
        let name = f.file_name().into_string().ok()?;
        Some(name.strip_prefix('.')?.strip_suffix(END)?.to_string())
    };
    fs::read_dir(folder.outbox())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(of)
        .collect()
}

pub(crate) fn some_follow(folder: &Folder) -> bool {
    ids(folder)
        .iter()
        .any(|id| read(folder, id).is_some_and(|k| !k.at.is_empty()))
}

/// This hidden file of the outbox belongs to a thing that waits, or still has to follow one.
pub(crate) fn is_wanted(folder: &Folder, hidden: &str, waits: &[outbox::Waiting]) -> bool {
    hidden.strip_suffix(END).is_some_and(|id| {
        waits.iter().any(|w| w.id == id) || read(folder, id).is_some_and(|k| !k.at.is_empty())
    })
}

/// Send what follows a thing Fusion has already.
pub(crate) fn follow(folder: &Folder, client: &Client<'_>) -> Result<(), Problem> {
    for id in ids(folder) {
        let Some(k) = read(folder, &id).filter(|k| !k.at.is_empty()) else {
            continue;
        };
        let body = json!({"kept": k.at, "with": k.with});
        match client.json("POST", "with", Some(&body)) {
            Err(Problem::Said(why)) if !why.is_empty() => {
                // (the file is gone from there, or this Fusion is an older one: asking again won't help)
                forget(folder, &id);
                return Err(Problem::Said(why));
            }
            Err(e) => return Err(e),
            Ok(_) => forget(folder, &id),
        }
    }
    Ok(())
}

/// A file on this device, as Fusion can tell whether it has it, whatever it's called.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mine {
    pub name: String,
    pub size: u64,
    /// Fusion's own key of a file's contents (`fusion_nodes::replicate::content_key`): the SHA-1 of its size, its first
    /// 64 KiB and its last, so a long video is told at once.
    pub key: String,
}

/// Blocking.
pub fn mine(at: &Path) -> Result<Mine, String> {
    const CHUNK: u64 = 64 * 1024;
    let fail = |e: std::io::Error| format!("This file can't be read: {e}");
    let mut f = fs::File::open(at).map_err(fail)?;
    let size = f.metadata().map_err(fail)?.len();
    let mut h = Sha1::new();
    h.update(size.to_string());
    let mut piece = Vec::new();
    (&mut f).take(CHUNK).read_to_end(&mut piece).map_err(fail)?;
    h.update(&piece);
    if size > 2 * CHUNK {
        f.seek(SeekFrom::Start(size - CHUNK)).map_err(fail)?;
        piece.clear();
        f.take(CHUNK).read_to_end(&mut piece).map_err(fail)?;
        h.update(&piece);
    }
    let key = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    let name = at.file_name().unwrap_or_default().to_string_lossy().into();
    Ok(Mine { name, size, key })
}

/// Fusion's own of this file: its reference and its name; no reference: it came just now and is still being read. None: it
/// doesn't have it.
pub fn known(client: &Client<'_>, m: &Mine) -> Result<Option<(String, String)>, Problem> {
    let v = client.json("GET", &format!("known?key={}&size={}", m.key, m.size), None)?;
    let of = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    Ok(Some((of("ref"), of("name"))).filter(|(_, name)| !name.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{account, fake, say};

    fn some() -> With {
        With {
            note: "For the lease".into(),
            people: vec!["Sana".into()],
            tags: vec!["rent".into()],
            collection: "House".into(),
            into: String::new(),
        }
    }

    fn one(dir: &Path) -> Folder {
        let f = Folder::new(dir);
        let from = dir.join("in.txt");
        fs::write(&from, "Hello").unwrap();
        outbox::copy(&f, "A1", "Note.txt", &from).unwrap();
        f
    }

    #[test]
    fn goes_with_the_file_while_it_waits() {
        let d = tempfile::tempdir().unwrap();
        let f = one(d.path());
        put(&f, &["A1".into()], &[], &some()).unwrap();
        outbox::tidy(&f);
        let a = account();
        let h = fake(|_| say(200, &json!({"kept": "2026-12-28/Note.txt"})));
        let sent = outbox::send(&f, &Client::new(&h, &a, "t"), &|_, _| {}).unwrap();
        assert_eq!(sent[0].kept, "2026-12-28/Note.txt");
        let asked = h.1.lock().unwrap();
        assert_eq!(asked.len(), 1);
        assert!(
            asked[0].url.contains("&last=1&with=%7B"),
            "{}",
            asked[0].url
        );
        assert!(ids(&f).is_empty());
    }

    #[test]
    fn follows_a_file_that_left_already() {
        let d = tempfile::tempdir().unwrap();
        let f = one(d.path());
        let a = account();
        let h = fake(|_| say(200, &json!({"kept": "2026-12-28/Note.txt"})));
        let gone = outbox::send(&f, &Client::new(&h, &a, "t"), &|_, _| {}).unwrap();
        put(&f, &["A1".into()], &gone, &some()).unwrap();
        // the computer sleeps, and the app is opened again: it still waits
        let away = fake(|_| Err("asleep".into()));
        let c = Client::new(&away, &a, "t");
        assert_eq!(outbox::send(&f, &c, &|_, _| {}), Err(Problem::Unreachable));
        outbox::tidy(&f);
        assert_eq!(ids(&f), ["A1"]);
        outbox::send(&f, &Client::new(&h, &a, "t"), &|_, _| {}).unwrap();
        let asked = h.1.lock().unwrap();
        assert!(asked[1].url.ends_with("/phone/v1/with"), "{}", asked[1].url);
        let body = String::from_utf8(asked[1].body.clone().unwrap()).unwrap();
        assert!(body.contains("2026-12-28/Note.txt") && body.contains("For the lease"));
        assert!(ids(&f).is_empty());
    }

    #[test]
    fn written_while_the_file_was_on_its_way() {
        let d = tempfile::tempdir().unwrap();
        let f = one(d.path());
        let told = beside(&f, "A1");
        put(&f, &["A1".into()], &[], &some()).unwrap();
        let g = Gone {
            id: "A1".into(),
            kept: "2026-12-28/Note.txt".into(),
        };
        went(&f, &g, told.as_deref());
        assert_eq!(read(&f, "A1").unwrap().at, g.kept, "it follows");
    }

    #[test]
    fn tells_a_file_by_its_contents() {
        let d = tempfile::tempdir().unwrap();
        let at = d.path().join("a b.txt");
        fs::write(&at, "abc").unwrap();
        let m = mine(&at).unwrap();
        // (sha1 of "3abc")
        assert_eq!(
            (m.size, m.key.as_str()),
            (3, "849a2d6d722dd7429b22eaad96c44aee92450bb7")
        );
        let a = account();
        let h = fake(|_| say(200, &json!({"ref": "x7", "name": "Lease"})));
        let c = Client::new(&h, &a, "t");
        assert_eq!(known(&c, &m), Ok(Some(("x7".into(), "Lease".into()))));
        let none = fake(|_| say(200, &json!({"ref": ""})));
        assert_eq!(known(&Client::new(&none, &a, "t"), &m), Ok(None));
    }

    #[test]
    fn says_what_was_chosen() {
        assert_eq!(some().line(), "For the lease, Sana, #rent, House");
        assert!(With::default().is_empty());
        assert_eq!(serde_json::to_string(&With::default()).unwrap(), "{}");
    }
}
