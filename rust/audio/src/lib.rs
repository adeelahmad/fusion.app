//! pytts's audio plumbing in Rust (unit 5, L4): audio.py, prep.py and restore.py.
//!
//! audio.py's names are at the crate root, so `use fusion_audio as A;` reads like pipeline.py's
//! `from . import audio as A`: the prepare chain's filters and what ffmpeg prints back
//! ([`DENOISE`], [`LEVEL`], [`ASTATS`], [`level_filter`], [`noise_floor_from_astats`],
//! [`speech_segments_from_silencedetect`], ...), the timelines ([`TimeMap`], [`speech_pieces`],
//! [`choose_split`]), the tools ([`ffmpeg_exe`], [`ffprobe_exe`], [`need_ffmpeg`], [`run`]), media
//! metadata ([`fs_info`], [`content_key`], [`audio_key`], [`media_info`], [`archive_meta`]), files
//! ffmpeg won't open ([`sniff`], [`rescue`]), [`quality`], the restoration plan ([`parse_steps`],
//! [`plan_steps`], [`dsp_filter`]), [`resample`], and the sample-exact copies ([`cut_spans`],
//! [`write_pieces`], [`frames`], [`duration`]). [`prep`] is prep.py and [`restore`] restore.py.
//!
//! Where the original returns a dict, this returns a [`pycompat::Dict`] of Python values in the same
//! key order (they go to JSON and the catalogue). Errors are the original's exception kinds and words.
//! The ffmpeg_path setting is passed in where the original reads it from `tools.configure`.

#![forbid(unsafe_code)]

pub mod media;
pub mod numpy;
pub mod pieces;
pub mod prep;
pub mod prepare;
pub mod quality;
pub mod resample;
pub mod restore;
pub mod sniff;
pub mod sound;
pub mod steps;
pub mod timeline;
pub mod tools;

pub use media::{
    CREATED_TAGS, archive_meta, audio_key, content_key, extract_whisper_audio, fs_info, media_info,
    media_info_from_ffmpeg, probe_cmd,
};
pub use pieces::{cut_spans, duration, frames, write_pieces};
pub use prepare::{
    ASTATS, DENOISE, FRAME, LEVEL, LIFTS, MIN_SILENCE_S, NO_AUDIO, NOISE_MARGIN_DB, Num, PAD_S,
    SILENCE, SR, THRESH_CEIL_DB, THRESH_FLOOR_DB, UNREADABLE, WHISPER_AUDIO_MEMBER, auto_lift,
    level_filter, no_audio, noise_floor_from_astats, silence, silence_threshold,
    silencedetect_filter, speech_level_from_astats, speech_segments_from_silencedetect, unreadable,
};
pub use quality::{CLICK_RATIO, clicks, quality};
pub use resample::{fit_length, resample};
pub use sniff::{Rescue, WHAT, mp4_boxes, rescue, sniff, what};
pub use steps::{
    ALL_STEPS, CATHAR, DENOISERS, DSP_STEPS, MODEL_STEPS, dsp_filter, model_steps, parse_steps,
    plan_steps, split_step, uses_cathar,
};
pub use timeline::{SPLIT_WINDOW, TimeMap, choose_split, speech_pieces};
pub use tools::{
    Completed, FFMPEG_MISSING, ffmpeg_exe, ffprobe_exe, need_ffmpeg, run, tool_report, untrunc_exe,
};

/// audio.py's `ToolMissing`: the error kind need_ffmpeg raises (a RuntimeError in the original).
pub const TOOL_MISSING: &str = "ToolMissing";
