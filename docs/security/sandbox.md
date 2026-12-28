# Sandbox

**Code Fusion didn't write runs in a box: a WebAssembly sandbox inside the binary, or a small Linux VM with only the
folders it needs.**

**What:** How plugins, the Python node, shell tools and programs run, what each can reach, and where each kind of box
is available.

**Where:** WebAssembly in `rust/plugins` (wasmtime); microVMs in `rust/sandbox` (microsandbox), placed on this
computer or a node by `rust/nodes/src/sandboxes.rs`. ADR-031, ADR-036, ADR-037, ADR-040 and ADR-100 in
`rust/DECISIONS.md`.

**Why:** A plugin, a model's shell command or a file's content can be hostile. The box limits what it can read,
write and send, so a bad one damages only its own work folder.

**How:** Light code (plugins, Python) runs in wasmtime in every build. Shells and heavy tools run in microVMs in
builds with the `sandbox` feature. Plugin programs you allow run in the system's own sandbox on Linux and macOS, and as
you on Windows.

```mermaid
flowchart TB
  subgraph FUSION["fusion process"]
    ENGINE["Flow engine and Ask"]
    subgraph WT["wasmtime"]
      WP["Plugin modules"]
      PY["Python node"]
    end
  end
  subgraph VMS["microVMs"]
    SH["Chat and agent shell"]
    CLI["Run a command"]
    TOOLS["OpenRefine, Label Studio"]
    TRAIN["Speech training"]
  end
  subgraph OS["the system's sandbox"]
    PROG["Allowed plugin programs"]
  end
  SCREEN["Plugin screens, in a frame"]
  ENGINE --> WT
  ENGINE -- "chosen folders" --> VMS
  ENGINE -- "emptied environment" --> PROG
  SCREEN -- "only the calls you allowed" --> ENGINE
```

*Three ways to run outside code. The third needs your allow, and has no box on Windows or when you turn it off.*

!!! video "Video coming: Check the sandbox and watch a VM appear (60 s)"
    Shows: `fusion sandbox check` printing *The sandbox works*, then a *Run a command* node running, and its VM on
    the Sandboxes page with its folders and memory.

## What runs where

| What | Box | Folders it sees | Network | Code | Status |
|---|---|---|---|---|---|
| WebAssembly plugin node | wasmtime, WASI preview 1 | `/work` (read-write), `/plugin` (read-only), `/input` (read-only) | None directly; through the host to hosts in `permissions.network`, HTTPS only | `rust/plugins/src/wasm.rs`, `net.rs` | ✅ every build |
| Python node (`code.python`), `data.python` | CPython 3.12 for WASI in wasmtime | `/code` and `/input` (read-only), `/work`, `/packages` (read-only), and `/net` for its calls when it names sites | None directly (no sockets in preview 1); through the host to the sites the node names, HTTPS only | `rust/plugins/src/python.rs`, `rust/refine/src/steps.rs` | ✅ every build |
| Plugin program (`exec`, `cli`, `mcp`) | Linux: Landlock and seccomp. macOS: `sandbox-exec`. Windows, or turned off: none | The plugin's folder and the item (read-only), its work folder, the system's programs and libraries; without the box, anything you can read | None, or any host once `permissions.network` names one | `rust/plugins/src/confine.rs`, `program.rs` | ⚙️ only once you allow the plugin; tested on Linux, not yet on a real Mac |
| Plugin screen (`ui`) | A frame with an origin of its own (`sandbox="allow-scripts allow-forms"`) and a policy that loads nothing | None | None; Fusion's API only through the app, only the calls you allowed | `rust/plugins/src/screens.rs`, `web/src/plugins/PluginFrame.tsx`, `rust/app/src/plugin_calls.rs` | ✅ every build |
| Ask chat's shell, AI agent's shell (`agent.run`) | microVM, Alpine 3.22, 1 CPU, 512 MiB | The conversation's folders (read-only unless you allowed writing), attachments (read-only), `/fusion` (its own bridge folder) | None | `rust/ask/src/sandbox.rs`, `rust/steps/src/agent.rs` | ⚙️ sandbox builds |
| Run a command (`exec.cli`) | microVM, Alpine unless the node names an image; removed after its command | The item's folder read-only (on a node, only the file), an empty output folder | None | `rust/steps/src/cli.rs` | ⚙️ sandbox builds |
| OpenRefine | microVM, Temurin 21 image pinned by digest, 2 CPUs, 2 GiB by default | OpenRefine (pinned by SHA-256) read-only, its workspace | No way out; port 3333 published on `127.0.0.1` | `rust/refine/src/host.rs` | ⚙️ sandbox builds |
| Label Studio | microVM, image pinned by digest, 2 CPUs, 2 GiB | Its data folder | No way out; its port published on `127.0.0.1` | `rust/tune/src/host.rs` | ⚙️ sandbox builds |
| Speech training | microVM, `python:3.12-slim-bookworm` pinned by digest | The job folder, the base model read-only | HTTPS (443) to `pypi.org`, `files.pythonhosted.org`, `download.pytorch.org`, `huggingface.co`, `hf.co`, `xethub.hf.co` and their subdomains | `rust/tune/src/speech/job.rs` | ⚙️ sandbox builds |
| DBpedia Spotlight on a node | microVM, image pinned by digest, 2 CPUs, 16 GiB | Its model folder | First start: HTTPS to `dbpedia.org` for the model; later starts: none; port 80 on `127.0.0.1` | `rust/app/src/dbpedia_node.rs` | ⚙️ sandbox builds, x86-64 nodes |

<details markdown="1">
<summary>WebAssembly limits, in numbers (1 minute)</summary>

| Limit | Plugins | Python node |
|---|---|---|
| Time | `timeout_s`, 60 s by default | `timeout_s`, 60 s |
| Memory | `memory_mb`, 1024 | `memory_mb`, 512 |
| CPU | Epoch interruption (cancel stops it at once) | `cpu`, 200 billion instructions (fuel) |
| Reply | 16 MiB | 16 MiB |
| Calls out | 1000 a job; 30 s and 16 MiB a call (a file transfer up to 6 hours and 64 GiB); HTTPS only, plain HTTP only to a declared `localhost` or `127.0.0.1`; no redirects followed | The same rules, to the sites the node names (`network`); they are part of what is approved |
| Secrets | Only the plugin's own secret settings, in its job; blanked out (`•••`) of anything it says back | None in its job |
| Runs when | The plugin is in your plugins folder or linked; one installed from an index waits for your approval of its hosts, programs and hooks | Its code's SHA-256 is approved; code you save on the canvas or run yourself is approved as it goes |

</details>

<details markdown="1">
<summary>The microVM, in detail (2 minutes)</summary>

- **One plan for every VM.** Each tool describes a `Plan` (image, folders, CPUs, memory, user, environment, network,
  published ports) and `fusion_sandbox::exec_for` runs it here or on a node (`rust/sandbox/src/lib.rs`).
- **Network** is one of three: `None` (nothing), `Ingress` (nothing out, published ports answer) or `Https(hosts)`
  (port 443 to those domains and their subdomains only, everything else denied), set as microsandbox's network
  policy (`rust/sandbox/src/microvm.rs`).
- **Ports** are published on `127.0.0.1` only. On a node, the node publishes on its own loopback and this computer
  forwards its own `127.0.0.1` port to it over the node link; nothing opens on the node's network.
- **Memory** comes from Fusion's memory limit (ADR-053), so a VM waits rather than starve the computer.
- **The bridge.** The chat's and agent's shell call Fusion's tools as commands: `fusion <tool> ...` writes a request
  file in `/fusion/rpc`, Fusion runs the tool with the question's own sources and writes the answer back. No network
  is involved; at most 40 calls a command, 120 s a command, 30,000 characters of output to the model.
- **Fusion's home is never mounted** beyond the conversation's own sandbox folder.
- **Secret-looking files inside a folder you add are visible in the VM** (Ask's own file tools skip them; the shell
  does not). Add only the folders the question needs (ADR-031).
- **The runtime** (`msb` and libkrunfw) and images are fetched on first use into `~/.microsandbox`.

</details>

## Running on a node

A sandbox can run on one of your other Fusion machines (ADR-100): set *Run on* on the node, or the default in
Settings › Sandboxes › Where they run. The folders go as tars over the Noise node link, cached by fingerprint; only changed files of
writable folders come back. A node is dialled only at a mesh address or a private one (RFC 1918, 100.64/10, ULA,
link-local, loopback); a host name must resolve only to such addresses (`rust/sandbox/src/route.rs`). A node runs
sandboxes for others only while *Run sandboxes for other Fusions* is on; with it off, others see only its list.

## Status by platform

| Platform | WebAssembly (plugins, Python) | microVM sandbox |
|---|---|---|
| macOS, Apple silicon (DMG, `make`) | ✅ | ✅ built with the `sandbox` feature; boots on the owner's Mac, `exec.cli` and OpenRefine ran there |
| macOS, Intel | ✅ | 💡 microsandbox can't run there |
| Linux tarball | ✅ | ⚙️ built without the sandbox: those tools say they can't run |
| Linux from source with KVM | ✅ | ✅ `make FEATURES=sandbox` ([setup steps](../setup-steps.md)) |
| Windows | ✅ in code | 💡 not shipped; microsandbox needs WHP (preview) |

Check a build with `fusion sandbox check` (or `make sandbox`): it boots Alpine once and prints *The sandbox works*,
or says why it can't.

## See also

- [Trust boundaries](trust-boundaries.md), boundaries 3 and 4
- [Threat model: entry points](threat-model/entry-points.md)
- The user guide to the [sandbox](../user/sandbox.md)
- [Network activity](../network.md) for the downloads each tool makes
