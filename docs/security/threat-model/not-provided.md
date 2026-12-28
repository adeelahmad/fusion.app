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
| Protection of locked data while Fusion runs | The key opens by itself on your unlocked computer (ADR-150) | A screen lock; the [vault](../../user/encryption.md#the-vault) keeps a file from other apps, not from someone at your keyboard |
| Undo for everything an AI does | Many steps can be undone, not all; *Allow everything* also deletes and spends without asking | Keep *Autopilot* or *Ask for everything*, and set budgets |
| Access control by a file's privacy label | The label decides what goes in a package (ADR-172), not what search, plugins or AI apps read | Namespaces, scopes and *Unpair* |
| Control over what a cloud service does with what you sent | Their terms govern it | Use local models; send DBpedia questions to your own node |
| End-to-end encryption for Telegram | A bot's chats pass through Telegram's servers | Keep alerts short; leave the bot off if that matters |
| Correct answers from a model | Hostile or plain wrong text can steer a model | Check the cited sources; put an approval node before actions |
| A rate limit on webhook calls | Not built (ADR-062 lists it for later) | Keep hook tokens private; rotate one that leaked |

## Known gaps (alpha)

- The databases are readable on the disk until you [lock them](../../user/encryption.md); files Fusion makes from yours are locked
  with them. Not locked in any case: transcript files beside your recordings, things you had Fusion make, packages, archived
  email, datasets, trained models, logs, the cache, and what waits in the `sent` folder. They rely on disk encryption.
- What Fusion puts in the default store (copies of your files and offloaded files) is encrypted only when that store is
  locked (Storage › **Lock what goes there**, or a secure store). On a plain remote, the service that keeps it can read it. Snapshots of
  the catalogue are locked once backups are set up (Settings › **Backups**); ones sent before that stay readable until you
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
- The Windows installer isn't signed, so Windows can't vouch for it; check the published SHA-256.
- The iPhone, iPad and Watch app is built and signed by you with your own Apple account; no copy of it is published.
- `web_host` other than a localhost name turns the Host check off (`rust/app/src/guard.rs`); the token still guards
  every request.
- Windows has no microVMs, so the tools that need one say they can't run there. On Linux they need `/dev/kvm`
  ([setup steps](../../setup-steps.md)).

## Not yet verified

| Check | Status |
|---|---|
| A fuzzing campaign over the document and image parsers | 💡 not started; the desktop core has fuzz targets |
| VM isolation of Label Studio and the agent's shell on the Mac | ⚙️ the VM boots and `exec.cli` and OpenRefine ran there; those two not checked |
| A sandbox run on a second, physical machine (ADR-100) | ⚙️ wire and route tests only |
| The mesh between two physical machines (ADR-102) | ⚙️ real nebula clients on one machine only |
| The real DBpedia Spotlight VM on an x86-64 node (ADR-101) | ⚙️ a stand-in Spotlight only |
| A full restore of a real archive onto a new computer | ⚙️ format parity only |
| Paired phones, Siri, links and the Watch on real devices (ADR-139, ADR-149, ADR-157) | ⚙️ the simulator and a stand-in phone only |
| Encryption's key in the Mac's real Keychain, and a large real archive | ⚙️ invented archives on Linux and a Mac |
| The app behind its sign-in through a real tunnel, Google or GitHub (ADR-140) | ⚙️ stand-ins only |
| iCloud Drive carrying the sync folder (ADR-143) | ⚙️ an ordinary folder only |
| Rented machines on a real account (ADR-109) | ⚙️ a pretend provider only |
| A computer lost and replaced, with nodes at work (ADR-156) | ⚙️ on one machine only |
| Real Telegram | ⚙️ stand-ins that follow the Bot API's documented answers |
| The sandbox on Windows | 💡 microsandbox needs WHP (preview); not in the Windows release |

## Next

- [7. Misuse](misuse.md)
- [Residual risks in the summary](../index.md#residual-risks)
