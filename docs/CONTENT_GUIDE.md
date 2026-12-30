# Content guide

**How Fusion's words sound, and the rules that keep them the same on every screen, message and page.**

**What.** Voice, tone, the words Fusion uses for its own things, and the grammar and number rules for every button,
toast, error, empty state, command-line message, API error, web page and doc. **Where.** This page; the look and the
brand are in the [style guide](STYLE_GUIDE.md), and how a docs page is laid out is in
[Writing these docs](writing-docs.md). **Why.** Words are the most direct way Fusion talks to the person using it.
When the same thing is said the same way everywhere, they learn it once. **How.** Write with the three voice rules,
pick the tone for the moment, use the words in the [word list](#words-we-use), and check the
[rules](#grammar-and-mechanics) before you ship.

```mermaid
flowchart LR
  V["Voice: direct, honest, helpful"] --> T["Tone: picked for the moment"]
  T --> W["Words: the word list"]
  W --> R["Rules: case, numbers, dates"]
  R --> S["What the person reads"]
```

*The voice never changes; the tone fits the moment; the words and rules keep it consistent.*

Everyone who writes something a person will read follows this page: whoever builds a screen, writes an error,
adds a node, updates the site or writes a doc.

## Voice

Voice is who Fusion is. It's the same on every screen and for every reader.

| Rule | Means | Fusion example |
|---|---|---|
| **Direct and clear** | Say the point first, in as few words as it takes. One idea a sentence. | "3 recordings failed. Open them to see why." |
| **Honest** | Say what really happened and what Fusion really knows. No hype, no blame, no promises a test doesn't back. | "The voice match is a guess (score 0.62). Check it before you name the speaker." |
| **Helpful** | Tell the person what to do next, at the moment they need it. | "No AI model is set up. Open **Settings › AI** to pick one." |

The project rule sums it up: **say what happened, then what to do.**

## Tone

Tone changes with the moment, the way you'd speak differently when someone is busy, stuck or done.

| Moment | Tone | Fusion example |
|---|---|---|
| Everyday work (most screens) | **Neutral.** Short, informative, no feeling added. | "Add a watched folder to start transcribing." |
| Something finished | **Quietly pleased.** A plain confirmation; a little more only after long work. | "Saved." · "Dataset version 3 is finished: 1,204 examples." |
| Something went wrong | **Calm and useful.** Name the problem, then the fix. No "sorry", no "oops". | "Fusion can't reach the IMAP server. Check the address in **Settings › Email**, then try again." |
| Learning something new | **Guiding.** Offer the quick way and the full way; let them choose. | "New to workflows? Start from the default one, or read the [workflows guide](workflows.md)." |
| A limit or a rule | **Firm and plain.** State the rule and its reason once. | "This node can't run here: plugins that start a program need your OK in **Settings › Plugins**." |

Fusion keeps one person's own data, so it never scolds, lectures or guilt-trips. It only says "sorry" when it lost
something of the person's that can't be brought back.

## Writing principles

- **Short and to the point.** Leave out what the person doesn't need. "Saved" beats "Your changes have been saved
  successfully."
- **Most important first.** "2 files failed" before "Transcription finished". Lead with the number or the result.
- **Talk like a person.** No codes or internal names in place of a sentence: "The page couldn't load. Try again." not
  "HTTP 500" or `ERR_FETCH`. Add the technical detail after the sentence, where it helps someone fix it.
- **No exaggeration.** No "best", "always", "never fails", "instantly". Say what it does.
- **Equal footing.** No begging ("please"), no apologies, no blame ("you entered a wrong value"). Say what Fusion
  needs: "The port must be a number from 1 to 65535."
- **Neutral examples.** Invented people and data only (John, Foo, Bar, "Team meeting"), never real ones.

## Words we use

Use one word for one thing and one verb for one action, so a button always does what the same word did elsewhere.
The meanings of Fusion's own nouns are in the [glossary](concepts/glossary.md).

### Actions

| Use | For | Don't use |
|---|---|---|
| **New \<thing\>** | The button or menu item that opens a blank thing to fill in ("New dataset", "New workflow") | Add new, Create new |
| **Create** | The button that makes the thing once it's filled in ("Create", "Create dataset") | Make, Submit, OK |
| **Add** | Putting something into something that already exists ("Add to collection", "Add a watched folder") | Attach, Insert, New (for this) |
| **Remove** | Taking something out of a list, collection or person; the thing itself stays | Delete (for this), Detach |
| **Delete** | Getting rid of something for good, from the catalogue or the disk. Ask first if it can't be undone | Remove (for this), Erase, Destroy |
| **Forget** | Dropping what Fusion learned (a voiceprint, faces, a guess) while keeping the file | Delete (for this) |
| **Clear** | Emptying a field, a selection, a filter or a log | Reset (unless it truly resets to defaults) |
| **Discard** | Dropping changes that aren't saved yet | Throw away, Cancel (for this) |
| **Save** | Keeping changes | Apply (unless it applies without saving), Submit |
| **Cancel** | Closing a dialog without doing anything | Close (when work would be lost), No |
| **Close** | Closing a panel or dialog that changes nothing | Dismiss, Done (unless something finished) |
| **Turn on / Turn off** | Switching a feature; its state reads **On** / **Off** | Enable / Disable, Activate |
| **Sign in / Sign out** | Starting and ending a session (Fusion's sign-in page, an account) | Log in, Login, Log out |
| **Run** | Starting a workflow, a node or a job now | Execute, Trigger (as a verb), Launch |
| **Stop** | Ending something that's running | Abort, Kill, Terminate |
| **Undo** | Taking back the last change | Revert (in the app), Roll back (except for models) |
| **Open** | Going to a page or file | View, Navigate to, Go to |
| **Take it in** | Bringing a held-back email (or another file Fusion held back) into your library | Import (in the app), Accept, Approve |
| **Assign to** | Saying who a file or an email is about ("Assign to a person") | Tag (for people on files), Link, Attach |

### Things

| Use | Don't use |
|---|---|
| Fusion | FUSION, fusion (in prose; the command is `fusion`) |
| workflow (canvas, page), flow (in technical docs) | pipeline, graph (for a workflow) |
| recording | audio file, clip (unless it is a clip) |
| person, people | user (for someone in a recording), contact |
| address (an email address, a web address), URL (in technical docs and settings that take one) | link (for an address you type) |
| allow list, block list | whitelist, blacklist |
| Inbox (the page), held back (email Fusion kept out of your library), relevant | spam, junk (in the app), filtered, quarantined |
| library (everything Fusion has taken in) | catalogue (in the app; fine in technical docs) |
| time zone | timezone, TZ |
| sign-in (noun, "the sign-in page") | login (noun) |
| folder | directory (in the app; fine in CLI docs) |
| default store (the place), archive (what it holds), copy (a file in it) | backup (for the default store: a backup is something else), mirror |
| original (the person's own file) | source file, master |
| Fusion's metadata (what Fusion writes into a copy), XMP (in technical docs) | tags (for all of it), sidecar (in the app: say "a .xmp file beside it") |
| Settings › AI | Settings > AI, Settings / AI |
| main model (Settings › AI's), cheap model (the second, small one for bulk work: Settings › AI › Cheap model) | bulk model, mini model, budget model, secondary LLM |
| macOS (the system), Mac (the computer), Linux, Windows | OS X, Macintosh |
| language, in words ("Urdu (Latin script)"); the tag (`ur-Latn`) beside it or in technical docs | locale, lang code (in the app) |
| Roman Urdu (in prose) | roman-urdu, Urdu-Latin |

## Grammar and mechanics

### Capitals

- **Sentence case** for everything: titles, headings, buttons, menu items, labels, tabs. "Find duplicates", not
  "Find Duplicates".
- **Proper nouns** keep their capitals: Fusion, Whisper, Label Studio, Settings, Chats (as page names).
- A sentence that starts with a number doesn't capitalise the next word: "3 files failed".
- **Acronyms in capitals:** AI, MCP, OCR, IMAP, URL. File extensions in lower case: "notes.pdf".

### Contractions

Use the common ones: can't, don't, isn't, it's, you're, we'll, couldn't. They sound like a person. Skip unusual ones
(would've, it'll, there're) and slang (ain't, y'all). Avoid "'s" for "is" or "has" after a name, where it reads like
a possessive: "Foo is speaking", not "Foo's speaking".

### Pronouns

- Speak to the person as **you**.
- Fusion is **Fusion** in messages ("Fusion couldn't reach the server"), not "we" or "I".
- No "my" where it adds nothing: "Edit profile", not "Edit my profile". Keep it only where it names the scope, on a
  button that acts on everything the person has ("Look at my pictures", "Find faces in my files"), or a choice the
  person reads as their own words ("My data (the passages above)").

### Active voice

Say who did it: "Fusion matched 12 faces to Foo", not "12 faces were matched". Use the passive only when who did
it doesn't matter: "Saved", "3 files were skipped because they're empty".

### Articles

Use "a" and "the" in sentences, empty states and help text. Drop them on buttons, menu items and dialog titles:
"Add folder", "Delete recording?".

### Punctuation

- **No full stop** on buttons, titles, headings, menu items, tabs, labels, placeholders, tooltips, one-sentence
  toasts, checkboxes and radio buttons. Use full stops when there's more than one sentence.
- **Oxford comma:** "voices, faces, and names".
- **No semicolons.** Make two sentences.
- **No "&"** except in a proper name. Write "and".
- **Ellipsis (…)** only for something in progress ("Transcribing…") or a menu item that opens a dialog
  ("Delete…"). One character, not three dots.
- **Exclamation marks** almost never. Not in errors.
- **Question marks** only for a real question: "Delete 3 recordings?", "Forgot the password?".
- **Quotation marks** around names the person typed: Delete "Team meeting"? For a UI element, use **bold** instead
  (see below).
- **Colon** to introduce a list. The word after a colon is lower case unless it's a name.
- **Slashes:** write "or" when there's room ("audio or video"); a slash only where space is tight.
- **Ranges:** an en dash with no spaces: 10–100 MB, Jan 15–31.

### No Latin abbreviations

| Use | Not |
|---|---|
| for example, such as | e.g. |
| that is | i.e. |
| and so on, and more (or end the list) | etc. |
| through, by way of | via (in UI text; fine in technical docs) |

### Lists

- Start with a short sentence that ends in a colon.
- Keep the items parallel: all start with a verb, or all are nouns.
- Capital first letter, no punctuation at the end of each item, no commas between items.
- Six items or fewer; split a longer list.
- Numbered lists only for steps in order.

### Menus

Order items by how often they're used, most common first. Use "verb + noun" ("Rename recording"), or just the verb
when the menu already names the thing ("Rename"). Put destructive items last, after a divider.

### Inclusive words

- No words about age, gender or ability to describe a group: "firefighter", not "fireman"; "everyone", not "guys".
- **allow list / block list**, not whitelist / blacklist. **primary / replica**, not master / slave (a git branch
  named `master` is a name, not prose).
- Regions by name, not "overseas" or "foreign".
- **Never colour alone.** Say "Press **Approve**", not "press the green button". A status always has a word or icon
  next to its colour.
- Describe the goal, not the sense used to reach it: "Learn more", not "See more"; "Find", not "Look for".

### UI elements

Write the name of a button, menu, page or setting in **bold**, exactly as it appears: Press **Save**. Open
**Settings › AI**. Use `›` between levels of a path. Use quotation marks for a UI element only where bold can't be
shown (a plain-text log or a terminal).

## Numbers, dates and times

### Numbers

- Digits for all numbers in the app: "3 files", not "three files".
- A comma every three digits from 1,000: 1,204 examples, 5,345 MB. Not in years (2026), ports (8000), versions
  (2.19.1), page numbers or resolutions (1920 × 1080).
- A space between a number and its unit: 5 MB, 12 s, 2 h. Not for percentages: 45%.
- Sizes: B, KB, MB, GB, TB. Fusion counts in steps of 1,024.

### Times and durations

- **24-hour clock:** 07:05, 21:30. No am or pm.
- Durations, short form (tables, chips): 45 s, 12 min, 2 h 5 min. In a sentence, write the words: "about 2 hours".
- Recording positions are clock stamps: 1:23 in a short recording, 00:01:23 in transcripts and citations.
- How long ago, by age:

| Age | Show |
|---|---|
| Under a minute | just now |
| Under an hour | 13 min ago |
| Under a day | 3 h ago |
| Yesterday | yesterday |
| Under a week | 4 days ago |
| Older | the date: 14 Aug 2026 (with the time where it matters: 14 Aug 2026, 10:30) |

### Dates

- Spell out the month, short form where space is tight: 14 December 2026, 14 Dec 2026. Fusion uses the date order
  of the person's own locale, so "Dec 14, 2026" in the United States.
- Where a machine-readable date helps (file names, exports, logs, the CLI), use ISO 8601: 2026-12-14.
- Never all-number dates with slashes (12/14/2026, 14/12/2026): they read differently in different countries.
- No "1st", "23rd".
- Date ranges with an en dash: 6–8 Feb 2026. Weeks start on Monday.
- Months and days are short only inside a date: "Recorded in September", not "Recorded in Sep".

## Errors, empty states and confirmations

- **An error** says what failed and what to do, in that order, in one or two sentences. Add the technical detail
  after it, for whoever has to fix it: "Fusion couldn't read "notes.pdf": the file is damaged. Open it in another
  app to check it, or delete it from the folder. (pdf: bad xref at 1,204)"
- **An empty state** says what isn't there and, if there is one, the action that fills it: "No datasets yet. Make
  one from search results with **Make a dataset**."
- **A confirmation** asks a question that names the thing and the result, and its buttons repeat the verb:
  Delete "Team meeting"? · "This deletes the recording and its transcript for good." · **Delete** / **Cancel**.
- **A toast** is one short sentence with no full stop: "Saved", "3 faces added to Foo". Add **Undo** when the
  action can be undone.
- **Command-line and API errors** follow the same rule: the sentence first, then the code or detail. Exit codes and
  error codes don't change: scripts depend on them.

## What not to change

Some words are names that saved workflows, settings files, plugin manifests or scripts carry: node kinds
(`flow.approve`), setting keys, API field names, CLI flags, error codes. Changing them breaks the person's data, so
they're one-way doors (see the project rules and `rust/DECISIONS.md`). Fix only the words a person reads around them:
labels, help text and messages.

Command-line help and errors that match the original Python app word for word are checked by the parity tests, so
they keep the reference's wording (some still say "e.g.") until that check is retired. New messages follow this
guide.

## Checklist before you ship

1. Does it say what happened, then what to do?
2. Sentence case, no full stop on a button or title?
3. The words in the [word list](#words-we-use)?
4. No "sorry", "please", "e.g.", "etc." or "successfully"?
5. 24-hour times, commas in big numbers, a space before units?
6. Every UI element in **bold**, and nothing told by colour alone?
7. Does every control have a name a screen reader can read, that matches its visible words ([Accessibility](ACCESSIBILITY.md))?

## See also

- [Style guide](STYLE_GUIDE.md): the brand, colours, type and the web app's design system
- [Accessibility](ACCESSIBILITY.md): keyboard, contrast, names and the check every page passes
- [Writing these docs](writing-docs.md): how a docs page is laid out
- [Glossary](concepts/glossary.md): what each of Fusion's words means
