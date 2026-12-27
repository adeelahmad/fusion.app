//! The dictionary (read from Fusion's home, so it works while Fusion is closed) and Fusion's API: searching what you
//! copied and the archive, and counting what's used.

use desktop_core::fusion as P;
use fusion_dictionary::typing::{Pick, SHOWN};
use fusion_dictionary::{Index, Store, FILE};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::SystemTime;

/// The most of a clip's text that's typed.
const WHOLE: usize = 1024 * 1024;

fn api() -> Option<P::Api> {
    P::Api::local().ok()
}

#[derive(Default)]
pub struct Words {
    index: Rc<Index>,
    read: Option<(PathBuf, SystemTime, u64)>,
}

impl Words {
    /// The dictionary as it is now: read again when its file (or the namespace in use) changed.
    pub fn index(&mut self) -> Rc<Index> {
        let file = P::space_home(&P::home()).join(FILE);
        let is = std::fs::metadata(&file).ok().and_then(|m| Some((file.clone(), m.modified().ok()?, m.len())));
        if is != self.read {
            // a file that doesn't read leaves what there was
            if let Ok(store) = Store::open(&file) {
                self.index = Rc::new(store.index());
                self.read = is;
            }
        }
        self.index.clone()
    }
}

/// What you copied, then lines of the archive, that have `q`'s words. For a thread of its own: it asks Fusion.
pub fn search(q: &str) -> Vec<Pick> {
    let Some(api) = api() else { return Vec::new() };
    let q = P::query(q);
    let items = |path: String| match api.get(&path).map(|mut v| v["items"].take()) {
        Ok(Value::Array(a)) => a,
        _ => Vec::new(),
    };
    let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
    let mut out = Vec::new();
    let texts = items(format!("/api/clips?q={q}&limit=12")).into_iter().filter(|c| c["kind"] != "picture");
    for c in texts.take(4) {
        let id = text(&c, "id");
        let mut words = text(&c, "text");
        if c["cut"].as_bool().unwrap_or(false) {
            match api.get_bytes(&format!("/api/clips/{}/content", P::query(&id))) {
                Ok((_, all)) if all.len() <= WHOLE => words = String::from_utf8_lossy(&all).into_owned(),
                _ => continue,
            }
        }
        out.push(Pick { text: words, hint: text(&c, "app_name"), clip: id, ..Pick::default() });
    }
    for l in items(format!("/api/dictionary/archive?q={q}&limit={SHOWN}")) {
        out.push(Pick { text: text(&l, "text"), hint: text(&l, "title"), ..Pick::default() });
    }
    out.truncate(SHOWN);
    out
}

/// Counts a use, so what you use most comes first.
pub fn used(pick: Pick) {
    let path = if !pick.entry.is_empty() {
        format!("/api/dictionary/{}/used", P::query(&pick.entry))
    } else if !pick.clip.is_empty() {
        format!("/api/clips/{}/used", P::query(&pick.clip))
    } else {
        return;
    };
    std::thread::spawn(move || api().map(|a| a.post(&path, &json!({}))));
}
