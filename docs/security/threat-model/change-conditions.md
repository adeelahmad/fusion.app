# 8. Change conditions

**Twelve changes that would make this threat model out of date.**

**What:** The events that require this model to be revised before it is used to sort reports again.

**Where:** Section 8 of the [threat model](../../threat-model.md). The rule for pull requests is on that page under
*Where new surface goes*.

**Why:** The model's claims hold only for the build it describes.

**How:** If any item below happens, revise the model in the same pull request: [entry points](entry-points.md),
[what Fusion provides](provided-properties.md), [network.md](../../network.md), and
`.claude-security/threat-model.md`.

- A new listening port, or a change to a default bind address (`web_host`, `api_host`, `node_host`, the MCP port).
- A new route that skips the guard, like `/hooks/<id>`, `/phone/v1/`, the functions' invoke address, `/public/` or `/iiif/`.
- A new or changed MCP tool that writes, or a third OAuth scope.
- A new assistant mode, or a line taken out of what no AI may call (`never()` in `rust/actions/src/lib.rs`).
- A new call for paired phones (`PASSED` in `rust/app/src/phones.rs`), or a new kind of paired device.
- A new thing Fusion locks, or a new way to open what is locked (ADR-150).
- A new outgoing connection, or a feature that sends data out by default.
- A new parser for a file format, or a parser moved out of Rust.
- A new way to run outside code: a plugin runtime, a host function for WebAssembly modules, a sandbox image, or an OS
  sandbox for plugin programs on Windows (which would close a gap).
- A new kind of secret, or a change to where secrets are kept (`rust/config/src/vault.rs` `FILES`).
- The sandbox shipped on Windows, or a sandbox given network by default.
- More than one person using one Fusion (accounts, roles, sharing).

## Next

- [9. Open questions](open-questions.md)
