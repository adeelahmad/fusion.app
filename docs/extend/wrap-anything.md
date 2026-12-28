# Wrap an API, a program or an MCP tool

**A node can be a few lines of YAML: an API call, a command-line program, or one tool of an MCP server. No code.**

**What.** Three node kinds in a plugin's `plugin.yml`, beside `wasm` and `exec`: `http`, `cli` and `mcp` (ADR-124).
A node has exactly one of the five.

**Where.** Any plugin: one you link while you work on it (`fusion plugin link`), one you install, or one a workflow
from the [Marketplace](../user/marketplace.md) bundles.

**Why.** Most nodes people want are "call this service" or "run this tool". These kinds let anyone add one without
learning Fusion's job format, and keep the rules a plugin already has: only declared hosts, programs only once you
allow them, secrets never in logs.

## An API call (`http`)

```yaml
id: dictionary
name: Dictionary
version: 1.0.0
permissions:
  network: [api.dictionaryapi.dev]
nodes:
  - id: define
    role: derive
    title: Define a word
    inputs: {word: Text}
    outputs: {meaning: Text}
    http:
      method: GET
      url: "https://api.dictionaryapi.dev/api/v2/entries/en/{{inputs.word | url}}"
      outputs: {meaning: /0/meanings/0/definitions/0/definition}
```

| Key | What |
|---|---|
| `method` | `GET`, `POST`, `PUT`, `PATCH`, `DELETE` or `HEAD`. Default `GET`. |
| `url` | HTTPS, to a host in `permissions.network`. |
| `headers`, `query` | Maps of strings. |
| `json`, `body`, `form` | What it sends: JSON, text, or a form. One of them. |
| `body_file: input` | Sends the item's file as the body. |
| `outputs` | `{<port>: <JSON pointer>}` into the answer. Left out, the whole answer goes to the first output. |

Fusion makes the call, so the plugin needs no network of its own. A `429` waits and tries again, a `5xx` tries again,
and any other `4xx` fails with the service's own words.

## A program (`cli`)

```yaml
  - id: count
    role: derive
    inputs: {text: Text}
    outputs: {words: Text}
    cli:
      argv: [wc, -w]
      stdin: "{{inputs.text}}"
      stdout: text
```

| Key | What |
|---|---|
| `argv` | The program and its arguments. Each one can hold templates. |
| `stdin` | What it reads, if anything. |
| `env` | Extra environment variables. The program starts with an empty environment plus these. |
| `stdout` | `text` (to the first output), `json` (with `outputs` pointers), or `reply` (it answers in Fusion's job format). |

Nothing runs until you allow it: `fusion plugin allow <id>`, or *Allow its programs* in **Automate › Plugins**. On
Linux and macOS it then runs in the system's sandbox: it reads the plugin's folder and the item, writes its work folder,
and reaches the internet only when `permissions.network` names a host. A program that needs more of your files, such as
one that reads your own settings, needs `fusion plugin sandbox <id> --off`: it then runs as you. On Windows it always
runs as you.

## One tool of an MCP server (`mcp`)

```yaml
  - id: fetch
    role: derive
    inputs: {url: Text}
    outputs: {page: Text}
    mcp:
      command: [uvx, mcp-server-fetch]      # or url: https://mcp.example.com/mcp
      tool: fetch
      arguments: {url: "{{inputs.url}}"}
```

`command` starts the server on your computer (a program, so you allow it first); `url` reaches one over Streamable
HTTP (a host in `permissions.network`). `outputs` points into the tool's result; left out, its text goes to the first
output.

## Templates

Every string in these three kinds can hold `{{...}}`:

| Template | What |
|---|---|
| `{{params.x}}` | The node's parameter `x`, as set on the canvas. |
| `{{settings.x}}` | The plugin's setting `x`. A secret reaches the call only; anything said back is blanked. |
| `{{inputs.port}}` | What came in on an input port. |
| `{{resource.id}}`, `{{resource.path}}`, `{{resource.name}}`, `{{resource.kind}}` | The item being worked on. |
| `{{work}}`, `{{dir}}` | The node's work folder, and the plugin's folder. |

Add `| url` to percent-encode a value, or `| json` to write it as JSON. A string that is one template alone keeps
the value's type, so `json: {n: "{{params.count}}"}` sends a number.

## Check it

```sh
fusion plugin check ./my-plugin       # what's wrong, including hosts the plugin forgot to declare
fusion plugin list                    # what each node runs
```

Then share it: [Marketplace](../user/marketplace.md#share-your-workflow).
