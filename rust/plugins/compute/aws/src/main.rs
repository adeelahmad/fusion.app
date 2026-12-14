//! Fusion's AWS compute plugin (ADR-041): a WebAssembly node in the group `compute/train`.
//!
//! - start: the job uploaded to the owner's S3 bucket, and a SageMaker training job that unpacks it, runs
//!   Fusion's command on one GPU instance and keeps `out.tar` as its model (SageMaker stops the instance when
//!   the command ends, or at `max_hours`), answered `pending`;
//! - poll: the job's status; once it completed, its model.tar.gz downloaded, then the job's files deleted
//!   from the bucket;
//! - stop: the training job stopped, its upload deleted.

//!
//! The same module answers the plugin's service nodes (`plugin.aws.s3_get`, `lambda_invoke`...; nodes.rs), by
//! the job's `kind`.

mod node;
mod nodes;

fn main() {
    let job = fusion_compute_kit::job::read();
    let reply = if nodes::IDS.contains(&nodes::id(&job)) {
        nodes::answer(&job)
    } else {
        node::answer(&job)
    };
    fusion_compute_kit::job::write(&reply);
}
