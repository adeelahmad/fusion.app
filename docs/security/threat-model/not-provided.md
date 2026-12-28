# 6. What Fusion does not provide

**These are the limits we know about; a report that matches one is a known gap, not a new bug.**

**What:** Properties Fusion does not claim, the known gaps of the alpha, and the checks that have not yet been run.

**Where:** Section 6 of the [threat model](../../threat-model.md).

**Why:** Saying what is not protected is as useful as saying what is: it tells you what to do yourself.

**How:** Read the limit, then what you can do about it today.

## Not provided by design

| Property | Why not | What to do |
|---|---|---|
| Protection from someone using your unlocked computer, or a program running as you | Fusion runs as you; they are you as far as the OS is concerned | Disk encryption, a screen lock, care with what you run |
| User accounts, roles or per-person permissions | Fusion is for one person; the token is all-or-nothing | Don't share the token; use namespaces to keep work apart, not to keep people out |
| An audit log of reads | Activity logs views, plays, exports and edits for the dashboard (`activity`), but it is not tamper-evident | Treat it as a convenience, not evidence |
| Encryption of the catalogue at rest | It relies on disk encryption | Turn on FileVault, BitLocker or LUKS |
| Control over what a cloud service does with what you sent | Their terms govern it | Use local models; send DBpedia questions to your own node |
| End-to-end encryption for Telegram | A bot's chats pass through Telegram's servers | Keep alerts short; leave the bot off if that matters |
| Correct answers from a model | Hostile or plain wrong text can steer a model | Check the cited sources; put an approval node before actions |
| A rate limit on webhook calls | Not built (ADR-062 lists it for later) | Keep hook tokens private; rotate one that leaked |

## Known gaps (alpha)

- The databases are readable on the disk until you [lock them](../../user/encryption.md). Transcript files, pictures and
  other files Fusion makes aren't locked at all yet; they rely on disk encryption.
- What Fusion puts in the default store (copies of your files and offloaded files) is encrypted only when that store is
  locked (Storage › **Lock what goes there**, or a secure store). On a plain remote, the service that keeps it can read it. Snapshots of
  the catalogue are locked once you set a passphrase (System › **Backups**); ones sent before that stay readable until you
  delete them (`fusion store forget-readable`).
- The macOS app is ad-hoc signed and not notarised (no Apple Developer account yet), so Gatekeeper can't vouch
  for it; check the published SHA-256.
- Some dependencies carry advisories that can't be fixed until upstream moves (listed in the [scan report](../scan.md),
  with why they don't reach Fusion's own use).
- No external security audit yet.
- A plugin's outside programs, once allowed, run as you with an emptied environment and no sandbox on Windows, and
  anywhere you turn *Keep its programs in the sandbox* off (`rust/plugins/src/confine.rs`). In the sandbox, a program
  whose plugin names a host can reach any host.
- A WebAssembly plugin's calls out are checked by host name; the host's addresses are not checked, so a declared name
  that points at a private address is called. Calls a plugin makes through `fusion.http` are not priced by the spend
  guard (a compute plugin's reported training cost is).
- `web_host` other than a localhost name turns the Host check off (`rust/app/src/guard.rs`); the token still guards
  every request.
- The Linux tarball is built without the sandbox, so its sandbox tools say they can't run until Fusion is built from
  source with `FEATURES=sandbox` ([setup steps](../../setup-steps.md)).

## Not yet verified

| Check | Status |
|---|---|
| A fuzzing campaign over the document and image parsers | 💡 not started; the desktop core has fuzz targets |
| VM isolation of Label Studio and the agent's shell on the Mac | ⚙️ the VM boots and `exec.cli` and OpenRefine ran there; those two not checked |
| A sandbox run on a second, physical machine (ADR-100) | ⚙️ wire and route tests only |
| The mesh between two physical machines (ADR-102) | ⚙️ real nebula clients on one machine only |
| The real DBpedia Spotlight VM on an x86-64 node (ADR-101) | ⚙️ a stand-in Spotlight only |
| A full restore of a real archive onto a new computer | ⚙️ format parity only |
| Real Telegram | ⚙️ stand-ins that follow the Bot API's documented answers |
| The sandbox on Windows | 💡 microsandbox needs WHP (preview); Windows is not shipped |

## Next

- [7. Misuse](misuse.md)
- [Residual risks in the summary](../index.md#residual-risks)
