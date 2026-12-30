//! Every page of Fusion, by what it's for, as on the computer (`web/src/shell/places.ts`, `web/src/settings/topics.ts`):
//! those this app has a page of its own for open that, the others open as Fusion's own page, inside the app.

use crate::page::{Act, Block, Go, Who};
use crate::screens::{Here, entry, head};

/// `(its address, its name, what it's for)`.
type Section = (&'static str, &'static str, &'static str);

pub struct Place {
    pub id: &'static str,
    pub title: &'static str,
    icon: &'static str,
    about: &'static str,
    groups: &'static [(&'static str, &'static [Section])],
}

#[rustfmt::skip]
pub const PLACES: &[Place] = &[
    Place { id: "home", title: "Search and ask", icon: "magnifyingglass", about: "Answers, scenes, exact searches, the dashboard", groups: &[("", &[
        ("/review", "To review", "Names, homes, email and approvals waiting on you"),
        ("/games", "Games", "Confirm what Fusion found by playing, and watch your own AI grow"),
        ("/briefing", "Briefing", "What matters this morning, or how the day went and what's next, to read or hear"),
        ("/make", "Make", "Texts, podcast episodes, videos, translations and pictures from your files"),
        ("/check", "Check", "Questions about a text, picture or sound, how alike two things are, and passport photos"),
        ("/noticed", "Worth knowing", "What your files say together: clashes, papers that run out, bills above the price"),
        ("/find", "Search", "Every file, by words and by meaning"),
        ("/find/advanced", "Advanced search", "A form for exact searches"),
        ("/find/folders", "Search a folder", "Notes and code in a folder on this computer, by words and by meaning"),
        ("/dashboard", "Dashboard", "What is in the archive and how it is used"),
        ("/try", "Try everything", "What Fusion does, step by step, on an invented family"),
    ])] },
    Place { id: "people", title: "People", icon: "person.2", about: "Catch up, family, documents, faces", groups: &[
        ("", &[
            ("/people", "Everyone", ""),
            ("/catch-up", "Catch up", "What you said you would do, and what to ask about"),
            ("/contacts", "Contacts", "How to reach people, from your phone, Google or Outlook"),
            ("/family", "Family", "Who is what to whom"),
            ("/birthdays", "Birthdays", "Whose is next, and a reminder in time"),
            ("/papers", "Documents", "Passports, reports and other papers, under the people they belong to"),
            ("/people?show=unnamed", "To name", "Voices without a name"),
        ]),
        ("How it all connects", &[

            ("/graph", "Graph map", "People, places and topics, and how they connect"),
            ("/graph?tab=groups", "Groups", "People and names that come up together"),
            ("/graph?tab=claims", "Claims", "Who said what"),
            ("/graph?tab=ask", "Ask the graph", "A question about how people and things connect"),
            ("/graph?tab=same", "Possible doubles", "Two names that may be one person or thing"),
            ("/graph?tab=history", "Changes to undo", "Merges and fixes, and taking them back"),
        ]),
        ("How Fusion knows them", &[
            ("/people?show=voices", "Voices", ""),
            ("/faces", "Faces", "Faces found in pictures and videos"),
            ("/people?show=text", "Names in text", "People talked or written about"),
        ]),
        ("At a glance", &[
            ("/people?view=table", "As a table", "Who is most linked, and merging several at once"),
        ]),
    ] },
    Place { id: "email", title: "Mail", icon: "envelope", about: "Read, write and file your email", groups: &[
        ("", &[
            ("/inbox", "Inbox", "Read, write and file your mail"),
            (
                "/inbox?view=important",
                "Important email",
                "What needs you, and what your phone is told of",
            ),
            ("/inbox?view=starred", "Starred email", ""),
            ("/inbox?view=snoozed", "Snoozed email", "Back in the inbox when you said"),
            ("/inbox?view=sent", "Sent email", ""),
            ("/inbox?view=drafts", "Email drafts", "Emails you haven't sent yet"),
        ]),
    ] },
    Place { id: "docs", title: "Docs", icon: "square.stack", about: "Notes, audio, videos, PDFs, images and every other file", groups: &[
        ("", &[
            ("/resources?tab=all", "Everything", "Every file"),
            ("/feeds", "Feeds", "What's new on the sites and podcasts you follow"),
            ("/resources?tab=all&kind=audio", "Audio", "Calls, meetings, voice notes and anything else to listen to"),
            ("/resources?tab=all&kind=video", "Videos", ""),
            ("/resources?tab=all&kind=pdf", "PDFs", ""),
            ("/resources?tab=all&kind=image", "Images", "Photos, scans, screenshots and other pictures"),
            ("/resources?tab=all&kind=document", "Documents", "PDFs, Word files, slides, sheets and text"),
            ("/resources?tab=all&kind=webpage", "Web pages", ""),
            ("/resources?tab=all&kind=email", "Saved email", "The email that is kept with your files"),
            ("/search", "Recordings", "Everything with speech in it, as a table with filters"),
        ]),
        ("Notes", &[
            ("/notes", "Notes", "Write anything, and link it to everything else"),
            ("/notes/all", "All notes", "Every note in one list, to sort, narrow and tidy"),
            ("/notes/templates", "Templates", "Notes that start with their headings in place"),
            ("/notes/trash", "Trash", "Deleted notes, kept for 30 days"),
        ]),
        ("Organised by you", &[
            ("/files", "Files", "Your folders, as they are on your computer"),
            ("/homes", "Homes", "Projects and areas of your life"),
            ("/tags", "Tags", ""),
            ("/share", "Share", "Who may have a file, and packages of only that"),
        ]),
        ("Organised by Fusion", &[
            ("/kinds", "Kinds", "Bills, contracts, meetings and more"),
            ("/data", "Data", "Your library, spreadsheets, databases and GitHub as tables"),
            ("/resources", "Found inside", "What the nodes read, saw and heard in your files"),
        ]),
        ("Tidy up", &[
            ("/homes/needs", "Needs a home", ""),
            ("/kinds/needs", "Needs a kind", ""),
            ("/duplicates", "Duplicates", ""),
            ("/search?f.kind=failed", "Files that failed", ""),
        ]),
    ] },
    Place { id: "chats", title: "Chats", icon: "bubble.left.and.bubble.right", about: "Talk with the AI about everything you have", groups: &[
        ("", &[
            ("/chats", "Chats", "Talk with the AI, with your chats from ChatGPT, Claude and Gemini"),
        ]),
    ] },
    Place { id: "calendar", title: "Calendar", icon: "calendar", about: "Events, invitations and what happened on a day", groups: &[
        ("", &[
            ("/calendar", "Calendar", "Your calendars, birthdays and to-dos, kept in step with your phone’s calendar"),
            ("/day", "Days", "What happened on a day"),
        ]),
    ] },
    Place { id: "todos", title: "To-dos", icon: "checklist", about: "Everything there is to do, in one list", groups: &[
        ("", &[("/todos", "To-dos", "What there is to do, in your projects and areas")]),
    ] },
    Place { id: "photos", title: "Photos & videos", icon: "photo.on.rectangle", about: "Every photo and video by day, with people, places and albums", groups: &[
        ("", &[
            ("/photos", "Photos & videos", "Every photo and video by day, with people, places and albums"),
            ("/scenes", "Scenes", "Moments in videos, by what is in them"),
            ("/clips", "Clips", "Moments of your recordings, kept under a name"),
        ]),
    ] },
    Place { id: "collections", title: "Collections", icon: "folder", about: "Things that go together, as a list, a gallery, a table or a board", groups: &[
        ("", &[("/collections", "Collections", "Anything together: recordings, pictures, documents, emails, people")]),
    ] },
    Place { id: "capture", title: "What comes in", icon: "tray.and.arrow.down", about: "Watched folders, email, clipboard, screen", groups: &[
        ("", &[
            ("/capture", "Bring things in", "Record, add files or a link, and see what is being read"),
            ("/capture/record", "Cameras and screens", "Record several cameras, microphones and screens of your computer at once"),
            ("/capture/new", "Just in", "What came in last"),
            ("/send", "Sent to Fusion", "What you sent from other apps, with your notes"),
        ]),
        ("Comes in by itself", &[
            ("/watch", "Watched folders", "Folders Fusion reads, and what is waiting"),
            ("/capture/email", "Email accounts", ""),
            ("/capture/browser", "Browser", "Save pages from Chrome, Edge or Firefox"),
            ("/capture/phone", "Phone", "Your iPhone or iPad"),
            ("/capture/google-photos", "Photos from Google", "Everything in Google Photos into folders of your own"),
            ("/capture/photos", "Photos from Apple", "Your iCloud library into folders of your own"),
            ("/capture/notes", "Notes from other apps", "Out of Notion, Trilium, Apple Notes or Obsidian"),
            ("/clipboard", "Clipboard", "What you copied"),
            ("/capture/record", "Cameras and screens", "Several cameras, microphones and screens of your computer at once"),
            ("/capture/screen", "Screen", "Record what you do"),
            ("/capture/live", "Live", "What your computer sees and hears right now, without keeping any of it"),
        ]),
        ("For typing", &[
            ("/dictionary", "Dictionary", "Your words, names and snippets"),
            ("/dictionary/ideas", "Suggested words", ""),
            ("/dictionary/writing", "AI writing", "Tones and prompts for the pencil on the keyboard"),
        ]),
    ] },
    Place { id: "teach", title: "Teach", icon: "graduationcap", about: "Judge, datasets, training, your own models", groups: &[
        ("", &[
            ("/teach", "Teach Fusion", "A pair to judge, what Fusion learned, and your datasets"),
            ("/models", "Your models", "An AI model of your own, taught from your files on this computer"),
            ("/train-agent", "Train your own agent", "Show Fusion a task once, and it does it again"),
        ]),
        ("Judge", &[
            ("/same", "Same or not?", "Is it the same voice, face or picture?"),
            ("/prefer", "Better answer?", "Pick the better of two answers"),
            ("/rank", "Which passage answers?", "Pick the passage that answers"),
        ]),
        ("Collect", &[
            ("/datasets", "Datasets", ""),
            ("/datasets/topics", "Topics", "Data about one subject"),
            ("/make-data", "Make examples", "Questions, dialogues and labels from your files"),
            ("/make-data?tab=prompts", "Prompts", "What models are told when they make examples"),
        ]),
        ("Train and test", &[
            ("/learning", "Models in use", "What learned from your answers"),
            ("/datasets/tune", "Training runs", "Fine-tune a model"),
            ("/benchmarks", "Benchmarks", "Test models on your own questions"),
            ("/playground", "Playground", "Try models side by side"),
        ]),
    ] },
    Place { id: "automate", title: "Automate & agents", icon: "arrow.triangle.branch", about: "What Fusion does by itself", groups: &[
        ("", &[
            ("/agents", "Agents", "Small helpers that each look after one job by themselves"),
            ("/apps", "Use my apps", "Say it, and Fusion does it on your Mac"),
            ("/workflows", "Workflows", ""),
            ("/workflows/runs", "Runs", ""),
            ("/approvals", "Waiting for you", "Steps that need your OK"),
        ]),
        ("Get more", &[
            ("/marketplace", "Marketplace", "Workflows and nodes to add"),
            ("/settings/plugins", "Plugins", "Parts others made"),
            ("/plugin-pages", "Plugin pages", "Pages your plugins bring"),
            ("/functions", "Functions", "Your own code as steps"),
        ]),
        ("Look closer", &[
            ("/workflows/dashboard", "How runs went", ""),
            ("/workflows/compare", "Compare workflows", ""),
            ("/workflows/events", "Events", ""),
            ("/workflows/hooks", "Webhooks", "Start a workflow from outside"),
        ]),
    ] },
    Place { id: "settings", title: "Settings", icon: "gearshape", about: "AI, machines, storage and costs", groups: &[
        ("", &[("/settings", "All settings", "Find any setting")]),
        ("Everyday", &[
            ("/settings/account", "Sign-in and remote access", "Open Fusion from anywhere, who may, and AI apps over MCP"),
            ("/settings/phones", "iPhone and iPad", "Pair your phone and its keyboard"),
            ("/settings/sync", "Sync between devices", "Your dictionary, clipboard and search index, through iCloud Drive"),
            ("/settings/looks", "Looks", "Light or dark, colour, text size"),
            ("/settings/notifications", "Notifications", "What tells you, and quiet hours"),
            ("/settings/speech", "Languages and speech", "How recordings are written down, and voice chat"),
            ("/settings/music", "Music", "What counts as music"),
        ]),
        ("AI", &[
            ("/settings/models", "Models", "What answers, reads and listens"),
            ("/settings/costs", "Costs", "Budgets, and what was spent"),
            ("/settings/search", "Search and chats", "Answers, web results, words left out"),
            ("/settings/assistant", "Assistant", "What it may do without asking, and what it remembers"),
            ("/settings/apps", "Apps that ask", "Let a chat app or a program ask your library, as if it were an AI model"),
            ("/settings/map", "Map and fields", "How people, places and topics are found, and your own fields"),
        ]),
        ("Machines", &[
            ("/monitor", "Monitor", "Processor, memory and graphics now"),
            ("/nodes", "Your machines", "Other computers, and rented ones"),
            ("/settings/mesh", "Mesh", "A private network of your own devices"),
            ("/sandboxes", "Sandboxes", "Safe places code runs in"),
            ("/system", "Queue and logs", "What is waiting, and what failed"),
            ("/settings/computer", "Speed and addresses", "How much of this computer Fusion uses, its ports and logs"),
        ]),
        ("Your data", &[
            ("/storage", "Storage", "What each feature takes, and turning them off"),
            ("/system/backups", "Backups", "Copies of the catalogue"),
            ("/settings/passwords", "Passwords", "KeePass, Bitwarden or 1Password, on the computer Fusion runs on"),
            ("/settings/export", "Export everything", "All of it in one folder, in formats other apps open"),
            ("/settings/use", "What you use", "How often you use each part of Fusion, kept on this computer"),
            ("/settings/files", "Files Fusion reads", "Which files, watched folders, and what is written next to them"),
            ("/settings/connected", "Connected apps", "Email accounts, Mattermost, Telegram and screen capture"),
            ("/settings/privacy", "Privacy", "Usage statistics, and where keys and settings are kept"),
        ]),
    ] },
];

/// This app's own page for one of Fusion's addresses.
pub(crate) fn own(at: &str) -> Option<Go> {
    let part = |p: &str| Go::ReviewOf { part: p.into() };
    Some(match at {
        "/review" => Go::Review,
        "/games" => Go::Games,
        "/resources?tab=all" => Go::library("all"),
        "/photos" => crate::photos::go(""),
        "/search" => Go::library("recordings"),
        "/resources?tab=all&kind=video" => Go::library("videos"),
        "/resources?tab=all&kind=image" => Go::library("pictures"),
        "/resources?tab=all&kind=document" => Go::library("documents"),
        "/homes" => Go::Homes,
        "/todos" => Go::Todos { done: false },
        "/files" => Go::Folders,
        "/collections" => Go::Collections,
        "/tags" => Go::Tags,
        "/kinds" => Go::Kinds,
        "/day" => Go::Day { from: 0, to: 0 },
        "/homes/needs" => part("homes"),
        "/kinds/needs" => part("kinds"),
        "/graph?tab=same" => part("doubles"),
        "/people" => Go::people(Who::Everyone, ""),
        "/people?show=unnamed" => Go::people(Who::ToName, ""),
        "/people?show=voices" => Go::people(Who::Voices, ""),
        "/catch-up" => Go::CatchUp,
        "/papers" => Go::Papers {
            person: String::new(),
            section: String::new(),
        },
        "/family" => Go::Family,
        "/birthdays" => Go::Birthdays,
        "/dictionary" => Go::Dictionary,
        "/dictionary/ideas" => Go::Ideas,
        "/dictionary/writing" => Go::Writing,
        "/clipboard" => Go::clips(""),
        "/approvals" => part("approvals"),
        _ => return None,
    })
}

/// The places, for More.
pub(crate) fn all() -> Vec<Block> {
    let mut b = vec![
        head("All of Fusion", ""),
        entry(
            "mic",
            "Talk with Fusion",
            "Ask about your files out loud and hear the answer",
            Act::Talk,
        ),
        entry(
            "bubble.left",
            "Assistant",
            "Ask it to do anything in Fusion",
            Act::Web("/chats".into()),
        ),
    ];
    b.extend(PLACES.iter().map(|p| {
        entry(
            p.icon,
            p.title,
            p.about,
            Act::Open(Go::Place { id: p.id.into() }),
        )
    }));
    b
}

pub(crate) fn title(id: &str) -> &'static str {
    PLACES
        .iter()
        .find(|p| p.id == id)
        .map_or("Fusion", |p| p.title)
}

pub(crate) fn page(id: &str, here: &Here<'_>) -> Vec<Block> {
    let mut b = Vec::new();
    if here.account.is_some_and(|a| a.web.is_empty()) {
        b.push(Block::Note(CLOSED.into()));
    }
    for (group, sections) in PLACES.iter().filter(|p| p.id == id).flat_map(|p| p.groups) {
        if !group.is_empty() {
            b.push(head(group, ""));
        }
        b.extend(sections.iter().map(|(at, label, about)| {
            let (icon, act) = match own(at) {
                Some(go) => ("chevron.right.circle", Act::Open(go)),
                None => ("macwindow", Act::Web((*at).into())),
            };
            entry(icon, label, about, act)
        }));
    }
    b
}

pub(crate) const CLOSED: &str = "Pages with a window beside them are your computer's own, shown inside this app. They open once you allow it: on your computer, turn on Open Fusion to the internet in Settings › Sign-in and remote access.";

#[cfg(test)]
mod tests {
    use super::*;

    /// Every address of a page in the web app's own list.
    fn addresses(of: &str) -> Vec<String> {
        let at = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../web/src")
            .join(of);
        let text = std::fs::read_to_string(&at).unwrap();
        let mut found: Vec<String> = text
            .split("href: '")
            .skip(1)
            .map(|r| r.split('\'').next().unwrap().to_string())
            .collect();
        // (settings' topics: by their id, or a page of their own)
        for line in text
            .lines()
            .filter(|l| l.starts_with("  {id: '") && of.contains("topics"))
        {
            let id = line
                .trim_start_matches("  {id: '")
                .split('\'')
                .next()
                .unwrap();
            found.push(format!("/settings/{id}"));
        }
        for line in text.lines().filter_map(|l| l.strip_prefix("  page('")) {
            found.push(line.split('\'').next().unwrap().into());
        }
        found
    }

    #[test]
    fn no_page_of_fusion_is_missing_here() {
        let here: Vec<&str> = PLACES
            .iter()
            .flat_map(|p| p.groups)
            .flat_map(|g| g.1)
            .map(|s| s.0)
            .collect();
        let mut want = addresses("shell/places.ts");
        assert!(want.len() > 60, "{want:?}");
        want.extend(addresses("settings/topics.ts"));
        want.retain(|a| a != "/" && a != "/settings/all");
        let missing: Vec<&String> = want
            .iter()
            .filter(|a| !here.contains(&a.as_str()))
            .collect();
        assert!(missing.is_empty(), "add to PLACES: {missing:?}");
    }
}
