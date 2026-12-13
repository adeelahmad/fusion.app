//! Fusion's AWS compute plugin (ADR-041): a WebAssembly node in the group `compute/train`.
//!
//! - start: the job uploaded to the owner's S3 bucket, and a SageMaker training job that unpacks it, runs
//!   Fusion's command on one GPU instance and keeps `out.tar` as its model (SageMaker stops the instance when
//!   the command ends, or at `max_hours`), answered `pending`;
//! - poll: the job's status; once it completed, its model.tar.gz downloaded, then the job's files deleted
//!   from the bucket;
//! - stop: the training job stopped, its upload deleted.

mod node;

fn main() {
    let job = fusion_compute_kit::job::read();
    fusion_compute_kit::job::write(&node::answer(&job));
}
