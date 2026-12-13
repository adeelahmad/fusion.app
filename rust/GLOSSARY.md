# Glossary

The original's words, what they mean, and their names in Rust. Every unit uses these names.

| Term | Meaning | Rust |
| --- | --- | --- |
| catalogue | The SQLite database of everything pytts knows (`pytts.db` in PYTTS_HOME) | `store::Store` |
| recording (file, media) | One audio or video file in the catalogue; `media` row, id in paths as `{id}` | `Media` |
| line (segment) | One transcript line of a recording, by index `idx` | `Segment` |
| turn | A stretch of one speaker in a recording | `Turn` |
| speaker | A speaker label within one recording (S1, S2), maybe named | `Speaker` |
| voice (person) | A named person across recordings, matched by voiceprints | `Voice` |
| voiceprint | A CAM++ embedding (192 floats) of a speaker or voice | `Voiceprint` |
| run | One transcription batch: files, timings, outcomes | `Run` |
| job | A background action of the API, with events and retries | `Job` |
| collection (channel) | A named set of recordings, by hand or by rule; shown as `#name` | `Collection` |
| rule | A collection's query text (`said contains budget`) | `Rule` |
| field | A user-defined field on a recording, collection, person, entity or link | `FieldDef`, `FieldValue` |
| target | A thing fields and pages attach to: m12, c3, v5, e7, r9 | `Target` |
| note, highlight, chapter | A recording's notes, marked passages and chapters | `Note`, `Highlight`, `Chapter` |
| version, change batch | A saved state of a transcript; a set of edits that can be undone | `Version`, `Batch` |
| page, page blob | A BlockSuite notes page and its attachments | `Page`, `PageBlob` |
| graph: entity, relation, evidence | The knowledge graph's names, their links, and the lines that show them | `Entity`, `Relation`, `Evidence` |
| graph node id | `e<entity id>` or `v<voice id>` on the map | `NodeId` |
| group | A Leiden community of the graph | `Group` |
| node | Another machine running pytts, synced over Noise | `Node` |
| watched folder | A folder (local or rclone `remote:path`) pytts watches for recordings | `WatchedFolder` |
| remote | An rclone remote | `Remote` |
| archive store | Where copies of recordings and outputs are kept on a remote | `ArchiveStore` |
| token | The API's secret (`web.token`), as Bearer or the `pytts_token` cookie | `Token` |
| the guard | The API's middleware: Host, X-Pytts, token | `guard` |
| Ask run | One question on the Ask page: its steps, events and checkpoint, `/api/ask/runs/{id}`; not a transcription run | `fusion_ask::store::RunRow` |
| checkpoint | An Ask run's state after its last finished step: Stop keeps it, Continue and Retry go on from it | `fusion_ask::research::State` |
| endpoint (Ask) | A model server Ask can call: the AI settings' own ("main") and those Ask's settings add | `fusion_ask::llm::Endpoint` |
| web backend | Where Ask searches the web: SearXNG, Brave, the model's own search, DuckDuckGo, in the order set | `fusion_ask::web::Searcher` |
| allowlisted folder | A folder on this machine Ask may search and read, never write | `fusion_ask::folders::Folders` |
