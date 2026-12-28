# Search like Google

Type words, or use the operators you know from Google. They work on recordings, videos, pictures, documents, email and
web pages alike.

![An AI answer above the results, with the recording and the second it came from](../screenshots/brochure/answers.jpg)

Type in the box on **Home**, or in the one on top of every page. Press the microphone to say it instead. Suggestions
come from your own files, people and collections as you type.

To jump to a page, a person or a setting, or to do something, press **Cmd+K** instead: see
[one box for everything](getting-around.md#one-box-for-everything-cmdk).

## Operators

| Type this | To find |
|---|---|
| `"annual report"` | These words together |
| `budget -draft` | Without a word. It works on any operator too: `-type:email` |
| `london OR paris` | Either word. Use brackets to group |
| `"the * of rent"` | Up to five words in the gap |
| `rent AROUND(3) london` | Two words at most 3 words apart |
| `intitle:budget`, `allintitle: annual budget` | Words in the title or the file's name |
| `intext:invoice`, `allintext: paid invoice` | Words in what was said or written |
| `inurl:2024` | In the file's path or the page's address |
| `site:example.com` | Web pages from a site, and email from addresses there |
| `folder:Work` | In a folder with this in its name |
| `in:"Family videos"` | In one of your collections |
| `type:video` | A recording, video, picture, document, page or email |
| `filetype:pdf` | Files that end in this |
| `lang:urdu`, `tag:receipts` | In a language, with one of your tags |
| `person:John` | Someone heard, seen or tagged in it, or that it's about |
| `speaker:John` | Someone who speaks in the recording |
| `from:sara`, `to:ali`, `subject:invoice` | Who sent an email, who it went to, its subject |
| `after:2024-03`, `before:2024`, `2019..2023` | By date |
| `duration:5m..10m`, `size>50MB` | By length and size |
| `related:x12` | Files like this one |

## One list for everything

Every kind of file is ranked together, by the words in it and by what it means. A file with your words in its title goes
up the list. Tabs count what was found: All, Recordings, Videos, Pictures, Documents, Email and
People. **Tools** narrow it by time, type, person, language, length and tag, and show newest first or only the exact words.
**Advanced search** is a form with every field, and shows the search it writes as you fill it in.

Pick a result to see what Fusion knows about it beside the list: a player, summary, speakers, people and places
mentioned, facts, chapters, faces, tags, collections, datasets and the file's details. On a phone, use **⋯ › Show
everything about it**. Its title opens the file.

Over the list you can act on everything found: **Save as a collection** (its recordings, kept up to date), **Make a
dataset**, **Run a workflow**, **Tag them** and **Export**. Make a dataset, Run a workflow and tagging take the first 500 files.
In **Tag files**, type tags with commas between them, or press the ones you use, then **Add** or **Take off**. The same
is on **Library › Everything**, for one file or all of those shown.

A picture or a sound with no words in it is found by meaning once Fusion has
[read it](../search-by-meaning.md#everything-at-once-pictures-videos-and-sounds-too).

Search by meaning stays quick as the archive grows: past 40,000 passages Fusion first looks at a rough copy of them in
memory, then compares the closest ones exactly.

## AI answers

Ask a question ("when does the lease end?") and Fusion writes a few sentences from the files it finds, each with the
number of the file it comes from. Questions in Roman Urdu and Punjabi count too ("party kab hai").

- **The results don't wait for it.** It's written while you read them, and closing the page stops it.
- **It stays on your computer.** The model Ask uses writes it when that model is on this computer or your network, else
  [Fusion's own model](../models.md). A model online writes it only if you pick one for search answers.
- **It only uses your files.** If they don't say, it says so. If it gives no source, it warns you to check.
- The first time, Fusion's own model downloads (1.1 GB, once). It says so until it's ready.
- Fusion's own model is small: check names, dates and amounts against the file.

Choose when to answer (questions, every search, or never) and which model writes it in **Settings › Search answers and
the web**. For any other search, press **Answer this with AI**.

## Web results

Off until you turn them on. They come from a [SearXNG](https://docs.searxng.org) server, whose address you give in
**Settings › Search answers and the web**.

- **Only the words you type are sent**, with operators the web knows (`"…"`, `-`, `OR`, `site:`, `filetype:`,
  `intitle:`, `before:`). People, folders, tags and collections are left out. Whoever runs the server can see
  the words.
- **It has to let apps search.** Public servers usually don't: on 27 Dec 2026, none of the 78 we tried did. On your
  own server, add `json` under `search: formats:` in `settings.yml`.
- A server that needs a sign-in can have a user name and password. Fusion keeps the password with its other keys and never
  shows it again.
- With no server, there are links that open the same search in DuckDuckGo or Google in your browser.

## For programs and the assistant

The assistant has the actions `search_all` and `answer_search`. The API:

| Call | Answers |
|---|---|
| `GET /api/search/all?q=` | The list (with nothing typed, `sort` alone lists everything; a file that doesn't say when it was made goes by when it was `added`): `tab`, `page`, `per`, `sort` (`newest`, `oldest`), `by` (`words`, `meaning`), and the tools `when`, `from`, `to`, `type`, `filetype`, `person`, `folder`, `site`, `lang`, `collection`, `tag`, `min`, `max`, `exact=1` |
| `GET /api/search/language` | The operators, tabs and tools, for a page to show |
| `GET /api/search/compose?all=&phrase=&any=&none=…` | Advanced search's form written as one search |
| `GET /api/search/complete?q=` | Suggestions while typing |
| `GET /api/search/answer?q=` | The AI answer. With `Accept: text/event-stream` it comes as it's written (`reading`, `sources`, `text`, `end`); otherwise the end as JSON. `ask=1` answers any words |
| `GET /api/search/web?q=&page=&when=` | Web results and what state they're in |

`PUT /api/ask/settings` takes `search: {web, answers, model}`, `web.searxng: {url, user}` and the secret
`searxng_password`.

## Related

- [Search by meaning](../search-by-meaning.md)
- [Search, metadata and tags](../search-metadata-tags.md)
- [Ask](ask.md)
- [Network connections](../network.md)
