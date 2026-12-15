//! Errors as a state machine names them (`States.Timeout`, a task's own names), and how `ErrorEquals` matches them.

use serde_json::{Value, json};

/// The predefined error names.
pub mod names {
    pub const ALL: &str = "States.ALL";
    pub const DATA_LIMIT_EXCEEDED: &str = "States.DataLimitExceeded";
    pub const EXCEED_TOLERATED_FAILURE_THRESHOLD: &str = "States.ExceedToleratedFailureThreshold";
    pub const HEARTBEAT_TIMEOUT: &str = "States.HeartbeatTimeout";
    pub const INTRINSIC_FAILURE: &str = "States.IntrinsicFailure";
    pub const ITEM_READER_FAILED: &str = "States.ItemReaderFailed";
    pub const NO_CHOICE_MATCHED: &str = "States.NoChoiceMatched";
    pub const PARAMETER_PATH_FAILURE: &str = "States.ParameterPathFailure";
    pub const PERMISSIONS: &str = "States.Permissions";
    pub const RESULT_PATH_MATCH_FAILURE: &str = "States.ResultPathMatchFailure";
    pub const RESULT_WRITER_FAILED: &str = "States.ResultWriterFailed";
    pub const RUNTIME: &str = "States.Runtime";
    pub const TASK_FAILED: &str = "States.TaskFailed";
    pub const TIMEOUT: &str = "States.Timeout";
    pub const BRANCH_FAILED: &str = "States.BranchFailed";
    pub const QUERY_EVALUATION_ERROR: &str = "States.QueryEvaluationError";
}

/// An error raised in a state: its name and what happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AslError {
    pub error: String,
    pub cause: String,
}

impl AslError {
    pub fn new(error: impl Into<String>, cause: impl Into<String>) -> AslError {
        AslError {
            error: error.into(),
            cause: cause.into(),
        }
    }

    pub fn runtime(cause: impl Into<String>) -> AslError {
        AslError::new(names::RUNTIME, cause)
    }

    /// What a Catch hands its next state: `{"Error": ..., "Cause": ...}`.
    pub fn output(&self) -> Value {
        json!({"Error": self.error, "Cause": self.cause})
    }

    /// `States.Runtime` and `States.DataLimitExceeded` end the execution unless named exactly; `States.ALL` doesn't
    /// take them.
    pub fn terminal(&self) -> bool {
        self.error == names::RUNTIME || self.error == names::DATA_LIMIT_EXCEEDED
    }
}

impl std::fmt::Display for AslError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.error, self.cause)
    }
}

/// Whether a Retry's or Catch's `ErrorEquals` takes this error.
pub fn matches(error_equals: &[String], e: &AslError) -> bool {
    error_equals.iter().any(|name| {
        if *name == e.error {
            return true;
        }
        match name.as_str() {
            names::ALL => !e.terminal(),
            names::TASK_FAILED => !e.terminal() && e.error != names::TIMEOUT,
            _ => false,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards_take_what_the_spec_says() {
        let v = |xs: &[&str]| xs.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        let custom = AslError::new("ValueError", "x");
        let timeout = AslError::new(names::TIMEOUT, "x");
        let runtime = AslError::runtime("x");
        assert!(matches(&v(&["ValueError"]), &custom));
        assert!(matches(&v(&[names::ALL]), &custom));
        assert!(matches(&v(&[names::ALL]), &timeout));
        assert!(!matches(&v(&[names::ALL]), &runtime));
        assert!(matches(&v(&[names::RUNTIME]), &runtime));
        assert!(matches(&v(&[names::TASK_FAILED]), &custom));
        assert!(!matches(&v(&[names::TASK_FAILED]), &timeout));
        assert!(!matches(&v(&["Other"]), &custom));
        assert_eq!(
            custom.output(),
            json!({"Error": "ValueError", "Cause": "x"})
        );
    }
}
