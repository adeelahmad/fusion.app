# API and MCP

**Programs talk to Fusion three ways: the local HTTP API with Fusion's token, the read-only MCP server for AI assistants, and webhooks that start or resume a workflow.**

**What.** The HTTP API (address, sign-in, the main route groups), the MCP server and its tools, OAuth for ChatGPT and other web apps, and webhooks coming in.

**Where.** Routes are wired in `rust/app/src/units/mod.rs` and answered mostly by `rust/reads` (with `rust/server`, `rust/nodes`, `rust/steps` and `rust/app/src` for their own groups; webhooks are `rust/steps/src/hooks.rs`). The API's sign-in check is `rust/app/src/guard.rs`. The MCP server is `rust/mcp` (`server.rs`, `tools.rs`, `oauth.rs`).

**Why.** Fusion is local first: the API listens on this computer only, and a tunnel exposes the MCP server, webhook calls and a paired phone's calls (ADR-022, ADR-062, ADR-077, ADR-139). The app and its API join them only when the owner opens them, behind a sign-in (ADR-140).

**How.** Scripts and agents on this computer use the API with the token in `<home>/web.token`. AI assistants use MCP with the MCP token, or sign in with OAuth when they live on the web. Outside services call `POST /hooks/<id>` with the hook's own token.

```mermaid
sequenceDiagram
  participant C as MCP client
  participant T as Cloudflare tunnel
  participant M as MCP server
  participant O as OAuth
  participant A as Fusion API and Chats
  C->>T: POST /mcp (no token)
  T->>M: forwarded
  M-->>C: 401 with resource metadata
  C->>O: register, authorize (PKCE)
  O-->>C: owner presses Allow, token issued
  C->>T: POST /mcp tools/call search_words
  T->>M: forwarded with Bearer token
  M->>A: the same search Ask uses
  A-->>M: results with citations
  M-->>C: tool result
```

*A web client signs in with OAuth through the tunnel, then calls read-only tools that ask Fusion's own API and Chats.*

## The HTTP API

| What | Value |
|---|---|
| Address | `http://127.0.0.1:8767` (`api_port`; `--port` or `PORT` changes it). The web app on `127.0.0.1:8765` forwards `/api` and `/media` to it, so either works. |
| File socket | `api_socket: auto` also listens on `api.sock` beside the catalogue (a named pipe on Windows), which only your user can open. |
| Token | `<home>/web.token` (`~/.config/fusion` unless `FUSION_HOME` is set). `fusion serve` prints a link with it that signs the browser in. |
| Sign-in | `Authorization: Bearer <token>`, or the cookie `fusion_token` that `POST /api/login` sets. |
| Changes | Every method other than GET and HEAD needs the header `X-Fusion: 1` (no cross-site forms). |
| Host | When it listens on this computer, the `Host` must be `127.0.0.1`, `localhost` or `::1` (no DNS rebinding). |
| Errors | JSON `{"error": "..."}` with the status: 401 not signed in, 403 refused, 404 not found, 400 bad input, 503 a tool is missing, 507 storage full. |
| A plugin's own token | A plugin's program calls `http://127.0.0.1:<port>/as-plugin/api/...` with `Authorization: Bearer fpl_...`, and only what its `permissions.api` names and you allowed. Make or take away the token in Automate › Plugins. It isn't a sign-in: it works nowhere else. |
| No sign-in | `/iiif/...` and `/public/...` (GET), `POST /hooks/<id>` (its own token), `POST /api/login`. |

```sh
TOKEN="$(cat ~/.config/fusion/web.token)"
curl -s http://127.0.0.1:8767/api/plugins -H "Authorization: Bearer $TOKEN"
curl -s -X POST http://127.0.0.1:8767/api/flows/photos/runs \
  -H "Authorization: Bearer $TOKEN" -H "X-Fusion: 1" -H "Content-Type: application/json" \
  -d '{"scope": {"by": "collection", "id": "Inbox"}, "dry_run": true}'
```

### Route groups

There are several hundred routes. They group by their first segment:

| Group | Prefixes | What for |
|---|---|---|
| Library and files | `/api/files`, `/api/resources`, `/api/library`, `/api/collections`, `/api/day`, `/api/homes`, `/api/kinds`, `/api/tags`, `/api/notes`, `/media/{id}` | Recordings, every other file and its derived files, facts, metadata, collections, homes and kinds |
| Taking in | `/api/watch`, `/api/capture`, `/api/mail`, `/api/storage`, `/api/backups`, `/api/exports` | Watched folders, screen capture, mailboxes, uploads, storage, backups |
| People | `/api/people`, `/api/voices`, `/api/speakers`, `/api/faces`, `/api/merges`, `/api/same` | Voiceprints, faces and names that point to one person |
| Search and chats | `/api/search` ([one list, answers and web results](../user/search.md#for-programs-and-the-assistant)), `/api/find`, `/api/ask` (and `/api/ask/export`, `/api/ask/read`, `/api/ask/collection` for exports and collections of what the AI read), `/api/ai`, `/api/chats`, `/api/pictures`, `/api/scenes`, `/api/sounds` | Search by words and meaning, Ask, AI on one recording |
| Graph | `/api/graph`, `/api/ontology` | The knowledge graph, its review and history |
| Flows and automation | `/api/flows`, `/api/hooks`, `/api/approvals`, `/api/events`, `/api/jobs`, `/api/failed`, `/api/notifications` | Flows and runs, webhooks, approvals, the event stream (`GET /api/events` is Server-Sent Events) |
| Extensions | `/api/plugins`, `/api/python`, `/api/sandboxes`, `/api/mcp`, `/api/telegram` | Plugins, the Python node, sandbox VMs, the MCP server's settings, the Telegram bot |
| Datasets and learning | `/api/datasets`, `/api/dataset-build`, `/api/refine`, `/api/tune`, `/api/bench`, `/api/evals`, `/api/prefer`, `/api/learning`, `/api/topic-data`, `/api/prompts`, `/api/playground` | Datasets and versions, refining, fine-tuning (local and through compute plugins), benchmarks, learning loops |
| Machines and spend | `/api/mesh`, `/api/nodes`, `/api/spend`, `/api/system`, `/api/settings`, `/api/logs`, `/api/pause`, `/api/ease`, `/api/memory`, `/api/workers` | The private network, other Fusion machines, AI spend and budgets, settings, logs |

<details markdown="1">
<summary>Routes most useful to an agent (1 minute)</summary>

| Route | What |
|---|---|
| `GET /api/flows`, `GET /api/flows/{id}`, `PUT /api/flows/{id}` | List, read and save flows. |
| `POST /api/flows/validate` | Check a flow without saving it. |
| `POST /api/flows/{id}/runs` | Start a run: `{"scope": {"by": "all"}}` (or `collection`, `search`, `ids`), with `dry_run` to see what it would take. |
| `GET /api/flows/runs/{run}`, `.../items`, `.../events`, `.../trace` | Follow a run. |
| `POST /api/flows/runs/{run}/cancel`, `pause`, `resume`, `retry` | Steer a run. |
| `GET /api/flows/steps`, `GET /api/flows/types` | The node catalogue and port types. |
| `GET /api/approvals?state=pending`, `POST /api/approvals/{id}/answer` | Approvals ([Approvals](../approvals.md)). |
| `GET /api/changes?after=&limit=` | What came in or changed since you last asked, oldest first: `{changes: [{ref, kind, title, what, first_seen, updated}], next, more}`. Keep `next` and send it as `after` the next time. `what` is `new`, `changed` or `gone`. |
| `POST /api/events`, `GET /api/events/heard` | Send an event; the last events heard ([Flow control](../flow-control.md)). |
| `GET /api/plugins` and the rest of `/api/plugins` | [Plugin reference](plugin-reference.md). |
| `GET /api/python`, `POST /api/python/run`, `POST /api/python/approve` | The Python node's runtime, a direct run, approving code. |
| `POST /api/python/packages`, `DELETE /api/python/packages/{name}` | Packages from PyPI the code may import. |
| `GET /api/ai/status`, `GET /api/ai/models` | The AI endpoint in Settings › AI and its models. |

</details>

## The MCP server

| What | Value |
|---|---|
| Endpoint | `http://127.0.0.1:8769/mcp` (the port is a setting; every other path is 404) |
| Transport | MCP streamable HTTP, stateless, JSON answers (`rmcp`) |
| Off by default | Turn it on in **Settings › MCP and remote access** |
| Sign-in | `Authorization: Bearer <MCP token>` (shown on that page, or `GET /api/mcp/token`; `POST /api/mcp/token` makes a new one), or an OAuth access token |
| Host | This computer, or a tunnel's hostname; anything else is 404 |
| Scopes | `fusion.read` for every app; `fusion.datasets` to make datasets; `fusion.actions` to do things in Fusion. The last two only when you allow them for that app. Tools that only read say so (`readOnlyHint: true`) |
| Fusion's own token | Has all three, and the few tools no signed-in app gets (below) |
| Remote access | A Cloudflare quick tunnel (`https://<random>.trycloudflare.com`) or your own named tunnel. The MCP server and webhook calls go through it; the app and its API only behind the owner's sign-in (`/signin`, ADR-140), which takes a browser's session cookie, not the API's token. |

For an MCP client on this computer, copy the setup shown under **Connecting a client** on the settings page. It is the endpoint above plus the `Authorization` header.

### The tools

Most tools ask Fusion's API (`API_TOOLS` in `rust/mcp/src/tools.rs`), and five do Fusion's named actions. Beside them are the tools for the recordings (`rust/ask/src/tools.rs`, *Chats* below), which appear once there are recordings and are the same tools the model in Chats uses. [The MCP guide](../user/mcp.md#the-tools) lists every one.

| Capability | Tools | From |
|---|---|---|
| Recordings: words and meaning | `search_words`, `search_meaning` | Chats |
| Recordings: read and list | `list_recordings`, `read_recording`, `recording_info`, `list_speakers` | Chats |
| Knowledge graph | `graph_find`, `graph_walk` (Chats), `graph_ask` (API) | Both |
| Files and what nodes found | `search_results`, `resource_info`, `find_duplicates` | API |
| Documents and languages | `read_document` (Chats and API), `list_files`, `list_languages` (API) | Both |
| Pictures and video | `search_faces`, `search_pictures`, `similar_pictures`, `nearby_pictures`, `search_scenes`, `video_frames` | API |
| Sound | `search_sounds` | API |
| People and days | `get_person`, `get_dossier`, `get_day`, `catch_up`, `list_documents`, `list_family` | API |
| Organising | `list_collections`, `list_namespaces`, `list_kinds`, `get_kind`, `list_homes`, `get_home` | API |
| Chats | `list_chats`, `export_chat` (Markdown, OpenAI chat messages, JSON Lines, ChatGPT's or ShareGPT's shape) | API |
| Storage | `storage_features` | API |
| Machines and learning | `mesh_status`, `job_status`, `learning_status` | API |
| Datasets, to read | `list_datasets`, `get_dataset`, `read_examples` | API |
| Datasets, to make (`fusion.datasets`) | `create_dataset`, `add_examples`, `edit_example`, `new_dataset_version`, `freeze_dataset_version`, `export_dataset_version` | API |
| Do things (`fusion.actions`) | `find_actions`, `look_with_action`, `do_action`, `action_result`, `undo_action` | Actions |
| Fusion's own token only: chats | `ask_chat`, `change_chat`, `delete_chats`, `import_chats`, `undo_chat_import` | API |
| Fusion's own token only: the rest | `use_apps`, `apps_status`, `apps_stop`, `find_login`, `lock_logins`, `transcribe_rest`, `tag_files`, `confirm_person_suggestions`, `reject_person_suggestions`, `turn_feature`, `ask_to_remove_from_storage` | API |

With several namespaces (Work, Home), the recordings' tools take a `namespace` argument: an id or `all`. Answers cite recordings as `[#id @ hh:mm:ss]` and files as `[x12 p.3]`.

!!! note "Adding a tool"
    The tool list is part of the binary. A new tool is a code change in `rust/mcp/src/tools.rs` (or a new Ask tool in `rust/ask`), not a plugin. To let AI apps do something new, add a named action in `rust/actions` instead: `do_action` finds it, and Fusion's own assistant can do it too.

### OAuth for ChatGPT and other web apps

Web apps can't be given a token by hand, so Fusion is its own OAuth 2.1 authorization server (ADR-077).

1. Turn on the MCP server and **Remote access** in Settings › MCP and remote access.
2. Copy the `https://.../mcp` endpoint and add it in ChatGPT (or Claude's custom connectors, MCP Inspector, Cursor) as an MCP server with OAuth.
3. The app opens a Fusion page. Press **Allow** on the request in Settings › MCP and remote access, or paste the MCP token on that page.

!!! video "Video coming: Connect ChatGPT to Fusion with OAuth (90 s)"
    Shows: Settings › MCP and remote access, turning on Remote access, adding the /mcp address in ChatGPT, pressing Allow in Fusion, and a first search that cites a recording.

| Endpoint | Standard |
|---|---|
| `/.well-known/oauth-protected-resource` (and `/mcp` after it) | Protected resource metadata, RFC 9728 |
| `/.well-known/oauth-authorization-server`, `/.well-known/openid-configuration` | Authorization server metadata, RFC 8414 |
| `POST /oauth/register` | Dynamic client registration, RFC 7591 (public clients) |
| `GET /oauth/authorize` | Authorization code with PKCE S256 only; `iss` in every answer (RFC 9207) |
| `POST /oauth/token` | `authorization_code` and `refresh_token`; `resource` checked (RFC 8707) |
| `POST /oauth/revoke` | Revocation, RFC 7009 |

- Access tokens last one hour. A refresh token works once and lasts 30 days from its last use; reusing an old one disconnects that app.
- The issuer is the address the request came to, so a token from the tunnel doesn't work on `127.0.0.1`, and a quick tunnel's new address means connecting again.
- A request to `/mcp` without a token gets `401` with `WWW-Authenticate: Bearer realm="Fusion", resource_metadata="<issuer>/.well-known/oauth-protected-resource/mcp", scope="fusion.read"`.
- `<home>/mcp-oauth.json` (owner-only) keeps registered apps and the SHA-256 of each token, never the tokens.
- Agents on this computer can answer requests and disconnect apps: `GET /api/mcp`, `POST /api/mcp/oauth/answer` (`{"request": id, "allow": true}`), `POST /api/mcp/oauth/disconnect` (`{"id": id}`).
- Not done: ChatGPT's mTLS client certificate isn't checked, and `private_key_jwt` isn't offered. ⚙️

More for owners: [Connecting ChatGPT and other apps](../user/mcp-oauth.md) and [Fusion for AI assistants](../user/mcp.md).

## Webhooks in

A webhook belongs to one workflow. A call to it starts a run, sends an event, or lets runs waiting at a **Wait for a webhook** step go on (ADR-062).

| What | Value |
|---|---|
| Address | `POST /hooks/<id>` on the API's address, and on the tunnel's address when it is up |
| Check | The hook's token only: `Authorization: Bearer <hook token>`, `X-Fusion-Hook-Token`, or a GitHub-style `X-Hub-Signature-256` HMAC of the body |
| Manage | `GET`/`POST /api/hooks`, `GET`/`PATCH`/`DELETE /api/hooks/{id}`, `GET`/`POST /api/hooks/{id}/token`, `POST /api/hooks/{id}/test` (signed in) |
| Answers | `202` started or event sent, `200` resumed, `400` bad body, `401` unknown hook or wrong token, `403` hook off, `409` nothing waiting, `503` engine not running |
| Tokens | `<home>/hook-secrets.json` or the system's secret store; `fh_` and 64 hex digits |

```sh
curl -X POST http://127.0.0.1:8767/hooks/<id> \
  -H "Authorization: Bearer <hook token>" -H "Content-Type: application/json" \
  -d '{"ids": ["x12"]}'
```

The full guide, with body shapes and `hook.wait`: [Hooks and triggers](../hooks-and-triggers.md).

## See also

- [Extend Fusion](index.md): which extension point to use.
- [Hooks and triggers](../hooks-and-triggers.md), [Flow control](../flow-control.md), [Approvals](../approvals.md), [Workflows](../workflows.md).
- [Network](../network.md): what listens where and what leaves the computer.
- [Plugin reference](plugin-reference.md): the plugins API.
