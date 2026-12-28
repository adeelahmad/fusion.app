# Security: summary

**We assumed every web page, file, plugin and network neighbour is hostile. Here is what they still cannot do.**

**In one screen.** Fusion protects one person's archive, their secrets and their computer. It runs on that person's
own machine, for them alone, so the threats come from what reaches it from outside:

| The threat | What stops it |
|---|---|
| A web page in your browser calls Fusion's API (CSRF, DNS rebinding) | Fusion listens on `127.0.0.1`; every call needs the token; the `Host` must be a localhost name; changes need the `X-Fusion` header |
| Hostile content (a file, email or web page) attacks a parser or steers an AI model | Parsers in Rust in the binary; programs and shells run in microVMs with no network; what an AI may do follows the mode you picked, and keys, sign-in and budgets are out of its reach |
| A plugin, a Python node or a program reaches more than it should | WebAssembly plugins see only their own folders and the hosts they declared; Python code runs only after you approve it; outside programs only once you allow them, in the system's sandbox on Linux and macOS |
| Someone on the internet reaches Fusion through a tunnel or a bot | The MCP server is behind the tunnel, behind OAuth or its token, and an app reads unless you also let it make datasets; the app itself only if you open it, behind its own sign-in; the Telegram bot answers its one linked owner |

**What:** The top threats to Fusion 0.6.0 (public alpha), the control that stops each, the file that enforces it and
the test that checks it.

**Where:** The `fusion` binary on your computer, its web app and API, its MCP server, and the optional links to your
other machines (nodes, mesh) and to services you turn on.

**Why:** Fusion holds recordings, email, faces, voiceprints and the keys to your AI and cloud accounts. A mistake
here exposes another person's words, not just yours.

**How:** Local by default, a token on every request, a scope for every app outside, a mode for every AI inside, sandboxes for
code, and nothing leaves unless a feature you turned on sends it. The full model is the [threat model](../threat-model.md).

```mermaid
flowchart LR
  subgraph OUT["Outside: untrusted"]
    WEB["Web pages"]
    CONTENT["Files, email, web"]
    REMOTE["Tunnel and Telegram"]
  end
  subgraph PC["Your computer"]
    GUARD["Request guard"]
    CORE["Fusion core"]
    BOX["Sandboxes and plugins"]
    DATA[("Archive and keychain")]
  end
  WEB -- "needs token and X-Fusion" --> GUARD
  REMOTE -- "OAuth, by scope" --> CORE
  CONTENT -- "parsed as data" --> CORE
  GUARD --> CORE
  CORE -- "folders you chose" --> BOX
  CORE --> DATA
```

*Everything from outside meets a check before it reaches the core; code Fusion did not write runs in a box.*

## What we protect, and from whom

| Asset | Examples |
|---|---|
| The archive | Recordings, transcripts, documents, email, pictures, video, and what is made from them: catalogue, graph, embeddings, faces, voiceprints, datasets, trained adapters |
| Secrets | AI provider keys, Telegram and Hugging Face tokens, IMAP passwords, cloud training keys, the backup key, the mesh CA key, the API token ([secrets](secrets-and-keys.md)) |
| The computer | Models, workflows, plugins and programs Fusion runs should get no more of the machine than they need ([sandbox](sandbox.md)) |
| The promise | Nothing leaves unless a feature you turned on sends it ([network](../network.md), [privacy](../../PRIVACY.md)) |

The adversaries are a web page in your browser, someone on your network, the author of content Fusion reads, a
plugin or workflow you install, a cloud service you chose, the supply chain, and someone who reaches a remote door
(the tunnel, a webhook, the bot). Someone with your unlocked computer is out of scope. Detail:
[adversaries](threat-model/adversaries.md).

## Top threats, controls and evidence

STRIDE: **S**poofing, **T**ampering, **R**epudiation, **I**nformation disclosure, **D**enial of service,
**E**levation of privilege. Paths are under `rust/` unless they start with another folder.

<details markdown="1">
<summary>Threats 1 to 5: the browser, the network, the tunnel, webhooks, Telegram (2 minutes)</summary>

| # | STRIDE | Threat | Control (code) | Checked by |
|---|---|---|---|---|
| 1 | S, E | A web page calls the API (CSRF), or a DNS name pointed at `127.0.0.1` reaches it (rebinding) | Bound to `127.0.0.1`; the `Host` must be `127.0.0.1`, `localhost` or `::1` while bound there; every method but GET and HEAD needs `X-Fusion: 1`, which a cross-site form can't send; the sign-in cookie is `HttpOnly; SameSite=Strict` (`app/src/guard.rs`, `app/src/ui.rs`, `server/src/server_api.rs`) | `guard::tests::hosts_tokens_and_headers_as_the_original_checks_them`, `the_new_names_are_taken_too`; `ui::tests::host_names_without_their_port`; `rust/tools/ui_parity.py` against the original app |
| 2 | S, I | Someone on the network, or a local program without the token, reads the archive | The token (`web.token`, 24 random bytes, owner-only file) on every request, compared in constant time; a wrong sign-in waits 500 ms (`app/src/guard.rs`, `cli/src/services.rs`, `server/src/server_api.rs`) | The guard unit tests above (a wrong cookie and a missing token are refused) |
| 3 | S, I | Someone on the internet uses the MCP tunnel | The MCP server's gate wants the MCP token or an OAuth access token for that address; OAuth 2.1 with PKCE S256, a scope to read and one to make datasets, the owner presses Allow; 1 hour access, 30 day refresh rotated with reuse detection; 10 wrong typed tokens in 10 minutes stop the form (`mcp/src/server.rs`, `mcp/src/oauth.rs`) | `mcp/tests/mcp_http.rs::the_gate_wants_the_token_and_a_known_host`; `mcp/tests/oauth_http.rs::a_remote_client_connects_with_oauth`; `oauth::tests::private_addresses_are_not_fetched`; the official MCP SDK client in `rust/tools/mcp_oauth_client` |
| 3b | S, I, E | Someone on the internet opens the app through the tunnel | Closed unless the owner opened it with a way to sign in; then every path but the sign-in page needs a session: OAuth (PKCE, state, nonce, verified addresses the owner listed) or a password (Argon2id, 10 tries in 10 minutes from one place); sessions in a `__Host-` cookie, SHA-256 on disk, ended by any change; who may sign in, the tunnel and the MCP token can't be changed through the tunnel; answers marked so Cloudflare never caches them (`mcp/src/signin.rs`, `app/src/remote.rs`) | `mcp/tests/signin_http.rs`; `rust/tools/remote_app_e2e.py` |
| 4 | S, T | A forged webhook call starts or resumes a run | `POST /hooks/<id>` only, one path segment; its own token (`fh_` plus 256 random bits) as Bearer, `X-Fusion-Hook-Token` or a GitHub HMAC; unknown hook and wrong token give the same 401 (`steps/src/hooks.rs`, `app/src/guard.rs`) | `hooks::tests::tokens_are_taken_three_ways`, `tokens_are_new_each_time`; `guard::tests::hook_calls_bring_their_own_token` |
| 5 | S, E | A stranger messages your Telegram bot or presses its approval buttons | Long polling, no open port; one owner linked by an 8-character code valid 10 minutes; others get one short reply an hour and nothing else; only the owner's presses count (`telegram/src/lib.rs`, `telegram/src/chat.rs`) | `telegram/tests/telegram_bot.rs::pairing_links_the_first_private_chat_with_a_valid_code`, `an_expired_code_links_no_one`, `approvals_come_with_buttons_and_only_the_owner_answers`; `rust/tools/telegram_e2e.py` |

</details>

<details markdown="1">
<summary>Threats 6 to 10: plugins, Python, programs, prompt injection, spend (2 minutes)</summary>

| # | STRIDE | Threat | Control (code) | Checked by |
|---|---|---|---|---|
| 6 | E, I | A WebAssembly plugin reads your files or sends data out | wasmtime with WASI: `/work`, `/plugin` (read-only) and `/input` (read-only) only; no sockets; calls out only through the host to hosts in `permissions.network`, HTTPS only, no redirects followed; time, memory and cancel caps; secrets blanked out of what comes back (`plugins/src/wasm.rs`, `plugins/src/net.rs`) | `plugins/tests/plugins/run.rs::a_module_cant_leave_its_folders`, `time_memory_and_cancel_caps`, `secrets_go_in_the_job_and_are_blanked_out_of_what_comes_back`; `net.rs::a_module_calls_a_declared_host_and_is_refused_any_other` |
| 7 | E | A plugin's outside program, or an install, gets more than you agreed | Programs run only once you allow that plugin, with an emptied environment, in the system's sandbox on Linux and macOS; an install waits until you approve what it asks for, and again when an update asks for more; zips checked against the index's SHA-256 (`plugins/src/program.rs`, `plugins/src/confine.rs`, `plugins/src/install.rs`) | `run.rs::an_outside_program_runs_only_once_allowed`; `install.rs::installing_checks_asks_keeps_the_old_one_and_uninstalls`, `hooks_become_flows_that_are_off_until_turned_on` |
| 8 | E, I | Python code in a flow reads keys or the network | CPython for WASI in wasmtime: no sockets, no environment, no secrets; Fusion makes its calls, only to the sites the node names; code and sites run only once their SHA-256 is approved; the runtime is kept only if it matches its pins (`plugins/src/python.rs`) | `python.rs::python_cannot_read_fusions_config_or_keys`, `python_cannot_write_outside_its_work_folder`, `python_has_no_network`, `approvals_wait_until_the_owner_says`, `the_download_is_taken_only_when_it_matches_its_pins` |
| 9 | T, E, I | Hostile text steers Ask, the agent node or an MCP client into acting or leaking | Ask and the assistant act under the mode the owner picked, and keys, sign-in, budgets, approvals and the mode are out of reach in every one (`actions/src/lib.rs`); MCP apps read, or make datasets that wait for review; the chat's and agent's shell runs in a microVM with no network, seeing only folders you chose; Ask never reads secret-looking files or Fusion's home; consequential steps wait for an approval node (`ask/src/sandbox.rs`, `ask/src/folders.rs`, `mcp/src/tools.rs`, `steps/src/approve.rs`) | `folders::tests::searches_only_inside_and_never_secrets`, `reads_in_pages_and_refuses_the_way_out`; `rust/tools/ask_scope_e2e.py`; `actions/src/tests.rs::what_no_agent_may_call`, `what_each_mode_lets_run`; `rust/tools/actions_e2e.py`. **Gap:** a model can still be talked into a wrong answer or a wrong step the mode allows; answers cite sources and steps are logged |
| 10 | D | A runaway flow or chat spends money on a paid model | Every LLM call priced before it is sent and refused when a budget would be crossed; written to the ledger after (`spend/src/lib.rs`, guard in the LLM clients of `reads` and `ask`) | `spend/src/tests.rs::ledger_state_and_guard`, `item_budget_per_resource`, `scope_reaches_the_task` |

</details>

<details markdown="1">
<summary>Threats 11 to 18: nodes, mesh, secrets, downloads, dependencies, phones, stolen disks, rented machines (3 minutes)</summary>

| # | STRIDE | Threat | Control (code) | Checked by |
|---|---|---|---|---|
| 11 | S, I | A machine that isn't yours joins the node link or receives a sandbox | Noise XX with pinned keys: a key you didn't add is dropped after the handshake; sandboxes go only to nodes at mesh or private addresses; a node runs them only with *Run sandboxes for other Fusions* on (`nodes/src/peer.rs`, `nodes/src/nodes.rs`, `sandbox/src/route.rs`, `nodes/src/sandboxes.rs`) | `route::tests::mesh_first_then_private_never_public`; `sandboxes::tests::only_private_and_mesh_addresses_are_used`, `a_node_not_serving_others_only_shows_its_list`, `a_node_stops_by_name_only_what_was_started_for_it` |
| 12 | S, E | A revoked or foreign device stays on the mesh | Fusion is the Nebula CA; revoked certificates go on the blocklist; a node on one hub's mesh refuses another hub's CA; only the hub a node joined through renews or removes it (`mesh/src`, `nodes/src/meshlink.rs`) | `mesh/tests/tunnel.rs::a_revoked_device_is_refused`, `real_nebula_reaches_fusion_through_the_tunnel`; `mesh/tests/members.rs::a_revoked_node_cannot_rejoin`; `meshlink::tests::only_the_hub_renews_or_removes_a_node_and_joining_by_hand_holds` |
| 13 | I | Another program or a synced folder reads Fusion's secrets | Secrets files move into the OS store (Keychain, Credential Manager, Secret Service) when it answers; else they stay owner-only (0600) files (`config/src/vault.rs`) | `vault::tests::enable_moves_files_in_and_disable_puts_them_back`, `a_home_without_the_marker_stays_on_files`, `startup_follows_the_setting`; `plugins/tests/plugins/secrets.rs` |
| 14 | T | A tampered model, ffmpeg or runtime download | Pinned versions, checked by SHA-256 (and size) before use; container images pinned by digest (`reads/src/fetch_ffmpeg.rs`, `plugins/src/python.rs`, ADR-032, ADR-040) | `fetch_ffmpeg::tests::a_matching_download_is_unpacked_and_used_and_a_wrong_one_is_refused`, `the_pinned_download_for_this_computer_checks_out` |
| 15 | T | A compromised dependency | `cargo audit` on every `Cargo.lock`, `npm audit`, gitleaks over the whole history, licence check, Dependabot (`scripts/scan.sh`, `.github/workflows/security.yml`) | The [scan report](scan.md), weekly and on every pull request |
| 16 | S, I, T | A stolen token, or the tunnel's operator, uses or reads a paired phone's calls | Calls and answers locked end to end with Noise, each taken once and within 5 minutes; a fixed list of calls, with switches for each device; Unpair ends it (`envelope/src/lib.rs`, `app/src/phones.rs`) | `envelope::tests::nothing_of_it_can_be_read_or_changed_on_the_way`, `a_call_is_taken_once_and_in_time`; `rust/tools/phone_e2e.py`. **Not verified:** a real device |
| 17 | I | Someone reads a stolen disk, a copied home folder or a cloud store | One key locks the databases, what Fusion makes, the default store and the vault, once turned on; backups always (`db`, `crypt`, `stores`) | `rust/tools/encryption_e2e.py`, `backup_e2e.py`; `stores/src/locked.rs::an_archive_is_locked_and_opened_again` |
| 18 | S, I, D | A rented or linked machine reads the archive, or goes on spending | A rented machine gets a sandbox's or a step's files only, needs a grant and a budget, and ends at its hour limit; a replaced computer is refused by its nodes (`nodes/src/rented.rs`, `nodes/src/turn.rs`, `scale`) | `rented::tests::a_rented_machine_may_only_say_hello_join_the_mesh_and_run_sandboxes`; `turn::tests::the_one_replaced_is_refused_for_good_and_learns_of_it`. **Not verified:** a real account |

</details>

## Residual risks

<details markdown="1">
<summary>What is still open in the alpha (1 minute)</summary>

| Residual risk | What would close it |
|---|---|
| The databases are readable on the disk until you lock them, and some files Fusion writes always are | [Lock the databases](../user/encryption.md); turn on disk encryption (FileVault, BitLocker, LUKS) |
| In *Allow everything*, an AI deletes and pays without asking | Keep *Autopilot*; set budgets |
| A plugin's outside program, once allowed, runs as you on Windows | A sandbox for programs there too; Linux and macOS have one (ADR-162) |
| A model can still be steered by hostile text into a wrong answer | Check the cited sources; keep approval nodes before actions |
| The macOS app is ad-hoc signed and not notarised, and the Windows installer isn't signed | Signing certificates (an Apple Developer account, one for Windows); until then check the published SHA-256 |
| Some advisories wait for upstream (the MCP tunnel's TLS and DNS crates, microsandbox's `age`) | Listed with reasons in the [scan report](scan.md) |
| Setting `web_host` to `0.0.0.0` turns the Host check off and opens the port to your network | Keep the default; use the mesh to reach Fusion from your devices |
| No fuzzing campaign over the document and image parsers; no external audit | Planned |
| VM isolation on real hardware is not checked for every tool, and remote sandboxes have not run on a second machine | See [what is not verified](threat-model/not-provided.md) |

</details>

## What we do not provide

Fusion does not protect you from someone using your unlocked computer, from a program already running as you, from
what a cloud service you chose does with what you sent it, or from a wrong answer a model gives. It has no user
accounts, no roles and no audit log of reads. The full list: [not provided](threat-model/not-provided.md).

## See also

- [Threat model](../threat-model.md): the overview, the trust boundary picture and every section.
- [Trust boundaries](trust-boundaries.md), [Sandbox](sandbox.md), [Secrets](secrets-and-keys.md).
- [Network activity](../network.md): every connection Fusion can make.
- [Privacy](../../PRIVACY.md), [Security scan](scan.md), [Website analytics](../analytics.md).
- How to report a problem: [SECURITY.md](../../SECURITY.md).
