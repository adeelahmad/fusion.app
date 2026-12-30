# Fusion for AI assistants (MCP)

Fusion has a built-in [MCP](https://modelcontextprotocol.io) server. Connect ChatGPT, Claude, Cursor or any MCP
client to it and that assistant can search and read your own knowledge: conversations, people, the graph, pictures,
video frames, sounds, and even your machines' status. It is the same knowledge Fusion builds for you, offered to the
assistant you already use, on your terms.

- **Reads, and does things only if you let it.** An app that signs in reads (the OAuth scope `fusion.read`). To do
  things in Fusion it needs `fusion.actions`, and to make datasets `fusion.datasets`: it has them when it asks and you
  allow it, or when you turn on **Can do things in Fusion** beside it. The MCP token has all three.
- **Risky steps wait for your yes.** What deletes, sends, shares, costs money or changes settings is asked on the
  Approvals page and in Telegram first, whatever the permission mode. What an app adds to a dataset waits for your
  review.
- **Your Mac's apps are apart.** Only Fusion's own MCP token can use them, and only once you
  [let it](apps.md#from-an-app-connected-over-mcp).
- **Yours to switch off.** The server is off until you turn it on in **Settings › MCP and remote access**, and you
  can disconnect any app there at once.
- **Private by default.** On this computer it needs no tunnel. For assistants on the web, turn on **Remote access**
  (a Cloudflare quick tunnel or your own domain): the MCP server goes through it, and Fusion itself only if you
  [open it with a sign-in](remote-access.md).

## The tools

76 tools: 63 built into the server, 5 that do what Fusion's pages do, and 8 for your recordings that come from Chats
(they appear once you have recordings). With several namespaces (Work, Home), the recordings' tools take a `namespace` argument: an id or `all`.

| Capability | Tools |
|---|---|
| Knowledge graph | `graph_ask` (a question answered from the graph and recordings), `graph_find`, `graph_walk` |
| Search by words and meaning | `search_words`, `search_meaning` (optional `index`: which embedding model's index, the one in use when left out), `search_results` (what Fusion's nodes found in every file: labels, faces, text) |
| Pictures and video | `search_faces`, `search_pictures`, `similar_pictures`, `nearby_pictures`, `video_frames` (what was on screen), `search_scenes` |
| Everything at once | `search_everything` (recordings' words, files' text, pictures, moments of videos and sounds, by meaning or like a file) |
| Decisions | `decide` (one of the answers you give, a yes or no, or a score, about a text, with how likely each answer is) |
| Sound and voices | `search_sounds`, `list_speakers` |
| People and days | `get_person`, `person_suggestions` (who else may be this person, by voice and face; with Fusion's own token, `confirm_person_suggestions` and `reject_person_suggestions`), `get_dossier` (a topic, person or place as its page shows it), `get_day`, `catch_up` (what you promised someone, what they promised you, what to ask about), `list_documents` (whose passport, report or lease, and what's expiring; hidden numbers left out), `list_family` |
| Recordings | `list_recordings`, `read_recording`, `recording_info`, `find_duplicates`, `partial_recordings` (transcribed only in part; with Fusion's own token, `transcribe_rest` does the rest) |
| Documents, email and files | `read_document` (a file's text by page, its language and the names it says), `list_files` (by kind or language), `list_languages`, `read_conversation` (a whole email conversation) |
| How things are organised | `tags` (with Fusion's own token, `tag_files`), `list_collections`, `list_namespaces`, `list_kinds`, `get_kind`, `list_homes`, `get_home`, `resource_info` |
| Your Mac's apps (with Fusion's own token, once you [let it](apps.md#from-an-app-connected-over-mcp)) | `use_apps` (a task in plain words; you say yes first), `apps_status`, `apps_stop` |
| Your chats | `list_chats` (found by any word in them; those from ChatGPT, Claude and Gemini too), `export_chat` (as Markdown, OpenAI chat messages, JSON Lines rows, ChatGPT's or ShareGPT's shape). With Fusion's own token: `ask_chat` (asks Fusion's AI, in a new chat or one that's there), `change_chat` (rename, star), `import_chats`, `undo_chat_import` and `delete_chats` (these two only when your permission mode is **Allow everything**, since deleting asks you first otherwise) |
| Your password manager (with Fusion's own token only) | `find_login` (a pointer to a login by its name or site, never a password or a user name), `lock_logins` |
| Datasets (read) | `list_datasets`, `get_dataset` (versions, counts, export formats), `read_examples` (a page of examples, by state, split, kind or words) |
| Datasets (make, with `fusion.datasets`) | `create_dataset`, `add_examples` (up to 500 at once), `edit_example`, `new_dataset_version`, `freeze_dataset_version`, `export_dataset_version` |
| Do things in Fusion (with `fusion.actions`) | `find_actions` (what can be done, by what you want or by area), `look_with_action` (an action that only reads), `do_action`, `action_result` (how a step that waited for you ended), `undo_action` |
| Storage | `storage_features` (what each feature takes, when it was last used, whether it's on; with Fusion's own token, `turn_feature` turns one off or on, and `ask_to_remove_from_storage` asks you to let its downloads go: nothing goes until you say yes under Settings › Storage) |
| Infrastructure and learning | `mesh_status` (your private network), `job_status` (a background job), `learning_status` (the learning loops) |

Answers cite their sources as `[#id @ hh:mm:ss]` for recordings and `[x12 p.3]` for files, so the assistant can
point you to the moment it quotes.

## Letting an assistant do things

A connected assistant can do what you do on Fusion's pages: add a to-do or an event, look through your inbox, write
an email draft, tidy photos and files, follow a feed, start a workflow. They are the same several hundred named actions
[Fusion's own assistant](assistant.md) has, so a new feature is there for both at once.

1. The app looks for an action (`find_actions`: "add a to-do"), then does it (`do_action`) or reads with it
   (`look_with_action`).
2. What can be undone happens at once and is kept in the list of steps under the app's name. The app can take back its
   own steps (`undo_action`), and no one else's.
3. What deletes, sends, shares, starts something heavy, costs money, or changes settings, an agent or a workflow waits for your
   yes on the **Approvals** page (and in Telegram): "ChatGPT asks: Delete a collection". Nothing happens until you
   answer. With no answer in 30 minutes it's a no.

Which steps ask depends on the permission mode in **Settings › Assistant**: with **Ask for everything**, every change
does. **Allow everything** doesn't hold for connected apps: they still ask before the steps above. And when an app has
read something in Fusion that gives orders to an AI (a trick in an email, say), each change it makes in the next hour asks.

Some things no app can do, whatever you allow: answer approvals, send an email to other people, read passwords and
keys, change budgets, sign-in or permissions, allow code to run. Hidden numbers of your documents are taken out of
every answer.

To let an app do things: turn on **Can do things in Fusion** beside it in **Settings › MCP and remote access**. It
doesn't have to connect again, though it may have to list its tools again. An app that asks for it when it connects
says so before you press **Allow**. An app with the MCP token always can.

## Letting an assistant make datasets

An assistant can turn what it finds in your archive into training data: "make a dataset of question and answer
pairs from my budget meetings". It works like this:

1. It makes the dataset (`create_dataset`) and adds examples (`add_examples`). Each example goes into the dataset's
   draft **waiting for your review**, marked as made by that app (its name shows on the example).
2. If it changes an example (`edit_example`), the changed one waits for your review again. The old one stays stored.
3. Open **Teach › Datasets**, pick the dataset and open **Review**: keep or drop each example.
4. A version freezes only once nothing waits. The assistant can ask to freeze it (`freeze_dataset_version`), but
   Fusion refuses while any example waits for you. After that it can export the frozen version
   (`export_dataset_version`) to files on this computer.

The MCP token can always do this. An app that signs in with OAuth asks for the scope `fusion.datasets`, and Fusion
tells you so before you press **Allow**; without it the app only reads, and it never sees these tools.

## Connect an assistant

**On this computer** (Claude Code, Claude Desktop, Cursor, VS Code): turn the server on in **Settings › MCP and
remote access**, then copy the client setup shown under **Connecting a client**, with its MCP token.

**On the web** (ChatGPT, Claude's custom connectors): turn on **Remote access** too, copy the `https://…/mcp`
address and add it in the assistant as an MCP server with OAuth. Fusion is its own sign-in server (OAuth 2.1 with
PKCE): press **Allow** in Fusion when it asks. Full steps, what an app gets and the endpoints for developers:
[Connecting ChatGPT and other apps (OAuth)](mcp-oauth.md).

## Things to ask

- "What did John and I decide about the London trip? Quote the moment."
- "Who do I talk with most about launches, and what do they usually say?"
- "Find the meeting where a whiteboard was on screen and show me the frames."
- "What happened on 2 March 2024? Recordings, files and who was there."
- "Find photos of receipts from last month and anything taken near them."
- "Is my GPU machine online on the mesh, and is the faces model waiting for my OK?"

- "Add milk to my to-dos, and move Thursday's dentist to Friday at 10:00."
- "Draft an answer to Sara's last email. I'll send it myself."

## Not yet

- An app can't approve examples of a dataset or freeze one with examples waiting: those stay yours.
- ChatGPT's mTLS client certificate isn't checked (see [the OAuth page](mcp-oauth.md)).
