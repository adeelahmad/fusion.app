//! fusion-flow against fake steps (plan §13, P3): the flow format and its validation (types, cycles),
//! routing, backoff on a fake clock, blocked re-arm, crash poison, memo hits, cancel under a second,
//! pause (finish and now), shards resuming, coalesced events, cursors, review gates; servers that aren't
//! answering, tried one item at a time (down). The 100k-item run is tests/scale.rs.

mod common;
mod control;
mod down;
mod engine;
mod experiments;
mod format;
mod meters;
mod pending;
mod roles;
