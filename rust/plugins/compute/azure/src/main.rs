//! Fusion's Azure compute plugin (ADR-041): a WebAssembly node in the group `compute/train`.
//!
//! - start: tokens for Azure's management API and its storage (a service principal's client credentials), the
//!   workspace's datastore looked up (its storage account and container), the job uploaded there as a block blob,
//!   an environment made from the Docker image, and a command job started that unpacks it, runs Fusion's command
//!   and writes `out.tar` to its output folder in the same datastore; answered `pending`;
//! - poll: the job's status; once it's Completed the result downloaded and both blobs deleted; a job that failed
//!   or was canceled fails, its blob deleted; Azure ML ends it after `max_hours` (the job's timeout);
//! - stop: the job canceled and its blobs deleted.

mod node;

fn main() {
    let job = fusion_compute_kit::job::read();
    fusion_compute_kit::job::write(&node::answer(&job));
}
