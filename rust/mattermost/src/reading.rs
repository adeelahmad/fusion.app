//! The channels read: what's new, changed or deleted since the last look, and, the first time, their past, page by
//! page from the newest (each page kept as it comes, so a stop part way goes on from there).

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use chrono::NaiveDate;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::client::{ApiError, Client, PAGE, Post, SINCE, User};
use crate::days::{self, Folder, Message, Sent, Who, day_of};
use crate::settings::{Chosen, FOLDER, Read, Server, Whose};
use crate::{Mattermost, ms, pause};

/// The largest file taken from a message.
const FILE_BYTES: u64 = 500 << 20;
/// Changes are asked for again from this long before the last one seen: one written slowly isn't missed.
const OVERLAP: i64 = 5_000;

/// Why a channel's reading ended early.
enum Halt {
    /// Fusion was stopped or paused, or the settings changed: it goes on later.
    Stopped,
    /// The token isn't taken.
    Refused(String),
    Wrong(String),
}

impl From<ApiError> for Halt {
    fn from(e: ApiError) -> Halt {
        if e.refused() {
            Halt::Refused(e.said)
        } else {
            Halt::Wrong(e.said)
        }
    }
}

impl From<String> for Halt {
    fn from(e: String) -> Halt {
        Halt::Wrong(e)
    }
}

/// One server's channels, as one account or bot sees them.
struct Reader<'a> {
    fusion: &'a Mattermost,
    server: &'a Server,
    client: Client,
    /// Everybody seen, by id.
    people: HashMap<String, User>,
    stop: &'a CancellationToken,
}

impl Mattermost {
    /// Reads a server's channels as they need it, until it's stopped.
    pub(crate) async fn read_on(
        self: Arc<Self>,
        id: String,
        stop: CancellationToken,
        look: Arc<Notify>,
    ) {
        let mut asked = false;
        loop {
            // (both see the same settings: a change starts this anew)
            if let Ok(s) = self.server(&id) {
                for whose in [Whose::Account, Whose::Bot] {
                    self.read_as(&s, whose, asked, &stop).await;
                }
            }
            asked = tokio::select! {
                () = stop.cancelled() => return,
                () = look.notified() => true,
                () = tokio::time::sleep(self.timing.look) => false,
            };
        }
    }

    async fn read_as(&self, s: &Server, whose: Whose, asked: bool, stop: &CancellationToken) {
        let bot = whose == Whose::Bot;
        if if bot {
            s.bot.is_none()
        } else {
            s.account.is_none()
        } {
            return;
        }
        // (the bot's own state is told by its live connection)
        let tell = |state: &str, why: &str| {
            if !bot {
                self.set_live(&s.id, |l| {
                    l.account = state.into();
                    l.account_error = why.into();
                });
            }
        };
        if self.host.paused() {
            return;
        }
        let listed = match self.client(s, whose) {
            Ok(c) => c.channels().await.map(|l| (c, l)),
            Err(e) => return tell("refused", &e),
        };
        let (client, listed) = match listed {
            Ok(l) => l,
            Err(e) if e.refused() => {
                let why = if s.session {
                    "Your sign-in has ended. Sign in again."
                } else {
                    "The server doesn't take this token any more. Paste a new one."
                };
                return tell("refused", why);
            }
            Err(e) => return tell("retrying", &e.said),
        };
        tell("on", "");
        let mut r = Reader {
            fusion: self,
            server: s,
            client,
            people: HashMap::new(),
            stop,
        };
        let mut wrote = false;
        for c in s.channels.iter().filter(|c| c.bot == bot) {
            if stop.is_cancelled() {
                break;
            }
            let was = self.progress(s, c);
            let Some(there) = listed.iter().find(|l| l.id == c.id) else {
                let why = "Not in this channel any more, so nothing new comes from it.";
                self.keep(s, c, |r| r.error = Some(why.into()));
                continue;
            };
            let (t, newest) = (ms(), there.last_post_at);
            let long = t - was.looked >= as_ms(self.timing.longest);
            let quiet = newest > was.newest && t - newest >= as_ms(self.timing.quiet);
            // (an edit or a deletion doesn't show in the list: those are seen once an hour)
            if !(asked || !was.filled || long || quiet) {
                continue;
            }
            self.set_live(&s.id, |l| l.reading = Some(c.name.clone()));
            let went = r.channel(c, &mut wrote).await;
            self.set_live(&s.id, |l| l.reading = None);
            match went {
                Ok(()) => self.keep(s, c, |r| {
                    r.error = None;
                    r.looked = t;
                    r.newest = newest;
                }),
                Err(Halt::Stopped) => break,
                Err(Halt::Refused(why)) => {
                    tell("refused", &why);
                    break;
                }
                Err(Halt::Wrong(why)) => {
                    self.say(&format!("{} on {}: {why}", c.name, s.name));
                    self.keep(s, c, |r| r.error = Some(why));
                }
            }
        }
        if wrote {
            self.take_in().await;
        }
    }

    /// The folder watched and looked at.
    async fn take_in(&self) {
        let (host, folder) = (self.host.clone(), self.files.home.join(FOLDER));
        let went = tokio::task::spawn_blocking(move || host.take_in(&folder)).await;
        if let Ok(Err(e)) = went {
            self.say(&format!("what came can't be taken in: {e}"));
        }
    }

    fn progress(&self, s: &Server, c: &Chosen) -> Read {
        crate::lock(&self.state)
            .servers
            .get(&s.id)
            .and_then(|h| h.channels.get(&c.id))
            .cloned()
            .unwrap_or_default()
    }

    fn keep(&self, s: &Server, c: &Chosen, f: impl FnOnce(&mut Read)) {
        let went = self.with_state(|st| {
            f(st.servers
                .entry(s.id.clone())
                .or_default()
                .channels
                .entry(c.id.clone())
                .or_default());
        });
        if let Err(e) = went {
            // (the same messages are read again next time, which changes nothing)
            self.say(&e);
        }
    }
}

fn as_ms(d: std::time::Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

impl Reader<'_> {
    fn go_on(&self) -> Result<(), Halt> {
        if self.stop.is_cancelled() || self.fusion.host.paused() {
            return Err(Halt::Stopped);
        }
        self.fusion.host.room(0).map_err(Halt::Wrong)
    }

    fn folder(&self, c: &Chosen) -> Folder {
        let home: PathBuf = self.fusion.files.home.join(FOLDER);
        let host = self
            .server
            .url
            .split_once("://")
            .map_or(self.server.url.as_str(), |(_, h)| h);
        Folder {
            dir: home.join(days::safe(host)).join(&c.folder),
            server: self.server.name.clone(),
            chat: c.name.clone(),
            label: days::safe(&c.name),
        }
    }

    async fn channel(&mut self, c: &Chosen, wrote: &mut bool) -> Result<(), Halt> {
        self.go_on()?;
        let was = self.fusion.progress(self.server, c);
        if let Some(upto) = was.upto {
            self.news(c, upto, wrote).await?;
        }
        if !was.filled {
            self.past(c, was.before, wrote).await?;
        }
        Ok(())
    }

    /// What changed since the last look.
    async fn news(&mut self, c: &Chosen, upto: i64, wrote: &mut bool) -> Result<(), Halt> {
        let since = (upto - OVERLAP).max(0);
        let mut got = self.client.since(&c.id, since).await?;
        if got.len() >= SINCE {
            // more than the server gives at once: back from the newest instead
            got.clear();
            let mut before: Option<String> = None;
            loop {
                self.go_on()?;
                let page = self.client.page(&c.id, before.as_deref()).await?;
                let last = page.last().map(|p| (p.id.clone(), p.create_at));
                let whole = page.len() >= PAGE;
                let newest = page.iter().map(|p| p.update_at).max();
                self.write(c, page, wrote).await?;
                got.extend(newest.map(|u| Post {
                    update_at: u,
                    ..Post::default()
                }));
                match last {
                    Some((id, at)) if whole && at > since => before = Some(id),
                    _ => break,
                }
            }
        }
        let next = got.iter().map(|p| p.update_at).max().unwrap_or(0).max(upto);
        got.retain(|p| !p.id.is_empty());
        self.write(c, got, wrote).await?;
        self.fusion.keep(self.server, c, |r| r.upto = Some(next));
        Ok(())
    }

    /// Its past, from the newest message (or from where this got to) back to the moment it was asked from.
    async fn past(
        &mut self,
        c: &Chosen,
        mut before: Option<String>,
        wrote: &mut bool,
    ) -> Result<(), Halt> {
        loop {
            self.go_on()?;
            let page = self.client.page(&c.id, before.as_deref()).await?;
            let newest = page.iter().map(|p| p.update_at).max();
            let last = page.last().map(|p| (p.id.clone(), p.create_at));
            let done = page.len() < PAGE || last.as_ref().is_none_or(|(_, at)| *at < c.from);
            self.write(c, page, wrote).await?;
            before = last.map(|(id, _)| id).or(before);
            self.fusion.keep(self.server, c, |r| {
                if r.upto.is_none() {
                    r.upto = Some(newest.unwrap_or(c.from).max(c.from));
                }
                r.before = if done { None } else { before.clone() };
                r.filled = done;
            });
            if done {
                return Ok(());
            }
            if *wrote {
                // (a long past shows as it comes)
                self.fusion.take_in().await;
                *wrote = false;
            }
            if pause(self.stop, std::time::Duration::from_millis(50)).await {
                return Err(Halt::Stopped);
            }
        }
    }

    /// Everybody in these messages known by name.
    async fn meet(&mut self, posts: &[Post]) -> Result<(), Halt> {
        let mut new: Vec<String> = posts
            .iter()
            .filter(|p| p.delete_at == 0 && p.is_message())
            .map(|p| p.user_id.clone())
            .filter(|u| !u.is_empty() && !self.people.contains_key(u))
            .collect();
        new.sort();
        new.dedup();
        if new.is_empty() {
            return Ok(());
        }
        for u in self.client.users(&new).await? {
            self.people.insert(u.id.clone(), u);
        }
        Ok(())
    }

    fn who(&self, p: &Post) -> Who {
        let called = p.props["override_username"].as_str().map(str::trim);
        if let Some(n) = called.filter(|n| !n.is_empty() && p.by_program()) {
            return Who {
                name: n.into(),
                email: String::new(),
            };
        }
        match self.people.get(&p.user_id) {
            Some(u) => Who {
                name: u.name(),
                email: if u.is_bot {
                    String::new()
                } else {
                    u.email.trim().to_lowercase()
                },
            },
            None => Who {
                name: "Someone".into(),
                email: String::new(),
            },
        }
    }

    /// Messages put into their days' files: new ones and edits in, deleted ones out.
    async fn write(&mut self, c: &Chosen, posts: Vec<Post>, wrote: &mut bool) -> Result<(), Halt> {
        let bot = self.server.bot.as_ref().map(|b| b.id.clone());
        let posts: Vec<Post> = posts
            .into_iter()
            .filter(|p| p.create_at >= c.from && p.is_message() && bot.as_ref() != Some(&p.user_id))
            .collect();
        if posts.is_empty() {
            return Ok(());
        }
        self.meet(&posts).await?;
        let folder = self.folder(c);
        std::fs::create_dir_all(&folder.dir)
            .map_err(|e| format!("{} can't be made: {e}", folder.dir.display()))?;
        let mut by_day: BTreeMap<NaiveDate, Vec<Post>> = BTreeMap::new();
        for p in posts {
            let day = folder.home_of(&p.id, p.create_at)?;
            by_day.entry(day).or_default().push(p);
        }
        for (day, posts) in by_day {
            let mut d = folder.load(day)?;
            let (mut new, mut last) = (0, 0);
            for p in posts {
                if p.delete_at != 0 {
                    d.messages.retain(|m| m.id != p.id);
                    continue;
                }
                let had = d
                    .messages
                    .iter()
                    .find(|m| m.id == p.id)
                    .map(|m| m.files.clone())
                    .unwrap_or_default();
                let files = self.files(c, &folder, day, &p, &had).await?;
                let text = days::words(&p);
                if text.is_empty() && files.is_empty() {
                    continue;
                }
                let who = self.who(&p);
                let m = Message {
                    id: p.id.clone(),
                    at: day_of(p.create_at).1,
                    ms: p.create_at,
                    from: who.name.clone(),
                    text,
                    reply: !p.root_id.is_empty(),
                    files,
                };
                if days::put(&mut d, m, who) {
                    new += 1;
                    last = last.max(p.create_at);
                }
            }
            if folder.store(day, d)? {
                self.fusion.host.whole(&folder.path(day));
                *wrote = true;
            }
            if new > 0 {
                self.fusion.keep(self.server, c, |r| {
                    r.taken += new;
                    r.last = r.last.max(last);
                });
            }
        }
        Ok(())
    }

    /// A message's files, each fetched once.
    async fn files(
        &self,
        c: &Chosen,
        folder: &Folder,
        day: NaiveDate,
        p: &Post,
        had: &[Sent],
    ) -> Result<Vec<Sent>, Halt> {
        let mut out = Vec::new();
        let named = p.metadata.files.clone().unwrap_or_default();
        for id in p.file_ids.iter().flatten() {
            if let Some(h) = had.iter().find(|h| &h.id == id && h.kept.is_some()) {
                out.push(h.clone());
                continue;
            }
            let info = named.iter().find(|f| &f.id == id);
            let name = info.map_or("file", |f| f.name.as_str()).to_string();
            let size = info.map_or(0, |f| f.size);
            let mut sent = Sent {
                id: id.clone(),
                name: name.clone(),
                kept: None,
            };
            if c.files && size <= FILE_BYTES {
                self.go_on()?;
                self.fusion.host.room(size).map_err(Halt::Wrong)?;
                let part = days::part(&folder.dir, id);
                let to = days::file_name(day, id, &name);
                match self
                    .client
                    .file(id, &part, FILE_BYTES, self.fusion.host.locks(&name))
                    .await
                {
                    Ok(_) => {
                        self.fusion.host.whole(&part);
                        std::fs::rename(&part, folder.dir.join(&to))
                            .map_err(|e| format!("{to} wasn't kept: {e}"))?;
                        sent.kept = Some(to);
                    }
                    Err(e) => {
                        let _ = std::fs::remove_file(&part);
                        // (gone from the server, or not for this account: the message still comes in)
                        if !e.for_good() {
                            return Err(e.into());
                        }
                    }
                }
            }
            out.push(sent);
        }
        Ok(out)
    }
}
