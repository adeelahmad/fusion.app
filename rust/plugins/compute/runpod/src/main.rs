//! Fusion's RunPod compute plugin (ADR-041): a WebAssembly node in the group `compute/train`.
//!
//! - start: a network volume in the chosen data center, the job uploaded to it through RunPod's S3 API, a GPU
//!   pod that unpacks it, runs Fusion's command and writes `out.tar` back to the volume (then removes itself
//!   when its pod key may), answered `pending`;
//! - poll: the result downloaded once it's there, then the pod and the volume removed; a pod that ended
//!   without one, or ran past `max_hours`, is removed and the job fails;
//! - stop: the pod and the volume removed.

mod node;

fn main() {
    let job = fusion_compute_kit::job::read();
    fusion_compute_kit::job::write(&node::answer(&job));
}
