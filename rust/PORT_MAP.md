# Port map: pytts

3 of 7 units have a Rust port; no original changed since it was recorded.

## Ports

| Unit | Crate | In Rust | Kept in the original | Cases | Last diff | Original |
| --- | --- | --- | --- | ---: | ---: | --- |
| `rust/tools/ports_probe.py` | `rust/ports` | `constants`, `role`, `free`, `occupy`, `release`, `spawn`, `holder`, `claim`, `stop_child`, `stop_missing`, `in_use_os`, `in_use_other`, `eaddrinuse` | `PortsExit` | 1707 | 1707/1707 | unchanged |
| `rust/tools/settings_probe.py` | `rust/settings` | `load`, `load_with_env`, `coerce`, `finalize`, `as_dict`, `resolve_path`, `built_whisper`, `find_whisper`, `detect_device`, `read_secrets`, `write_secret`, `set_config_values`, `default_of`, `describe`, `raw_values`, `raw_values_with_env`, `check`, `editable`, `read_config` | `SettingsExit` | 1211 | 1211/1211 | unchanged |
| `rust/tools/store_probe.py` | `rust/store` | `reset`, `close`, `schema`, `columns`, `one`, `rows`, `side_one`, `begin_run`, `end_run`, `add_vitals`, `done`, `voices_only`, `known_voices_in`, `named_voice_vectors`, `voice_vectors`, `voices_of`, `same_audio`, `same_sound`, `reuse_transcription`, `set_audio_key`, `media_id`, `upsert_media`, `save_result`, `save_segments`, `set_outputs`, `save_translation`, `has_voice`, `save_voice`, `media`, `media_many`, `set_voice_model`, `set_speakers`, `segments`, `turns`, `search`, `stats`, `timings`, `speakers`, `voices`, `speaker_by_id`, `unname_speakers`, `rename_voice`, `merges`, `unmerge`, `delete_voice`, `centroids`, `windows`, `speaker`, `voice`, `name_speakers`, `group_speakers`, `fts_query`, `media_date`, `is_busy`, `blob_of`, `vec_of`, `damage`, `is_corrupt`, `risky_place`, `check`, `check_at`, `rebuild_indexes`, `side_dbs`, `check_side`, `heal`, `explain`, `salvage`, `files`, `sql`, `sql_tables`, `upkeep_scene` | - | 11658 | 11648/11658 | unchanged |

## Not ported yet

In the order `analyze` suggests.

| Unit | Status | Lines | Exports | Readiness |
| --- | --- | ---: | ---: | ---: |
| `pytts/webapp/` | ready | 164 | 4 | 71 |
| `transcribe_batch.py` | ready | 7 | 0 | 100 |
| `pytts/` | blocked | 29665 | 0 | 0 |
| `pytts/web/` | blocked | 4469 | 0 | 0 |

2 of these units have no port on purpose (2 blocked, 0 kept in the original), so 2 units are left to port:

- `pytts/`: blocked, Uses dynamic code (eval, new Function or computed imports)
- `pytts/web/`: blocked, Uses dynamic code (eval, new Function or computed imports)

Regenerate with `rust-anything map --write`. Commit this file: when the original changes upstream, the next map marks every port whose recording it outdated.
