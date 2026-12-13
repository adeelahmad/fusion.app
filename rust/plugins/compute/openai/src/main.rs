//! Fusion's OpenAI-compatible fine-tuning plugin (ADR-041 amended 2026-12-07): a WebAssembly node in the group
//! `compute/finetune`.
//!
//! - quote: what the run may cost, from the tokens Fusion counted, the epochs and the price per million;
//! - start: `params.train` (and `params.validation`) uploaded as files for fine-tuning, a supervised fine-tuning job
//!   started on `params.model` (else the setting), answered `pending`;
//! - poll: the job followed; once it succeeded, `model.json` (`{model, trained_tokens, job}`) written in the work
//!   folder as the result and the files deleted; failed or cancelled, the files deleted and the job fails;
//! - stop: the job cancelled and the files deleted.

mod node;

fn main() {
    let job = fusion_compute_kit::job::read();
    fusion_compute_kit::job::write(&node::answer(&job));
}
