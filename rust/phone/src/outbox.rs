//! What's added on this device (a recording, pictures, files, a page) and Fusion doesn't have yet. Each waits in the
//! shared folder's `outbox/` as `<id>~<name>` until it's sent, so nothing is lost while the computer is asleep. It
//! goes in pieces: a Cloudflare tunnel takes 100 MB at most in one request, and a phone shouldn't hold a video in
//! memory.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::client::{Client, Problem};
use crate::store::Folder;

/// A piece's size.
pub const PIECE: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub id: String,
    pub name: String,
    pub size: u64,
    path: PathBuf,
}

/// One sender at a time in this process: the app opening and a file just added both start one.
static SENDING: Mutex<()> = Mutex::new(());

fn failed(e: &std::io::Error) -> String {
    format!("This wasn't kept on the device: {e}")
}

/// A place for a new file called `name` to be written to, then handed over with [`keep`]. `id`: letters and digits.
pub fn place(folder: &Folder, id: &str, name: &str) -> Result<PathBuf, String> {
    let dir = folder.outbox();
    fs::create_dir_all(&dir).map_err(|e| failed(&e))?;
    let name: String = name
        .chars()
        .map(|c| {
            if c == '/' || c == ':' || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    let id: String = id.chars().filter(char::is_ascii_alphanumeric).collect();
    // (a file's name is 255 bytes at most)
    let mut start = 0;
    while name.len() - start > 180 || !name.is_char_boundary(start) {
        start += 1;
    }
    // (hidden until it's whole; its ending stays its own: iOS's recorder goes by it)
    Ok(dir.join(format!(".{id}~{}", &name[start..])))
}

/// The file at [`place`] is whole: it waits to be sent.
pub fn keep(at: &Path) -> Result<(), String> {
    let name = at.file_name().unwrap_or_default().to_string_lossy();
    fs::rename(at, at.with_file_name(name.trim_start_matches('.'))).map_err(|e| failed(&e))
}

/// Take away what was never finished: a recording or a copy the app was closed in the middle of. Only as the app opens.
pub fn tidy(folder: &Folder) {
    for f in fs::read_dir(folder.outbox())
        .into_iter()
        .flatten()
        .flatten()
    {
        if f.file_name().to_string_lossy().starts_with('.') {
            let _ = fs::remove_file(f.path());
        }
    }
}

/// A web page as a file to add: named by its title, else by where it's from, with its address on top.
pub fn web_page(address: &str, html: &str) -> (String, String) {
    let low = html.to_ascii_lowercase();
    let title = low
        .find("<title")
        .and_then(|a| Some(a + low[a..].find('>')? + 1))
        .and_then(|a| Some(html[a..a + low[a..].find("</title")?].trim()))
        .map(|t| {
            t.replace("&amp;", "&")
                .replace("&#39;", "'")
                .replace("&quot;", "\"")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|t| !t.is_empty());
    let host = address.split("://").nth(1).unwrap_or(address);
    let name = title.unwrap_or_else(|| host.split(['/', '?', '#']).next().unwrap_or(host).into());
    let short: String = name.chars().take(100).collect();
    let safe = address.replace("--", "%2D%2D");
    // (where browsers put it too: after the doctype, or the page would be read as an old one)
    let at = if low.trim_start().starts_with("<!doctype") {
        low.find('>').map_or(0, |a| a + 1)
    } else {
        0
    };
    (
        format!("{}.html", short.trim().trim_end_matches('.')),
        format!(
            "{}\n<!-- saved from url=({:04}){safe} -->\n{}",
            &html[..at],
            safe.len(),
            &html[at..]
        ),
    )
}

/// Copy a file in, to be sent as `name`.
pub fn copy(folder: &Folder, id: &str, name: &str, from: &Path) -> Result<(), String> {
    let to = place(folder, id, name)?;
    fs::copy(from, &to).map_err(|e| failed(&e))?;
    keep(&to)
}

/// What waits, oldest first.
pub fn waiting(folder: &Folder) -> Vec<Waiting> {
    let mut all: Vec<_> = fs::read_dir(folder.outbox())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| {
            let whole = f.file_name().into_string().ok()?;
            if whole.starts_with('.') {
                return None;
            }
            let (id, name) = whole.split_once('~')?;
            let m = f.metadata().ok()?;
            Some((
                m.modified().ok(),
                Waiting {
                    id: id.into(),
                    name: name.into(),
                    size: m.len(),
                    path: f.path(),
                },
            ))
        })
        .collect();
    all.sort_by(|a, b| (a.0, &a.1.id).cmp(&(b.0, &b.1.id)));
    all.into_iter().map(|(_, w)| w).collect()
}

/// Take one back before it's sent.
pub fn forget(folder: &Folder, id: &str) -> Result<(), String> {
    for w in waiting(folder).iter().filter(|w| w.id == id) {
        fs::remove_file(&w.path).map_err(|e| format!("This wasn't removed: {e}"))?;
    }
    Ok(())
}

/// Send all that waits: how many Fusion took. One it can't take stops the rest, which wait for the next time.
pub fn send(
    folder: &Folder,
    client: &Client<'_>,
    how_far: &dyn Fn(&Waiting, f64),
) -> Result<usize, Problem> {
    let _one = SENDING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut sent = 0;
    for w in waiting(folder) {
        let said = |e: std::io::Error| Problem::Said(format!("{} can't be read: {e}", w.name));
        let mut f = File::open(&w.path).map_err(said)?;
        let mut from = 0;
        loop {
            let mut piece = Vec::new();
            (&mut f)
                .take(PIECE as u64)
                .read_to_end(&mut piece)
                .map_err(said)?;
            let next = from + piece.len() as u64;
            // (or it was cut short on disk: what's there is all there is)
            let last = next >= w.size || piece.len() < PIECE;
            client.add_piece(&w.id, &w.name, from, &piece, last)?;
            from = next;
            how_far(&w, from as f64 / w.size.max(1) as f64);
            if last {
                break;
            }
        }
        fs::remove_file(&w.path).map_err(said)?;
        sent += 1;
    }
    Ok(sent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::{account, fake, say};
    use serde_json::json;

    #[test]
    fn a_web_page_is_named_by_its_title() {
        let (name, html) = web_page(
            "https://example.com/a?b=1",
            "<!DOCTYPE html><html><head><title>\n Rent &amp; bills </title></head><body>Hi</body></html>",
        );
        assert_eq!(name, "Rent & bills.html");
        assert!(
            html.starts_with(
                "<!DOCTYPE html>\n<!-- saved from url=(0025)https://example.com/a?b=1 -->\n<html>"
            ),
            "{html}"
        );
        assert_eq!(
            web_page("https://example.com/a", "plain").0,
            "example.com.html"
        );
    }

    #[test]
    fn waits_until_fusion_has_it() {
        let d = tempfile::tempdir().unwrap();
        let f = Folder::new(d.path());
        assert_eq!(waiting(&f), []);
        let whole = vec![7u8; PIECE + 5];
        let from = d.path().join("in.m4a");
        fs::write(&from, &whole).unwrap();
        copy(&f, "A-1", "Call: with/Sana.m4a", &from).unwrap();
        // one still being recorded isn't sent
        fs::write(place(&f, "B2", "Half.m4a").unwrap(), "x").unwrap();
        let w = waiting(&f);
        assert_eq!(
            (w.len(), w[0].name.as_str(), w[0].id.as_str()),
            (1, "Call  with Sana.m4a", "A1")
        );
        let a = account();
        let h = fake(|_| Err("asleep".into()));
        let c = Client::new(&h, &a, "t");
        assert_eq!(send(&f, &c, &|_, _| {}), Err(Problem::Unreachable));
        assert_eq!(waiting(&f).len(), 1, "it waits");
        let h = fake(|_| say(200, &json!({"ok": true})));
        let c = Client::new(&h, &a, "t");
        let far = Mutex::new(Vec::new());
        let n = send(&f, &c, &|_, x| far.lock().unwrap().push(x)).unwrap();
        assert_eq!((n, waiting(&f).len()), (1, 0));
        let asked = h.1.lock().unwrap();
        assert_eq!(asked.len(), 2);
        assert!(
            asked[1]
                .url
                .ends_with("add?up=A1&from=8388608&name=Call%20%20with%20Sana.m4a&last=1")
        );
        assert_eq!(asked[1].body.as_ref().map(Vec::len), Some(5));
        assert_eq!(far.lock().unwrap().last(), Some(&1.0));
    }

    #[test]
    fn a_long_name_keeps_its_ending_and_one_can_be_taken_back() {
        let d = tempfile::tempdir().unwrap();
        let f = Folder::new(d.path());
        let from = d.path().join("x");
        fs::write(&from, "").unwrap();
        copy(&f, "C3", &format!("{}.pdf", "پ".repeat(200)), &from).unwrap();
        let w = waiting(&f);
        assert!(w[0].name.ends_with("پ.pdf"));
        forget(&f, "C3").unwrap();
        assert_eq!(waiting(&f), []);
    }
}
