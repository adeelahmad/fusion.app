//! What a screen of the app shows, as plain data. [`crate::screens`] makes them from what Fusion answers; the iOS
//! code (`ios/src/draw.rs`) draws them and does what a tap asks for.

use serde::{Deserialize, Serialize};

/// A screen, and what it's about.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Go {
    Home,
    /// A search's results: the words, the tab and the page (from 1).
    Results {
        words: String,
        tab: String,
        page: usize,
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
    },
    /// One file, by its reference (`m12` a recording, `x7` anything else).
    Item {
        id: String,
        name: String,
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
    More,
    Alerts,
    /// The dictionary and the set-up steps, kept on this device.
    Dictionary,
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
#[derive(Clone, Debug, PartialEq, Serialize)]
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
    /// Open the file itself.
    File {
        id: String,
        name: String,
    },
    /// A page of the whole Fusion, in the browser, with its own sign-in.
    Web(String),
    /// Tell Fusion, then show the screen again.
    Tell(Tell),
    /// Ask who a group of faces is, then tell Fusion.
    AskName {
        group: i64,
    },
    /// Take back a file that waits to be sent, by its id.
    Forget(String),
    /// Ask another question.
    AskAgain,
    Record,
    Photos,
    Files,
    Link,
}

/// A change on the owner's Fusion.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Tell {
    Approve { id: i64, yes: bool },
    Name { group: i64, name: String },
    NotThem { group: i64, name: String },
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

#[derive(Clone, Debug, PartialEq, Serialize)]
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

/// Where a search field sends what's typed.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub enum Field {
    Search,
    People,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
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
}

impl Page {
    pub fn new(title: &str, blocks: Vec<Block>) -> Page {
        Page {
            title: title.into(),
            blocks,
        }
    }
}
