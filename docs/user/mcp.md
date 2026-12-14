# Fusion for AI assistants (MCP)

Fusion has a built-in [MCP](https://modelcontextprotocol.io) server. Connect ChatGPT, Claude, Cursor or any MCP
client to it and that assistant can search and read your own knowledge: conversations, people, the graph, pictures,
video frames, sounds, and even your machines' status. It is the same knowledge Fusion builds for you, offered to the
assistant you already use, on your terms.

- **Read-only.** Every tool only reads. Each one is marked `readOnlyHint: true`, and the OAuth scope is
  `fusion.read`. There are no write tools: an assistant can't change, delete or send anything.
- **Yours to switch off.** The server is off until you turn it on in **Settings › MCP and remote access**, and you
  can disconnect any app there at once.
- **Private by default.** On this computer it needs no tunnel. For assistants on the web, turn on **Remote access**
  (a Cloudflare quick tunnel or your own domain): only the MCP server goes through it, never the app itself.

## The tools

31 tools: 23 built into the server, and 8 for your recordings that come from Ask (they appear once you have
recordings). With several namespaces (Work, Home), the recordings' tools take a `namespace` argument: an id or `all`.

| Capability | Tools |
|---|---|
| Knowledge graph | `graph_ask` (a question answered from the graph and recordings), `graph_find`, `graph_walk` |
| Search by words and meaning | `search_words`, `search_meaning`, `search_results` (what Fusion's nodes found in every file: labels, faces, text) |
| Pictures and video | `search_faces`, `search_pictures`, `similar_pictures`, `nearby_pictures`, `video_frames` (what was on screen), `search_scenes` |
| Sound and voices | `search_sounds`, `list_speakers` |
| People and days | `get_person`, `get_dossier` (a topic, person or place as its page shows it), `get_day` |
| Recordings | `list_recordings`, `read_recording`, `recording_info`, `find_duplicates` |
| Documents, email and files | `read_document` (a file's text by page, its language and the names it says), `list_files` (by kind or language), `list_languages` |
| How things are organised | `list_collections`, `list_namespaces`, `list_kinds`, `get_kind`, `list_homes`, `get_home`, `resource_info` |
| Your Ask conversations | `list_chats`, `export_chat` (as OpenAI chat messages, JSON Lines rows or Markdown) |
| Infrastructure and learning | `mesh_status` (your private network), `job_status` (a background job), `learning_status` (the learning loops) |

Answers cite their sources as `[#id @ hh:mm:ss]` for recordings and `[x12 p.3]` for files, so the assistant can
point you to the moment it quotes.

## Connect an assistant

**On this computer** (Claude Code, Claude Desktop, Cursor, VS Code): turn the server on in **Settings › MCP and
remote access**, then copy the client setup shown under **Connecting a client**, with its MCP token.

**On the web** (ChatGPT, Claude's custom connectors): turn on **Remote access** too, copy the `https://…/mcp`
address and add it in the assistant as an MCP server with OAuth. Fusion is its own sign-in server (OAuth 2.1 with
PKCE): press **Allow** in Fusion when it asks. Full steps, what an app gets and the endpoints for developers:
[Connecting ChatGPT and other apps (OAuth)](mcp-oauth.md).

## Things to ask

- "What did Ali and I decide about the Lahore trip? Quote the moment."
- "Who do I talk with most about launches, and what do they usually say?"
- "Find the meeting where a whiteboard was on screen and show me the frames."
- "What happened on 2 March 2024? Recordings, files and who was there."
- "Find photos of receipts from last month and anything taken near them."
- "Is my GPU machine online on the mesh, and is the faces model waiting for my OK?"

## Not yet

- Write tools (adding notes, naming a voice, starting a workflow) are not built: everything is read-only today.
- ChatGPT's mTLS client certificate isn't checked (see [the OAuth page](mcp-oauth.md)).
