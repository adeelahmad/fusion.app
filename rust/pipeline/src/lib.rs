//! pytts's transcription pipeline (unit 5, L4): pipeline.py's batch around whisper.cpp, the files it
//! writes beside each recording and the markers a stopped run picks up from.
pub mod batch;
pub mod light;
pub mod markers;
pub mod outputs;
pub mod preflight;
pub mod report;
pub mod sched;
pub mod select;
pub mod tools;
pub mod whisper;
pub mod work;
