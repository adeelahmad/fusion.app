//! What Fusion's compute plugins share (ADR-041). A compute plugin has a node in the group `compute/train`:
//! Fusion hands it a job folder packed as one tar (`params.bundle`, in its work folder) and the command that
//! trains it (`params.command`, run in the unpacked folder with `FUSION_RESULT` and `FUSION_MAX_SECONDS` set);
//! the node starts it on another computer and answers `pending` until the result (a tar, or a tar.gz holding
//! one) is saved in its work folder as `outputs.result`. `params.action` is `start`, `poll` (with the last
//! checkpoint) or `stop`.
//!
//! - [`aws`]: AWS's protocols (JSON, REST-JSON, Query, S3's REST-XML), its errors sorted into Fusion's
//!   classes, a small XML reader and STS (who the keys are, a role assumed).
//! - [`job`]: the job on stdin, the reply on stdout.
//! - [`net`]: calls out through the host's `fusion.http` (a stand-in when built for tests on this computer).
//! - [`sigv4`]: AWS Signature Version 4, for S3 and S3-compatible stores and for AWS's JSON APIs.
//! - [`upload`]: the job put into an S3 store, as a multipart upload when it's over 5 GB.
//!
//! Costs (ADR-041, 2026-12-05): `params.action: quote` answers `outputs: {usd_per_hour, max_hours, estimated,
//! what}` before a run, so Fusion can check the owner's AI budgets; every `pending` checkpoint carries
//! `started` (seconds since 1970) and `usd_per_hour`, and a finished run may give `facts.usd` (what the provider
//! billed), so Fusion writes what the run cost to its AI spend ledger.

pub mod aws;
pub mod job;
pub mod net;
pub mod sigv4;
pub mod upload;
