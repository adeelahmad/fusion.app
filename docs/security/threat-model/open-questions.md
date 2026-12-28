# 9. Open questions

**Questions the code raised while this model was written, for the owner to answer.**

**What:** Places where the code, the docs and the intended behaviour may not agree, or where a decision is needed.

**Where:** Section 9 of the [threat model](../../threat-model.md). Each names the files involved.

**Why:** An open question can't close a report; it can only escalate one.

**How:** Each answer either becomes a property in [what Fusion provides](provided-properties.md), a limit in
[not provided](not-provided.md), or a code change.

| # | Question | Files | Why it matters |
|---|---|---|---|
| Q1 | The mesh guide says to open `http://10.73.0.1:8765` from a phone. With the default `web_host` of `127.0.0.1`, the web app and the API refuse any `Host` that isn't a localhost name, and the mesh tunnel carries the bytes unchanged. Does a phone on the mesh get "this server only answers to localhost"? If it works, what lets it through? Answered: the guard answers this machine's own mesh address as it does localhost while the mesh is on (`the_mesh_address_is_answered_as_localhost_is`), and still wants the token | `rust/app/src/ui.rs`, `rust/app/src/guard.rs`, `rust/mesh/src/tunnel/netstack.rs`, `docs/user/mesh.md` | Nobody needs `web_host` `0.0.0.0` to use a phone (see [misuse](misuse.md)) |
| Q2 | Should plugin programs get an OS sandbox, or run in a microVM like `exec.cli`? | `rust/plugins/src/program.rs`, ADR-036, ADR-037 | Answered (ADR-162): the system's sandbox on Linux and macOS. Windows has none yet, and a named host opens the whole internet to it |
| Q3 | Should a WebAssembly plugin's `fusion.http` refuse a declared host name that resolves to a private address, as OAuth's client-metadata fetch does? | `rust/plugins/src/net.rs`, `rust/mcp/src/oauth.rs` | A plugin could reach services on your network under a public-looking name |
| Q4 | Should webhook calls have a rate limit, and failed tries a back-off, as the OAuth form has? | `rust/steps/src/hooks.rs`, ADR-062 | The token has 256 bits, so guessing is not the risk; load from a leaked address is |
| Q5 | Should *Run sandboxes for other Fusions* stay on by default? | ADR-100, `rust/nodes/src/sandboxes.rs` | A compromised linked node can run VMs on this one while it is on |
| Q6 | Is there a way to make a new node key (`node.key`) after a leak? The mesh CA can only be thrown away whole (`POST /api/mesh/reset`, while the mesh is off), which means enrolling every device again | `rust/nodes`, `rust/mesh/src/api.rs` | [Secrets](../secrets-and-keys.md) can't yet say how to rotate them |
| Q7 | Does the API's file socket (`api.sock`) apply the same guard as the TCP port? This model didn't trace it | `rust/app/src/main.rs`, `rust/server` | Any process that can open it already runs as you, so it is out of scope either way; the docs should say which |

## Next

- Back to the [threat model](../../threat-model.md)
- [Security summary](../index.md)
