# Several machines

**Your other computers can run Fusion as nodes: they sync with this one over an encrypted link, can join a private mesh Fusion runs itself, and can host sandboxes for it, all without a server in between.**

**What.** Nodes (your other machines running Fusion), the Nebula-compatible mesh that connects them and your phones and laptops, sandboxes placed on a chosen node, and the ways to reach Fusion from outside.

**Where.** `rust/nodes` (the node link, sync, setup over SSH, sandboxes on nodes, mesh enrolment), `rust/mesh` (certificate authority and tunnel), `rust/sandbox` (placement and the microVM runner), `rust/mcp` (the MCP server and its Cloudflare tunnel), `rust/telegram`.

**Why.** A laptop shouldn't have to transcribe hours of audio or hold a 16 GB model when a GPU box at home can. Every machine is a full Fusion, so none of them is a single point of failure, and no traffic goes through a service you don't own.

**How.** You add a node from Settings › Nodes over SSH; Fusion copies itself there and the two trust each other's keys. From then on they talk over a Noise link. If this machine runs the mesh, the node joins it by itself and the two reach each other at mesh addresses first. A sandbox whose placement is `node:<id>` is sent over the same link.

```mermaid
flowchart LR
  subgraph MAC["Your Mac (hub)"]
    F1[Fusion]
    CA[Mesh CA]
    T1["Tunnel 10.73.0.1"]
  end
  subgraph GPU["Linux GPU node"]
    F2[Fusion node]
    VM[microVM]
  end
  subgraph PHONE["Phone or laptop"]
    MN[Mobile Nebula]
  end
  subgraph CLOUD["Internet"]
    CF[Cloudflare tunnel]
    AI[AI app]
    TGAPI[Telegram]
  end
  F1 -->|SSH setup| F2
  F1 <-->|Noise link| F2
  T1 <-->|Nebula UDP| F2
  F1 -->|sandbox plan| F2
  F2 --> VM
  MN <-->|Nebula UDP| T1
  AI --> CF -->|MCP only| F1
  F1 -->|long polling| TGAPI
```

*Machines are boxes; the Noise link carries sync and sandbox work, the mesh carries private traffic across networks, and a public tunnel carries the MCP server, and the app only behind the owner's sign-in.*

!!! video "Video coming: Add a node and run a sandbox there (2 min)"
    Shows: Settings › Nodes › Add a node with its setup steps, the node joining Settings › Mesh by itself, and a sandbox on the Sandboxes page started with *Run on* set to that node.

| Part | What it does | Code | Status |
|---|---|---|---|
| Node setup | Over SSH: copies a release build, a kept build or builds on the node (CUDA when it has an NVIDIA GPU), runs `fusion node init`, starts a service, trusts both keys, first sync | `rust/nodes/src/nodes.rs`, `rust/nodes/src/crossbuild.rs`, `rust/nodes/src/releases.rs` | ⚙️ built, not yet verified on a fresh machine |
| Node link | TCP inside Noise (`Noise_XX_25519_ChaChaPoly_BLAKE2s`); each node's id comes from its X25519 key | `rust/nodes/src/peer.rs` | ✅ |
| Sync | Active-active replication of documents with revisions (recordings by content key, voices, fields, collections, watched folders, claims) | `rust/nodes/src/replicate.rs` | ✅ |
| Shared work | A recording both nodes see is claimed by the first to start it; a slower node can wait `node_defer_minutes` for a faster free one; *Send to* copies recordings to another node's inbox, checked by size and SHA-256 | `rust/watch/src/lib.rs`, `rust/nodes/src/sends.rs` | ⚙️ built, not yet verified |
| Mesh CA | Signs Nebula certificates (v1 and v2) for your machines and devices; QR codes for Mobile Nebula; one-click revoke (ADR-080) | `rust/mesh/src/cert.rs`, `rust/mesh/src/mesh.rs`, `rust/mesh/src/enroll.rs` | ⚙️ built, not yet verified |
| Mesh tunnel | This machine as a Nebula host inside the binary, with a userspace TCP/IP stack; handshakes both ways, relays, dual-stack UDP (ADR-102) | `rust/mesh/src/tunnel/` | ⚙️ checked against real nebula, not on two physical machines |
| Mesh members | A linked node joins the hub's mesh by itself, is renewed, and leaves when revoked | `rust/nodes/src/meshlink.rs` | ⚙️ built, not yet verified |
| Sandboxes on a node | A sandbox plan run in the node's own microVM, over the node link (ADR-100) | `rust/sandbox/src/lib.rs`, `rust/nodes/src/sandboxes.rs` | ⚙️ needs `--features sandbox` on both |
| DBpedia through a node | Name lookups and Spotlight answered by a node's own services (ADR-101) | `rust/reads/src/dbpedia.rs`, `rust/app/src/dbpedia_node.rs` | ⚙️ the Spotlight VM not yet run for real |
| Remote access | The MCP server over a Cloudflare quick tunnel or your own named tunnel; the whole app too when the owner opens it, behind a sign-in (OAuth, or a username and password) | `rust/mcp/src/quick.rs`, `rust/mcp/src/named.rs`, `rust/mcp/src/signin.rs`, `rust/app/src/remote.rs` | ✅ |
| Telegram | Your own bot by long polling: Fusion calls out, nothing listens | `rust/telegram/src/bot.rs` | ✅ |
| Mattermost | Your own server or a company's, over its API and WebSocket: Fusion calls out, nothing listens | `rust/mattermost/src/client.rs` | ✅ |
| Compute plugins | Training on a rented GPU (RunPod, AWS SageMaker, Lambda, Azure ML) | `rust/plugins/compute/` | ⚙️ built with `make plugins` from a source checkout |
| Machines started by load | Starting and stopping machines as work comes in | none | 💡 planned |

<details markdown="1">
<summary>The mesh in more detail (2 minutes)</summary>

- **Network.** `10.73.0.0/16` by default; it can change only before anything is signed. The machine that runs the CA is `10.73.0.1`, in groups `fusion-node` and `fusion-lighthouse`.
- **Keys.** The CA's Ed25519 key (`mesh-ca.key`) and this machine's X25519 key (`mesh-host.key`) are secrets, kept in the OS store when the home uses it. Everything else is in `<home>/mesh.json`.
- **Lifetimes.** Fusion machines' certificates last 30 days and renew when a third is left; phones' and laptops' last a year.
- **Devices.** *Add a device* takes the device's public key and never sees its private key (or makes a pair and shows the private key once). Revoking puts every certificate the device had on the blocklist configs carry.
- **Inside the binary.** The tunnel answers pings and carries TCP to the web app's, the API's and the nodes' ports on loopback. A packet whose source isn't its device's certificate address is dropped. A device on the mesh is trusted like a local browser, which is why only your own CA signs it.
- **Members.** A Fusion without its own CA can be a member of another's mesh. After a hello on the node link, the hub enrols a linked node that isn't on a mesh, renews it, and sends `mesh.leave` to a revoked one. `auto_nodes` off on the hub means nodes join only by hand. Only the hub a node joined through may renew or remove it.
- **Limits.** One hub is the only lighthouse and relay; a second hub isn't supported. Addresses inside the mesh are IPv4. Not yet tried on two physical machines.

</details>

<details markdown="1">
<summary>Sandboxes placed on a node (1 minute)</summary>

- **Placement.** `Place` is `""` (the default), `here`, or `node:<id>`. It is saved as `run_on` on `exec.cli` and `agent.run`, `sandbox_on` for the chat, `run_on` in OpenRefine's, Label Studio's and speech training's options, and `place` in `<home>/sandboxes.json`.
- **One runner.** Every microVM (the chat's shell, `exec.cli`, `agent.run`, OpenRefine, Label Studio, speech training, DBpedia Spotlight) is one `Plan` run by `fusion_sandbox::local()` here, or by the remote runner the nodes crate registers.
- **On the wire.** Messages `sandbox.hello`, `have`, `put`, `run`, `rpc`, `ports`, `connect`, `get`, `done`, `stop`, `manage` on the node link. Folders go as tars cached by fingerprint; only changed files of writable folders come back. Published ports are forwarded as streams to `127.0.0.1` here, never opened on the node's network.
- **Private routes only.** A node is dialled only at a mesh address or a private one (RFC 1918, 100.64/10, ULA, link-local, loopback). A host name must resolve to such addresses only.
- **Opt in.** A node runs sandboxes for others when its build has them and `serve_nodes` is on (the default). With serving off, another node sees only the overview, and it can stop only sandboxes started for it.

</details>

<details markdown="1">
<summary>Fusion's own GPU steps on a node (1 minute)</summary>

- **What travels.** Only steps registered in `fusion_steps::away::JOBS`: today `asr.whisper`. Its `run_on` is `""` (here), `node:<id>` or `pool:<id>`. The other side gets the sound, the model and the step's settings. It never sees the catalogue, the flow or the recording's name.
- **On the wire.** Messages `step.hello`, `have`, `put`, `run`, `wait`, `done` on the same node link, at the same private and mesh addresses as sandboxes. Files are cached by fingerprint. The sound's fingerprint is salted per run and the copy is deleted after it; the model is kept. A dropped link is dialled again and the work goes on.
- **One way.** A rented machine may only answer. Its own `step.*` requests are refused.
- **Machines.** `fusion_sandbox::native::machines(kind)` lists the nodes and pools that can run a step. A pool tries your own nodes that report a GPU for that step before it rents one.

</details>

## See also

- [Nodes](../user/nodes.md), [The mesh](../user/mesh.md), [Remote access](../user/remote-access.md), [Sandboxes](../user/sandbox.md)
- [Trust boundaries](../security/trust-boundaries.md) and [Network](../network.md)
- [Architecture overview](../architecture.md)
