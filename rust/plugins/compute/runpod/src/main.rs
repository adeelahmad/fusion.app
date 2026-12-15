//! Fusion's RunPod compute plugin (ADR-041): a WebAssembly node in the group `compute/train`.
//!
//! - start, with only the API key (proxy mode, `node/proxy.rs`): a GPU pod running Fusion's job server
//!   (`serve.py`) on port 8000; polls send the job up and bring `out.tar` back through the pod's HTTPS proxy
//!   (`https://<pod>-8000.proxy.runpod.net`), in 32 MiB parts, with a per-run token;
//! - start, with the S3 keys too: a network volume in the chosen data center, the job uploaded to it through
//!   RunPod's S3 API, a GPU pod that unpacks it, runs Fusion's command and writes `out.tar` back to the volume
//!   (then removes itself when its pod key may), answered `pending`;
//! - poll: the result downloaded once it's there, then the pod and the volume removed; a pod that ended
//!   without one, or ran past `max_hours`, is removed and the job fails;
//! - stop: the pod (and the volume, if any) removed.

mod node;

fn main() {
    let job = fusion_compute_kit::job::read();
    fusion_compute_kit::job::write(&node::answer(&job));
}
