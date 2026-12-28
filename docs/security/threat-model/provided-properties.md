# 5. What Fusion provides

**These are the promises: a report that breaks one is a security bug.**

**What:** Every defence Fusion claims, the code that enforces it, and how it is checked, including what is not yet
verified.

**Where:** Section 5 of the [threat model](../../threat-model.md). The short version is the
[security summary](../index.md)'s top threats.

**Why:** Each row is a property a report can be measured against.

**How:** Find the threat, read the defence, then the check. **Not verified** marks what tests don't yet cover.

## Defences, and how each is checked

<details markdown="1" open>
<summary>The browser, the network and the tunnel (2 minutes)</summary>

| Threat | Defence | Checked by |
|---|---|---|
| Browser pages calling the API | Listens on 127.0.0.1; every request needs the token (Bearer or the sign-in cookie); `Host` must name this machine (no DNS rebinding); changes need the `X-Fusion` header, which a cross-site form can't send. The Host check applies while bound to a localhost name. This machine's own mesh address (10.73.0.1) is answered as localhost is while the mesh is on: a browser sends that literal only when it opened it, so DNS rebinding can't use it, and the token is still needed. Exceptions: `POST /hooks/<id>` (its own token), reads of `/iiif/` and `/public/` (recordings marked public only), `/api/login` | Request-guard unit tests (`rust/app/src/guard.rs`, incl. `the_mesh_address_is_answered_as_localhost_is`); parity with the original app's guard (`rust/tools/ui_parity.py`) |
| Network neighbours | Local-only by default; opening it (`web_host`) still needs the token; remote access goes through the Nebula mesh (certificates Fusion signs, revocable) or the tunnel, which exposes the MCP tools behind OAuth 2.1, webhooks and a paired phone's calls, each with its own token, and the app only behind the owner's sign-in | Mesh tested against real Nebula 1.10; MCP OAuth tested with the official MCP SDK client (`rust/tools/mcp_oauth_client`) |
| Token guessing | 24 random bytes in `web.token` (owner-only), constant-time comparison; a wrong sign-in waits 500 ms; OAuth's typed-token form stops after 10 wrong tries in 10 minutes | Guard tests; `rust/mcp/tests/oauth_http.rs` |
| The MCP server through the tunnel | The tunnel exposes the MCP server, webhooks (`/hooks/<id>`) and a paired phone's own calls (`/phone/v1/…`, ADR-139, ADR-142; what each device may do has its switches), and nothing else of the app unless the owner opens it (next row); 58 tools: 48 only read (`read_only_hint`); 6 make datasets, only with the scope `fusion.datasets`, and their rows wait for the owner's review (ADR-127); 4 (tag files, say who someone is or isn't, transcribe the rest) answer only to Fusion's own token, never to an app that signed in; tokens stored as SHA-256 only; refresh reuse disconnects the app; client metadata never fetched from a private address | `the_gate_wants_the_token_and_a_known_host`, `a_remote_client_connects_with_oauth`, `private_addresses_are_not_fetched` |
| The app through the tunnel (ADR-140) | Off by default; no way to sign in, no app; every path needs a session but the sign-in page; OAuth with PKCE, state and nonce and only verified addresses or ids on the owner's list; passwords as Argon2id, 10 tries in 10 minutes from one address (an IPv6 /64), 100 from everyone; session tokens as SHA-256 only, 30 days, 7 unused, ended by any change; http sent to https; nothing kept by Cloudflare's cache; the sign-in, the tunnel and the MCP token can't be changed through it. **Remaining risk:** Cloudflare ends the TLS and can see the traffic; whoever takes a signed-in browser has what you have | `rust/mcp/tests/signin_http.rs`; `rust/tools/remote_app_e2e.py`. **Not verified:** a real tunnel, Google or GitHub |
| Webhooks | One path segment, POST only; `fh_` plus 256 random bits; Bearer, `X-Fusion-Hook-Token` or GitHub's HMAC; the same 401 for an unknown hook and a wrong token; tokens in the secret store | `rust/steps/src/hooks.rs` tests; `hook_calls_bring_their_own_token` |
| Telegram | Long polling (no port); one owner by a code valid 10 minutes; strangers get at most one short reply an hour and nothing is acted on; only the owner's button presses count; the token is checked with Telegram before it is saved and never shown back | `rust/telegram/tests/telegram_bot.rs`; `rust/tools/telegram_e2e.py` (stand-ins for the Bot API; real Telegram untested from CI) |
| Adding a phone by one QR (ADR-080, amended 2026-12-14): a join page and the phone's `fusion.yml` (with its private key) over plain HTTP on the home network, from a separate listener on all interfaces | The path holds a 128-bit random token; the link works once and for 10 minutes; the key is made only when the file is downloaded and Fusion doesn't keep it; the listener answers nothing but `/join/<token>` and closes after the download, after 10 minutes, on Cancel or on a new link; Settings › Mesh shows when the phone joined, so a stranger's download is noticed, and revoke is one click. **Remaining risk:** someone on the same Wi-Fi who can see the traffic or the QR in those 10 minutes could take the key first; on an untrusted network use *Keep the key on the phone* (public key only, about 4 more steps) | `rust/mesh/src/phone.rs` unit tests (single use, expiry, cancel, file contents). **Not verified:** a real phone with Mobile Nebula 0.8.1 |

</details>

<details markdown="1">
<summary>Content, code and AI (2 minutes)</summary>

| Threat | Defence | Checked by |
|---|---|---|
| Hostile files | Parsers in memory-safe Rust where possible; ffmpeg runs as a separate program; sandbox tools run in a microVM | Fuzz targets for the desktop core (`desktop/fuzz`); e2e tests with generated files. **Not verified:** no fuzzing campaign over the document and image parsers yet |
| An AI that acts (ADR-129, ADR-154) | Ask and the assistant share one mode and start in *Autopilot*: they read and make changes that can be undone, and ask before they touch the owner's files, delete, send or pay. A question unanswered for 30 minutes is a no. No mode opens keys, sign-in, budgets, approvals, code approvals, the clipboard history, the recorder, encryption, sync, phones, or the mode; an action carrying a secret is refused; steps are logged and many have Undo | `what_no_agent_may_call`, `what_each_mode_lets_run`, `a_secret_in_a_body_and_a_far_reaching_setting` (`rust/actions/src/tests.rs`); `rust/tools/actions_e2e.py`. **Remaining risk:** *Allow everything* deletes and pays without asking, up to the budgets |
| Hidden numbers on documents (ADR-148) | A passport's or an account's number is masked before text goes to a remote model, an MCP app, a log or an export; only a press by the owner shows it | `every_text_is_cleaned_wherever_it_sits` (`rust/config/src/screen.rs`); `rust/tools/papers_e2e.py` |
| Addresses that content names (feeds, pages, links) | Fusion fetches public addresses only, checked after DNS and on every redirect, so a page or feed can't be used to read the owner's network | `private_addresses_are_not_public` (`rust/ask/src/web.rs`). A plugin's declared host isn't checked this way ([not provided](not-provided.md)) |
| Prompt injection from content | What a model may do follows the mode (above); MCP apps read, or write drafts that wait for review; consequential actions in workflows wait for an approval node; the AI agent's shell runs inside the sandbox VM; Ask's file tools never read secret-looking files or Fusion's home | Agent and approval tests; `searches_only_inside_and_never_secrets`; `rust/tools/ask_scope_e2e.py`. **Gap:** a model can still be steered to give a wrong answer from hostile text; answers cite sources so you can check them |
| WebAssembly plugins | wasmtime with WASI: they see their work folder, their own folder (read-only) and the item's file (read-only) only, and may call only the hosts declared in `permissions.network`, shown to you before first use; HTTPS only, no redirects followed, 30 s and 16 MiB a call, 1000 calls a job; time, memory and cancel caps; secret values blanked out of what a plugin says back | `rust/plugins/tests/plugins/run.rs`, `net.rs` |
| Plugin programs and installs | Outside programs run only once you allow them, with an emptied environment (PATH, HOME, LANG, TMPDIR), in the system's sandbox on Linux (Landlock and seccomp) and macOS (`sandbox-exec`), and as the owner on Windows (ADR-162); installs wait for your approval of hosts, programs and hooks, and again when an update asks for more; hooks are off until turned on | `an_outside_program_runs_only_once_allowed`; `a_program_keeps_to_its_folders`; `installing_checks_asks_keeps_the_old_one_and_uninstalls`; `hooks_become_flows_that_are_off_until_turned_on` |
| Plugin screens (ADR-162) | A frame with an origin of its own and a policy that loads nothing; it calls Fusion only through the app, only what the owner allowed; its token is kept as a hash; some calls no plugin may have | `a_screen_is_one_document_that_can_load_nothing`, `a_plugin_calls_nothing_until_it_is_allowed_and_a_theme_leaves_with_it`, `what_no_plugin_may_ask` |
| Marketplace (ADR-124) | A registry is pinned to the commit read; a workflow installs turned off; its plugins' hosts, programs and hooks wait for one approval; publishing refuses a workflow that holds a plugin's secret | `rust/marketplace` tests. Nothing but the registry's own review vouches for an author |
| Python node | CPython for WASI in wasmtime: `/code`, `/work`, `/input`, `/packages` only; no sockets (calls go through Fusion, to the sites the approved node names), no environment, no secrets; caps on time, memory and instructions; runs only once its SHA-256 is approved | `rust/plugins/tests/plugins/python.rs` (the escape tests run the real runtime) |
| Heavier tools | The chat's shell, `exec.cli`, the agent's shell, OpenRefine, Label Studio and speech training run in microVMs with their own disk, chosen folders and no network unless the tool needs it ([sandbox](../sandbox.md)) | `fusion sandbox check`; `exec.cli` and OpenRefine ran in VMs on the owner's Mac. **Not verified on real hardware:** VM isolation of Label Studio and the agent's shell on the Mac |
| Cloud services | Off until you add them; every model call goes through the spend log and budgets; the AI sees only the passages a task needs | Spend-guard tests (`rust/spend/src/tests.rs`) |

</details>

<details markdown="1">
<summary>Secrets, downloads and dependencies (1 minute)</summary>

| Threat | Defence | Checked by |
|---|---|---|
| Secrets in files or logs | Secrets files live in the OS secret store (Keychain, Credential Manager, Secret Service) when it answers, else in owner-only files; `web.token` stays an owner-only file; logs and tests never carry real tokens; `.gitignore` excludes common credential files ([secrets](../secrets-and-keys.md)) | Vault tests (`rust/config/src/vault.rs`); gitleaks over the whole git history (see the [scan report](../scan.md)) |
| Downloads (models, ffmpeg, tools) | Pinned versions, checked by SHA-256 (and size) before use; container images pinned by digest | Pin tests (`rust/reads/src/fetch_ffmpeg.rs`, `rust/plugins/tests/plugins/python.rs`); first-use download e2e |
| Dependencies | `cargo audit` on every `Cargo.lock`, `npm audit`, licence check, Dependabot | [scan report](../scan.md) |
| Backups | restic's format (AES-256-CTR with Poly1305-AES, a checksum on every piece), key opened by the recovery key or a passphrase | restic itself checks and restores them, and an empty computer gets everything back (`rust/tools/backup_e2e.py`, invented data). **Not verified:** a real archive on a new machine |

</details>

<details markdown="1">
<summary>Your other machines: nodes, sandboxes on nodes, the mesh, DBpedia (2 minutes)</summary>

| Threat | Defence | Checked by |
|---|---|---|
| A machine that isn't yours on the node link | Noise XX with each machine's static key; a key not in Nodes is dropped after the handshake | `rust/nodes/src/peer.rs` (`two_sessions_both_ways`) |
| Sandboxes run on a node (ADR-100) | Only on your own nodes, over the Noise-encrypted node link, dialled at mesh or private addresses only (never a public one); only the folders a tool needs are sent, and only changed files of writable folders come back; a VM's ports come back to 127.0.0.1 on your computer and are never opened on the node's network; a node runs them only while *Run sandboxes for other Fusions* is on, and with it off other nodes see only its sandbox list (no logs, stopping or removing); a node stops by name only the sandboxes it started there | Route-policy and wire unit tests (`rust/sandbox/src/route.rs`, `rust/nodes/src/sandboxes.rs`). **Not verified:** a real run on a second machine |
| The mesh run by Fusion (ADR-080, ADR-102): nodes join by themselves, Fusion relays | Only machines already linked in Nodes (Noise-authenticated keys you added) are signed, as kind *fusion*; a revoked node is never signed again until restored; a node on one hub's mesh refuses another hub's CA; a node that left by hand (or joins only by hand) refuses to be put on a mesh by another node; only the hub a node joined through can renew it or take it off the mesh; Fusion relays only between devices with valid, unrevoked certificates and can't read relayed traffic (end-to-end Noise between the two). Members don't relay | `rust/nodes/src/meshlink.rs` tests (enrol, renew, revoke, opt-out over a real node link); `rust/mesh/tests/tunnel.rs` relay test with two real nebula 1.10 clients. **Not verified:** two physical machines |
| Work handed to a node while this computer is away (ADR-156) | Whole tasks only, from machines the node trusts, each with a time limit; locked on the node with a key only it has; deleted only once the result is safe here; a replaced computer is refused for good; a node never spends, sends or writes to the archive | `the_one_replaced_is_refused_for_good_and_learns_of_it`, `an_answer_is_let_go_only_once_a_backup_holds_it`; `rust/tools/offline_e2e.py`. **Not verified:** separate machines |
| Rented machines (ADR-109, ADR-134) | Off until a pool is made; each start needs a grant and fits the budgets; a key for each machine, revoked when it stops; it may only say hello, join the mesh and run sandboxes; it ends itself at its hour limit. **Remaining risk:** whoever can read instance data in the owner's cloud account can read that one key | `a_rented_machine_may_only_say_hello_join_the_mesh_and_run_sandboxes`. **Not verified:** a real account |
| Functions' invoke address (ADR-128) | Off with no invoke keys; AWS's signature or a Bearer secret; loopback, private and mesh addresses only, nothing that came through a tunnel or proxy | `only_private_routes_get_in`, `keys_sign_as_aws_does`; `rust/tools/functions_e2e.py` |
| Mesh devices (phones, laptops) | Certificates signed by Fusion's CA for the device's own public key; revoking puts every certificate it had on the blocklist; a packet whose source isn't its certificate's address is dropped; the token is still needed | `a_revoked_device_is_refused`, `real_nebula_reaches_fusion_through_the_tunnel`; `rust/tools/mesh_interop.sh` |
| A node answering DBpedia questions for another (ADR-101) | Only nodes you trusted can ask (Noise, pinned keys); the node answers from addresses on its own network only (loopback, private ranges, `.local`) and refuses a public one, so a misconfigured node can't leak your names to DBpedia; its Spotlight runs in a microVM published on 127.0.0.1, with no network after the model download | `fusion_reads::dbpedia` unit tests (`is_local`, refusal); `rust/tools/dbpedia_node_e2e.py` (two linked Fusions, a stand-in Spotlight). **Not verified:** the real Spotlight VM on an x86-64 node |

</details>

<details markdown="1">
<summary>Phones, sync, recording, sharing and what is stored (2 minutes)</summary>

| Threat | Defence | Checked by |
|---|---|---|
| A paired iPhone or iPad's calls, and a lost one (ADR-139, ADR-142, ADR-170) | A token for each device, kept here as a hash; calls and answers locked end to end with Noise, so the tunnel sees only when and how much; each call taken once and within 5 minutes; a fixed list, with switches for reading, changing and clips; never settings, sign-in, workflows or plugins; Unpair ends it | `nothing_of_it_can_be_read_or_changed_on_the_way`, `a_call_is_taken_once_and_in_time`, `an_answer_is_for_its_call_and_from_that_fusion` (`rust/envelope`); `rust/tools/phone_e2e.py`. **Not verified:** a real device |
| Siri, Shortcuts, links and the Watch (ADR-149) | A link that adds or asks shows it and waits for a yes; answers go only to an app's scheme; every action needs an unlocked device; the Watch holds no token | `rust/phone/src/links.rs` tests. **Not verified:** a real device |
| The sync folder (ADR-143) | Sealed before it's written (Argon2id, XChaCha20-Poly1305), each part bound to its device and place; every part off until turned on. **Remaining risk:** whoever has the passphrase and the folder writes as one of your devices; an old copy of the whole folder put back isn't noticed | `opens_with_the_passphrase_and_as_the_file_it_is`, `another_passphrase_is_locked_and_a_new_one_starts_over`; `rust/tools/sync_e2e.py`. **Not verified:** iCloud Drive |
| Recording by surprise (ADR-115, ADR-158) | Cameras, microphones and screens start only by a press at this computer: not from a phone, the tunnel or an AI; a bar on every page and the menu bar icon say so; private windows you name are cut out of the screen capture (one that opens may show for up to half a second) | `rust/tools/recorder_e2e.py`, `rust/tools/capture_e2e.py` |
| Clipboard history (ADR-138) | Off until turned on; what a password manager marks, what looks like a password or key, and apps you name are left out; no AI reads it; not in backups | `settings_are_off_first_and_a_broken_file_is_off` (`rust/clips`); `what_no_agent_may_call` |
| Something shared that shouldn't be (ADR-172, ADR-173) | A file without a label never goes in a package; pictures, videos and recordings go without their metadata, and stay out if that fails; a dataset leaves only with a yes from everyone in it; Fusion sends nothing itself. Documents go in as they are, and the page says so | `rust/tools/share_e2e.py`, `rust/tools/gym_e2e.py` |
| The podcast address (ADR-167) | Off until asked for; a 256-bit key in the address, compared in constant time, renewed or ended by a press; only recordings made as episodes | `keys_are_compared_whole` (`rust/app/src/made.rs`) |
| Email Fusion sends | Only to the account's own address: the step has no field for another; Google and Microsoft sign-in with PKCE and a one-time state, access tokens in memory only | `rust/mail` tests. **Not verified:** a real Google or Microsoft account |
| A stolen disk, a copied home, the service that keeps the default store (ADR-150) | Off until turned on. Databases in SQLCipher's format; the files Fusion makes, the vault and the default store in rclone's crypt format, names too; one key in the OS secret store, opened too by a recovery key, passphrase or GPG key; nothing is locked before a checked backup and the recovery key typed back; nothing readable is deleted without a press | `an_archive_is_locked_and_opened_again`, `files_move_into_the_vault_and_out_again`; `rust/tools/encryption_e2e.py` (43 checks, on Linux and a Mac, invented data). What stays readable: [not provided](not-provided.md) |
| An update that goes wrong (ADR-147) | A copy of the databases and settings before a new version changes them, and a way back | `rust/tools/before_update_e2e.py`, `rust/tools/upgrade_e2e.py` |

</details>

## Next

- [6. What Fusion does not provide](not-provided.md)
- [Security summary](../index.md)
