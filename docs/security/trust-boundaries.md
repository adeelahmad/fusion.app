# Trust boundaries

**Trust changes at eight edges; each has one check, and this page names it and the file it lives in.**

**What:** Where data crosses from something Fusion trusts to something it doesn't, or back: the browser, the local
machine, the sandbox VM, plugins, remote AI providers, the tunnel, mesh nodes and the phone.

**Where:** Section 2 of the [threat model](../threat-model.md). Every check named here is in `rust/` (or `desktop/`).

**Why:** A finding matters only if someone on the untrusted side of a boundary can reach the code it lands in.

**How:** Read the overview, then the boundary a report crosses.

## Overview

```mermaid
flowchart TB
  subgraph WAN["Internet"]
    PAGE["Web pages"]
    AI["Remote AI providers"]
    CF["Cloudflare tunnel"]
    TG["Telegram"]
  end
  subgraph LOCAL["Your computer"]
    BR["Browser"]
    subgraph FP["fusion process"]
      G["Request guard"]
      CORE["API and engine"]
      GATE["MCP gate"]
      PL["WebAssembly plugins"]
    end
    VM["Sandbox VM"]
    PROG["Plugin programs"]
  end
  subgraph MINE["Your devices"]
    NODE["Fusion nodes"]
    PHONE["Phone or laptop"]
  end
  BR -- "(1) token, Host, X-Fusion" --> G
  PAGE -- "(1) refused" --> G
  G --> CORE
  CORE -- "(3) folders, no network" --> VM
  CORE -- "(4) own folders, declared hosts" --> PL
  CORE -- "(4) allowed only" --> PROG
  CORE -- "(5) prompt only" --> AI
  CF -- "(6) OAuth, read-only" --> GATE
  GATE --> CORE
  TG -- "(6) owner only" --> CORE
  NODE -- "(7) Noise keys" --> CORE
  PHONE -- "(8) certificate, then token" --> G
```

*Numbers match the sections below; boundary 2 is the computer itself, between Fusion and the other programs you run.*

| # | Boundary | The check | Code | Status |
|---|---|---|---|---|
| 1 | Browser to Fusion | Bound to `127.0.0.1`; token; Host; `X-Fusion` | `rust/app/src/guard.rs`, `rust/app/src/ui.rs` | ✅ |
| 2 | Fusion and the local machine | Owner-only files, OS secret store, Ask never reads secrets | `rust/config/src/vault.rs`, `rust/ask/src/folders.rs` | ✅ |
| 3 | Fusion to a sandbox VM | Only the folders a tool needs; no network unless the tool needs it | `rust/sandbox` | ⚙️ builds with the `sandbox` feature |
| 4 | Fusion to plugins | WASI folders, declared hosts, approvals | `rust/plugins` | ✅; programs have no OS sandbox |
| 5 | Fusion to remote AI providers | Off until added; budgets; only the prompt a task needs | `rust/reads/src/llm.rs`, `rust/ask`, `rust/spend` | ✅ |
| 6 | Internet to Fusion (tunnel, webhooks, bot) | MCP gate and OAuth; hook tokens; one Telegram owner | `rust/mcp`, `rust/steps/src/hooks.rs`, `rust/telegram` | ✅ |
| 7 | Fusion to mesh nodes | Noise XX with pinned keys; private routes only | `rust/nodes`, `rust/sandbox/src/route.rs` | ✅; not run on two physical machines |
| 8 | Phone or laptop to Fusion | A Nebula certificate Fusion signed, then the token | `rust/mesh` | ✅ |

## 1. The browser

```mermaid
sequenceDiagram
  participant P as Web page
  participant B as Browser
  participant U as Web app :8765
  participant A as API :8767
  P->>B: fetch to 127.0.0.1
  B->>U: Host and cookie
  U->>U: Host a localhost name?
  U->>A: forward /api
  A->>A: X-Fusion on a change?
  A->>A: token matches web.token?
  A-->>B: answer, or 401 or 403
```

*The web app checks Host; the API checks Host again, then the header and the token.*

- **Host.** While bound to `127.0.0.1`, `localhost` or `::1`, both the web app (`ui.rs`) and the API's guard
  (`guard.rs`) refuse a `Host` that isn't one of those names, with "this server only answers to localhost". That stops
  DNS rebinding. With `web_host` set to another address there is no Host check.
- **Changes.** Any method other than GET and HEAD needs `X-Fusion: 1` (or the older `X-Pytts: 1`). A plain form or
  image from another site can't add a custom header, and a script from another site can't either without a CORS
  preflight, which Fusion's API doesn't answer with an allow.
- **Token.** Every request carries the token from `web.token`, as `Authorization: Bearer` or the sign-in cookie
  (`pytts_token`; `fusion_token` is taken too). The cookie is `HttpOnly; SameSite=Strict`. Compared in constant
  time; a wrong sign-in at `/api/login` waits half a second.
- **Exceptions.** `POST /hooks/<id>` (its own token); GET and HEAD of `/iiif/...` and `/public/...` (only recordings
  you marked public answer, with `Access-Control-Allow-Origin: *`); `/api/login`.
- **The desktop window** is Tauri 2 with a content security policy (`desktop/src-tauri/tauri.conf.json`); it may
  show only the app's own pages (`desktop/src-tauri/src/guard.rs`), and signs in by passing the token as a header.

## 2. The local machine

Fusion runs as you. Other programs you run can read what you can read, so this boundary is about keeping secrets
out of easy reach, not about stopping them. Secrets files move into the OS secret store when it answers, else stay
owner-only (0600); `web.token` stays an owner-only file so local tools can sign in ([secrets](secrets-and-keys.md)). Ask's
file tools never read secret-looking files (`.env`, SSH keys, `credentials.json`, `web.token` and others) or Fusion's
home (`rust/ask/src/folders.rs`). The databases are encrypted once you [lock them](../user/encryption.md); the
key is in the secret store, so a program running as you may still ask for it.

## 3. The sandbox VM

A microVM (microsandbox) gets only the folders its tool needs, read-only unless writing was allowed, and no network
unless the tool needs it: the chat's shell and `exec.cli` have none; OpenRefine and Label Studio answer only on their
published ports; speech training may reach HTTPS on six package and model hosts. Ports are published on
`127.0.0.1` only. The chat's tools reach Fusion from inside only through files in `/fusion` (at most 40 calls a
command). Detail: [sandbox](sandbox.md).

## 4. Plugins

```mermaid
flowchart LR
  JOB["Job JSON"] --> MOD["Module in wasmtime"]
  MOD -- "fusion.http" --> HOST["Host: declared hosts only"]
  HOST --> WWW["HTTPS"]
  MOD --- W["/work rw"]
  MOD --- PF["/plugin ro"]
  MOD --- IN["/input ro"]
```

*A WebAssembly plugin sees three folders and calls out only through the host.*

WebAssembly modules and Python code run in wasmtime with WASI preview 1: no sockets, no environment, time, memory
and CPU caps. Calls out go through the host, to hosts in `permissions.network` (a plugin) or the sites the node names (Python) only. An outside program (`exec`) runs
only once you allow that plugin, with an emptied environment, as you, and with no OS sandbox. Detail:
[sandbox](sandbox.md).

## 5. Remote AI providers

Nothing goes to a cloud model until you add a provider in Settings › AI. Then the provider sees the prompt a task
needs: your question and the passages picked to answer it, or what a workflow node sends. Every call goes through the
spend guard in the LLM clients (`fusion_reads::llm::Client::chat`, `fusion_ask`'s client), priced before it is sent
and refused when a budget would be crossed. A model's answer is untrusted text: it can't run code or change data
except through tools the task gave it, and archive tools only read.

## 6. The tunnel, webhooks and the bot

```mermaid
sequenceDiagram
  participant App as AI app
  participant CF as Cloudflare
  participant M as MCP :8769
  participant O as Owner
  App->>CF: GET /mcp
  CF->>M: Host is the tunnel name
  M-->>App: 401 with resource metadata
  App->>M: /oauth/authorize with PKCE
  M->>O: Allow in Settings
  O-->>M: Allow
  M-->>App: code, then tokens
  App->>M: /mcp with access token
  M-->>App: read-only tool answers
```

*An AI app through the tunnel: it reaches the MCP server, and the owner allows it once.*

- **Tunnel.** A quick (`*.trycloudflare.com`) or named Cloudflare tunnel exposes the MCP server's port. The gate answers only the local names and the tunnel's hostnames, and only with the MCP token or an OAuth
  access token for that address (`rust/mcp/src/server.rs`). OAuth details are in [entry points](threat-model/entry-points.md).
- **The app, when the owner opens it (ADR-140).** Off by default, and it can't be on without a way to sign in. At a
  tunnel's hostname everything else goes to the sign-in (`rust/mcp/src/signin.rs`): no session, no answer, the web
  app's own files included. A session comes from an OAuth provider (PKCE, state, nonce, a verified address or an
  account id on the owner's list) or a password (Argon2id, tries limited). The caller's own cookies, `Authorization`
  and forwarding headers are dropped, the app's token is added inside the process and never goes out
  (`rust/app/src/remote.rs`), and answers are marked so no shared cache keeps them. Who may sign in, the tunnel and
  the MCP token can't be changed through it.
- **Webhooks.** `POST /hooks/<id>` through the tunnel is handed to the app's hook handler, marked
  `X-Fusion-Via: tunnel`; the hook's own token is the check.
- **A paired phone (ADR-139, ADR-170).** Its calls (`/phone/v1/sealed`) and their answers are locked between the phone and
  Fusion with the Noise protocol (`rust/envelope`), under a key the phone reads from the pairing code, so the tunnel's
  operator sees only when there was a call and how big it was. The phone never goes back to an open call, and takes
  nothing said outside of the lock as Fusion's word. An app from before this sends its calls in the tunnel's own
  encryption, which Cloudflare can open.
- **Telegram.** The bot polls Telegram (no port open). It acts only for the one linked owner; everything it sends
  passes through Telegram's servers, which are not end-to-end encrypted. Its questions go through the app's own API
  with `web.token`.

## 7. Mesh nodes

The node link is Noise XX (`Noise_XX_25519_ChaChaPoly_BLAKE2s`) with each machine's static key; a key that isn't in
your Nodes list is dropped after the handshake (`rust/nodes/src/peer.rs`). It listens on `0.0.0.0:8790` once you
have added a node. Sandboxes go to a node only at a mesh or private address (`rust/sandbox/src/route.rs`). A node
answers DBpedia questions only from its own network and never forwards them to a public address. On the mesh, Fusion
signs only machines already linked in Nodes, as kind *fusion*.

## 8. The phone (and laptops)

A phone joins the mesh with Mobile Nebula and a certificate Fusion signed for its public key; Fusion never sees a
private key it didn't make, and shows one it made only once. Revoking puts every certificate the device had on the
blocklist that every config carries. A packet whose source isn't its device's certificate address is dropped. A
device on the mesh then reaches the web app, API and node ports at 10.73.0.1 and still needs the token: it is
trusted like a browser on this machine, so add only your own devices.

## See also

- [Threat model](../threat-model.md), [3. Entry points](threat-model/entry-points.md),
  [4. Adversaries](threat-model/adversaries.md)
- [Sandbox](sandbox.md), [Secrets](secrets-and-keys.md), [Network activity](../network.md)
