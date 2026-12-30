//! A channel as files: one for each day, in Fusion's own chat format, with the files people sent beside them. A day's
//! file is read, changed and written whole, so the same messages read twice change nothing.
//!
//! ```json
//! {"fusion_chat": 1, "app": "Mattermost", "server": "Acme", "chat": "Garden", "day": "2026-12-30",
//!  "people": [{"name": "Ada Lovelace", "email": "ada@example.com"}],
//!  "messages": [{"id": "…", "at": "2026-12-30T09:30", "ms": 1798581000000, "from": "Ada Lovelace", "text": "Hello",
//!                "reply": true, "files": [{"id": "…", "name": "plan.pdf", "kept": "2026-12-30 plan (a1b2c3).pdf"}]}]}
//! ```

use std::io::Write as _;
use std::path::{Path, PathBuf};

use chrono::{Local, NaiveDate, TimeZone};
use fusion_crypt::door;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::client::Post;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sent {
    pub id: String,
    pub name: String,
    /// Its name in this folder; None: it wasn't taken.
    pub kept: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Message {
    pub id: String,
    /// The day and the time here.
    pub at: String,
    pub ms: i64,
    pub from: String,
    pub text: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub reply: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<Sent>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Who {
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Day {
    pub fusion_chat: u32,
    pub app: String,
    pub server: String,
    pub chat: String,
    pub day: String,
    pub people: Vec<Who>,
    pub messages: Vec<Message>,
}

/// The day a moment falls on here, and the time.
pub fn day_of(ms: i64) -> (NaiveDate, String) {
    let t = Local
        .timestamp_millis_opt(ms)
        .single()
        .unwrap_or_else(|| chrono::DateTime::UNIX_EPOCH.with_timezone(&Local));
    (t.date_naive(), t.format("%Y-%m-%dT%H:%M").to_string())
}

/// A channel's folder.
pub struct Folder {
    pub dir: PathBuf,
    pub server: String,
    pub chat: String,
    /// What its files' names end in: the channel.
    pub label: String,
}

impl Folder {
    pub fn path(&self, day: NaiveDate) -> PathBuf {
        self.dir.join(format!("{day} {}.json", self.label))
    }

    pub fn load(&self, day: NaiveDate) -> Result<Day, String> {
        let path = self.path(day);
        match door::read_to_string(&path) {
            Ok(t) => serde_json::from_str(&t).map_err(|e| {
                format!(
                    "{} can't be read: {e}. Move it away, then look again.",
                    path.display()
                )
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Day::default()),
            Err(e) => Err(format!("{} can't be read: {e}", path.display())),
        }
    }

    /// The day whose file has this message: its own, or (this computer has moved to another time zone since) the one
    /// beside it.
    pub fn home_of(&self, id: &str, ms: i64) -> Result<NaiveDate, String> {
        let own = day_of(ms).0;
        for d in [Some(own), own.pred_opt(), own.succ_opt()]
            .into_iter()
            .flatten()
        {
            if self.load(d)?.messages.iter().any(|m| m.id == id) {
                return Ok(d);
            }
        }
        Ok(own)
    }

    /// The day written if anything in it changed; whether it did. A day with nothing left in it is taken away.
    pub fn store(&self, day: NaiveDate, mut d: Day) -> Result<bool, String> {
        let before = self.load(day)?;
        d.messages.sort_by(|a, b| (a.ms, &a.id).cmp(&(b.ms, &b.id)));
        d.people
            .retain(|p| d.messages.iter().any(|m| m.from == p.name));
        d.people.sort_by(|a, b| a.name.cmp(&b.name));
        d.fusion_chat = 1;
        d.app = "Mattermost".into();
        d.server = self.server.clone();
        d.chat = self.chat.clone();
        d.day = day.to_string();
        if before.messages == d.messages && (before.people == d.people || d.messages.is_empty()) {
            return Ok(false);
        }
        let path = self.path(day);
        if d.messages.is_empty() {
            return std::fs::remove_file(&path)
                .map(|()| true)
                .map_err(|e| format!("{} can't be taken away: {e}", path.display()));
        }
        let text = serde_json::to_string_pretty(&d).map_err(|e| e.to_string())?;
        // (hidden until it's whole)
        let tmp = part(&self.dir, &format!("{day}"));
        let put = || {
            std::fs::create_dir_all(&self.dir)?;
            let mut f = door::create(&tmp)?;
            f.write_all(text.as_bytes())?;
            f.write_all(b"\n")?;
            f.finish()?;
            std::fs::File::options()
                .write(true)
                .open(&tmp)?
                .sync_all()?;
            std::fs::rename(&tmp, &path)
        };
        put().map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("{} can't be saved: {e}", path.display())
        })?;
        Ok(true)
    }
}

/// Whether two messages say the same.
pub fn put(day: &mut Day, m: Message, who: Who) -> bool {
    if let Some(p) = day.people.iter_mut().find(|p| p.name == who.name) {
        if !who.email.is_empty() {
            p.email = who.email;
        }
    } else {
        day.people.push(who);
    }
    match day.messages.iter_mut().find(|x| x.id == m.id) {
        Some(x) => {
            *x = m;
            false
        }
        None => {
            day.messages.push(m);
            true
        }
    }
}

/// A message's words: its own, then what a program put in its cards.
pub fn words(p: &Post) -> String {
    let mut out = vec![p.message.trim().to_string()];
    for a in p.props["attachments"].as_array().into_iter().flatten() {
        let field = |k: &str| a[k].as_str().map(str::trim).unwrap_or_default();
        let before = out.len();
        for k in ["pretext", "title", "text"] {
            if !field(k).is_empty() {
                out.push(field(k).to_string());
            }
        }
        for f in a["fields"].as_array().into_iter().flatten() {
            let (t, v) = (
                f["title"].as_str().unwrap_or_default(),
                match &f["value"] {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    v => v.to_string(),
                },
            );
            if !v.trim().is_empty() {
                out.push(format!("{t}: {v}").trim_start_matches(": ").to_string());
            }
        }
        if out.len() == before && !field("fallback").is_empty() {
            out.push(field("fallback").to_string());
        }
    }
    out.retain(|l| !l.is_empty());
    out.join("\n")
}

/// A name that's safe as a file's or a folder's on any system.
pub fn safe(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let words = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = words.chars().take(80).collect();
    let short = short.trim_matches(['.', ' ']);
    if short.is_empty() {
        "file".into()
    } else {
        short.into()
    }
}

/// What a file sent on a day is kept as: `2026-12-30 plan (a1b2c3).pdf`.
pub fn file_name(day: NaiveDate, id: &str, name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let (stem, ext) = match last.rsplit_once('.') {
        Some((s, e))
            if !s.is_empty()
                && (1..=10).contains(&e.len())
                && e.bytes().all(|b| b.is_ascii_alphanumeric()) =>
        {
            (s, format!(".{e}"))
        }
        _ => (last, String::new()),
    };
    format!("{day} {} ({}){ext}", safe(stem), short(id))
}

/// The first letters of an id.
pub fn short(id: &str) -> String {
    id.chars()
        .filter(char::is_ascii_alphanumeric)
        .take(6)
        .collect()
}

/// A place for a file while it comes (hidden, so nothing takes it in half written).
pub fn part(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!(".{}.{}.part", short(id), std::process::id()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn folder(name: &str) -> Folder {
        let dir =
            std::env::temp_dir().join(format!("fusion-mm-days-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Folder {
            dir,
            server: "Acme".into(),
            chat: "Garden".into(),
            label: "Garden".into(),
        }
    }

    fn msg(id: &str, ms: i64, text: &str) -> Message {
        Message {
            id: id.into(),
            at: day_of(ms).1,
            ms,
            from: "Ada".into(),
            text: text.into(),
            ..Message::default()
        }
    }

    #[test]
    fn a_day_is_written_only_when_it_changed() {
        let f = folder("same");
        let ms = 1_798_581_000_000;
        let day = day_of(ms).0;
        let who = || Who {
            name: "Ada".into(),
            email: "ada@example.com".into(),
        };
        let mut d = f.load(day).unwrap();
        assert!(put(&mut d, msg("b", ms + 1, "later"), who()));
        assert!(put(&mut d, msg("a", ms, "Hello"), who()));
        assert!(f.store(day, d).unwrap());
        let mut d = f.load(day).unwrap();
        assert_eq!(
            (d.messages[0].id.as_str(), d.chat.as_str()),
            ("a", "Garden")
        );
        assert!(!put(&mut d, msg("a", ms, "Hello"), who()));
        assert!(!f.store(day, d).unwrap(), "the same again");
        let mut d = f.load(day).unwrap();
        put(&mut d, msg("a", ms, "Hello all"), who());
        assert!(f.store(day, d).unwrap(), "an edit");
        assert_eq!(f.home_of("a", ms).unwrap(), day);
        assert_eq!(
            f.home_of("a", ms + 86_400_000).unwrap(),
            day,
            "the day beside"
        );
        let head = std::fs::read(f.path(day)).unwrap();
        assert!(String::from_utf8_lossy(&head[..40]).contains("\"fusion_chat\": 1"));
        let mut d = f.load(day).unwrap();
        d.messages.clear();
        assert!(f.store(day, d).unwrap());
        assert!(!f.path(day).exists(), "everything in it was deleted");
        std::fs::remove_dir_all(&f.dir).unwrap();
    }

    #[test]
    fn names_are_only_names() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 30).unwrap();
        assert_eq!(
            file_name(d, "abcdefgh", "../../plan: v2.pdf"),
            "2026-12-30 plan v2 (abcdef).pdf"
        );
        assert_eq!(
            file_name(d, "abcdefgh", "Makefile"),
            "2026-12-30 Makefile (abcdef)"
        );
        assert_eq!(safe("..\u{0}/ "), "file");
        assert_eq!(safe("Garden / Shed"), "Garden Shed");
    }

    #[test]
    fn a_card_reads_as_words() {
        let p = Post {
            props: json!({"attachments": [{"fallback": "x", "title": "Build 7", "text": "failed", "fields": [{"title": "Branch", "value": "main"}]},
                                          {"fallback": "only this"}]}),
            ..Post::default()
        };
        assert_eq!(words(&p), "Build 7\nfailed\nBranch: main\nonly this");
    }
}
