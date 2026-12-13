//! Fusion's Lambda compute plugin (ADR-041): a WebAssembly node in the group `compute/train`.
//!
//! - start: a filesystem in the chosen region, the job uploaded to it through Lambda's Filesystem S3 Adapter, a
//!   GPU instance launched with it mounted, whose cloud-init unpacks the job, runs Fusion's command and writes
//!   `out.tar` back to the filesystem; answered `pending`;
//! - poll: the result downloaded once it's there, then the instance ended and the filesystem deleted (a
//!   filesystem can be deleted only once no instance has it, so that may take a poll or two more); an instance
//!   that ended without a result, or ran past `max_hours`, is ended and the job fails;
//! - stop: the instance ended and the filesystem deleted.

mod node;

fn main() {
    let job = fusion_compute_kit::job::read();
    fusion_compute_kit::job::write(&node::answer(&job));
}
