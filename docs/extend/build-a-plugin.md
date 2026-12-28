# Build a plugin

**A plugin is a folder with a `plugin.yml` and a WebAssembly module: Fusion runs it in its own sandbox, on every computer, with nothing to install.**

**What.** A step-by-step tutorial that builds the real example plugin `hello` (`rust/plugins/examples/hello`), runs it, links it into Fusion, and then shows how to add settings, secrets, calls out, hooks and long jobs, and how to ship it.

**Where.** Your plugin's folder, anywhere on disk while you develop it. Fusion reads plugins from `<home>/plugins/<id>/` and from folders you link (`fusion plugin link`). The home is `~/.config/fusion` unless `FUSION_HOME` says otherwise.

**Why.** A plugin adds nodes without rebuilding Fusion, and it is the only way Fusion calls a cloud service (CLAUDE.md, non-negotiable 2). The sandbox means a plugin sees only its own files and the hosts it declares (ADR-036, ADR-037).

**How.** The node reads one job as JSON on stdin and writes one reply as JSON on stdout. Fusion handles the rest: scheduling, retries, the memo store, and keeping what the reply holds.

```mermaid
sequenceDiagram
  participant Dev as Plugin author
  participant CLI as fusion plugin
  participant Owner
  participant Home as Fusion home
  participant Eng as Flow engine
  participant Wasm as WebAssembly sandbox
  Dev->>CLI: install hello.zip (or an id from a source)
  CLI->>CLI: sha256 checked against the index
  CLI->>Home: unpack into plugins/.staging
  CLI->>CLI: plugin.yml checked
  CLI-->>Owner: hosts, programs, hooks it asks for
  Owner->>CLI: approve (--yes)
  CLI->>Home: old one to .prev, new one to plugins/hello
  Eng->>Home: notices within seconds, reads plugins and settings
  Eng->>Wasm: job on stdin (one item)
  Wasm-->>Eng: reply on stdout
  Eng->>Eng: keep facts, texts, files by role
```

*Install checks and stages the plugin and waits for the owner's approval; a running Fusion takes it and runs its nodes in the sandbox.*

## Before you start

- Fusion built and on your PATH (`make install`), version 2.17 or later. This branch is 2.19.1.
- A language that builds a WASI preview 1 command. The examples use Rust: `rustup target add wasm32-wasip1`.
- A scratch folder for temporary files. `fusion plugin run` makes its work folder under `TMPDIR`, so set it: `export TMPDIR=$HOME/scratch/tmp`.

## 1. Start from a template

```sh
fusion plugin new hello --role extract
```

This writes three files: `plugin.yml` (one node of that role), `reply.example.json` (the reply shape the role expects) and `README.md`. The role decides what Fusion keeps from the node's replies, so pick it first:

| Role | What Fusion keeps besides output values |
|---|---|
| `source` | Facts, derived files, texts, found resources |
| `meta` | Facts |
| `derive` | Facts, derived files, found resources |
| `extract` | Facts, derived files, texts |
| `make` | Facts, derived files, made things (with provenance) |
| `dataset` | Facts, derived files |
| `output`, `control`, `query` | Only the output values |

A reply that holds something its role may not write fails the item with a message that says so (`Role::allows` in `rust/flow/src/step.rs`).

## 2. Write the manifest

This is the real `rust/plugins/examples/hello/plugin.yml`:

```yaml
# An example Fusion plugin: one extract node, a WebAssembly module built from src/main.rs.
id: hello
name: Hello
version: 0.1.0
fusion: ">=2.17"
description: Counts a document's words and says hello.
settings:
  greeting: {type: string, default: Hello, label: Greeting}
nodes:
  - id: count
    role: extract
    title: Count words
    wasm: count.wasm
    inputs: {resource: Resource}
    outputs: {text: Text}
    timeout_s: 30
```

- `id` is lower-case letters, digits, `_` and `-`. The node's step kind is `plugin.hello.count`.
- `fusion: ">=2.17"` is the range of Fusion versions it works with. A plugin outside the range isn't loaded, and `fusion plugin check` says `it needs Fusion >=2.17; this is <version>`.
- `wasm` names a file inside the plugin's folder. Paths with `..`, absolute paths and links leading out are refused.
- `inputs` and `outputs` are typed ports, written as a map (`{text: Text}`) or a list. The types are the engine's (`Resource`, `Text`, `File`, `Image`, `Json` and so on).

Every field is in the [Plugin reference](plugin-reference.md).

## 3. Write the node

The job arrives on stdin. The fields a node usually reads are `resource` (with `path` and `name`), `inputs`, `params`, `settings` and `work`. This is the core of `rust/plugins/examples/hello/src/main.rs`:

```rust
let job: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
let greeting = job["settings"]["greeting"].as_str().unwrap_or("Hello");
let name = job["resource"]["name"].as_str().unwrap_or("something");
let words = job["resource"]["path"]
    .as_str()
    .and_then(|p| std::fs::read_to_string(p).ok())
    .map(|t| t.split_whitespace().count())
    .unwrap_or(0);
eprintln!("progress 0.5");
let note = format!("{greeting}, {name}! It has {words} words.");
let work = job["work"].as_str().unwrap_or("/work");
let wrote = std::fs::write(format!("{work}/note.txt"), &note).is_ok();
let mut reply = json!({
    "outputs": {"text": note},
    "texts": [{"kind": "note", "text": note}],
    "facts": {"words": words},
});
if wrote {
    reply["files"] = json!([{"path": "note.txt", "kind": "note", "mime": "text/plain"}]);
}
```

- Inside the sandbox the item's file is at `/input` (read-only), the work folder is `/work` (read-write) and the plugin's folder is `/plugin` (read-only). The job's `resource.path`, `work` and `dir` name those paths.
- Lines on stderr are the node's log. A line `progress 0.5` moves its progress bar (read when the module ends).
- Files go in the work folder and are named in `files`. The engine moves them into the store; a plugin never writes the catalogue.
- To fail, answer `{"error": "what went wrong", "retry": true}`. With `retry: true` the item is tried again later.

## 4. Build it

```sh
cd rust/plugins/examples/hello
cargo build --release --target wasm32-wasip1
cp target/wasm32-wasip1/release/hello-plugin.wasm count.wasm
```

Any language that builds a WASI preview 1 command works. Fusion checks that the file starts with the WebAssembly magic bytes.

## 5. Check and run it once

```sh
fusion plugin check rust/plugins/examples/hello
fusion plugin run rust/plugins/examples/hello count --file notes.txt --settings '{"greeting": "Hi"}'
```

`check` prints the plugin and `It checks.`, or every problem with where it is (`nodes.count`, `settings.greeting`, `fusion`). It exits with 2 when the plugin can't be used.

`run` calls the node once, outside any flow, and prints its reply. Options: `--file <path>` (the item's file), `--kind <kind>` (`document` if left out), `--params <json>`, `--settings <json>`. Use a file you made for the test, never your own data.

## 6. Put it in Fusion

```sh
fusion plugin link rust/plugins/examples/hello
```

Fusion takes it within a few seconds, running or not. The node shows on the canvas as **Count words** (`plugin.hello.count`) in the group `plugins/extract`, and in **Automate › Plugins** with its settings. Build it again and the new module is used from the next item. `fusion plugin unlink hello` takes it out again.

## 7. Add settings and secrets

Settings have a type: `boolean`, `number`, `string`, `choice` (with `choices`) or `secret`. The node gets them all in its job's `settings`: the defaults first, then what the owner set in `plugins.json`, then its secrets.

```yaml
settings:
  api_key: {type: secret, label: "API key"}
  region: {type: choice, default: us-east-3, choices: [us-east-2, us-east-3], label: Region}
```

- A secret has no default in the manifest. The owner sets it in **Automate › Plugins** (a password field, never shown back) or with `fusion plugin secret <id> <key>`, which reads the value from stdin.
- Secrets are kept in the system's own store (Keychain, Credential Manager, Secret Service) when the home keeps its secrets there, otherwise in `<home>/plugin-secrets.json`, readable by the owner only (ADR-042).
- A secret reaches the plugin only in its job's `settings`. Any secret value (4 characters or longer) in what the plugin says back, its error or its log is replaced with `•••`.

## 8. Call a web service

A WebAssembly node has no sockets. It asks Fusion to make the call through two imports, `fusion.http` and `fusion.http_read`, and Fusion calls only the hosts the manifest lists:

```yaml
permissions:
  network: ["api.openai.com", "setting:base_url"]
```

That line is from `rust/plugins/compute/openai/plugin.yml`. `setting:base_url` stands for the host of the URL the owner puts in the string setting `base_url`. The request and reply are JSON (`{method, url, headers, body}` in, `{status, headers, body}` out). For Rust, `rust/plugins/compute/kit/src/net.rs` has a ready `call()` you can copy. The limits (HTTPS only, 30 s, 16 MiB, 1000 calls a job) are in the [Plugin reference](plugin-reference.md).

## 9. Run on events (hooks)

```yaml
hooks:
  - on: [resource.added]
    when: {op: ext, any: [txt, md]}
    run: count
```

Each hook becomes a flow of one node (`plugin-hello-1`) that is **off** until the owner turns the plugin's hooks on (`fusion plugin hooks hello`, or the switch in Automate › Plugins). `on` takes any flow trigger from [Hooks and triggers](../hooks-and-triggers.md). `when` is a predicate on the resource.

## 10. Long remote jobs

A node that starts work elsewhere (a GPU job) answers `{"pending": true, "checkpoint": {...}, "retry_after_s": 30}`. Fusion calls it again after that many seconds with the checkpoint in `job.checkpoint`, without counting a failed try. Past the node's `max_wait_s` (a day if left out) the item fails. The compute plugins in `rust/plugins/compute` work this way; `kit/src/lib.rs` describes their `start`, `poll`, `stop` and `quote` actions.

## 11. Test it

- **Check in CI.** Run `fusion plugin check <folder>` on every change; exit code 2 means a problem.
- **One call by hand.** `fusion plugin run` with an invented file and `--settings` for each case.
- **Unit tests without the sandbox.** Build the node's logic as a library and test it on your computer. The kit does this for calls out: `net::fake(...)` answers them in tests (`rust/plugins/compute/kit/src/net.rs`).
- **Fusion's own tests** for plugins are in `rust/plugins/tests/plugins/` (manifest checks, the sandbox, calls out, secrets, install). Read them for the exact behaviour.
- **Try a cloud plugin on invented data first.** For compute plugins: `fusion train-remote check <id>` (spends nothing) and `fusion train-remote trial <id>`.

## 12. Ship it

1. Zip the folder: `plugin.yml`, the `.wasm` files and anything they read. A zip with one top folder holding `plugin.yml` works too. No links; at most 256 MiB zipped and 512 MiB unpacked.
2. Write an index (`index.yml`, Stash's format) with one entry per version:

    ```yaml
    - id: hello
      name: Hello
      version: 0.1.0
      date: "2026-12-14"
      path: hello-0.1.0.zip
      sha256: <sha256 of the zip>
    ```

3. Publish the index and zip over HTTPS, or in a folder. The owner adds the index's address to `"sources"` in `<home>/plugins.json` (none by default).
4. The owner runs `fusion plugin available`, then `fusion plugin install hello`. Fusion shows what the plugin asks for (hosts, programs, hooks) and installs only with `--yes`, or `"approve": true` on `POST /api/plugins/install`.

!!! video "Video coming: Install a plugin and set its key (60 s)"
    Shows: Automate › Plugins, installing from a source, the list of hosts it asks for, Approve, then setting a secret and seeing the node on the canvas.

**Versions.** `version` is compared number by number (`0.2.0` > `0.1.9`). An update needs the owner's approval again only when it asks for more hosts, programs or hooks. The old version is kept in `plugins/.prev/<id>/`. `fusion plugin uninstall <id>` moves it to `plugins/.trash/`, turns its hooks and programs off, and keeps what it made.

!!! warning "Outside programs"
    A node can run a program instead (`exec: ["{dir}/my-tool"]`). It runs as the owner, with an emptied environment, and with no OS sandbox yet. Its items wait until the owner allows the plugin's programs (`fusion plugin allow <id>`). Prefer WebAssembly.

## Next

- [Plugin reference](plugin-reference.md): every field, the job and reply, limits.
- [Extend Fusion](index.md): the other extension points.
- [Build a node](build-a-node.md): when the work belongs in Fusion itself.
- [Training on a rented GPU](../user/remote-training.md): the compute plugins from the owner's side.
