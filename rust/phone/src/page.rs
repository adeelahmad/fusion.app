//! What a screen of the app shows, as plain data. [`crate::screens`] makes them from what Fusion answers; the iOS
//! code (`ios/src/draw.rs`) draws them and does what a tap asks for.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::text::encode;

/// A screen, and what it's about.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Go {
    Home,
    /// A search's results: the words, the tab and the page (from 1).
    Results {
        words: String,
        tab: String,
        page: usize,
        /// How it's sorted and narrowed, as the search's own query (`sort=oldest&person=Sana`).
        #[serde(default)]
        with: String,
    },
    /// The answer to a question, loaded beside the results.
    Answer {
        words: String,
        asked: bool,
    },
    /// Everything kept, newest first.
    Library {
        tab: String,
        page: usize,
        /// The day the page before ended in, so it isn't headed twice.
        day: String,
        #[serde(default)]
        with: String,
    },
    /// Photos and videos by the day they were taken; `with`: the call's own filter (`starred=1`, `person=Sana`).
    Photos {
        with: String,
        /// How many came before these, and the day those ended in.
        from: usize,
        day: String,
    },
    /// One file, by its reference (`m12` a recording, `x7` anything else).
    Item {
        id: String,
        name: String,
    },
    /// More of what a recording says, from this line (its place in the list) on, at least up to that one.
    Lines {
        id: String,
        name: String,
        from: usize,
        upto: usize,
    },
    /// The lines of a recording that say this.
    Find {
        id: String,
        name: String,
        words: String,
    },
    /// Where a recording's parts start.
    Chapters {
        id: String,
        name: String,
    },
    /// What the AI wrote about a recording, and what it can write.
    Written {
        id: String,
        name: String,
    },
    /// One thing it wrote. `of`: the recording's reference.
    Doc {
        doc: i64,
        name: String,
        of: String,
    },
    People {
        which: Who,
        words: String,
    },
    Person {
        name: String,
    },
    Capture,
    Review,
    /// One part of what waits (`names`, `email`…).
    ReviewOf {
        part: String,
    },
    More,
    /// One of Fusion's places (`teach`, `settings`…) and all it has.
    Place {
        id: String,
    },
    Alerts,
    /// Projects, areas and subjects things belong to, and one of them.
    Homes,
    InHome {
        id: i64,
        name: String,
    },
    /// What there is to do; `done`: with the ones ticked off.
    Todos {
        done: bool,
    },
    /// The folders on the computer (ADR-194), one of them, what's starred and the trash.
    Folders,
    Folder {
        path: String,
        name: String,
        /// The first of its things to show.
        from: usize,
    },
    Starred,
    Trash,
    /// The files kept on this device.
    Offline,
    Collections,
    Collection {
        id: i64,
        name: String,
    },
    Tags,
    Kinds,
    /// What happened between these moments; 0 to 0: today.
    Day {
        from: i64,
        to: i64,
    },
    /// What files are about; `of`: one type (`Location`), "": every one.
    Topics {
        of: String,
        words: String,
    },
    /// One of them, by its number in the graph (`e7`).
    Thing {
        id: String,
        name: String,
    },
    /// What people said they'd do for each other, and one person's.
    CatchUp,
    CatchUpWith {
        name: String,
    },
    /// Documents about people, somebody's ("": everyone's), of one section ("": all).
    Papers {
        person: String,
        section: String,
    },
    /// What a file is as a document, on its own page.
    Paper {
        id: String,
    },
    /// The sections and kinds of document, to change them.
    PaperSetup,
    /// Who is what to whom.
    Family,
    /// Birthdays and other days of people.
    Birthdays,
    /// Files by one of the search's own filters (`collection=Trips`), for a page about it.
    Files {
        with: String,
        page: usize,
    },
    /// The fields its owner gave this kind of thing, and what they say about this one (`m12`, `v5`, `c3`, `e7`).
    Fields {
        target: String,
    },
    /// The games (ADR-224), and a round of one of them (`turn`: the AI's), begun when there were this many answers.
    Games,
    Game {
        id: String,
        began: u64,
    },
    /// The dictionary and the set-up steps, kept on this device.
    Dictionary,
    /// Words the archive suggests for it.
    Ideas,
    /// What the keyboard's pencil can do: tones, and templates of the person's own.
    Writing,
    /// What was copied on the computer.
    Clips {
        words: String,
    },
    SetUp,
    /// The archive, the dictionary and the clipboard history as text to copy.
    Copy,
    /// How many things wait, for Home.
    Waiting,
    /// What a search being typed may become; with no words, the latest searches.
    Suggest {
        words: String,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Who {
    #[default]
    Everyone,
    ToName,
    Voices,
    Faces,
}

/// What a tap does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Act {
    /// Open a screen after this one.
    Open(Go),
    /// Show this one in place of what the screen shows (its tabs and sections).
    Swap(Go),
    /// Play a recording or video, from a moment in it.
    Play {
        id: String,
        name: String,
        at: f64,
    },
    /// Hear it from there, in the bar under the screen, with the text beside it.
    Hear {
        id: String,
        name: String,
        at: f64,
    },
    /// Put this on the clipboard.
    Copy(String),
    /// Put the text a call answers on the clipboard.
    CopyFrom(String),
    /// Fetch what a call answers as a file of this name, to share or save.
    Send {
        call: String,
        name: String,
    },
    /// Fetch what a call answers and keep it on this device, to open without the computer.
    Keep {
        call: String,
        name: String,
    },
    /// Take what's kept for this call off this device.
    LetGo(String),
    /// Show what's kept for this call, without asking the computer.
    Kept(String),
    /// Pick one of these.
    Menu {
        title: String,
        choices: Vec<Button>,
    },
    /// Ask for words, starting with `text`, then tell Fusion with them as the call's `into`.
    Write {
        title: String,
        hint: String,
        text: String,
        /// More than a few words: a sheet rather than a line.
        long: bool,
        tell: Tell,
        into: String,
    },
    /// Tell Fusion, say that it's done, and offer to take it back.
    Do {
        tell: Tell,
        said: String,
        undo: Option<Tell>,
    },
    /// Pick one of what Fusion has, then tell it with the one picked as the call's `into`.
    Pick {
        title: String,
        among: Among,
        /// Or a new one, by the name typed; `make`: what makes it first, with that as its `name`.
        new: bool,
        make: Option<Tell>,
        tell: Tell,
        into: String,
    },
    /// Pick what the list `go` is narrowed to.
    Narrow {
        title: String,
        among: Among,
        go: Go,
        /// The part of the search's query it is.
        into: String,
    },
    /// Choose several files of this screen, to do one thing with all of them.
    Choose,
    /// Play where somebody talks longest.
    HearVoice {
        name: String,
    },
    /// Ask whether they're sure, then tell Fusion.
    Sure {
        title: String,
        detail: String,
        button: String,
        tell: Tell,
    },
    /// Open the file itself.
    File {
        id: String,
        name: String,
    },
    /// A page of the whole Fusion, in the browser, with its own sign-in.
    Web(String),
    /// Tell Fusion, then show the screen again.
    Tell(Tell),
    /// Take back a file that waits to be sent, by its id.
    Forget(String),
    /// Ask another question.
    AskAgain,
    /// Record sound.
    Record,
    /// Talk with Fusion: ask by voice and hear the answer.
    Talk,
    /// Film with the front or the back camera.
    Film,
    /// Record the whole screen.
    Screen,
    /// Take a photo.
    Camera,
    /// Paper, page by page, into one PDF.
    Scan,
    Photos,
    Files,
    Link,
}

/// What a [`Act::Pick`] picks from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Among {
    People,
    Homes,
    Kinds,
    Collections,
    Folders,
    Tags,
    /// What the search knows for one of its words (`person:`).
    Search(String),
}

/// One to pick, and what the call takes for it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Choice {
    pub label: String,
    pub detail: String,
    pub value: Value,
}

/// A change on the owner's Fusion.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Tell {
    Approve {
        id: i64,
        yes: bool,
    },
    /// Any other change: one of the phone's own calls.
    Call {
        method: String,
        path: String,
        body: Value,
    },
    /// One after another.
    All(Vec<Tell>),
}

impl Tell {
    pub fn call(method: &str, path: String, body: Value) -> Tell {
        Tell::Call {
            method: method.into(),
            path,
            body,
        }
    }

    /// It takes away what a page of its own shows.
    pub fn leaves(&self) -> bool {
        let of = ["doc?", "inhome?", "collection?"];
        matches!(self, Tell::Call { method, path, .. }
            if method == "DELETE" && of.iter().any(|p| path.starts_with(p)))
    }

    /// With words as its `into`, it gives what the screen shows another name.
    pub fn renames(&self, into: &str) -> bool {
        matches!(self, Tell::Call { method, path, .. }
            if matches!(into, "title" | "name") && method == "PATCH" || path.starts_with("rename?"))
    }

    /// With the one picked; a new one is made first, where something makes it.
    pub fn picked(&self, into: &str, what: Value, new: bool, make: Option<&Tell>) -> Tell {
        match make.filter(|_| new) {
            Some(m) => Tell::All(vec![m.with("name", what.clone()), self.with(into, what)]),
            None => self.with(into, what),
        }
    }

    /// The same, with what was typed or picked as its `into`: a part of its body, one more of a list there
    /// (`add[]`), a part of a part (`changes/place`), or a part of its path (`?name`). Of several, each of them.
    pub fn with(&self, into: &str, what: impl Into<Value>) -> Tell {
        let (mut t, what) = (self.clone(), what.into());
        if let Tell::All(all) = &t {
            return Tell::All(all.iter().map(|t| t.with(into, what.clone())).collect());
        }
        if let Tell::Call { path, body, .. } = &mut t {
            let (into, what) = match into.strip_suffix("[]") {
                Some(k) => {
                    let mut all = body[k].as_array().cloned().unwrap_or_default();
                    all.push(what);
                    (k, Value::Array(all))
                }
                None => (into, what),
            };
            if let Some(k) = into.strip_prefix('?') {
                let what = what
                    .as_str()
                    .map_or_else(|| what.to_string(), str::to_string);
                path.push(if path.contains('?') { '&' } else { '?' });
                path.push_str(&format!("{k}={}", encode(&what)));
                return t;
            }
            if !body.is_object() {
                *body = Value::Object(serde_json::Map::new());
            }
            match into.split_once('/') {
                Some((part, k)) => {
                    if !body[part].is_object() {
                        body[part] = Value::Object(serde_json::Map::new());
                    }
                    body[part][k] = what;
                }
                None => body[into] = what,
            }
        }
        t
    }
}

/// A piece of text.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Span {
    pub text: String,
    /// It's what was searched for.
    pub hit: bool,
    pub bold: bool,
    /// The number of a source, drawn as a small button.
    pub source: usize,
}

impl Span {
    pub fn plain(t: impl Into<String>) -> Span {
        Span {
            text: t.into(),
            ..Span::default()
        }
    }

    pub fn bold(t: impl Into<String>) -> Span {
        Span {
            text: t.into(),
            bold: true,
            ..Span::default()
        }
    }
}

/// What stands before a row.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub enum Lead {
    #[default]
    None,
    /// A round play button.
    Play,
    /// An SF Symbol in a grey tile.
    Icon(&'static str),
    /// A picture, by its call (`picture?id=…`).
    Picture(String),
    /// A face in a circle, by its call.
    Face(String),
    /// A person's first letter in a circle.
    Letter(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Button {
    pub label: String,
    pub main: bool,
    pub act: Act,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Row {
    pub lead: Lead,
    /// What a tap on the lead does, when it isn't what the row does.
    pub lead_act: Option<Act>,
    pub title: String,
    pub detail: String,
    pub text: Vec<Span>,
    pub tags: Vec<String>,
    /// At the right: "On", "Waiting".
    pub state: Option<State>,
    /// How far it is, from 0 to 1.
    pub done: Option<f64>,
    pub buttons: Vec<Button>,
    pub act: Option<Act>,
    /// What else can be done with it, behind a button with three dots.
    pub menu: Vec<Button>,
    /// It's what is said from this moment on: marked while it's heard.
    pub said_at: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct State {
    pub label: String,
    pub good: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Chip {
    pub label: String,
    pub count: Option<u64>,
    pub on: bool,
    pub act: Act,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Tile {
    pub icon: &'static str,
    pub title: String,
    pub detail: String,
    /// The first thing to reach for: filled.
    pub main: bool,
    pub act: Act,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Picture {
    /// The call that answers it.
    pub path: String,
    pub label: String,
    pub detail: String,
    pub act: Option<Act>,
    pub button: Option<Button>,
}

/// The person's own AI, drawn: its look is theirs, and it's as big as what they taught it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Pal {
    /// "": not named yet.
    pub name: String,
    /// `drop`, `block` or `cloud`.
    pub shape: String,
    /// `coral`, `sun`, `mint`, `sky` or `pink`.
    pub colour: String,
    /// From 0 (new) to 1 (as big as it gets).
    pub grown: f64,
    /// How much it learned today, from 0 to 1.
    pub full: f64,
    pub says: String,
}

/// One question on a card to swipe: right, left or up, or the button for each. A card that takes no answer is only shown.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Card {
    pub title: String,
    pub picture: Option<String>,
    pub text: String,
    pub hear: Option<Act>,
    pub note: String,
    pub right: Act,
    pub left: Act,
    pub up: Act,
}

impl Card {
    /// One that's only shown.
    pub fn still() -> Card {
        let nothing = || Act::Copy(String::new());
        Card {
            title: String::new(),
            picture: None,
            text: String::new(),
            hear: None,
            note: String::new(),
            right: nothing(),
            left: nothing(),
            up: nothing(),
        }
    }

    pub fn asks(&self) -> bool {
        matches!(self.right, Act::Do { .. })
    }
}

/// Pictures of what may be one thing: the ones that aren't are tapped, and the rest are settled at once.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Odd {
    /// Each find, its picture's call and where it's from.
    pub all: Vec<(i64, String, String)>,
    /// They belong, but for its `leave_out`.
    pub keep: Tell,
    /// None of them do.
    pub none: Tell,
    pub said: String,
    pub undo: Tell,
}

impl Odd {
    /// What to tell with these tapped.
    pub fn left_out(&self, out: &[i64]) -> Tell {
        if out.len() == self.all.len() {
            self.none.clone()
        } else {
            self.keep.with("leave_out", Value::from(out.to_vec()))
        }
    }

    /// What the button says with this many tapped.
    pub fn label(&self, out: usize) -> String {
        match out {
            0 => "All belong".into(),
            k if k == self.all.len() => "None of them".into(),
            k => format!("Leave out {k}"),
        }
    }
}

/// Where a search field sends what's typed.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub enum Field {
    Search,
    People,
    /// Within the recording the screen shows.
    Lines,
    Topics,
    Clips,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[expect(
    clippy::large_enum_variant,
    reason = "a screen is mostly rows, so boxing them would save nothing"
)]
pub enum Block {
    /// The mark and the name, large.
    Brand,
    /// Home's box.
    Ask,
    Field {
        words: String,
        hint: String,
        of: Field,
    },
    /// Sections: rounded, the picked one dark.
    Sections(Vec<Chip>),
    /// Results' tabs: words, the picked one underlined.
    Tabs(Vec<Chip>),
    /// Things to try, under Home's box.
    Try(Vec<Chip>),
    Head {
        title: String,
        detail: String,
        link: Option<(String, Act)>,
    },
    Row(Row),
    Tiles(Vec<Tile>),
    Pictures(Vec<Picture>),
    /// A card that stands out: an answer, or faces to name.
    Card {
        title: String,
        link: Option<(String, Act)>,
        text: Vec<Span>,
        pictures: Vec<Picture>,
        buttons: Vec<Button>,
        note: String,
    },
    /// People in a line: a letter and a name.
    Faces(Vec<(String, Act)>),
    Note(String),
    /// The person's own AI, and what it says.
    Pal(Pal),
    Swipe(Card),
    Odd(Odd),
    /// Large buttons, two beside each other.
    Keys(Vec<Button>),
    /// A quiet link in the middle.
    Link {
        label: String,
        act: Act,
    },
    /// More that's asked for once this is shown, and takes this place; the words show meanwhile ("": nothing).
    Later {
        go: Go,
        meanwhile: String,
    },
    /// The next page, asked for by a tap, in this place.
    More(Go),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Page {
    /// The large title; "": none.
    pub title: String,
    pub blocks: Vec<Block>,
    /// How many things wait for an answer, when it says so.
    pub waiting: Option<u64>,
    /// What to say on top while the computer is away ([`crate::kept::notice`]).
    pub away: Option<String>,
}

impl Page {
    pub fn new(title: &str, blocks: Vec<Block>) -> Page {
        Page {
            title: title.into(),
            blocks,
            waiting: None,
            away: None,
        }
    }
}
