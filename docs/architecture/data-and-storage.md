# Data and storage

**Everything Fusion knows lives in one home folder on your disk: a SQLite catalogue, an engine database, a folder of derived files and some small settings files, with every person pointing to one record.**

**What.** Where each kind of data is kept, the catalogue tables that matter, how results and their files are stored, how backups and the storage limit work, and how the schema changes.

**Where.** The home folder. `FUSION_HOME` sets it; otherwise `~/.config/fusion`, or `~/.config/pytts` when an install from before the rename has one there (nothing is moved). The rule is in `rust/config/src/brand.rs`.

**Why.** Files on disk, no extra database server. You can back up, move or inspect the home with ordinary tools, and a broken step never touches your original recordings.

**How.** Your own files stay where they are; the catalogue only points at them. Steps write their results as rows (facts, derivatives, text) and files under `derived/`, keyed by a memo key so the same work is never done twice. People are rows in `voices`, and every voiceprint, face, email address and graph entity that belongs to someone points at that row.

```mermaid
flowchart LR
  subgraph YOURS["Your files (left in place)"]
    F[Recordings, pictures, documents]
  end
  subgraph HOME["Fusion home folder"]
    CAT[("pytts.db catalogue")]
    FDB[("flows.db engine state")]
    DER["derived/ files"]
    SET["settings and secrets"]
    MOD["models/"]
  end
  subgraph AWAY["Elsewhere (optional)"]
    DS["Default store (rclone)"]
    BK["Encrypted backups"]
  end
  F -->|path and digest| CAT
  FDB -->|commits| CAT
  CAT --> DER
  CAT -->|copies, snapshots| DS
  DER -->|offload when full| DS
  CAT --> BK
  SET --> BK
```

*The catalogue points at your files; results go to the catalogue and `derived/`; copies, offloads and backups go elsewhere only if you set them up.*

## What is in the home folder

| Path in the home | What it holds | Code | Backed up |
|---|---|---|---|
| `pytts.db` | The catalogue (SQLite). The name is kept from before the rename | `rust/config/src/settings.rs`, `rust/catalogue` | ✅ |
| `flows.db` | The flow engine's runs, items, events, traces; a lock file beside it keeps a second runner off | `rust/flow/src/db.rs` | ✅ |
| `derived/<memo[0:2]>/<memo>/<name>` | Files steps made: keyframes, crops, thumbnails, restored audio | `rust/resources/src/derived.rs` | no (rebuildable) |
| `flows/<id>.json` and their history | Flows you made or cloned | `rust/steps/src/files.rs` | ✅ |
| `ask.db`, `ask.json` | Ask's runs and checkpoints; its settings | `rust/ask/src/store.rs` | ✅ |
| `lancedb/vectors.db` | Collection indexes for search by meaning (SQLite, despite the folder name) | `rust/reads/src/rag.rs` | ✅ |
| `<catalogue>.dbpedia.db` | The DBpedia answer cache and the chosen node | `rust/reads/src/dbpedia.rs` | not listed |
| `config.yml`, `flows.json`, `plugins.json`, `mcp.json`, `telegram.json`, `mattermost.json`, `prompts/` | Settings. On macOS and Windows the `config.yml` values can live in the plist or registry instead | `rust/config/src/prefs.rs`, `rust/native-prefs` | ✅ |
| `web.token` | The API's access token | `rust/app/src/guard.rs` | no |
| Secrets files (`secrets.yml`, `ask-secrets.json`, `mail-secrets.json`, `mesh-ca.key` and others) | Keys and passwords; moved into the Keychain, Credential Manager or Secret Service when that's on | `rust/config/src/vault.rs` (`FILES`) | ✅ (the backup is encrypted) |
| `mesh.json`, `faces.json`, `approvals.json`, `mail.json`, `mail-important.json`, `storage.json`, `sandboxes.json` | Small settings and records, one file each | the crate that owns each | ✅ |
| `push.json` | The phones and browsers told of notices | `rust/push/src/devices.rs` | ✅ (put back only on the same computer, or one with no Fusion yet) |
| `models/`, `whisper.cpp/`, `python/` | Downloaded models and runtimes, pinned by checksum, shared by every namespace | `rust/ml/src/models.rs` | no |
| `capture/screen` | Screen recordings, when screen capture is on | `rust/server/src/capture.rs` | with the recordings |
| `logs/` | Logs, one per watcher run in `logs/runs/` | `rust/reads/src/logs.rs` | no |
| `spaces/<id>/` | Each extra namespace, a full home of its own (ADR-076) | `rust/config/src/namespaces.rs` | per namespace |

*Backed up* means the file goes into a backup. Everything in the home does, but for what can be made or downloaded again: `made_again` in `rust/stores/src/repository.rs` lists that. Recordings are a part of the backup you turn on or off. Never read or print the secrets files; the table only names them. How backups work: ADR-164 in `rust/DECISIONS.md` and [the guide](../user/backups.md).

## The records that matter

```mermaid
erDiagram
  VOICES ||--o{ SPEAKERS : "named speaker"
  VOICES ||--o{ VOICE_PRINTS : "voice"
  VOICES ||--o{ FACE_PRINTS : "face"
  VOICES ||--o{ MAIL_ADDRESSES : "address"
  VOICES ||--o{ TAGGED_PEOPLE : "tagged"
  VOICES ||--o{ KG_ENTITIES : "is"
  MEDIA ||--o{ SEGMENTS : "lines"
  MEDIA ||--o{ SPEAKERS : "speakers"
  MEDIA ||--o| RESOURCES : "linked"
  RESOURCES ||--o{ RESOURCES : "parent of"
  RESOURCES ||--o{ RESOURCE_FACTS : "facts"
  RESOURCES ||--o{ DERIVATIVES : "derivatives"
  RESOURCES ||--o{ RESOURCE_TEXT : "text"
  RESOURCES ||--o{ FACE_PRINTS : "faces in"
  KG_ENTITIES ||--o{ KG_RELATIONS : "links"
  MEDIA ||--o{ KG_EVIDENCE : "evidence"
  VOICES {
    int id PK
    text name
    blob centroid
  }
  MEDIA {
    int id PK
    text path
    text content_key
  }
  RESOURCES {
    int id PK
    text uid
    text kind
    int media_id FK
    int parent_id FK
  }
  FACE_PRINTS {
    int id PK
    int resource_id FK
    int voice_id FK
  }
```

*A person is one `voices` row; speakers, voiceprints, faces, email addresses, tagged names and graph entities all point to it.*

| Table | What a row is | Defined in | Status |
|---|---|---|---|
| `voices` | A person, named or "Unknown N" | `rust/catalogue/src/schema.rs` | ✅ |
| `media`, `results`, `segments`, `speakers`, `turns`, `windows` | A recording, how its transcription went, its lines, speakers and their voiceprint windows | `rust/catalogue/src/schema.rs` | ✅ |
| `kg_entities`, `kg_relations`, `kg_evidence` | The knowledge graph's people, places and things, their links, and the lines that show them | `rust/catalogue/src/schema.rs` | ✅ |
| `resources` | Any file or part Fusion took in or made: audio, video, image, document, email, archive | `rust/resources/src/schema.rs` | ✅ |
| `resource_facts` | Facts per source and producer, best source first (user, embedded, sidecar, file system, derived, model) | `rust/resources/src/schema.rs` | ✅ |
| `derivatives` | Things a step made from a resource: keyframes, OCR, captions, faces, crops | `rust/resources/src/schema.rs` | ✅ |
| `resource_text`, `resource_fts` | Text found in resources, and its full-text index | `rust/resources/src/schema.rs` | ✅ |
| `flow_memo` | A step's outputs, under its memo key | `rust/resources/src/schema.rs` | ✅ |
| `flow_commits` | The engine's commit ledger (kept 30 days): what each item wrote, for exactly-once commits | `rust/resources/src/schema.rs` | ✅ |
| `generations` | Where a made thing came from: step, model, prompt, seed, consent | `rust/resources/src/schema.rs` | ✅ |
| `face_prints`, `face_rejects`, `tagged_people` | Face prints and who they are; "not this person"; names written in picture metadata | `rust/steps/src/faces.rs` | ✅ |
| `voice_prints` | Voiceprints from the voice nodes | `rust/steps/src/voices.rs` | ✅ |
| `mail_addresses`, `mail_people` | Email addresses and who they belong to | `rust/mail/src/people.rs` | ⚙️ built, not yet used for real |

<details markdown="1">
<summary>Resources, derivatives, the memo store and commits (2 minutes)</summary>

- **Resources.** Every file is a row in `resources` with a kind, an origin (`found`, `part`, `imported`, `made`) and a parent for parts (a mailbox's message, an email's attachment, a document's page). A recording keeps its `media` row and gets a linked resource when something needs one; the view `resources_all` lists both. Ids are never reused. Code: `rust/resources/src/model.rs`.
- **Facts.** One row per source and producer, not per key, so a photo has a few rows rather than dozens. The canonical columns on `resources` (title, date, place, size) take the best source.
- **Derivatives.** A derivative has a kind, a key (`t=000123.456`, `page=3`), the producer (`video.keyframes@2`), times or a page or a box, and either inline data or a file under `derived/`.
- **The memo store.** A step's result is kept under `sha256(step | version | canonical params | input digests | shard)`. The input digests start from the file's own SHA-256 or content key, so the same bytes with the same params never run twice, even under another path. Code: `rust/flow/src/memo.rs` (the one recipe) and `rust/resources/src/memo.rs`.
- **Commits.** The engine writes a batch of outputs and the memo row in one catalogue transaction, with a `flow_commits` row per item. If the app stops between that transaction and flows.db's update, the engine finds the item in the ledger at start and doesn't run it again (ADR-035). Code: `rust/resources/src/engine.rs`.

</details>

<details markdown="1">
<summary>Backups, the default store and the storage limit (1 minute)</summary>

| What | What it does | Code | Status |
|---|---|---|---|
| Default store | Every transcribed recording and its transcripts, and every picture, video, sound and document of its own, copied to one rclone remote, so other machines can play them | `rust/stores/src/copies.rs` | ✅ |
| Metadata in the archive | Each copy carries Fusion's ids, lineage, tags, people, homes, collections and the original's SHA-256 as XMP inside it (JPEG, PNG, MP4/MOV/M4A, WAV, MP3, PDF) or beside it (`<copy>.xmp`); originals only read; `archive_copies` keeps the checksums (ADR-120) | `rust/xmp`, `rust/stores/src/archive.rs` | ✅ |
| Snapshots | The catalogue and its indexes, cut in 1 MiB chunks stored once by SHA-256, plus a manifest per snapshot. With a passphrase set, sealed with AES-256-GCM under names only the key makes, in `locked/<key id>/` (ADR-150) | `rust/stores/src/offsite.rs` | ✅ |
| Encrypted backups | The catalogue, settings, transcript files and the recordings (each part on or off) to an rclone remote or a local folder, on a schedule, checked now and then | `rust/stores/src/backup.rs` | ✅ |
| Storage limit | `local_gb` in `storage.json`. Mirrors and caches are dropped first; derived files and big dataset or training files are copied to the default store and dropped here (a `.<name>.remote` file says where), then fetched back when read | `rust/reads/src/budget.rs` | ✅ |
| Memory limit | One budget for models, flow items, plugins and VMs | `rust/memory` | ✅ |

When the storage limit can't make room, new work stops with a plain message: a run takes no more files, the watcher leaves recordings for later, a step that writes files fails.

</details>

<details markdown="1">
<summary>How the schema changes: forward only (1 minute)</summary>

- **The catalogue's own schema** is made when the catalogue opens (`rust/catalogue/src/schema.rs`).
- **Extensions** (`fusion_resources`, `fusion_faces`, `fusion_voices`, `fusion_mail` and others) are made the first time something writes, never just by opening. Each is a list of numbered, forward-only steps with its version in `meta(<key>)`, bumped after each step. A step may only create tables, indexes, triggers on its own tables, or views. It never drops or renames a table or column. A catalogue at a higher version than the binary knows is left alone. Code: `rust/catalogue/src/extend.rs`.
- **flows.db** follows the same pattern with its own `meta('schema')`.
- **Data changes** run as resumable background jobs, not schema steps. Where an old row is reclassified on open (failed files that are really invalid source files, ADR-104), the catalogue is read first and written only when something needs changing.
- **Tests** for migrations run on a copy of a fixture (`rust/fixture`), never on a real home.

</details>

## See also

- [Architecture overview](../architecture.md)
- [One recording, start to finish](one-recording.md)
- [Resources](../concepts/resources.md) and [People](../concepts/people.md)
- [Several machines](multi-machine.md)
