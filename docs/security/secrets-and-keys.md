# Secrets

**Fusion keeps its keys in your operating system's own secret store, except the one token local tools need to sign
in.**

**What:** Every secret Fusion holds, where it is kept, who can read it, and how to replace it.

**Where:** `rust/config/src/vault.rs` (ADR-042) moves secrets files into the Keychain on macOS, Credential Manager
on Windows, or the Secret Service (GNOME Keyring, KWallet) on Linux. Items are under the service `Fusion`, account
`<home>/<file>`. `<home>/secret-store.json` lists which files are there and holds no secret.

**Why:** Files in the home folder can be read by any program you run, a backup tool or a synced folder. The OS store
keeps them out of plain sight and, on macOS, asks before another program reads them.

**How:** `fusion serve` moves the usual home's secrets into the store as it starts, if the store answers a
write-read-delete probe. If it doesn't (a Linux server with no Secret Service, say), the secrets stay in files only
you can read (0600) and the log says why.

```mermaid
flowchart LR
  FILE["Secrets file in home"] -- "serve starts" --> PROBE{"Store answers?"}
  PROBE -- "yes" --> STORE[("OS secret store")]
  PROBE -- "no" --> KEEP["Owner-only file"]
  STORE -- "fusion secrets file" --> KEEP
  KEEP -- "fusion secrets os" --> STORE
```

*A file leaves the disk only after the store gave the same bytes back; moving back restores the files byte for byte.*

!!! video "Video coming: Move secrets into the Keychain and back (45 s)"
    Shows: Settings › Secrets, *Move them to the Keychain*, the items under "Fusion" in Keychain Access, then
    *Keep them in files*.

## What secrets exist

| Secret | Kept in (vault file) | Made by | Status |
|---|---|---|---|
| AI provider key | `secrets.yml` (`ai_api_key`), or the environment (`PYTTS_AI_API_KEY`, or the provider's own such as `OPENAI_API_KEY`) | You, in Settings › AI | ✅ |
| MCP server token | `secrets.yml` (`mcp_token`) | Fusion, when the MCP server is first set up | ✅ |
| Cloudflare API token and named tunnel token | `secrets.yml` (`cloudflare_api_token`, `cloudflare_tunnel_token`) | You (API token); Cloudflare (tunnel token) | ✅ |
| The password for opening Fusion from anywhere (its Argon2id hash) and the sign-in provider's client secret | `secrets.yml` (`remote_app_password_hash`, `remote_app_client_secret`) | You | ✅ |
| Telegram bot token | `secrets.yml` (`telegram_bot_token`) | You, from @BotFather; checked with Telegram before it is saved | ✅ |
| Mattermost session or access token, and the bot's token | `secrets.yml` (`mattermost_<id>_token`, `mattermost_<id>_bot_token`) | You, by signing in or pasting it; checked with the server before it is saved. The password itself isn't kept | ✅ |
| Hugging Face token | `secrets.yml` (`hf_token`), `tune/hub.json` | You | ✅ |
| Label Studio token | `tune/label-studio.json` | Fusion or you | ✅ |
| Ask's keys (for example a Brave Search key) | `ask-secrets.json` | You | ✅ |
| Email passwords, and the refresh token of a Google or Microsoft sign-in | `mail-secrets.json` | You | ✅ |
| The key phone notices are signed with (P-256, ADR-199) | `push-key.json` | Fusion, the first time it's needed | ✅ |
| Webhook tokens (`fh_` plus 256 random bits) | `hook-secrets.json` | Fusion, per hook | ✅ |
| Plugins' secret settings (RunPod's and AWS's keys), and the marketplace's GitHub token | `plugin-secrets.json` | You, in Automate › Plugins and Marketplace | ✅ |
| The passphrase your devices' shared folder is sealed with | `sync-secret.json` | You, at least 12 characters | ✅ |
| What locks work this machine keeps for your other machines | `node-task-key.json` | Fusion | ✅ |
| Functions' invoke keys (`FKIA…` and a secret) | `functions/.keys.json`, an owner-only file, not in the store | Fusion, when you add one | ✅ |
| The podcast address's key (256 random bits) | `podcast.json`, not in the store | Fusion, when you turn the podcast on | ✅ |
| Plugins' tokens (`fpl_`) | Only their SHA-256 hashes, in `plugin-tokens.json` | Fusion, or you by hand | ✅ |
| Storage remotes' passwords | `storage-keys.json`; rclone's own config encrypted with `rclone-pass` (24 random bytes, Fusion's) when the home uses the store. `rclone-pass-before` is the one it replaced, when 0.1.0 to 0.5.0 made that one | You | ✅ |
| Backup key, and from it the key of the [locked databases](../user/encryption.md) | `backup-key.json`, locked by your passphrase (scrypt) and a recovery key; the same locked copy in `databases-locked.json` once the databases are locked | Fusion | ✅ |
| Datasets' install key (pseudonyms) | `datasets.key`, 32 random bytes | Fusion, the first time a dataset is masked | ✅ |
| Node identity (Noise static key) | `node.key` | Fusion | ✅ |
| Mesh CA key and this machine's mesh key | `mesh-ca.key`, `mesh-host.key` | Fusion, when the mesh is first used | ✅ |
| API token | `web.token`, an owner-only file, **never in the store** | Fusion, 24 random bytes | ✅ |
| MCP OAuth tokens | Only their SHA-256 hashes, in `mcp-oauth.json` (owner-only); the tokens themselves are held by the app you allowed | Fusion | ✅ |
| The keys phones lock their calls for (Curve25519, ML-KEM-768) | `phones.key`; the first's public half and the second's hash are in the pairing code | Fusion, when a device is first paired | ✅ |
| iPhone and iPad tokens (`fph_` plus 256 random bits) | Only their SHA-256 hashes, in `phones.json` (owner-only); each device keeps its own in its keychain (readable once the device was unlocked since it started, on that device only), and sends it only inside of locked calls (one that hasn't Fusion's key yet sends it in a header, and hands it to iOS's player as a cookie for that one address) | Fusion, per device paired | ✅ |

Kept owner-only, not in the store: `push.json` (each device told of notices: the address its maker gave, and what locks
a notice for it). Not secrets, but kept owner-only: `telegram.json` (the linked owner, a pairing code while there is one),
`mattermost.json` (each server's owner, who else is answered, the channels read, a pairing code while there is one) and
`secret-store.json` (which files are in the store).

## Who can read them

| Who | Can read | Why |
|---|---|---|
| Fusion, running as you | All of them | It needs them to call the services |
| Another program running as you | `web.token`, `mcp-oauth.json` hashes; on macOS, store items only after a prompt ("Always Allow"); on Linux and Windows, store items while your session is unlocked | The OS treats it as you; out of scope ([adversaries](threat-model/adversaries.md)) |
| A plugin | Only its own secret settings, given in its job; any secret value it says back is blanked out | `rust/plugins` |
| Python code, a sandbox VM | None: no secrets in a Python job; Fusion's home is not mounted in a VM | `rust/plugins/src/python.rs`, `rust/ask/src/sandbox.rs` |
| Ask's file tools | None: secret-looking files and Fusion's home are never read | `rust/ask/src/folders.rs` |
| The web app | Whether a secret is set, never its value (password fields are never shown back) | Settings pages |
| A backup | `secrets.yml` and `ask-secrets.json`, inside the encrypted backup | ADR-042 |
| Logs and tests | None: logs and tests never carry real tokens | Project rules; gitleaks scan |

## Where they are: commands

```sh
fusion secrets          # where the secrets are now
fusion secrets os       # move them into the OS secret store
fusion secrets file     # move them back to owner-only files
```

The same choice is under **Settings › Secrets**, and as `PUT /api/settings/secret-store` with `{"store": "os"}` or
`{"store": "file"}`. `FUSION_SECRET_STORE=os|file` decides it when `serve` starts. A home given by `FUSION_HOME`
(a test's or a fixture's) stays where it is unless you ask.

## How to rotate

| Secret | How | Status |
|---|---|---|
| API token (`web.token`) | Start Fusion with `--new-token` (`fusion serve --new-token` or `fusion api --new-token`); every browser is signed out | ✅ |
| AI provider key, Hugging Face token, Ask's keys, plugin keys | Make a new key at the provider, paste it in Settings, then revoke the old one there | ✅ |
| MCP token | Make a new one on the MCP settings page (`POST /api/mcp/token`); clients using the old one stop working | ✅ |
| An app connected by OAuth | Disconnect it in Settings › MCP and remote access (`POST /api/mcp/oauth/disconnect`); a refresh token used twice disconnects it by itself | ✅ |
| Webhook token | A new one from the Webhooks tab (`POST /api/hooks/{id}/token`); the old one stops working | ✅ |
| Telegram bot token | Revoke it in @BotFather and save the new one; a different bot's token forgets the linked owner | ✅ |
| Mattermost session or tokens | End the session or delete the token in Mattermost (Profile › Security, or Bot Accounts), then sign in again or paste the new one | ✅ |
| Email password | Change it at your provider, then in the account's settings | ✅ |
| A mesh device | Revoke it in Settings › Mesh; every certificate it had goes on the blocklist | ✅ |
| Mesh CA key | Only by throwing the mesh away (`POST /api/mesh/reset`, while the mesh is off) and enrolling every device again | ⚙️ no rotation in place |
| Node key (`node.key`) | No command found; see [open questions](threat-model/open-questions.md) | 💡 |
| Datasets' install key | Don't: a new key changes every dataset's pseudonyms (ADR-030, a one-way door) | by design |
| Backup key | Locked by your passphrase and recovery key; keep the recovery key somewhere safe | ✅ |

## Removing everything

Quit Fusion, delete its home folder, then remove its items in the OS store: they are named Fusion or pytts
([privacy](../../PRIVACY.md)).

## See also

- [Trust boundaries](trust-boundaries.md), boundary 2
- [Threat model](../threat-model.md), [Security summary](index.md)
- [Network activity](../network.md): secrets are only sent to the service they belong to
