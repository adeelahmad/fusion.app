# Vendored crates

- `whisper-rs/`: whisper-rs 0.16.0 (Unlicense) as published, plus `FullParams::set_greedy_best_of`
  (whisper_params.rs): with beam search, whisper-cli also sets greedy.best_of (5), which whisper.cpp uses when
  it falls back to a higher temperature; whisper-rs leaves it at -1, so its fallback samples one candidate
  instead of five. Drop this copy once upstream (codeberg.org/tazz4843/whisper-rs) has a setter.
  Also `new_from_reader_with_params` (whisper_ctx.rs): a model read a piece at a time from anything, for one that
  Fusion keeps locked (ADR-150): no readable copy, and not held in memory twice.
