//! How a step can fail, and what a flow or a runner call can answer instead of doing what was asked.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::step::FileState;

/// Why a step's run ended without outputs; it decides what the item does next (§7):
/// - `Transient`: tried again after `waits_s` (60, 300, 1800 s, ±20%), then failed;
/// - `RateLimited`: tried again after the server's Retry-After;
/// - `Pending`: not finished yet (a long remote job a plugin started and polls): called again after
///   `retry_after_s` with its checkpoint, and not counted as a failed try;
/// - `Permanent`: failed; tried again only when asked, or when the resource is fed again;
/// - `Blocked`: waits for what it needs (a program, a server, the budget), looked at again every 600 s
///   and at once on a capability event;
/// - `Crash`: the step died (a panic); after `max_crashes` the item is poisoned (failed);
/// - `Cancelled`: the run was cancelled, or the step stopped for a pause (then it goes back to ready).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "class", rename_all = "snake_case")]
pub enum FailureClass {
    Transient,
    RateLimited { retry_after_s: u64 },
    Pending { retry_after_s: u64 },
    Permanent,
    Blocked { needs: String },
    Crash,
    Cancelled,
}

impl FailureClass {
    pub fn name(&self) -> &'static str {
        match self {
            FailureClass::Transient => "transient",
            FailureClass::RateLimited { .. } => "rate_limited",
            FailureClass::Pending { .. } => "pending",
            FailureClass::Permanent => "permanent",
            FailureClass::Blocked { .. } => "blocked",
            FailureClass::Crash => "crash",
            FailureClass::Cancelled => "cancelled",
        }
    }
}

/// A step's failure: its class, a short kind (`ValueError`, `timeout`, `exit 2`), the message for
/// people and any detail (a stderr tail, a traceback).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StepError {
    pub class: FailureClass,
    #[serde(default)]
    pub kind: String,
    pub message: String,
    #[serde(default)]
    pub detail: String,
}

impl StepError {
    pub fn new(class: FailureClass, message: impl Into<String>) -> StepError {
        StepError {
            class,
            kind: String::new(),
            message: message.into(),
            detail: String::new(),
        }
    }

    pub fn transient(message: impl Into<String>) -> StepError {
        StepError::new(FailureClass::Transient, message)
    }

    pub fn permanent(message: impl Into<String>) -> StepError {
        StepError::new(FailureClass::Permanent, message)
    }

    pub fn rate_limited(retry_after_s: u64, message: impl Into<String>) -> StepError {
        StepError::new(FailureClass::RateLimited { retry_after_s }, message)
    }

    /// Not finished yet: call again after `retry_after_s` (at least 1), not counted as a failed try.
    pub fn pending(retry_after_s: u64, message: impl Into<String>) -> StepError {
        StepError::new(
            FailureClass::Pending {
                retry_after_s: retry_after_s.max(1),
            },
            message,
        )
        .with_kind("pending")
    }

    pub fn blocked(needs: impl Into<String>, message: impl Into<String>) -> StepError {
        StepError::new(
            FailureClass::Blocked {
                needs: needs.into(),
            },
            message,
        )
    }

    pub fn crash(message: impl Into<String>) -> StepError {
        StepError::new(FailureClass::Crash, message)
    }

    pub fn cancelled() -> StepError {
        StepError::new(FailureClass::Cancelled, "cancelled").with_kind("cancelled")
    }

    /// What a checkpoint answers while the run pauses: the step stops there, and its item goes back to
    /// ready with the checkpoint kept.
    pub fn paused() -> StepError {
        StepError::new(FailureClass::Cancelled, "paused at a checkpoint").with_kind("paused")
    }

    pub fn with_kind(mut self, kind: impl Into<String>) -> StepError {
        self.kind = kind.into();
        self
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> StepError {
        self.detail = detail.into();
        self
    }

    /// A failure of the ported Python-shaped code (a `PyError`'s class name and text): a missing tool
    /// blocks the node on it; otherwise `passing` (P4 passes `fusion_reads::jobs::passing(e)`, the rule
    /// the jobs retry by) makes it transient, else permanent.
    pub fn from_python(kind: &str, message: &str, passing: bool) -> StepError {
        let class_name = kind.rsplit('.').next().unwrap_or(kind);
        let class = if class_name == "ToolMissing" {
            FailureClass::Blocked {
                needs: message.to_string(),
            }
        } else if passing {
            FailureClass::Transient
        } else {
            FailureClass::Permanent
        };
        StepError::new(class, message).with_kind(class_name)
    }

    /// A step that couldn't read its file, from what triage found it to be (`server::triage` Reason):
    /// empty, gone, no permission and unreadable are permanent; an iCloud placeholder waits for the
    /// download (blocked on `icloud`); a file that reads fine now failed for a passing reason.
    pub fn from_file(state: FileState) -> StepError {
        let e = match state {
            FileState::ICloud => StepError::blocked(
                "icloud",
                "the file is in iCloud only: it waits until it's downloaded",
            ),
            FileState::Ok => StepError::transient("the file reads fine now"),
            FileState::Empty => StepError::permanent("the file is empty (0 bytes)"),
            FileState::Gone => StepError::permanent("the file is gone"),
            FileState::Permission => StepError::permanent("no permission to read the file"),
            FileState::Unreadable => StepError::permanent("the file can't be read"),
        };
        e.with_kind(state.id())
    }
}

impl fmt::Display for StepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.kind.is_empty() {
            write!(f, "{}", self.message)
        } else {
            write!(f, "{}: {}", self.kind, self.message)
        }
    }
}

impl std::error::Error for StepError {}

/// What's wrong with a flow (or a step's description): where (`nodes.ocr.params.threshold`,
/// `edges[2]`), a stable code for the canvas, and the message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub at: String,
    pub code: String,
    pub message: String,
}

impl Problem {
    pub fn new(at: impl Into<String>, code: &str, message: impl Into<String>) -> Problem {
        Problem {
            at: at.into(),
            code: code.to_string(),
            message: message.into(),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.at.is_empty() {
            write!(f, "{}", self.message)
        } else {
            write!(f, "{}: {}", self.at, self.message)
        }
    }
}

/// Why a runner call couldn't do what it was asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlowError {
    NoSuchRun(String),
    NoSuchItem(i64),
    NoSuchFlow(String),
    /// It can't be done in the state it's in (approving an item that isn't waiting).
    State(String),
    /// flows.db answered with an error.
    Db(String),
    /// The runner has stopped (or is stopping).
    Stopped,
}

impl fmt::Display for FlowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FlowError::NoSuchRun(id) => write!(f, "no run '{id}'"),
            FlowError::NoSuchItem(id) => write!(f, "no item {id}"),
            FlowError::NoSuchFlow(id) => write!(f, "no flow '{id}'"),
            FlowError::State(why) => f.write_str(why),
            FlowError::Db(e) => write!(f, "flows.db: {e}"),
            FlowError::Stopped => f.write_str("the flow runner has stopped"),
        }
    }
}

impl std::error::Error for FlowError {}

impl From<rusqlite::Error> for FlowError {
    fn from(e: rusqlite::Error) -> FlowError {
        FlowError::Db(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_errors_classified() {
        assert_eq!(
            StepError::from_python("builtins.ValueError", "bad", false).class,
            FailureClass::Permanent
        );
        assert_eq!(
            StepError::from_python("OSError", "busy", true).class,
            FailureClass::Transient
        );
        assert_eq!(
            StepError::from_python("pytts.ToolMissing", "ffmpeg", false).class,
            FailureClass::Blocked {
                needs: "ffmpeg".into()
            }
        );
        assert_eq!(
            StepError::from_file(FileState::ICloud).class,
            FailureClass::Blocked {
                needs: "icloud".into()
            }
        );
        assert_eq!(
            StepError::from_file(FileState::Gone).class,
            FailureClass::Permanent
        );
        let json = serde_json::to_value(FailureClass::RateLimited { retry_after_s: 30 }).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"class": "rate_limited", "retry_after_s": 30})
        );
    }
}
