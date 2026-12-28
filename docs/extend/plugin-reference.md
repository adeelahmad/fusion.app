# Plugin reference

**Every field `plugin.yml` can hold, what a node gets and gives back, and the rules the sandbox enforces, as the code on this branch reads them.**

**What.** The manifest (only the fields the parser reads), the job and reply, the lifecycle, permissions, network, secrets and version compatibility.

**Where.** The manifest parser is `rust/plugins/src/folder.rs` (plugin level) and `rust/flow/src/manifest.rs` (`NodeManifest`, node level). The job and reply are `rust/flow/src/contract.rs`. The sandbox is `rust/plugins/src/wasm.rs`, calls out `rust/plugins/src/net.rs`, settings and secrets `rust/plugins/src/home.rs`, install `rust/plugins/src/install.rs`.

**Why.** The manifest and the node contract are one-way doors once others write plugins (ADR-027, ADR-036, ADR-037, ADR-041). This page is the contract.

**How.** `fusion plugin check <folder>` reads `plugin.yml` with PyYAML's rules (YAML 1.1), checks it against this Fusion's version, and lists every problem. The same check runs when Fusion starts and when a plugin is installed.

```mermaid
stateDiagram-v2
  [*] --> Staged: install (zip, sha256)
  Staged --> Waiting: checked
  Waiting --> Installed: owner approves
  Waiting --> [*]: not approved
  [*] --> Linked: plugin link
  Installed --> Loaded: within seconds
  Linked --> Loaded: within seconds
  Loaded --> Running: item scheduled
  Running --> Loaded: reply
  Running --> Pending: pending reply
  Pending --> Running: after retry_after_s
  Loaded --> Trash: uninstall
  Trash --> [*]
```

*A plugin is staged, approved and installed (or linked), taken by a running Fusion at once, and run once per item.*

## Manifest: plugin level

| Field | Type | Required | What it does |
|---|---|---|---|
| `id` | string | Yes | Lower-case letters, digits, `_` and `-`; no `.`. Node kinds are `plugin.<id>.<node>`. A second plugin with a taken id is refused. |
| `name` | string | No | Shown in Settings › Plugins; the `id` when left out. |
| `version` | string | No | The plugin's version, compared number by number (`v` prefix allowed). Used to pick the newest from an index. |
| `description` | string | No | Shown in Settings › Plugins and `fusion plugin list`. |
| `fusion` | string | No | The Fusion versions it works with (see [Compatibility](#compatibility)). |
| `settings` | map | No | `key: {type, default, label, choices}` (see [Settings and secrets](#settings-and-secrets)). |
| `permissions.network` | list | No | Hosts its WebAssembly nodes may call through Fusion (see [Network](#network)). |
| `permissions.api` | list | No | Calls of Fusion's own API it may make, such as `GET /api/resources/{id}` (see [Using your data](#using-your-data)). |
| `ui` | map | No | Its own `pages`, `panels` and `theme` (see [Screens and themes](#screens-and-themes)). |
| `nodes` | list | Yes, unless it has a `ui` | The nodes (next table). Two nodes with one id are refused. |
| `hooks` | list | No | Flows of one node started by events (see [Hooks](#hooks)). |

Fields that ADR-027 names but the parser does not read yet, and so ignores: `url`, `requires`, `tasks`, `sources`, `outputs` and `flows`. 💡 planned only.

## Manifest: node level

| Field | Type | Default | What it does |
|---|---|---|---|
| `id` | string | (required) | The node's id within the plugin. |
| `role` | string | (required) | `source`, `meta`, `derive`, `extract`, `make`, `dataset`, `output`, `control` or `query`. Decides what Fusion keeps from replies. `step` reads as `derive`, `sink` as `output`. |
| `title` | string | the id | Its name on the canvas. |
| `doc` | string | empty | One line on what it does. |
| `group` | string | `plugins/<role>` | Where the canvas lists it. `compute/train` and `compute/finetune` mark compute plugins (ADR-041). |
| `version` | integer | 1 | Part of the memo key: bump it when the same input should give a new result. |
| `class` | string | `cpu` | The lane its items wait in: `gpu`, `cpu`, `io` or `remote`. |
| `remote` | string | none | For `class: remote`, the server its calls go to (it names the lane). |
| `inputs`, `outputs` | map or list | none | Typed ports: `{text: Text}`, `{image: {type: Image, doc: "..."}}`, or a list of `{name, type, optional, doc}`. |
| `params` | object | no params | A JSON Schema object for its parameters. |
| `memo` | boolean | by role | Whether results are memoized. Off by default for `source`, `output`, `control` and `query`; on for the rest. |
| `accepts` | predicate | none | Which resources it takes, as `{op: kind, any: [image]}`, `{op: ext, any: [txt]}`, `{op: not, of: {...}}`. |
| `wasm` | string | none | A WebAssembly module in the plugin's folder. A node has exactly one of `wasm`, `exec`, `http`, `cli` and `mcp`. |
| `exec` | list | none | An outside program's argv; `{dir}` is the plugin's folder. Opt-in (see [Permissions](#permissions)). |
| `http` | object | none | An API call the host makes, no code ([Wrap an API, a program or an MCP tool](wrap-anything.md)). |
| `cli` | object | none | A program with its arguments filled in from templates. Opt-in, like `exec`. |
| `mcp` | object | none | One tool of an MCP server, by `command` (opt-in) or `url`. |
| `timeout_s` | number | 60 | The time cap for one call. |
| `max_wait_s` | number | 86400 | How long a `pending` job is waited for, from its first `pending`. |
| `memory_mb` | integer | 1024 for `wasm` | A WebAssembly node's memory cap (1 to 16384). For a program, what it declares, held by the OS where it can (ADR-053). The item waits for that much room in Fusion's memory limit. |

## The job (stdin)

| Field | What it holds |
|---|---|
| `node`, `kind` | The flow node's id and its step kind (`plugin.hello.count`). |
| `run`, `item`, `attempt` | Which run and item, and the try number. |
| `resource` | The resource it runs on, with `path` (`/input` inside the sandbox), `name`, `kind`. |
| `inputs` | Values by input port. |
| `params` | The node's parameters in the flow. |
| `settings` | The plugin's settings, secrets included. |
| `dir`, `work` | The plugin's folder (`/plugin`) and the work folder (`/work`). |
| `checkpoint` | What the last `pending` reply saved, when there was one. |
| `role` | The node's role. |
| `idempotency_key` | For `output` nodes: the same on every try. Send it along so the far side drops a repeat. |
| `shard` | `""` for the whole item. |
| `server` | For a program of a plugin you allowed some calls: `{url, token}`, where Fusion's API answers and a token for it (see [Using your data](#using-your-data)). Empty otherwise. |

## The reply (stdout)

| Field | What it does |
|---|---|
| `outputs` | Values by output port. |
| `facts` | Facts about the resource (with `facts_source`, `derived` if left out). |
| `metadata` | Changes to the resource's own metadata and tags (ADR-066). |
| `files` | Files in the work folder: `{path, kind, mime, key, t0, t1, page}`. |
| `texts` | Text to index: `{kind, text, lang, t0, page, derivative}`. |
| `resources` | Resources found inside this one: `{kind, part, path, name, mime, facts}`. They enter the same run. |
| `cost` | What the call cost, in USD. |
| `error`, `retry` | A failure; with `retry: true` it is tried again later. |
| `pending`, `checkpoint`, `retry_after_s` | Not finished: call again after `retry_after_s` (at least 1) with this checkpoint. It doesn't count as a failed try. |

A reply holding something its role may not write fails the item. Stdout may be 16 MiB, stderr 1 MiB.

## Lifecycle

| Stage | What happens | Command or route |
|---|---|---|
| Create | Template with one node of a role | `fusion plugin new <id> --role <role> [--dir <folder>]` |
| Check | Manifest, files and version range checked | `fusion plugin check <folder>` |
| Try | One call outside any flow | `fusion plugin run <folder> <node> [--file] [--kind] [--params] [--settings]` (a plugin id works in place of the folder) |
| Link | A folder of yours used in place | `fusion plugin link <folder>`, `fusion plugin unlink <id>` (or the folder) |
| Install | From a source's index or a zip; shown, then approved | `fusion plugin available`, `install <id> [--yes]` or `install <file.zip> [--yes]`, `POST /api/plugins/install` |
| Load | A running Fusion takes it within a few seconds, and again whenever its files change | `fusion plugin reload`, `POST /api/plugins/reload` |
| Configure | Settings, secrets, programs, calls, hooks | `secret <id> <key> [--clear]`, `allow <id> [--off]`, `sandbox <id> [--off]`, `api <id> [--off]`, `token <id> [--off]`, `hooks <id> [--off]`, Settings › Plugins |
| Update | Approval again only when it asks for more; old one in `plugins/.prev/<id>/` | `install` again |
| Remove | Moved to `plugins/.trash/`; hooks and programs off; what it made stays | `fusion plugin uninstall <id>`, `DELETE /api/plugins/{id}` |

A new or updated plugin, a link, a setting and a permission take effect while Fusion runs. Runs under way finish with the version they started with.

<details markdown="1">
<summary>The plugins API (1 minute)</summary>

All need Fusion's sign-in, like every `/api` route ([API and MCP](api-and-mcp.md)).

| Route | What |
|---|---|
| `GET /api/plugins` | The plugins loaded, their nodes, settings, asks and warnings. |
| `GET /api/plugins/available` | What the sources offer. |
| `POST /api/plugins/install` | `{"id", "approve"}`: answers 409 with what it asks for until `approve: true`. |
| `POST /api/plugins/{id}/allow` | `programs`, `confined` (its programs in the system's sandbox) and `api` (the calls it asks for), each `true` or `false`. |
| `POST /api/plugins/{id}/token` | `{"on": true}` makes a token, shown once; `false` ends it. |
| `POST /api/plugins/reload` | Reads every plugin again now. |
| `GET /api/plugins/screens` | The plugins' pages, panels and themes. |
| `GET /api/plugins/{id}/ui/{screen}` | One screen, as one document. |
| `GET`, `PUT /api/plugins/theme` | The theme in use; `{"plugin": id}`, or `null` for Fusion's own look. |
| `POST /api/plugins/{id}/hooks` | `{"on": true}` or `false`. |
| `PUT /api/plugins/{id}/settings` | `{key: value}`; secrets go to the secret store, the rest to `plugins.json`; `null` removes one. |
| `DELETE /api/plugins/{id}` | Uninstall. |

</details>

## Permissions

What a plugin asks for is shown before it is installed: the hosts it calls, the programs it runs, the events it hooks and the calls of Fusion's API it makes (`install::asks`). A new plugin always needs the owner's approval; an update needs it again only when one of those lists grew.

| Permission | Default | How the owner turns it on | Status |
|---|---|---|---|
| WebAssembly node runs | On once loaded | (installing or linking it) | ✅ |
| Calls to declared hosts | Only those in `permissions.network` | (approving the install) | ✅ |
| Outside programs (`exec`) | Off: items wait, blocked on `plugin:<id>:programs` | `fusion plugin allow <id>` or `POST /api/plugins/{id}/allow` | ⚙️ in the system's sandbox on Linux and macOS; as you on Windows |
| Hooks | Off | `fusion plugin hooks <id>` or the switch | ✅ |
| Fusion's API | Nothing | `fusion plugin api <id>` or *Let it use your data* | ✅ |
| Its own screens | Shown; they see nothing until the API is allowed | (installing or linking it) | ✅ |
| Its theme | Not used | Settings › Looks › Theme | ✅ |

<details markdown="1">
<summary>The WebAssembly sandbox (1 minute)</summary>

From `rust/plugins/src/wasm.rs` (ADR-036):

- wasmtime inside the binary, WASI preview 1. The module is compiled on its first call and kept.
- It sees `/work` (read-write), `/plugin` (read-only) and `/input` (the item's file, read-only, linked or copied in, up to 512 MiB copied). Nothing else.
- No sockets, no environment variables, one argument (the node's id).
- A time cap (`timeout_s`) and a memory cap (`memory_mb`). Cancelling an item stops it at once (epoch interruption, ticked every 20 ms).
- The same on macOS, Linux and Windows.

An outside program (`rust/plugins/src/program.rs`) gets an environment emptied to `PATH`, `HOME`, `LANG` and `TMPDIR`, runs in the plugin's folder, and is stopped at its time cap or when the item is cancelled. Its `progress` lines move the bar as they come.

On Linux (Landlock and seccomp) and macOS (`sandbox-exec`) it also runs in the system's sandbox: it reads the plugin's folder, the item's file and the system's own programs and libraries, writes only its work folder, and reaches the internet only when `permissions.network` names a host (the system can't tell hosts apart, so then it's any host). Fusion never falls back in silence: a plugin whose programs run as you says so in **Settings › Plugins**. Programs you allowed before this came keep running as they did until you turn it on.

More on the sandbox's threat model: [Sandbox](../security/sandbox.md).

</details>

## Network

A WebAssembly node imports two functions from the module `fusion`:

- `http(req_ptr: i32, req_len: i32) -> i32`: the request as JSON; answers the reply's length (-1 when the request can't be read).
- `http_read(dst_ptr: i32, cap: i32) -> i32`: copies the reply in; answers the bytes copied.

| Rule | Value |
|---|---|
| Request | `{"method", "url", "headers", "body"}` or `"body_base64"` |
| Reply | `{"status", "headers", "body"}` (`body_base64` when not text), or `{"status": 0, "error", "refused": true}` for a host not declared |
| Hosts | Exact (`api.runpod.io`) or `*.domain` for its subdomains; `setting:<key>` is the host of the URL in that string setting |
| Scheme | HTTPS only; plain HTTP only to a declared `localhost` or `127.0.0.1` |
| Redirects | Answered, not followed; the next call is checked again |
| Limits | 30 s and 16 MiB a call, 1000 calls a job |
| Large files | `"body_file": "/work/<path>"` streams a work-folder file as the body (`"body_range": [offset, length]` for a part); `"save_to": "/work/<path>"` streams a 2xx body into a file. Up to 6 hours and 64 GiB a call. Paths outside the work folder are refused. |

An outside program in the system's sandbox has no internet when `permissions.network` is empty, and all of it when a host is named. Out of the sandbox it has the network you have.

## Settings and secrets

| Type | Notes |
|---|---|
| `boolean`, `number`, `string` | With an optional `default` and a `label`. |
| `choice` | Needs `choices`. |
| `secret` | No `default` allowed in the manifest. |

- A node's job gets the defaults, then the owner's values from `<home>/plugins.json` (`settings`), then its secrets.
- Secrets are in the system's own store (Keychain, Credential Manager, Secret Service) when the home keeps its secrets there, else in `<home>/plugin-secrets.json`, owner-only (ADR-042).
- A secret goes to the plugin only in its job's `settings`: never in a flow, its params, a run's snapshot, events or logs.
- Any secret value of 4 characters or more is replaced with `•••` in everything the plugin says back (`home::Redacted`).
- The Python node gets no settings or secrets at all.

More: [Secrets](../security/secrets-and-keys.md).

<details markdown="1">
<summary>`<home>/plugins.json` (30 seconds)</summary>

| Key | What |
|---|---|
| `links` | Folders linked with `fusion plugin link`. |
| `allow_programs` | Plugins whose outside programs may run. |
| `confined` | Plugins whose programs run in the system's sandbox. |
| `allow_api` | `{id: [calls]}`, the calls you allowed. |
| `theme` | The plugin whose theme the app wears. |
| `hooks_on` | Plugins whose hooks run. |
| `sources` | Index addresses to install from (https URLs or folders). None by default. |
| `settings` | `{id: {key: value}}`, the owner's values (no secrets). |

Other keys are kept as they are. None of it is set by default.

</details>

## Using your data

`permissions.api` names calls of Fusion's own API, a method and a path each. `{x}` stands for one part of the path, a `*` at the end for the rest:

```yaml
permissions:
  api:
    - GET /api/resources/{id}
    - GET /api/people
    - PUT /api/notes/{target}
```

- You are shown the list when you install the plugin, and allow it in **Settings › Plugins** (*Let it use your data*). A new version that asks for more keeps what it had and waits for the rest.
- Some calls no plugin may have, and a manifest that names one is refused: settings, secrets, sign-in, plugins, running code, approvals, spending, storage, backups and the clipboard's history.
- Every call is made as the plugin, never as you: one that isn't on its list answers 403.

Who can call:

| From | How |
|---|---|
| One of its screens | `fusion.api('GET', '/api/people')` |
| One of its programs | `job.server`: send `Authorization: Bearer <token>` to `<url>/api/...`. The token is made for this run of Fusion. |
| A program of yours elsewhere on this computer | `fusion plugin token <id>` shows a token once; Fusion keeps only its SHA-256. `--off` ends it. |

A WebAssembly node gets no token: what it needs is in its job.

## Screens and themes

```yaml
ui:
  pages:                                   # Automate › Plugin pages
    - {id: library, title: Library at a glance, file: ui/library.html, doc: The newest things}
  panels:                                  # beside a file, among its tabs
    - {id: file, title: At a glance, file: ui/file.html, kinds: [audio, document]}
  theme: ui/warm.css                       # Settings › Looks › Theme
```

Try the example: `fusion plugin link rust/plugins/examples/glance`.

A screen is an HTML file in the plugin's folder. Fusion puts the scripts, styles and pictures it names (from that folder) into one document, and shows it in a frame that can load nothing else, from Fusion or from the internet, and can't see the app around it. What it has is `window.fusion`:

| Call | What it does |
|---|---|
| `await fusion.api(method, path, body)` | One of the plugin's allowed calls: its answer, or an error with `status`. |
| `await fusion.about()` | `{resource, dark, colors, language}`: the file a panel is beside (`x12`, `m7`), and the app's look. |
| `fusion.open('/resource/x12')` | Opens one of Fusion's own pages. |

The app's colours are there as `--fusion-text`, `--fusion-muted`, `--fusion-line`, `--fusion-link`, `--fusion-accent` and more, and a `fusion:about` event says when they change. A panel's frame grows with what's in it. With no `kinds`, a panel is beside every file.

A theme is a style sheet for the app: set Fusion's own colours (`--fu-bg`, `--fu-surface`, `--fu-ink`; `web/src/ui/fusion.css` lists them), or restyle anything. It may load nothing, so `@import` and addresses in `url()` are refused (`data:` pictures and fonts are fine). If a theme makes the app hard to use, `fusion plugin unlink` or `uninstall` takes it off.

There are no plugins that run script inside the app itself, with all of your rights: a frame that asks is enough, and it can't go wrong as badly.

## Hooks

```yaml
hooks:
  - on: [resource.added]           # flow triggers
    when: {op: kind, any: [audio]} # optional predicate
    run: count                     # one of its nodes
    params: {}                     # optional
```

Each entry becomes a flow `plugin-<id>-<n>` of one node, off until the owner turns the plugin's hooks on. `on` takes the flow triggers in [Hooks and triggers](../hooks-and-triggers.md) (such as `resource.added`, `media.transcribed`, `step.done:<kind>`, `schedule:every 6h`). A bare `on:` key reads as YAML 1.1's `true`; both spellings work, and `events` is taken too.

## Compatibility

`fusion` is a list of comparisons joined by commas: `">=2.17"`, `">=2.17, <3"`. Operators are `>=`, `<=`, `>`, `<`, `==` and `=`; a bare version means `>=`. Missing parts count as 0 (`2.17` is `2.17.0`). A plugin outside the range isn't loaded or installed, with the message `it needs Fusion <range>; this is <version>`. With no `fusion` field it loads on any version.

Index entries (`id`, `name`, `version`, `date`, `requires`, `path`, `sha256`, `metadata`) follow Stash's format. `requires` is read but not acted on.

## See also

- [Build a plugin](build-a-plugin.md): the tutorial.
- [Extend Fusion](index.md): all the extension points.
- [Node reference](node-reference.md): built-in nodes and their ports.
- [Sandbox](../security/sandbox.md), [Secrets](../security/secrets-and-keys.md).
- `rust/DECISIONS.md`: ADR-027, ADR-036, ADR-037, ADR-040 (Python node), ADR-041 (compute plugins), ADR-042, ADR-053.
