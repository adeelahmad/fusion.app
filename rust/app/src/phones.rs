//! The iPhone and iPad app (ADR-139): pairing a phone, its own token, and the few things a paired phone may ask.
//!
//! The owner's side, behind the API's guard:
//! - `GET /api/phones`: the paired phones, the pairing under way, and the addresses a phone can reach Fusion at.
//! - `POST /api/phones/pair` (`{"name"}`, optional): a one-time code, as a link and a QR code, for 10 minutes.
//!   `DELETE /api/phones/pair` stops it.
//! - `PATCH /api/phones/{id}` (`{"name"}`, `{"clips"|"library"|"change": true|false}`): rename a phone, or what it may do:
//!   read the clipboard history (off until the owner turns it on for that phone), search and open the library, add to
//!   it and answer what's waiting. The last two are on for a phone paired from now on, off for one paired before.
//! - `DELETE /api/phones/{id}`: unpair a phone; its token stops working at once.
//!
//! The phone's side, `/phone/v1/…`, reached through the Cloudflare tunnel (the MCP server hands these calls over, as
//! webhooks') or the mesh. Every call but `pair` carries the phone's token (`Authorization: Bearer fph_…`):
//! - `POST /phone/v1/pair` (`{"code", "name", "model"}`): the code for a token, once.
//! - `GET /phone/v1/hello`: Fusion's version and its addresses now, so a phone follows them when they change.
//! - `DELETE /phone/v1/me`: the phone unpairs itself.
//! - the calls in [`PASSED`], answered by the app's own routes, each only for a phone that may: the dictionary's always,
//!   the clipboard history, the library and changes to it by the phone's own switches. Nothing else of Fusion is
//!   reachable with a phone's token.
//! - `POST /phone/v1/add?up=&from=&name=[&last=1]`: a recording, picture or file from the phone, in pieces (a tunnel takes
//!   100 MB at most in one request), kept in `<home>/from-devices/<day>/` and taken in like any other file. A recording's
//!   end also has `sha=&began=&about=` ([`crate::incoming`], ADR-157).
//!   `with=` on the last piece is what goes with it (`{"note", "people", "tags", "collection"}`, ADR-152), put on it once
//!   the library has it; `POST /phone/v1/with` (`{"kept", "with"}`) is the same for one that's there already.
//! - `GET /phone/v1/known?key=&size=`: whether Fusion has a file that's on the phone, by its content key, and which.
//!
//! A change carries an id of its own (`_once`), so one told again after its answer got lost counts once; and each call
//! may carry the number of the last takeover the phone heard of (`_turn`): a computer that another one replaced answers
//! 421, and the phone goes to the next address (ADR-156).
//! - `POST /phone/v1/sealed`: any of these, and its answer, locked so that nobody on the way reads it, the tunnel's
//!   operator included (ADR-170, `fusion-envelope`). Fusion's public key is in the pairing link; a phone paired before
//!   there was one learns it from `hello`. The key is `<home>/phones.key`, in the OS's secret store where it has one.
//! - `GET /phone/v1/lock`: Fusion's ML-KEM key, for the second lock on those calls (ADR-227). It's too long for a QR
//!   code, so the pairing link and `hello` have its hash, and a phone takes no other.
//!
//! Each namespace pairs its own phones: while another one is open, a phone is told so (409), not that it's unpaired.
//!
//! Only the tokens' SHA-256 is kept, in `<home>/phones.json`.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use fusion_config::Env;
use fusion_mcp::Mcp;
use fusion_mcp::server::HookHandler;
use fusion_mcp::settings::{random_b64, write_atomic};
use fusion_nodes::turn::{REPLACED, Turn, Turns};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::guard::{Guard, fail};
use crate::incoming::{self, Came, End, Incoming, Piece};
use crate::original::Original;

/// Where the paired phones are kept, in Fusion's home.
pub const FILE: &str = "phones.json";
/// Where a phone's calls are.
pub const PREFIX: &str = "/phone/v1/";
/// The ids of the changes phones told last, by phone, in Fusion's home.
const DONE: &str = "phone-changes.json";
/// How many of them are remembered for each phone.
const DONE_KEPT: usize = 500;
/// How long a pairing code works, in seconds.
pub const LIFE: i64 = 600;
const TOKEN_PREFIX: &str = "fph_";
const MAX_PHONES: usize = 50;
/// The longest body a phone sends (a batch of dictionary entries).
const MAX_BODY: usize = 1024 * 1024;
/// The calls that carry what was said, as sound, and the longest of it (2 minutes and a bit, 16 kHz).
const HEARD: &str = "heard";
const LANGUAGE: &str = "language";
const MAX_SOUND: usize = 4 * 1024 * 1024;

/// The calls that answer with a file's words: a filed paper's hidden number shows in none of them (ADR-148). All of
/// them only read: what a phone writes back is never masked.
const WORDS: &[&str] = &["text", "search", "answer"];
/// The longest answer read whole to hide something in it.
const MAX_WORDS: usize = 32 * 1024 * 1024;

/// What a phone must be allowed for a call.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Needs {
    /// Paired is enough: the keyboard's own calls.
    Pairing,
    Clips,
    Library,
    Change,
}

/// What a phone may ask beyond its own pairing: `(method, its path, the app's route that answers, what it needs)`. The
/// route's `{x}` is the phone's `?x=`, the rest of the query goes along (ADR-138, ADR-139, ADR-142).
pub const PASSED: &[(&str, &str, &str, Needs)] = &[
    ("GET", "changes", "/api/dictionary/changes", Needs::Pairing),
    ("POST", "push", "/api/dictionary/push", Needs::Pairing),
    ("GET", "archive", "/api/dictionary/archive", Needs::Pairing),
    // (the games, ADR-224: what Fusion asks about, the answers, and the person's own AI)
    ("GET", "questions", "/api/questions", Needs::Library),
    ("GET", "town", "/api/questions/people", Needs::Library),
    ("POST", "said", "/api/questions/{id}/answer", Needs::Change),
    ("POST", "unsay", "/api/questions/undo", Needs::Change),
    ("GET", "yourai", "/api/your-ai", Needs::Library),
    ("POST", "yourai", "/api/your-ai", Needs::Change),
    ("GET", "clips", "/api/clips", Needs::Clips),
    // (one clip whole, its picture or its full text)
    ("GET", "clip", "/api/clips/{id}/content", Needs::Clips),
    ("GET", "search", "/api/search/all", Needs::Library),
    ("GET", "complete", "/api/search/complete", Needs::Library),
    ("GET", "tools", "/api/search/language", Needs::Library),
    ("GET", "answer", "/api/search/answer", Needs::Library),
    ("GET", "item", "/api/resources/{id}", Needs::Library),
    // (a conversation: it only reads the library, whatever it's asked, and what's said to it is heard and not kept)
    ("POST", "talk", "/api/talk", Needs::Library),
    ("GET", "talk", "/api/talk/{id}", Needs::Library),
    ("DELETE", "talk", "/api/talk/{id}", Needs::Library),
    ("POST", HEARD, "/api/voice/transcribe", Needs::Library),
    ("POST", LANGUAGE, "/api/voice/language", Needs::Library),
    ("GET", "text", "/api/resources/{id}/reader", Needs::Library),
    (
        "GET",
        "frames",
        "/api/resources/{id}/frames",
        Needs::Library,
    ),
    ("GET", "file", "/api/resources/{id}/file", Needs::Library),
    (
        "GET",
        "picture",
        "/api/resources/{id}/derivatives/{did}/file",
        Needs::Library,
    ),
    // (a recording by its number: its page, and its sound or video)
    ("GET", "recording", "/api/files/{id}", Needs::Library),
    ("GET", "sound", "/media/{id}", Needs::Library),
    // (whether its video can be shown now)
    ("GET", "film", "/api/files/{id}/video", Needs::Library),
    // (a long video in pieces, ADR-212: a recording's, and that of a file that isn't one)
    ("GET", "stream", "/media/{id}/stream/{part}", Needs::Library),
    (
        "GET",
        "pieces",
        "/api/resources/{id}/stream/{part}",
        Needs::Library,
    ),
    ("GET", "clean", "/api/files/{id}/clean", Needs::Library),
    // (its chapters, whose voices its unnamed ones are like, and itself as a file of another kind)
    (
        "GET",
        "chapters",
        "/api/files/{id}/chapters",
        Needs::Library,
    ),
    (
        "GET",
        "alike",
        "/api/files/{id}/speakers/matches",
        Needs::Library,
    ),
    ("GET", "export", "/api/files/{id}/export", Needs::Library),
    // (what the AI wrote, what it can write, and how that's going)
    ("GET", "doc", "/api/docs/{id}", Needs::Library),
    ("GET", "written", "/api/docs/{id}/download", Needs::Library),
    ("GET", "workflows", "/api/ai/workflows", Needs::Library),
    ("GET", "job", "/api/jobs/{id}", Needs::Library),
    ("GET", "voices", "/api/voices", Needs::Library),
    // (its photos by day, as they're shown, and this day in other years: ADR-195)
    ("GET", "photos", "/api/gallery/items", Needs::Library),
    ("GET", "photodays", "/api/gallery", Needs::Library),
    ("GET", "photo", "/api/gallery/item/{ref}", Needs::Library),
    (
        "GET",
        "photosmall",
        "/api/gallery/small/{ref}",
        Needs::Library,
    ),
    (
        "GET",
        "photofull",
        "/api/gallery/full/{ref}",
        Needs::Library,
    ),
    (
        "GET",
        "photolive",
        "/api/gallery/live/{ref}",
        Needs::Library,
    ),
    ("GET", "photopast", "/api/gallery/memories", Needs::Library),
    ("GET", "photosof", "/api/gallery/explore", Needs::Library),
    ("POST", "photoaway", "/api/gallery/archive", Needs::Change),
    ("GET", "faces", "/api/faces", Needs::Library),
    ("GET", "looks", "/api/faces/suggestions", Needs::Library),
    ("GET", "person", "/api/people/{name}", Needs::Library),
    ("GET", "waiting", "/api/approvals", Needs::Library),
    ("GET", "watching", "/api/watch", Needs::Library),
    // (Siri's "catch me up", ADR-149)
    ("GET", "catchup", "/api/catch-up", Needs::Library),
    // (the folders on this computer, the trash and what's starred: ADR-194. Nothing is deleted for good from a phone)
    ("GET", "places", "/api/files/places", Needs::Library),
    ("GET", "folder", "/api/files/in", Needs::Library),
    ("GET", "folders", "/api/files/folders", Needs::Library),
    ("GET", "starred", "/api/files/starred", Needs::Library),
    ("GET", "trash", "/api/files/trash", Needs::Library),
    ("GET", "shared", "/api/files/shared", Needs::Library),
    ("POST", "share", "/api/files/share", Needs::Change),
    ("DELETE", "share", "/api/files/share/{link}", Needs::Change),
    ("GET", "save", "/api/files/download", Needs::Library),
    ("POST", "folder", "/api/files/folder", Needs::Change),
    ("POST", "refile", "/api/files/rename", Needs::Change),
    ("POST", "move", "/api/files/move", Needs::Change),
    ("POST", "star", "/api/files/star", Needs::Change),
    ("POST", "trash", "/api/files/trash", Needs::Change),
    ("POST", "restore", "/api/files/restore", Needs::Change),
    // (to-dos, and the projects and areas they're in: ADR-163)
    ("GET", "todos", "/api/todos", Needs::Library),
    ("POST", "todo", "/api/todos", Needs::Change),
    ("PATCH", "todo", "/api/todos/{id}", Needs::Change),
    ("DELETE", "todo", "/api/todos/{id}", Needs::Change),
    ("GET", "alerts", "/api/notifications", Needs::Library),
    (
        "POST",
        "approve",
        "/api/approvals/{id}/answer",
        Needs::Change,
    ),
    ("POST", "name", "/api/faces/name", Needs::Change),
    ("POST", "notthem", "/api/faces/reject", Needs::Change),
    ("POST", "write", "/api/ai/run", Needs::Change),
    ("DELETE", "doc", "/api/docs/{id}", Needs::Change),
    // (a recording's title, notes, speakers and lines)
    ("PATCH", "about", "/api/files/{id}/meta", Needs::Change),
    ("POST", "note", "/api/files/{id}/notes", Needs::Change),
    ("PATCH", "noted", "/api/notes/{nid}", Needs::Change),
    ("DELETE", "noted", "/api/notes/{nid}", Needs::Change),
    ("POST", "speaker", "/api/speakers/name", Needs::Change),
    ("POST", "unname", "/api/speakers/unname", Needs::Change),
    (
        "PATCH",
        "line",
        "/api/files/{id}/segments/{idx}",
        Needs::Change,
    ),
    (
        "DELETE",
        "line",
        "/api/files/{id}/segments/{idx}",
        Needs::Change,
    ),
    ("POST", "lines", "/api/files/{id}/apply", Needs::Change),
    ("POST", "undo", "/api/files/{id}/undo", Needs::Change),
    // (what waits for its owner: guesses at whose a voice is, homes, kinds, email, doubles, answers to check)
    (
        "GET",
        "sounds",
        "/api/voices/{name}/suggestions",
        Needs::Library,
    ),
    ("GET", "homes", "/api/homes", Needs::Library),
    ("GET", "homeless", "/api/homes/needs", Needs::Library),
    ("GET", "kinds", "/api/kinds", Needs::Library),
    ("GET", "kindless", "/api/kinds/needs", Needs::Library),
    ("GET", "mail", "/api/mail/inbox", Needs::Library),
    ("GET", "doubles", "/api/graph/duplicates", Needs::Library),
    ("GET", "sets", "/api/datasets", Needs::Library),
    ("GET", "same", "/api/same", Needs::Library),
    ("GET", "speakers", "/api/speakers", Needs::Library),
    ("GET", "clipsof", "/api/voices/{name}/clips", Needs::Library),
    (
        "POST",
        "voiceis",
        "/api/voices/{name}/prints",
        Needs::Change,
    ),
    (
        "POST",
        "notvoice",
        "/api/voices/{name}/reject",
        Needs::Change,
    ),
    (
        "POST",
        "voiceagain",
        "/api/voices/{name}/unreject",
        Needs::Change,
    ),
    ("POST", "faceagain", "/api/faces/unreject", Needs::Change),
    ("POST", "rename", "/api/voices/{name}/rename", Needs::Change),
    ("PUT", "home", "/api/homes/file", Needs::Change),
    ("PUT", "kind", "/api/kinds/classify", Needs::Change),
    (
        "POST",
        "mailkeep",
        "/api/mail/inbox/{id}/import",
        Needs::Change,
    ),
    (
        "POST",
        "mailleave",
        "/api/mail/inbox/{id}/leave",
        Needs::Change,
    ),
    (
        "POST",
        "double",
        "/api/graph/duplicates/{a}/{b}",
        Needs::Change,
    ),
    (
        "POST",
        "undouble",
        "/api/graph/duplicates/undo",
        Needs::Change,
    ),
    (
        "POST",
        "homeguesses",
        "/api/homes/suggestions",
        Needs::Change,
    ),
    ("POST", "kindguesses", "/api/kinds/guesses", Needs::Change),
    ("POST", "seen", "/api/notifications/read", Needs::Change),
    // (how things are put in order, and the people, places and topics files are about)
    ("GET", "inhome", "/api/homes/{id}", Needs::Library),
    ("GET", "homeof", "/api/homes/of", Needs::Library),
    ("GET", "collections", "/api/collections", Needs::Library),
    ("GET", "collection", "/api/collections/{id}", Needs::Library),
    (
        "GET",
        "things",
        "/api/collections/{id}/things",
        Needs::Library,
    ),
    ("GET", "holds", "/api/collections/kinds", Needs::Library),
    ("GET", "tags", "/api/tags", Needs::Library),
    (
        "GET",
        "about",
        "/api/resources/{id}/metadata",
        Needs::Library,
    ),
    ("GET", "day", "/api/day", Needs::Library),
    ("GET", "map", "/api/graph", Needs::Library),
    ("GET", "thing", "/api/graph/node/{nid}", Needs::Library),
    ("GET", "fields", "/api/field-values", Needs::Library),
    ("PUT", "fields", "/api/field-values", Needs::Change),
    ("GET", "kindof", "/api/kinds/of", Needs::Library),
    ("GET", "words", "/api/words", Needs::Library),
    ("GET", "merges", "/api/voices/{name}/merges", Needs::Library),
    (
        "GET",
        "catchupwith",
        "/api/catch-up/person/{name}",
        Needs::Library,
    ),
    ("POST", "homes", "/api/homes", Needs::Change),
    // (words the archive suggests for the dictionary)
    ("GET", "ideas", "/api/dictionary/ideas", Needs::Library),
    ("POST", "idea", "/api/dictionary", Needs::Change),
    (
        "POST",
        "skipidea",
        "/api/dictionary/ideas/skip",
        Needs::Change,
    ),
    // (the keyboard's pencil: a text rewritten, and the templates for that, ADR-174)
    ("GET", "writing", "/api/writing", Needs::Library),
    ("POST", "reword", "/api/writing/run", Needs::Library),
    ("GET", "reworded", "/api/writing/run/{id}", Needs::Library),
    ("POST", "template", "/api/writing", Needs::Change),
    ("PATCH", "template", "/api/writing/{id}", Needs::Change),
    ("DELETE", "template", "/api/writing/{id}", Needs::Change),
    ("PATCH", "inhome", "/api/homes/{id}", Needs::Change),
    ("DELETE", "inhome", "/api/homes/{id}", Needs::Change),
    (
        "POST",
        "lookedover",
        "/api/homes/{id}/reviewed",
        Needs::Change,
    ),
    ("POST", "collections", "/api/collections", Needs::Change),
    (
        "PATCH",
        "collection",
        "/api/collections/{id}",
        Needs::Change,
    ),
    (
        "DELETE",
        "collection",
        "/api/collections/{id}",
        Needs::Change,
    ),
    ("POST", "collect", "/api/resources/collect", Needs::Change),
    ("POST", "tag", "/api/resources/{id}/tags", Needs::Change),
    ("PATCH", "thing", "/api/graph/entities/{id}", Needs::Change),
    ("POST", "firstkinds", "/api/kinds/seed", Needs::Change),
    ("POST", "merge", "/api/people/merge", Needs::Change),
    ("POST", "unmerge", "/api/merges/{id}/undo", Needs::Change),
    ("POST", "caught", "/api/catch-up/items", Needs::Change),
    ("PATCH", "caught", "/api/catch-up/items/{id}", Needs::Change),
    (
        "DELETE",
        "caught",
        "/api/catch-up/items/{id}",
        Needs::Change,
    ),
    // (the people, tags and collections to pick from for something shared)
    ("GET", "choices", "/api/sent/choices", Needs::Library),
    // (documents about people, and family, ADR-148: never a hidden number, which only the computer shows)
    ("GET", "papers", "/api/papers", Needs::Library),
    ("GET", "paper", "/api/papers/{id}", Needs::Library),
    ("PUT", "paper", "/api/papers/{id}", Needs::Change),
    ("POST", "paperis", "/api/papers/{id}/state", Needs::Change),
    ("POST", "papersare", "/api/papers/state", Needs::Change),
    ("POST", "paperlook", "/api/papers/look", Needs::Change),
    ("GET", "papersetup", "/api/papers/setup", Needs::Library),
    ("PUT", "papersection", "/api/papers/sections", Needs::Change),
    (
        "DELETE",
        "papersection",
        "/api/papers/sections",
        Needs::Change,
    ),
    ("PUT", "papertype", "/api/papers/types", Needs::Change),
    ("DELETE", "papertype", "/api/papers/types", Needs::Change),
    // (birthdays and other days, ADR-193)
    ("GET", "dates", "/api/dates", Needs::Library),
    ("POST", "dates", "/api/dates", Needs::Change),
    ("GET", "date", "/api/dates/{id}", Needs::Library),
    ("PUT", "date", "/api/dates/{id}", Needs::Change),
    ("DELETE", "date", "/api/dates/{id}", Needs::Change),
    ("POST", "notdate", "/api/dates/no", Needs::Change),
    ("GET", "family", "/api/family", Needs::Library),
    ("POST", "tie", "/api/family/ties", Needs::Change),
    ("DELETE", "tie", "/api/family/ties/{id}", Needs::Change),
    ("POST", "nottie", "/api/family/no", Needs::Change),
];
/// The phone's own way to add a file.
const ADD: &str = "add";
/// Its way to ask whether Fusion has a file.
const KNOWN: &str = "known";
/// Its way to say what goes with a file that Fusion has already: a note, people, tags and a collection.
const WITH: &str = "with";
/// Its way to ask any of these with the whole call and its answer locked.
const SEALED: &str = "sealed";
/// Fusion's own pair of keys for that, one for every space.
const KEY: &str = "phones.key";
/// Fusion's ML-KEM key, for whoever asks: it's a public one.
const LOCK: &str = "lock";
/// Where what phones add is kept, in Fusion's home: a folder for each day.
pub const ADDED: &str = "from-devices";
/// The longest piece of a file in one call.
const MAX_PIECE: usize = 16 * 1024 * 1024;

/// Where a phone's file is: `<day>/<name>` under what phones added, and nowhere else.
fn added_at(home: &Path, kept: &str) -> Option<PathBuf> {
    let (day, name) = kept.split_once('/')?;
    let plain =
        |p: &str| !p.is_empty() && !p.starts_with('.') && !p.contains(['/', '\\', ':', '\0']);
    let at = home.join(ADDED).join(day).join(name);
    (plain(day) && plain(name) && at.is_file()).then_some(at)
}

/// A file from a phone goes to the folder the person chose there (ADR-194). Where it is now.
fn placed(came: &mut Came, into: &str) -> Result<(), String> {
    let place = crate::place::get();
    let api = fusion_reads::api::shared(place.env.clone(), place.config.clone(), place.db.clone());
    let to = (|| {
        let st = api.store()?;
        let roots = fusion_files::roots::roots(&api, &st)?;
        let to = roots.folder(into)?;
        fusion_files::change::move_to(&st, &roots, &came.path.to_string_lossy(), &to)
    })()
    .map_err(|e: fusion_config::PyError| e.message)?;
    came.path = to;
    fusion_files::api::tell(&api);
    // (its end may be sent again, when this answer is lost)
    came.write().map_err(|(_, why)| why)
}

/// What was said with a file goes on it once the library has it, as with anything sent to Fusion (ADR-152).
fn goes_with(home: &Path, with: fusion_send::With, path: &Path) -> Result<(), String> {
    if with.is_empty() {
        return Ok(());
    }
    let what = fusion_send::Sent {
        with,
        ..fusion_send::Sent::from("phone")
    };
    fusion_send::Outbox::of(home).kept(what, path).map(|_| ())
}

/// A call from a phone: its own token is the check, not the sign-in.
pub fn is_phone_call(path: &str) -> bool {
    path.strip_prefix(PREFIX).is_some_and(|p| {
        ["pair", "hello", "me", LOCK, ADD, KNOWN, WITH, SEALED].contains(&p)
            || PASSED.iter().any(|(_, at, ..)| *at == p)
    })
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Phone {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub model: String,
    /// The token's SHA-256.
    pub token: String,
    pub added: i64,
    #[serde(default)]
    pub seen: i64,
    /// It may read the clipboard history.
    #[serde(default)]
    pub clips: bool,
    /// It may search and open the library.
    #[serde(default)]
    pub library: bool,
    /// It may add files, name faces and answer what waits.
    #[serde(default)]
    pub change: bool,
}

impl Phone {
    fn may(&self, n: Needs) -> Result<(), &'static str> {
        match n {
            Needs::Clips if !self.clips => Err(
                "The clipboard history is off for this phone. Turn it on in Settings › iPhone and iPad.",
            ),
            Needs::Library if !self.library => Err(
                "This device can't open your library. On your computer, turn on Library for it in Settings › iPhone and iPad.",
            ),
            Needs::Change if !self.change => Err(
                "This device can look but not change anything. On your computer, turn on Add and change for it in Settings › iPhone and iPad.",
            ),
            _ => Ok(()),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    phones: Vec<Phone>,
}

struct Pairing {
    code: String,
    name: String,
    expires: i64,
    /// The phone that took the code.
    phone: Option<String>,
}

/// The paired phones and the pairing under way.
pub struct Phones {
    home: PathBuf,
    pairing: Mutex<Option<Pairing>>,
    /// Held over each read-change-write of the file.
    file: Mutex<()>,
    /// The changes being made now, by phone and id.
    going: Mutex<HashSet<(String, String)>>,
}

/// A change with an id of its own, while it's made.
struct Once<'a> {
    phones: &'a Phones,
    of: (String, String),
}

impl Drop for Once<'_> {
    fn drop(&mut self) {
        lock(&self.phones.going).remove(&self.of);
    }
}

type Done = BTreeMap<String, Vec<String>>;

impl Phones {
    fn done(&self) -> Done {
        std::fs::read(self.home.join(DONE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// Before a change is made. Err: it was made before (true), or it's being made right now (false).
    fn once(&self, phone: &str, id: &str) -> Result<Once<'_>, bool> {
        let of = (phone.to_string(), id.to_string());
        if !lock(&self.going).insert(of.clone()) {
            return Err(false);
        }
        let once = Once { phones: self, of };
        let made = self
            .done()
            .get(phone)
            .is_some_and(|l| l.iter().any(|d| d == id));
        if made { Err(true) } else { Ok(once) }
    }
}

impl Once<'_> {
    /// It was made: remember its id.
    fn made(&self) {
        let (phone, id) = &self.of;
        let _held = lock(&self.phones.file);
        let mut all = self.phones.done();
        let l = all.entry(phone.clone()).or_default();
        l.push(id.clone());
        let old = l.len().saturating_sub(DONE_KEPT);
        l.drain(..old);
        let saved = serde_json::to_string(&all)
            .map_err(|e| e.to_string())
            .and_then(|t| write_atomic(&self.phones.home.join(DONE), &t, true));
        if let Err(e) = saved {
            eprintln!("phones: {DONE}: {e}");
        }
    }
}

/// `3.00000000000000ee`: a takeover's number and id.
fn turn_of(text: &str) -> Option<Turn> {
    let (n, id) = text.split_once('.')?;
    let hex = id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit());
    Some(Turn {
        n: n.parse().ok().filter(|n| hex && *n < 1 << 53)?,
        id: id.into(),
    })
}

fn asked(req: &Request, name: &str) -> Option<String> {
    form_urlencoded::parse(req.uri().query()?.as_bytes())
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) fn digest(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Equal, in time that doesn't depend on where they differ.
pub(crate) fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

pub(crate) fn random(bytes: usize) -> Result<String, String> {
    random_b64(bytes, base64::engine::general_purpose::URL_SAFE_NO_PAD)
}

/// A name as it's kept: one line, at most 60 characters.
pub(crate) fn tidy(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    words.join(" ").chars().take(60).collect()
}

/// What an iPhone's own player fetches by itself: it sends a cookie, not a header of ours.
const PLAYED: [&str; 2] = ["sound", "file"];
const COOKIE: &str = "fusion_phone=";
/// How many pixels a small picture has at most on a side, and how big one may be to be made small here.
const SMALL: u32 = 480;
const MAX_PICTURE: usize = 64 * 1024 * 1024;

/// The token from the player's cookie, put where the rest of the calls have it.
fn player_token(headers: &mut HeaderMap) {
    if headers.contains_key(header::AUTHORIZATION) {
        return;
    }
    let token = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(COOKIE))
        .and_then(|t| header::HeaderValue::from_str(&format!("Bearer {t}")).ok());
    if let Some(t) = token {
        headers.insert(header::AUTHORIZATION, t);
    }
}

/// A picture's answer made small, for a list on a phone; as it was when it can't be.
async fn small(r: Response, near: Option<[f32; 4]>) -> Response {
    let (mut head, body) = r.into_parts();
    let picture = head
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("image/"));
    let length = head
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse::<usize>().ok());
    if head.status != StatusCode::OK || !picture || length.is_none_or(|n| n > MAX_PICTURE) {
        return Response::from_parts(head, body);
    }
    let Ok(all) = axum::body::to_bytes(body, MAX_PICTURE).await else {
        return fail(StatusCode::BAD_GATEWAY, "This picture couldn't be read.");
    };
    let from = all.clone();
    let made = tokio::task::spawn_blocking(move || match near {
        Some(at) => fusion_images::decode::near(&from, at, SMALL),
        None => fusion_images::decode::small(&from, SMALL),
    })
    .await
    .ok()
    .flatten();
    let Some(jpeg) = made else {
        return Response::from_parts(head, Body::from(all));
    };
    head.headers.remove(header::ETAG);
    head.headers.remove(header::ACCEPT_RANGES);
    head.headers
        .insert(header::CONTENT_LENGTH, jpeg.len().into());
    head.headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("image/jpeg"),
    );
    Response::from_parts(head, Body::from(jpeg))
}

/// `near=0.1,0.2,0.05,0.1`: the part of the picture that's asked about, for a small one.
fn near(query: &str) -> Option<[f32; 4]> {
    let said = query.split('&').find_map(|p| p.strip_prefix("near="))?;
    let all: Vec<f32> = said
        .split(',')
        .map(|n| n.parse().ok().filter(|n| (0.0..=1.0).contains(n)))
        .collect::<Option<_>>()?;
    all.try_into().ok()
}

/// An answer with what the owner keeps hidden taken out of its words.
async fn hiding(r: Response) -> Response {
    let (mut head, body) = r.into_parts();
    let json = head
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"));
    if !json {
        return Response::from_parts(head, body);
    }
    let read = match axum::body::to_bytes(body, MAX_WORDS).await {
        Ok(all) => serde_json::from_slice::<Value>(&all).ok(),
        Err(_) => None,
    };
    let Some(mut v) = read else {
        return fail(StatusCode::BAD_GATEWAY, "This answer couldn't be read.");
    };
    // (reading what's hidden may ask the catalogue)
    let hid = tokio::task::spawn_blocking(move || {
        hide(&mut v);
        v
    });
    let Ok(v) = hid.await else {
        return fail(StatusCode::BAD_GATEWAY, "This answer couldn't be read.");
    };
    head.headers.remove(header::CONTENT_LENGTH);
    head.headers.remove(header::ETAG);
    Response::from_parts(head, Body::from(v.to_string()))
}

fn hide(v: &mut Value) {
    match v {
        Value::String(t) => {
            if let Some(m) = fusion_papers::hidden::mask_kept(t) {
                *t = m;
            }
        }
        Value::Array(a) => a.iter_mut().for_each(hide),
        Value::Object(o) => o.values_mut().for_each(hide),
        _ => {}
    }
}

/// The app's address for a phone's call: the route's `{x}` filled from the query, the rest of the query after it. None:
/// one is missing.
fn address(route: &str, query: &str) -> Option<String> {
    let mut path = route.to_string();
    let mut rest = form_urlencoded::Serializer::new(String::new());
    for (k, v) in form_urlencoded::parse(query.as_bytes()) {
        if matches!(&*k, "_once" | "_turn") {
            continue;
        }
        let hole = format!("{{{k}}}");
        if !path.contains(&hole) {
            rest.append_pair(&k, &v);
            continue;
        }
        // (one part of a path: never a way to another)
        if v.is_empty() || v == "." || v == ".." {
            return None;
        }
        let one: String = v
            .bytes()
            .map(|b| match b {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    char::from(b).to_string()
                }
                b => format!("%{b:02X}"),
            })
            .collect();
        path = path.replacen(&hole, &one, 1);
    }
    let rest = rest.finish();
    (!path.contains('{')).then(|| {
        if rest.is_empty() {
            path
        } else {
            format!("{path}?{rest}")
        }
    })
}

/// A file's name as a phone gives it, safe as one here: no folders, nothing hidden, no control or reserved characters.
pub(crate) fn file_name(given: &str) -> String {
    let name: String = given
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = name.trim_matches(['.', ' ']);
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    let stem: String = stem.chars().take(120).collect();
    let ext: String = ext.chars().take(12).collect();
    match (stem.trim_end(), ext.as_str()) {
        ("", _) => "File".into(),
        (s, "") => s.into(),
        (s, e) => format!("{s}.{e}"),
    }
}

/// `name` in `dir`, or `name 2`, `name 3`… when it's taken.
pub(crate) fn free_place(dir: &Path, name: &str) -> PathBuf {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) => (s, format!(".{e}")),
        None => (name, String::new()),
    };
    (1u32..)
        .map(|n| match n {
            1 => dir.join(name),
            n => dir.join(format!("{stem} {n}{ext}")),
        })
        .find(|p| !p.exists())
        .unwrap_or_else(|| dir.join(name))
}

/// The link a phone opens: `fusion-phone://pair?c=<code>&k=<Fusion's public key>&q=<its ML-KEM key's hash>&a=<address>…`.
fn pair_link(code: &str, keys: &Public, addresses: &[String]) -> String {
    let mut q = form_urlencoded::Serializer::new(String::new());
    q.append_pair("c", code);
    q.append_pair("k", &keys.key);
    q.append_pair("q", &keys.lock);
    for a in addresses {
        q.append_pair("a", a);
    }
    format!("fusion-phone://pair?{}", q.finish())
}

impl Phones {
    pub fn new(home: &Path) -> Phones {
        Phones {
            home: home.to_path_buf(),
            pairing: Mutex::new(None),
            file: Mutex::new(()),
            going: Mutex::default(),
        }
    }

    /// The phones on disk. A file that can't be read is an error, never "no phones": saving would lose them.
    fn load(&self) -> Result<Vec<Phone>, String> {
        let path = self.home.join(FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<Saved>(&text)
                .map(|s| s.phones)
                .map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    fn save(&self, phones: Vec<Phone>) -> Result<(), String> {
        let text =
            serde_json::to_string_pretty(&Saved { phones }).map_err(|e| format!("{FILE}: {e}"))?;
        write_atomic(&self.home.join(FILE), &text, true)
    }

    fn change<T>(&self, f: impl FnOnce(&mut Vec<Phone>) -> Result<T, String>) -> Result<T, String> {
        let _held = lock(&self.file);
        let mut phones = self.load()?;
        let out = f(&mut phones)?;
        self.save(phones)?;
        Ok(out)
    }

    /// A new code; one that was still waiting stops.
    pub fn start(&self, name: &str, now: i64) -> Result<(), String> {
        let code = random(16)?;
        *lock(&self.pairing) = Some(Pairing {
            code,
            name: tidy(name),
            expires: now + LIFE,
            phone: None,
        });
        Ok(())
    }

    pub fn cancel(&self) {
        *lock(&self.pairing) = None;
    }

    /// The code for a token: `(phone, token)`. The code works once.
    pub fn pair(
        &self,
        code: &str,
        name: &str,
        model: &str,
        now: i64,
    ) -> Result<(Phone, String), String> {
        // held to the end: two phones with one code can't both get in
        let mut pairing = lock(&self.pairing);
        let p = pairing
            .as_mut()
            .filter(|p| p.phone.is_none() && now < p.expires && same(&p.code, code))
            .ok_or("This code isn't valid any more. In Fusion, open Settings › iPhone and iPad and press Pair a device for a new one.")?;
        let token = format!("{TOKEN_PREFIX}{}", random(32)?);
        let given = tidy(name);
        let phone = Phone {
            id: random(9)?,
            name: [p.name.clone(), given, "iPhone".to_string()]
                .into_iter()
                .find(|n| !n.is_empty())
                .unwrap_or_default(),
            model: tidy(model),
            token: digest(&token),
            added: now,
            seen: now,
            clips: false,
            library: true,
            change: true,
        };
        self.change(|phones| {
            if phones.len() >= MAX_PHONES {
                return Err(format!(
                    "{MAX_PHONES} phones are paired already. Unpair one in Settings › iPhone and iPad."
                ));
            }
            phones.push(phone.clone());
            Ok(())
        })?;
        p.phone = Some(phone.id.clone());
        Ok((phone, token))
    }

    /// Whose token a request carries. Noted as seen, at most once a minute.
    pub fn who(&self, headers: &HeaderMap, now: i64) -> Option<Phone> {
        let d = digest(&Self::token(headers)?);
        let phone = self.load().ok()?.into_iter().find(|p| same(&p.token, &d))?;
        if now - phone.seen >= 60 {
            let id = phone.id.clone();
            let _ = self.change(|phones| {
                if let Some(p) = phones.iter_mut().find(|p| p.id == id) {
                    p.seen = now;
                }
                Ok(())
            });
        }
        Some(phone)
    }

    /// The namespace a phone's token belongs to, when it isn't this one: what it's called.
    pub fn elsewhere(&self, headers: &HeaderMap, root: &Path) -> Option<String> {
        let spaces = fusion_config::namespaces::Registry::load(root).ok()?;
        spaces.spaces().iter().find_map(|s| {
            let home = fusion_config::namespaces::home_in(root, &s.id);
            (home != self.home && Phones::new(&home).is_paired(headers)).then(|| s.name.clone())
        })
    }

    fn token(headers: &HeaderMap) -> Option<String> {
        headers
            .get(header::AUTHORIZATION)?
            .to_str()
            .ok()?
            .strip_prefix("Bearer ")
            .map(|t| t.trim().to_string())
            .filter(|t| t.starts_with(TOKEN_PREFIX))
    }

    fn is_paired(&self, headers: &HeaderMap) -> bool {
        Self::token(headers).is_some_and(|t| {
            let d = digest(&t);
            self.load()
                .is_ok_and(|l| l.iter().any(|p| same(&p.token, &d)))
        })
    }

    /// Rename it, or change what it may do. False: there's no such phone.
    pub fn edit(&self, id: &str, v: &Value) -> Result<bool, String> {
        let name = match &v["name"] {
            Value::Null => None,
            Value::String(n) if !tidy(n).is_empty() => Some(tidy(n)),
            _ => return Err("name: some text".into()),
        };
        let switch = |k: &str| match &v[k] {
            Value::Null => Ok(None),
            Value::Bool(b) => Ok(Some(*b)),
            _ => Err(format!("{k}: true or false")),
        };
        let (clips, library, change) = (switch("clips")?, switch("library")?, switch("change")?);
        self.change(|phones| {
            let Some(p) = phones.iter_mut().find(|p| p.id == id) else {
                return Ok(false);
            };
            if let Some(n) = name {
                p.name = n;
            }
            p.clips = clips.unwrap_or(p.clips);
            p.library = library.unwrap_or(p.library);
            p.change = change.unwrap_or(p.change);
            Ok(true)
        })
    }

    /// Unpair. False: there's no such phone.
    pub fn remove(&self, id: &str) -> Result<bool, String> {
        self.change(|phones| {
            let before = phones.len();
            phones.retain(|p| p.id != id);
            Ok(phones.len() < before)
        })
    }

    /// The page's view: no code or link once it's used or expired, and never a token's digest.
    fn view(&self, addresses: &[Address], keys: &Public, now: i64) -> Result<Value, String> {
        let phones = self.load()?;
        let urls: Vec<String> = addresses.iter().map(|a| a.url.clone()).collect();
        let pairing = match lock(&self.pairing).as_ref() {
            None => json!({"state": "none"}),
            Some(p) => match &p.phone {
                Some(id) => json!({"state": "paired", "phone": id}),
                None if now >= p.expires => json!({"state": "expired"}),
                None => {
                    let url = pair_link(&p.code, keys, &urls);
                    let qr = fusion_mesh::enroll::qr_svg(&url).map_err(|e| e.message)?;
                    json!({"state": "waiting", "url": url, "qr": qr, "expires": p.expires,
                           "seconds_left": p.expires - now})
                }
            },
        };
        Ok(json!({
            "phones": phones.iter().map(|p| json!({
                "id": p.id, "name": p.name, "model": p.model, "added": p.added, "seen": p.seen,
                "clips": p.clips, "library": p.library, "change": p.change,
            })).collect::<Vec<_>>(),
            "pairing": pairing,
            "addresses": addresses,
        }))
    }
}

/// Where a phone reaches this Fusion.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Address {
    /// tunnel (Cloudflare, the owner's own name), quick (Cloudflare, a name that changes), mesh (Nebula)
    pub kind: &'static str,
    pub url: String,
}

/// The addresses in the order a phone tries them, from the MCP view (tunnels) and the mesh's status.
fn addresses_in(mcp: &Value, mesh: &Value, api_port: u16) -> Vec<Address> {
    let mut out = Vec::new();
    let named = &mcp["named"];
    if named["state"] == "connected"
        && let Some(h) = named["hostname"].as_str().filter(|h| !h.is_empty())
    {
        out.push(Address {
            kind: "tunnel",
            url: format!("https://{h}"),
        });
    }
    let quick = &mcp["quick"];
    if quick["state"] == "running"
        && let Some(u) = quick["url"].as_str().filter(|u| u.starts_with("https://"))
    {
        out.push(Address {
            kind: "quick",
            url: u.trim_end_matches('/').to_string(),
        });
    }
    if mesh["state"] == "running"
        && let Some(a) = mesh["address"].as_str().filter(|a| !a.is_empty())
    {
        out.push(Address {
            kind: "mesh",
            url: format!("http://{a}:{api_port}"),
        });
    }
    out
}

#[derive(Clone)]
pub struct PhonesState {
    phones: Arc<Phones>,
    incoming: Arc<Incoming>,
    mcp: Option<Arc<Mcp>>,
    guard: Guard,
    port: u16,
    env: Env,
    /// The app's own routes, asked in this process with its token (set once they're all there).
    app: Arc<OnceLock<HookHandler>>,
    keys: Arc<OnceLock<Keys>>,
    /// The locked calls of the last minutes.
    seen: Arc<Mutex<fusion_envelope::Seen>>,
}

/// Fusion's own keys as they're kept. The ML-KEM one came later (ADR-227).
#[derive(Clone, Serialize, Deserialize)]
struct Keys {
    private: String,
    public: String,
    #[serde(default)]
    kem_seed: String,
    #[serde(default)]
    kem_public: String,
}

/// What a phone is told of them before it has them.
#[derive(Clone, Debug, Default)]
struct Public {
    key: String,
    /// The hash of the ML-KEM one.
    lock: String,
}

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

impl Keys {
    /// The ones in this home, made the first time.
    fn of(home: &Path) -> Result<Keys, String> {
        use base64::Engine as _;
        use fusion_config::vault;
        let lost = |e: std::io::Error| format!("The key your phones use can't be read: {e}");
        let kem = || {
            let k = fusion_envelope::kem_keys().ok_or("no key could be made")?;
            Ok::<_, String>((B64.encode(&*k.seed), B64.encode(&k.public)))
        };
        let kept = match vault::read(home, KEY).map_err(lost)? {
            Some(k) => k,
            None => {
                let k = fusion_envelope::keys().ok_or("no key could be made")?;
                let (kem_seed, kem_public) = kem()?;
                let k = Keys {
                    private: B64.encode(&*k.private),
                    public: B64.encode(&k.public),
                    kem_seed,
                    kem_public,
                };
                let text = serde_json::to_vec(&k).map_err(|e| e.to_string())?;
                // (another one that was made meanwhile is the one)
                match vault::create(home, KEY, &text).map_err(lost)? {
                    Some(kept) => kept,
                    None => {
                        vault::write_disk(&home.join(KEY), &text, true).map_err(lost)?;
                        text
                    }
                }
            }
        };
        let mut k: Keys = serde_json::from_slice(&kept).map_err(|_| {
            format!("The key your phones use can't be read ({KEY} in Fusion's folder). Delete it, then pair your phones again.")
        })?;
        if k.kem_seed.is_empty() {
            (k.kem_seed, k.kem_public) = kem()?;
            let text = serde_json::to_vec(&k).map_err(|e| e.to_string())?;
            if !vault::write(home, KEY, &text).map_err(lost)? {
                vault::write_disk(&home.join(KEY), &text, true).map_err(lost)?;
            }
        }
        Ok(k)
    }

    fn told(&self) -> Public {
        use base64::Engine as _;
        let kem = B64.decode(&self.kem_public).unwrap_or_default();
        Public {
            key: self.public.clone(),
            lock: B64.encode(fusion_envelope::hash_of(&kem)),
        }
    }
}

fn now() -> i64 {
    fusion_mesh::api::now()
}

pub(crate) fn ok(v: &Value) -> Response {
    let mut r = crate::mcp::ok(v.clone());
    r.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    r
}

pub(crate) fn object(b: &Bytes) -> Result<Value, String> {
    if b.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    match serde_json::from_slice::<Value>(b) {
        Ok(v @ Value::Object(_)) => Ok(v),
        _ => Err("expected a JSON object".into()),
    }
}

impl PhonesState {
    async fn addresses(&self) -> Vec<Address> {
        let mcp = match &self.mcp {
            Some(m) => m.view().await,
            None => Value::Null,
        };
        addresses_in(&mcp, &fusion_mesh::tunnel::status(), self.port)
    }

    async fn keys(&self) -> Result<Keys, String> {
        if let Some(k) = self.keys.get() {
            return Ok(k.clone());
        }
        let root = crate::namespaces::root(&self.env);
        let k = tokio::task::spawn_blocking(move || Keys::of(&root))
            .await
            .map_err(|e| e.to_string())??;
        Ok(self.keys.get_or_init(|| k).clone())
    }

    async fn page(&self) -> Response {
        let key = match self.keys().await {
            Ok(k) => k.told(),
            // (never a code without the key: that phone's calls could be read on the way)
            Err(e) => return fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
        };
        match self.phones.view(&self.addresses().await, &key, now()) {
            Ok(v) => ok(&v),
            Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
        }
    }

    /// A phone's call, locked or not.
    async fn phone_call(&self, req: Request) -> Response {
        if req.uri().path().strip_prefix(PREFIX) != Some(SEALED) {
            return self.answer(req).await;
        }
        if req.method() != Method::POST {
            return fail(StatusCode::METHOD_NOT_ALLOWED, "POST a locked call");
        }
        self.sealed(req).await
    }

    /// A locked call: opened, answered as any other, and its answer locked for that phone alone.
    async fn sealed(&self, req: Request) -> Response {
        use base64::Engine as _;
        let (parts, body) = req.into_parts();
        // (a piece of a file is the most, with what locking and the call itself add)
        let Ok(b) = axum::body::to_bytes(body, MAX_PIECE + MAX_BODY).await else {
            return fail(StatusCode::PAYLOAD_TOO_LARGE, "too big");
        };
        let (private, seed) = match self.keys().await {
            Ok(k) => (
                zeroize::Zeroizing::new(B64.decode(k.private).unwrap_or_default()),
                zeroize::Zeroizing::new(B64.decode(k.kem_seed).unwrap_or_default()),
            ),
            Err(e) => return fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
        };
        let own = fusion_envelope::Own {
            private: &private,
            seed: &seed,
        };
        let Some(asked) = fusion_envelope::open(own, &b) else {
            return fail(
                StatusCode::MISDIRECTED_REQUEST,
                "This call isn't locked for this Fusion.",
            );
        };
        let taken = lock(&self.seen).take(&asked, now());
        let r = match taken {
            Err(fusion_envelope::No::Again) => {
                return fail(StatusCode::CONFLICT, "This call was answered already.");
            }
            Err(fusion_envelope::No::Clock) => fail(
                StatusCode::BAD_REQUEST,
                "This device's clock and your computer's are more than five minutes apart. Set both to set the time by themselves, then try again.",
            ),
            Ok(()) => match inner(&parts.headers, asked.ask, asked.body) {
                Some(req) => self.answer(req).await,
                None => fail(StatusCode::BAD_REQUEST, "This call can't be read."),
            },
        };
        locked(asked.answer, r)
    }

    /// A phone's call: pairing with the code, all else with its token.
    async fn answer(&self, mut req: Request) -> Response {
        let method = req.method().clone();
        let at = req
            .uri()
            .path()
            .strip_prefix(PREFIX)
            .unwrap_or_default()
            .to_string();
        if method == Method::POST && at == "pair" {
            return self.pair(req).await;
        }
        if method == Method::GET && at == LOCK {
            return match self.keys().await {
                Ok(k) => ok(&json!({"lock": k.kem_public})),
                Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
            };
        }
        if method == Method::GET && PLAYED.contains(&at.as_str()) {
            player_token(req.headers_mut());
        }
        let who = self.phones.who(req.headers(), now());
        let Some(phone) = who.or_else(|| self.here(req.method(), req.headers())) else {
            let root = crate::namespaces::root(&self.env);
            if let Some(space) = self.phones.elsewhere(req.headers(), &root) {
                return fail(
                    StatusCode::CONFLICT,
                    &format!(
                        "Your computer has another space open. This device is paired with {space}: open it there, then try again."
                    ),
                );
            }
            return fail(
                StatusCode::UNAUTHORIZED,
                "This phone isn't paired with Fusion any more. Pair it again in Settings › iPhone and iPad.",
            );
        };
        let turns = Turns::of(&self.phones.home);
        if let Some(t) = asked(&req, "_turn").and_then(|t| turn_of(&t))
            && t > turns.mine()
        {
            // (this answer only: a phone can't prove a takeover, so what it says never stops the nodes' work)
            return fail(StatusCode::MISDIRECTED_REQUEST, REPLACED);
        }
        // (what's changed on a computer that was replaced would be lost with it)
        if method != Method::GET && turns.replaced() {
            return fail(StatusCode::MISDIRECTED_REQUEST, REPLACED);
        }
        match (method.as_str(), at.as_str()) {
            ("GET", "hello") => self.hello(&phone).await,
            ("DELETE", "me") => match self.phones.remove(&phone.id) {
                Ok(_) => ok(&json!({"ok": true})),
                Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
            },
            ("POST", ADD) => self.add(&phone, req).await,
            ("GET", KNOWN) => self.known(&phone, req).await,
            ("POST", WITH) => self.with(&phone, req).await,
            (m, p) => match PASSED.iter().find(|(pm, pp, ..)| *pm == m && *pp == p) {
                Some((_, _, route, needs)) => match phone.may(*needs) {
                    Ok(()) if WORDS.contains(&p) => {
                        // (whole, not as it's written: a stream can't be looked through)
                        req.headers_mut().remove(header::ACCEPT);
                        hiding(self.pass(route, req).await).await
                    }
                    Ok(()) => self.pass_once(&phone, route, req).await,
                    Err(why) => fail(StatusCode::FORBIDDEN, why),
                },
                None => fail(StatusCode::NOT_FOUND, "not found"),
            },
        }
    }

    /// Fusion's own desktop app, for Siri and Shortcuts on the Mac (ADR-149): it has the owner's token and asks on
    /// this machine, so it may do what the owner may. Never through the tunnel.
    fn here(&self, method: &Method, headers: &HeaderMap) -> Option<Phone> {
        if headers.contains_key("x-fusion-via") || self.guard.check(method, headers).is_err() {
            return None;
        }
        Some(Phone {
            name: "This computer".into(),
            clips: true,
            library: true,
            change: true,
            ..Phone::default()
        })
    }

    async fn hello(&self, phone: &Phone) -> Response {
        let keys = self.keys().await.map(|k| k.told()).unwrap_or_default();
        // the whole web app's address, when the owner opened it to a sign-in (ADR-140)
        let web = match &self.mcp {
            Some(m) => m.app_view().await["address"].clone(),
            None => json!(""),
        };
        let space = fusion_config::namespaces::Registry::load(&crate::namespaces::root(&self.env))
            .ok()
            .filter(|r| r.spaces().len() > 1)
            .and_then(|r| {
                r.get(&crate::namespaces::open_now(&self.env))
                    .map(|s| json!({"name": s.name, "color": s.color}))
            });
        ok(&json!({
            "fusion": fusion_config::VERSION,
            "id": phone.id,
            "name": phone.name,
            "clips": phone.clips,
            "library": phone.library,
            "change": phone.change,
            "space": space,
            "web": web,
            "turn": match Turns::of(&self.phones.home).mine() {
                t if t.n > 0 => json!(format!("{}.{}", t.n, t.id)),
                _ => Value::Null,
            },
            "addresses": self.addresses().await,
            // (for a phone paired before calls were locked: it locks the next ones)
            "key": keys.key,
            "lock": keys.lock,
        }))
    }

    /// The app's own routes, once the app is up.
    pub fn set_app(&self, app: HookHandler) {
        if self.app.set(app).is_err() {
            return;
        }
        // recordings that came just before Fusion stopped
        let me = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
            let i = me.incoming.clone();
            let left = tokio::task::spawn_blocking(move || i.unfinished()).await;
            for came in left.unwrap_or_default() {
                me.take_recording(came).await;
            }
        });
    }

    async fn ask(&self, method: Method, at: &str, headers: HeaderMap, body: Body) -> Response {
        let mut r = Request::new(body);
        let (Some(app), Ok(uri)) = (self.app.get(), at.parse()) else {
            return fail(
                StatusCode::SERVICE_UNAVAILABLE,
                "Fusion is starting. Try again in a moment.",
            );
        };
        *r.method_mut() = method;
        *r.uri_mut() = uri;
        *r.headers_mut() = headers;
        r.headers_mut()
            .insert("x-fusion", header::HeaderValue::from_static("1"));
        app(r).await
    }

    /// A change that was made already isn't made again.
    async fn pass_once(&self, phone: &Phone, route: &str, req: Request) -> Response {
        let id = asked(&req, "_once").filter(|i| (1..=80).contains(&i.len()));
        let Some(id) = id.filter(|_| req.method() != Method::GET) else {
            return self.pass(route, req).await;
        };
        let once = match self.phones.once(&phone.id, &id) {
            Ok(o) => o,
            Err(true) => return ok(&json!({"ok": true, "again": true})),
            // (the phone asks again later)
            Err(false) => {
                return fail(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "This change is being made now.",
                );
            }
        };
        let r = self.pass(route, req).await;
        if r.status().is_success() {
            once.made();
        }
        r
    }

    /// A phone's call as the app's own route answers it. Of its headers only what says how to answer goes along.
    async fn pass(&self, route: &str, req: Request) -> Response {
        let Some(at) = address(route, req.uri().query().unwrap_or_default()) else {
            return fail(StatusCode::BAD_REQUEST, "which one?");
        };
        let (parts, body) = req.into_parts();
        let mut headers = HeaderMap::new();
        for h in [
            header::ACCEPT,
            header::CONTENT_TYPE,
            header::RANGE,
            header::IF_RANGE,
            header::IF_NONE_MATCH,
        ] {
            if let Some(v) = parts.headers.get(&h) {
                headers.insert(h, v.clone());
            }
        }
        let body = if parts.method == Method::GET {
            Body::empty()
        } else {
            let most = match parts.uri.path().strip_prefix(PREFIX) {
                Some(HEARD | LANGUAGE) => MAX_SOUND,
                _ => MAX_BODY,
            };
            match axum::body::to_bytes(body, most).await {
                Ok(b) => Body::from(b),
                Err(_) => return fail(StatusCode::PAYLOAD_TOO_LARGE, "too big"),
            }
        };
        let query = parts.uri.query().unwrap_or_default();
        let wants_small = query.split('&').any(|p| p == "small=1");
        let near = near(query);
        let r = self.ask(parts.method, &at, headers, body).await;
        if wants_small { small(r, near).await } else { r }
    }

    async fn add(&self, phone: &Phone, req: Request) -> Response {
        if let Err(why) = phone.may(Needs::Change) {
            return fail(StatusCode::FORBIDDEN, why);
        }
        let (parts, body) = req.into_parts();
        let given: std::collections::HashMap<String, String> =
            form_urlencoded::parse(parts.uri.query().unwrap_or_default().as_bytes())
                .into_owned()
                .collect();
        let of = |k: &str| given.get(k).cloned().unwrap_or_default();
        let Ok(from) = of("from").parse::<u64>() else {
            return fail(StatusCode::BAD_REQUEST, "from: where this piece starts");
        };
        let Ok(piece) = axum::body::to_bytes(body, MAX_PIECE).await else {
            return fail(
                StatusCode::PAYLOAD_TOO_LARGE,
                "This piece is too big. Update the app.",
            );
        };
        let (incoming, phone) = (self.incoming.clone(), phone.id.clone());
        let (up, name, last) = (of("up"), of("name"), of("last") == "1");
        // a recording says what it is with its end (ADR-157)
        let end = Some(of("sha"))
            .filter(|s| last && !s.is_empty())
            .map(|sum| End {
                sum,
                began: of("began").parse().unwrap_or(0.0),
                about: incoming::about(&of("about")),
            });
        let with = serde_json::from_str::<fusion_send::With>(&of("with")).unwrap_or_default();
        // (the folder it was added in, said with the rest)
        let into = serde_json::from_str::<Value>(&of("with"))
            .ok()
            .and_then(|w| w["into"].as_str().map(str::to_string))
            .unwrap_or_default();
        let kept = tokio::task::spawn_blocking(move || {
            let p = Piece {
                phone: &phone,
                up: &up,
                from,
                name: &name,
                bytes: &piece,
                last,
            };
            // (the device keeps what doesn't fit within the limit, and sends it later)
            if p.from == 0 {
                crate::added::room(p.bytes.len() as u64)
                    .map_err(|e| (StatusCode::INSUFFICIENT_STORAGE, e))?;
            }
            incoming.keep(&p, end.as_ref())
        })
        .await;
        match kept {
            Ok(Ok(None)) => ok(&json!({"ok": true})),
            Ok(Ok(Some(came))) if came.about.is_some() => {
                // it's here, whole: the device needn't wait for the rest
                let name = came
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned());
                if !came.done {
                    let me = self.clone();
                    tokio::spawn(async move { me.take_recording(came).await });
                }
                ok(&json!({"ok": true, "name": name}))
            }
            Ok(Ok(Some(came))) if came.moves() => ok(&json!({"ok": true})),
            Ok(Ok(Some(mut came))) => {
                let home = self.phones.home.clone();
                if !came.path.exists() {
                    // (its end was sent again, and the file has been moved or deleted here since)
                    let name = came.path.file_name().map(|n| n.to_string_lossy());
                    return ok(&json!({"ok": true, "name": name}));
                }
                if !into.is_empty() && came.path.starts_with(home.join(ADDED)) {
                    let done = tokio::task::spawn_blocking(move || {
                        let r = placed(&mut came, &into);
                        (came, r)
                    })
                    .await;
                    let (back, r) = match done {
                        Ok(d) => d,
                        Err(e) => {
                            return fail(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string());
                        }
                    };
                    came = back;
                    if let Err(e) = r {
                        // (the folder was renamed or its disk is away: the file stays with what devices sent)
                        fusion_reads::logs::warning(&format!(
                            "{} stays in From your devices: {e}",
                            came.path.display()
                        ));
                    }
                }
                if let Err(e) = goes_with(&home, with, &came.path) {
                    fusion_reads::logs::warning(&format!(
                        "what was said with {} isn't kept: {e}",
                        came.path.display()
                    ));
                }
                self.take_in(&came.path).await
            }
            Ok(Err((status, why))) => fail(status, &why),
            Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
        }
    }

    /// A recording that came whole: an ordinary file, in the catalogue with what's known of it, and written down like
    /// any other. What fails is tried again at the next start.
    async fn take_recording(&self, came: Came) {
        let settled = tokio::task::spawn_blocking(move || {
            let mut came = came;
            let place = crate::place::get();
            let setting = fusion_reads::api::shared(
                place.env.clone(),
                place.config.clone(),
                place.db.clone(),
            )
            .cfg()
            .map(|c| fusion_reads::py::str_or_empty(c.get("ffmpeg_path")))
            .unwrap_or_default();
            let done = fusion_reads::tools::need_ffmpeg(&setting)
                .map_err(|e| e.to_string())
                .and_then(|ff| incoming::settle(&mut came, &ff));
            if let Err(why) = done {
                eprintln!("{}: kept as it was recorded: {why}", came.path.display());
            }
            came
        })
        .await;
        let Ok(mut came) = settled else { return };
        let path = came.path.to_string_lossy().into_owned();
        let found = self
            .say(
                Method::POST,
                "/api/resources/find",
                &json!({"path": path, "add": true}),
            )
            .await;
        let noted = match found.as_ref().map(|v| v["ref"].as_str()) {
            Ok(Some(r)) => {
                self.say(
                    Method::PATCH,
                    &format!("/api/resources/{r}/metadata"),
                    &came.facts(),
                )
                .await
            }
            Ok(None) => Err("the catalogue doesn't know it".into()),
            Err(e) => Err(e.clone()),
        };
        let queued = self
            .say(Method::POST, "/api/watch/retry", &json!({"files": [path]}))
            .await;
        match noted.and(queued) {
            Ok(_) => came.finished(),
            Err(why) => eprintln!("{path}: {why}. Fusion tries again when it starts."),
        }
    }

    /// Ask the app's own route: its answer, or what it says went wrong.
    async fn say(&self, method: Method, at: &str, body: &Value) -> Result<Value, String> {
        let mut h = HeaderMap::new();
        h.insert(
            header::CONTENT_TYPE,
            header::HeaderValue::from_static("application/json"),
        );
        let r = self.ask(method, at, h, Body::from(body.to_string())).await;
        let good = r.status().is_success();
        let v = axum::body::to_bytes(r.into_body(), MAX_BODY)
            .await
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .unwrap_or_default();
        if good {
            Ok(v)
        } else {
            Err(v["error"].as_str().unwrap_or("Fusion refused it").into())
        }
    }

    /// Whether Fusion has a file that's on the phone, and which it is.
    async fn with(&self, phone: &Phone, req: Request) -> Response {
        if let Err(why) = phone.may(Needs::Change) {
            return fail(StatusCode::FORBIDDEN, why);
        }
        #[derive(Deserialize)]
        struct Said {
            kept: String,
            with: fusion_send::With,
        }
        let said = axum::body::to_bytes(req.into_body(), MAX_BODY)
            .await
            .ok()
            .and_then(|b| serde_json::from_slice::<Said>(&b).ok());
        let Some(said) = said else {
            return fail(
                StatusCode::BAD_REQUEST,
                "kept and with: the file, and what goes with it",
            );
        };
        let Some(path) = added_at(&self.phones.home, &said.kept) else {
            return fail(
                StatusCode::NOT_FOUND,
                "Fusion doesn't have that file any more.",
            );
        };
        match goes_with(&self.phones.home, said.with, &path) {
            Ok(()) => ok(&json!({"ok": true})),
            Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
        }
    }

    async fn known(&self, phone: &Phone, req: Request) -> Response {
        if let Err(why) = phone.may(Needs::Library) {
            return fail(StatusCode::FORBIDDEN, why);
        }
        let given: std::collections::HashMap<String, String> =
            form_urlencoded::parse(req.uri().query().unwrap_or_default().as_bytes())
                .into_owned()
                .collect();
        let (Some(key), Some(Ok(size))) = (
            given.get("key").cloned(),
            given.get("size").map(|s| s.parse::<i64>()),
        ) else {
            return fail(StatusCode::BAD_REQUEST, "key and size: the file's own");
        };
        let home = self.phones.home.join(ADDED);
        let found = tokio::task::spawn_blocking(move || {
            let place = crate::place::get();
            let api = fusion_reads::api::shared(
                place.env.clone(),
                place.config.clone(),
                place.db.clone(),
            );
            let has = crate::have::known(&*api.store()?, &key, size)?;
            // (one that came from a phone just now, and isn't in the library yet: no reference, only its name)
            Ok::<_, fusion_config::PyError>(has.or_else(|| {
                crate::have::waiting(&home, &key, size).map(|name| (String::new(), name))
            }))
        })
        .await;
        match found {
            Ok(Ok(Some((id, name)))) => ok(&json!({"ref": id, "name": name})),
            Ok(Ok(None)) => ok(&json!({"ref": ""})),
            Ok(Err(e)) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e.message),
            Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
        }
    }

    /// A whole file from a phone, taken in as any other: a recording or video to be written down, the rest
    /// catalogued, which starts the workflows for its kind.
    async fn take_in(&self, path: &Path) -> Response {
        let p = path.to_string_lossy().into_owned();
        let recording = fusion_reads::sources::is_recording(fusion_reads::sources::kind_of_ext(
            &fusion_reads::sources::ext_of(&p),
        ));
        let (at, body) = if recording {
            ("/api/watch/retry", json!({"files": [p]}))
        } else {
            ("/api/resources/find", json!({"path": p, "add": true}))
        };
        let r = self
            .ask(
                Method::POST,
                at,
                HeaderMap::new(),
                Body::from(body.to_string()),
            )
            .await;
        if !r.status().is_success() {
            // (the file is kept: it can be added again on the computer)
            return r;
        }
        let v = axum::body::to_bytes(r.into_body(), MAX_BODY)
            .await
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .unwrap_or_default();
        if let Some(id) = v["ref"]
            .as_str()
            .and_then(|r| r.strip_prefix('x'))
            .and_then(|n| n.parse::<i64>().ok())
        {
            let place = crate::place::get();
            fusion_reads::api::shared(place.env.clone(), place.config.clone(), place.db.clone())
                .publish(&fusion_reads::py::dict([
                    ("type", pycompat::Py::Str("resource.added".into())),
                    ("resource_id", pycompat::Py::Int(id.into())),
                ]));
        }
        ok(&json!({
            "ok": true,
            "name": path.file_name().map(|n| n.to_string_lossy()),
            "ref": v["ref"],
            // (where it is under `from-devices`: what follows it says so)
            "kept": path.strip_prefix(self.phones.home.join(ADDED)).ok()
                .map(|p| p.to_string_lossy().replace('\\', "/")),
        }))
    }

    async fn pair(&self, req: Request) -> Response {
        let Ok(b) = axum::body::to_bytes(req.into_body(), MAX_BODY).await else {
            return fail(StatusCode::PAYLOAD_TOO_LARGE, "too big");
        };
        let v = match object(&b) {
            Ok(v) => v,
            Err(e) => return fail(StatusCode::BAD_REQUEST, &e),
        };
        let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        match self
            .phones
            .pair(&text("code"), &text("name"), &text("model"), now())
        {
            Ok((phone, token)) => ok(&json!({
                "id": phone.id, "name": phone.name, "token": token,
                "fusion": fusion_config::VERSION, "addresses": self.addresses().await,
            })),
            Err(e) => fail(StatusCode::FORBIDDEN, &e),
        }
    }
}

macro_rules! guarded {
    ($s:expr, $m:expr, $h:expr) => {
        if let Err(r) = $s.guard.check(&$m, &$h) {
            return r.into_response();
        }
    };
}

async fn list(State(s): State<PhonesState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    s.page().await
}

async fn start(State(s): State<PhonesState>, m: Method, h: HeaderMap, b: Bytes) -> Response {
    guarded!(s, m, h);
    let v = match object(&b) {
        Ok(v) => v,
        Err(e) => return fail(StatusCode::BAD_REQUEST, &e),
    };
    if s.addresses().await.is_empty() {
        return fail(
            StatusCode::CONFLICT,
            "A phone can't reach this Fusion yet. Turn on a Cloudflare tunnel (Settings › Sign-in and remote access) or the mesh (Settings › Mesh), then try again.",
        );
    }
    if let Err(e) = s
        .phones
        .start(v["name"].as_str().unwrap_or_default(), now())
    {
        return fail(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    s.page().await
}

async fn stop(State(s): State<PhonesState>, m: Method, h: HeaderMap) -> Response {
    guarded!(s, m, h);
    s.phones.cancel();
    s.page().await
}

async fn edit(
    State(s): State<PhonesState>,
    m: Method,
    h: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
    b: Bytes,
) -> Response {
    guarded!(s, m, h);
    match object(&b).and_then(|v| s.phones.edit(&id, &v)) {
        Ok(true) => s.page().await,
        Ok(false) => fail(StatusCode::NOT_FOUND, "no phone with that id"),
        Err(e) => fail(StatusCode::BAD_REQUEST, &e),
    }
}

async fn unpair(
    State(s): State<PhonesState>,
    m: Method,
    h: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Response {
    guarded!(s, m, h);
    match s.phones.remove(&id) {
        Ok(true) => s.page().await,
        Ok(false) => fail(StatusCode::NOT_FOUND, "no phone with that id"),
        Err(e) => fail(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

async fn other_method(req: Request) -> Response {
    crate::original::missing(&req)
}

async fn phone(State(s): State<PhonesState>, req: Request) -> Response {
    s.phone_call(req).await
}

pub fn state(env: &Env, host: &str, port: u16, mcp: Option<Arc<Mcp>>) -> PhonesState {
    let home = PathBuf::from(
        fusion_config::settings::Paths::from_env(env)
            .home
            .to_string(),
    );
    PhonesState {
        phones: Arc::new(Phones::new(&home)),
        incoming: Arc::new(Incoming::new(&home)),
        mcp,
        guard: Guard::new(host, &home),
        port,
        env: env.clone(),
        app: Arc::default(),
        keys: Arc::default(),
        seen: Arc::default(),
    }
}

/// The call that was locked, as any other. Who's asking and what for is in what was locked, never beside it; how it
/// came here (through the tunnel) stays as the outside says.
fn inner(outer: &HeaderMap, ask: fusion_envelope::Ask, body: Vec<u8>) -> Option<Request> {
    let mut headers = outer.clone();
    for h in [
        header::AUTHORIZATION,
        header::COOKIE,
        header::CONTENT_LENGTH,
        header::TRANSFER_ENCODING,
        header::CONTENT_TYPE,
        header::RANGE,
        header::IF_RANGE,
        header::IF_NONE_MATCH,
    ] {
        headers.remove(h);
    }
    let mut put = |h: header::HeaderName, v: String| {
        if !v.is_empty() {
            headers.insert(h, header::HeaderValue::from_str(&v).ok()?);
        }
        Some(())
    };
    put(header::CONTENT_TYPE, ask.kind)?;
    put(header::RANGE, ask.range)?;
    if let Some(t) = ask.token {
        put(header::AUTHORIZATION, format!("Bearer {t}"))?;
    }
    let mut r = Request::new(Body::from(body));
    *r.method_mut() = ask.method.parse().ok()?;
    *r.uri_mut() = format!("{PREFIX}{}", ask.path).parse().ok()?;
    *r.headers_mut() = headers;
    Some(r)
}

/// An answer, locked as it comes: a long file isn't held here whole. One that breaks off can't be opened at the end.
fn locked(answer: fusion_envelope::Answering, r: Response) -> Response {
    use futures_util::StreamExt as _;
    let (parts, body) = r.into_parts();
    let of = |h: header::HeaderName| {
        let v = parts.headers.get(h).and_then(|v| v.to_str().ok());
        v.unwrap_or_default().to_string()
    };
    let told = fusion_envelope::Told {
        status: parts.status.as_u16(),
        kind: of(header::CONTENT_TYPE),
        range: of(header::CONTENT_RANGE),
    };
    let Some((start, sealer)) = answer.start(&told) else {
        return fail(StatusCode::INTERNAL_SERVER_ERROR, "no key could be made");
    };
    let no = || std::io::Error::other("this answer can't be locked");
    let rest = futures_util::stream::unfold(
        Some((sealer, body.into_data_stream())),
        move |on| async move {
            let (mut sealer, mut from) = on?;
            match from.next().await {
                Some(Ok(b)) => match sealer.push(&b) {
                    Some(out) => Some((Ok(Bytes::from(out)), Some((sealer, from)))),
                    None => Some((Err(no()), None)),
                },
                Some(Err(e)) => Some((Err(std::io::Error::other(e)), None)),
                None => Some((sealer.finish().map(Bytes::from).ok_or_else(no), None)),
            }
        },
    );
    let all = futures_util::stream::once(async move { Ok(Bytes::from(start)) }).chain(rest);
    let mut out = Response::new(Body::from_stream(all));
    let h = out.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/octet-stream"),
    );
    h.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    out
}

/// A phone's call that came through the MCP server's tunnel, answered as `/phone/v1/…` is here.
pub fn tunnel_handler(s: PhonesState) -> fusion_mcp::server::HookHandler {
    Arc::new(move |req| {
        let s = s.clone();
        Box::pin(async move { s.phone_call(req).await })
    })
}

/// Where a link someone shares is opened: the tunnel's address, its own name first (true: it stays the same).
pub fn links_open_at(s0: &PhonesState) {
    let (s, now) = (s0.clone(), tokio::runtime::Handle::current());
    fusion_files::links::set_outside(Arc::new(move || {
        // (asked from a thread that may wait: the routes' own)
        let all = now.block_on(s.addresses());
        all.into_iter()
            .find(|a| a.kind != "mesh")
            .map(|a| (a.url, a.kind == "tunnel"))
    }));
    // links made before: the person's own tunnel runs for them too
    let Some(mcp) = s0.mcp.clone() else { return };
    tokio::spawn(async move {
        let any = tokio::task::spawn_blocking(|| {
            crate::added::api()
                .store()
                .and_then(|st| fusion_files::links::any(&st))
                .unwrap_or(false)
        })
        .await;
        if any.unwrap_or(false)
            && let Err(e) = mcp.open_for_links(false).await
        {
            eprintln!("fusion: links you shared: {e}");
        }
    });
}

pub fn router(s: PhonesState) -> Router<Original> {
    Router::new()
        .route("/api/phones", get(list).fallback(other_method))
        .route(
            "/api/phones/pair",
            post(start).delete(stop).fallback(other_method),
        )
        .route(
            "/api/phones/{id}",
            patch(edit).delete(unpair).fallback(other_method),
        )
        .route("/phone/v1/{call}", axum::routing::any(phone))
        .with_state(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fusion-phones-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn bearer(t: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(
            header::AUTHORIZATION,
            format!("Bearer {t}").parse().unwrap(),
        );
        h
    }

    #[test]
    fn a_phone_says_which_part_of_a_picture_it_wants() {
        assert_eq!(
            near("ref=x1&small=1&near=0.1,0.2,0.05,1"),
            Some([0.1, 0.2, 0.05, 1.0])
        );
        for not in [
            "ref=x1",
            "near=",
            "near=0.1,0.2,0.3",
            "near=0.1,0.2,0.3,7",
            "near=a,b,c,d",
        ] {
            assert_eq!(near(not), None, "{not}");
        }
    }

    fn code_of(p: &Phones) -> String {
        lock(&p.pairing).as_ref().unwrap().code.clone()
    }

    #[test]
    fn a_change_told_twice_is_made_once() {
        let d = home("changes");
        let p = Phones::new(&d);
        let first = p.once("a", "1").ok().unwrap();
        assert_eq!(p.once("a", "1").err(), Some(false), "it's being made");
        assert!(p.once("b", "1").is_ok(), "another phone's own");
        drop(first);
        // it didn't work out: it may be tried again
        p.once("a", "1").ok().unwrap().made();
        // also after a restart
        let p = Phones::new(&d);
        assert_eq!(p.once("a", "1").err(), Some(true));
        for n in 0..DONE_KEPT {
            p.once("a", &format!("x{n}")).ok().unwrap().made();
        }
        assert_eq!(p.done()["a"].len(), DONE_KEPT);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_takeovers_number_is_read() {
        assert_eq!(turn_of("3.00000000000000ee").unwrap().n, 3);
        for bad in ["", "3", "x.00000000000000ee", "3.../../", "3.zz"] {
            assert!(turn_of(bad).is_none(), "{bad}");
        }
        let at = address("/api/x/{id}", "id=4&_once=a&b=c&_turn=1.2");
        assert_eq!(at.as_deref(), Some("/api/x/4?b=c"));
    }

    #[test]
    fn a_code_pairs_one_phone_once() {
        let d = home("once");
        let p = Phones::new(&d);
        assert!(p.pair("", "x", "", 100).is_err(), "no pairing under way");
        p.start("", 100).unwrap();
        let code = code_of(&p);
        assert!(p.pair("wrong", "x", "", 101).is_err());
        let (phone, token) = p
            .pair(&code, "  Sana's \n iPhone ", "iPhone17,1", 101)
            .unwrap();
        assert_eq!(phone.name, "Sana's iPhone");
        assert!(p.pair(&code, "again", "", 102).is_err(), "used");
        assert_eq!(p.who(&bearer(&token), 200).unwrap().id, phone.id);
        assert_eq!(p.load().unwrap()[0].seen, 200);
        assert!(p.who(&bearer("fph_nope"), 200).is_none());
        assert!(p.who(&HeaderMap::new(), 200).is_none());
        let text = std::fs::read_to_string(d.join(FILE)).unwrap();
        assert!(!text.contains(&token), "only the digest is kept");
        let v = p.view(&[], &Public::default(), 200).unwrap();
        assert_eq!(v["pairing"]["state"], "paired");
        assert!(!v.to_string().contains(&digest(&token)));
        assert!(
            !phone.clips,
            "the clipboard history is off until it's turned on"
        );
        assert!(p.edit(&phone.id, &json!({"clips": true})).unwrap());
        assert!(p.who(&bearer(&token), 200).unwrap().clips);
        assert!(p.edit(&phone.id, &json!({"clips": "yes"})).is_err());
        assert!(!p.edit("nobody", &json!({"clips": true})).unwrap());
        assert!(p.remove(&phone.id).unwrap());
        assert!(!p.remove(&phone.id).unwrap());
        assert!(p.who(&bearer(&token), 201).is_none(), "unpaired: refused");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_phone_asks_only_for_what_is_listed() {
        assert_eq!(
            address("/api/files/{id}", "id=m1&q=a+b").as_deref(),
            Some("/api/files/m1?q=a+b")
        );
        for (route, query) in [
            ("/api/files/{id}", ""),
            ("/api/files/{id}", "id="),
            ("/api/files/{id}", "id=.."),
        ] {
            assert_eq!(address(route, query), None, "{route} {query}");
        }
        assert_eq!(
            address("/api/people/{name}", "name=..%2F..%2Fsettings%3Fx").as_deref(),
            Some("/api/people/..%2F..%2Fsettings%3Fx"),
            "a name stays one part of the path"
        );
        for path in ["add", "search", "sound", "hello"] {
            assert!(is_phone_call(&format!("{PREFIX}{path}")), "{path}");
        }
        for path in ["settings", "search/x", "", "../api/settings"] {
            assert!(!is_phone_call(&format!("{PREFIX}{path}")), "{path}");
        }
    }

    #[test]
    fn a_phone_paired_before_does_not_get_the_library_by_itself() {
        let old: Phone = serde_json::from_value(
            json!({"id": "1", "name": "Old", "model": "", "token": "", "added": 1, "seen": 1, "clips": true}),
        )
        .unwrap();
        assert!(old.may(Needs::Pairing).is_ok() && old.may(Needs::Clips).is_ok());
        assert!(old.may(Needs::Library).is_err() && old.may(Needs::Change).is_err());
        let d = home("may");
        let p = Phones::new(&d);
        p.start("", 1).unwrap();
        let (new, _) = p.pair(&code_of(&p), "New", "", 2).unwrap();
        assert!(new.may(Needs::Library).is_ok() && new.may(Needs::Change).is_ok());
        assert!(new.may(Needs::Clips).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_file_has_a_safe_name() {
        for (given, name) in [
            ("../../etc/passwd", "etc passwd"),
            ("..", "File"),
            (".hidden", "hidden"),
            ("Talk\n at 9:30.m4a", "Talk at 9 30.m4a"),
            ("", "File"),
        ] {
            assert_eq!(file_name(given), name, "{given:?}");
        }
    }

    #[test]
    fn the_players_cookie_is_the_token_unless_there_is_one() {
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, "a=b; fusion_phone=fph_1".parse().unwrap());
        player_token(&mut h);
        assert_eq!(h[header::AUTHORIZATION], "Bearer fph_1");
        let mut h = bearer("fph_2");
        h.insert(header::COOKIE, "fusion_phone=fph_1".parse().unwrap());
        player_token(&mut h);
        assert_eq!(h[header::AUTHORIZATION], "Bearer fph_2");
    }

    #[test]
    fn a_code_ends_after_ten_minutes_or_when_stopped() {
        let d = home("ends");
        let p = Phones::new(&d);
        p.start("Kitchen iPad", 100).unwrap();
        let code = code_of(&p);
        assert!(p.pair(&code, "x", "", 100 + LIFE).is_err());
        assert_eq!(
            p.view(&[], &Public::default(), 100 + LIFE).unwrap()["pairing"]["state"],
            "expired"
        );
        p.start("Kitchen iPad", 100).unwrap();
        let code = code_of(&p);
        p.cancel();
        assert!(p.pair(&code, "x", "", 101).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_an_empty_one() {
        let d = home("broken");
        std::fs::write(d.join(FILE), "{broken").unwrap();
        let p = Phones::new(&d);
        p.start("", 1).unwrap();
        assert!(p.pair(&code_of(&p), "x", "", 2).is_err());
        assert_eq!(
            std::fs::read_to_string(d.join(FILE)).unwrap(),
            "{broken",
            "not overwritten"
        );
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_addresses_come_tunnel_first() {
        let mcp = json!({"named": {"state": "connected", "hostname": "f.example.com"},
                         "quick": {"state": "running", "url": "https://a-b.trycloudflare.com"}});
        let mesh = json!({"state": "running", "address": "10.73.0.1"});
        let a = addresses_in(&mcp, &mesh, 8765);
        assert_eq!(
            a.iter().map(|x| x.url.as_str()).collect::<Vec<_>>(),
            [
                "https://f.example.com",
                "https://a-b.trycloudflare.com",
                "http://10.73.0.1:8765"
            ]
        );
        assert!(addresses_in(&Value::Null, &json!({"state": "off"}), 1).is_empty());
        assert_eq!(
            pair_link(
                "co-de",
                &Public {
                    key: "k-y".into(),
                    lock: "h".into()
                },
                &["https://f.example.com".into()]
            ),
            "fusion-phone://pair?c=co-de&k=k-y&q=h&a=https%3A%2F%2Ff.example.com"
        );
    }

    #[test]
    fn only_the_phones_own_paths_are_phone_calls() {
        for p in [
            "pair", "hello", "me", "changes", "push", "archive", "clips", "clip",
        ] {
            assert!(is_phone_call(&format!("{PREFIX}{p}")), "{p}");
        }
        for p in [
            "/phone/v1/",
            "/phone/v1/files",
            "/phone/v1/archive/x",
            "/phone/v2/archive",
            "/api/phones",
        ] {
            assert!(!is_phone_call(p), "{p}");
        }
    }

    /// A locked call as a phone sends it, answered: what's in it, or the status outside of the lock.
    async fn locked_call(
        s: &PhonesState,
        to: fusion_envelope::To<'_>,
        ask: &fusion_envelope::Ask,
        body: &[u8],
        times: usize,
    ) -> Result<(u16, Value), u16> {
        let (waiting, sent) = fusion_envelope::ask(to, ask, body).unwrap();
        let mut last = None;
        for _ in 0..times {
            let mut r = Request::new(Body::from(sent.clone()));
            *r.method_mut() = Method::POST;
            *r.uri_mut() = "/phone/v1/sealed".parse().unwrap();
            r.headers_mut()
                .insert("x-fusion-via", header::HeaderValue::from_static("tunnel"));
            last = Some(s.phone_call(r).await);
        }
        let r = last.unwrap();
        let status = r.status().as_u16();
        let b = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        let (told, said) = waiting.told(&b).ok_or(status)?;
        assert!(told.kind.starts_with("application/json"));
        Ok((told.status, serde_json::from_slice(&said).unwrap()))
    }

    #[tokio::test]
    async fn a_locked_call_is_answered_once_and_locked() {
        let d = home("locked");
        let mut env = Env::default();
        env.set("FUSION_HOME", &d.to_string_lossy());
        env.set("PYTTS_HOME", &d.to_string_lossy());
        let s = state(&env, "127.0.0.1", 0, None);
        s.phones.start("", now()).unwrap();
        use base64::Engine as _;
        let keys = s.keys().await.unwrap();
        let (key, kem) = (
            B64.decode(&keys.public).unwrap(),
            B64.decode(&keys.kem_public).unwrap(),
        );
        let one = fusion_envelope::To {
            key: &key,
            kem: None,
        };
        let both = fusion_envelope::To {
            kem: Some(&kem),
            ..one
        };
        let again = Keys::of(&d).unwrap();
        assert_eq!(again.public, s.keys().await.unwrap().public, "one for good");

        let mut ask = fusion_envelope::Ask {
            at: now(),
            method: "POST".into(),
            path: "pair".into(),
            kind: "application/json".into(),
            ..fusion_envelope::Ask::default()
        };
        let code = json!({"code": code_of(&s.phones), "name": "N"}).to_string();
        let (status, v) = locked_call(&s, both, &ask, code.as_bytes(), 1)
            .await
            .unwrap();
        assert_eq!(status, 200, "{v}");
        ask = fusion_envelope::Ask {
            at: now(),
            method: "GET".into(),
            path: "hello".into(),
            token: v["token"].as_str().map(str::to_string),
            ..fusion_envelope::Ask::default()
        };
        // (an app from before the second lock is answered with one)
        for to in [one, both] {
            let (status, v) = locked_call(&s, to, &ask, b"", 1).await.unwrap();
            assert_eq!((status, v["name"].as_str()), (200, Some("N")));
            assert_eq!(v["key"], again.public.as_str());
            assert_eq!(v["lock"], again.told().lock.as_str());
        }
        let free = fusion_envelope::Ask {
            path: "lock".into(),
            token: None,
            ..ask.clone()
        };
        let (status, v) = locked_call(&s, one, &free, b"", 1).await.unwrap();
        assert_eq!(
            (status, v["lock"].as_str()),
            (200, Some(keys.kem_public.as_str()))
        );
        // the same call a second time, one for another key, and a clock that's far off
        assert_eq!(locked_call(&s, both, &ask, b"", 2).await, Err(409));
        let other = fusion_envelope::keys().unwrap();
        assert_eq!(
            locked_call(
                &s,
                fusion_envelope::To {
                    key: &other.public,
                    ..both
                },
                &ask,
                b"",
                1
            )
            .await,
            Err(421)
        );
        ask.at -= 3600;
        let (status, v) = locked_call(&s, both, &ask, b"", 1).await.unwrap();
        assert!(status == 400 && v["error"].as_str().unwrap().contains("clock"));
        // a phone that isn't paired is told so, inside of the lock; nothing locked twice over
        (ask.at, ask.token) = (now(), Some("fph_nope".into()));
        assert_eq!(locked_call(&s, both, &ask, b"", 1).await.unwrap().0, 401);
        ask.path = "sealed".into();
        assert_eq!(locked_call(&s, both, &ask, b"", 1).await.unwrap().0, 401);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Keys from before the second lock keep what phones know of them, and get the new one once.
    #[test]
    fn keys_from_before_get_the_second_lock() {
        let d = home("older-key");
        let k = fusion_envelope::keys().unwrap();
        use base64::Engine as _;
        let old = json!({"private": B64.encode(&*k.private), "public": B64.encode(&k.public)});
        std::fs::write(d.join(KEY), old.to_string()).unwrap();
        let now = Keys::of(&d).unwrap();
        assert_eq!(now.public, B64.encode(&k.public));
        assert!(fusion_envelope::kem_key_ok(
            &B64.decode(&now.kem_public).unwrap()
        ));
        assert_eq!(Keys::of(&d).unwrap().kem_seed, now.kem_seed);
        std::fs::remove_dir_all(d).unwrap();
    }
}
