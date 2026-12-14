//! The models `fusion_facts` finds facts and questions with (ADR-118): the question writer (T5) and the reader
//! (RoBERTa) of `fusion_candle::qa`, downloaded on first use into the model cache (pinned, checked) and kept loaded.

use std::path::Path;

use fusion_candle::qa;
use fusion_config::{PyError, Result};
use fusion_facts::make::{Found, Models};

struct Qa {
    writer: qa::Generator,
    reader: qa::Reader,
}

fn err(e: fusion_candle::Error) -> PyError {
    PyError::new("OSError", e.0)
}

impl Models for Qa {
    fn id(&self) -> String {
        format!("{}+{}", qa::GENERATOR_ID, qa::READER_ID)
    }

    fn answers(&mut self, passage: &str, start: usize, end: usize) -> Result<Vec<String>> {
        self.writer.answers(passage, start, end).map_err(err)
    }

    fn question(&mut self, passage: &str, answer: &str, at: usize) -> Result<String> {
        self.writer.question(passage, answer, at).map_err(err)
    }

    fn read(&mut self, question: &str, passage: &str) -> Result<Option<Found>> {
        Ok(self
            .reader
            .answer(question, passage)
            .map_err(err)?
            .map(|s| Found {
                start: s.start,
                end: s.end,
                text: s.text,
                score: f64::from(s.score),
            }))
    }
}

/// The loader the app gives `fusion_facts` (`set_models`).
pub fn load(_home: &Path) -> Result<Box<dyn Models>> {
    let cache = fusion_pipeline::work::cache_dir().join("qa");
    let log = |line: &str| eprintln!("fusion: facts and questions: {line}");
    let files = qa::fetch(&cache, &log).map_err(err)?;
    let device = fusion_candle::pick_device("auto", true);
    Ok(Box::new(Qa {
        writer: qa::Generator::load(&files, &device).map_err(err)?,
        reader: qa::Reader::load(&files, &device).map_err(err)?,
    }))
}
