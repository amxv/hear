//! Stable error codes and the error value every operation returns.

use std::fmt;
use std::ops::Deref;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::catalog::Application;
use crate::target::CaptureTarget;

/// Stable machine-readable failure codes. The snake_case names are part of
/// the public JSON contract; add new codes rather than renaming old ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// Malformed arguments or values. Exit status 2.
    InvalidInput,
    /// A required external tool or encoder is missing.
    MissingDependency,
    /// The platform, backend or build cannot do what was asked.
    Unsupported,
    /// A target selector matched more than one source.
    AmbiguousTarget,
    /// A target selector matched nothing.
    TargetNotFound,
    /// The armed target disappeared or changed identity.
    TargetLost,
    /// The operating system refused access to the source.
    AccessDenied,
    /// A fixed recording contained only digital silence.
    Silence,
    /// The source armed but never delivered a frame.
    NoFrames,
    /// The source lost frames.
    Discontinuity,
    /// A deadline passed before the requested condition occurred.
    Timeout,
    /// The source failed, stalled or ended early.
    BrokenSource,
    /// A destination already exists.
    OutputExists,
    /// Some outputs were published and others were not.
    IncompletePublication,
    /// A file system operation failed.
    IoError,
    /// A completed assertion observed a negative result. Exit status 3.
    NegativeVerdict,
    /// A snapshot asked for more history than a watch holds.
    InsufficientHistory,
    /// No watch is running for this user.
    NotWatching,
    /// This user already runs a watch.
    AlreadyWatching,
    /// The command was interrupted. Exit status 130.
    Interrupted,
    /// An unexpected internal failure.
    Internal,
}

impl ErrorCode {
    /// Every code, in declaration order.
    pub const ALL: [ErrorCode; 21] = [
        ErrorCode::InvalidInput,
        ErrorCode::MissingDependency,
        ErrorCode::Unsupported,
        ErrorCode::AmbiguousTarget,
        ErrorCode::TargetNotFound,
        ErrorCode::TargetLost,
        ErrorCode::AccessDenied,
        ErrorCode::Silence,
        ErrorCode::NoFrames,
        ErrorCode::Discontinuity,
        ErrorCode::Timeout,
        ErrorCode::BrokenSource,
        ErrorCode::OutputExists,
        ErrorCode::IncompletePublication,
        ErrorCode::IoError,
        ErrorCode::NegativeVerdict,
        ErrorCode::InsufficientHistory,
        ErrorCode::NotWatching,
        ErrorCode::AlreadyWatching,
        ErrorCode::Interrupted,
        ErrorCode::Internal,
    ];

    /// The stable JSON name of this code.
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::InvalidInput => "invalid_input",
            ErrorCode::MissingDependency => "missing_dependency",
            ErrorCode::Unsupported => "unsupported",
            ErrorCode::AmbiguousTarget => "ambiguous_target",
            ErrorCode::TargetNotFound => "target_not_found",
            ErrorCode::TargetLost => "target_lost",
            ErrorCode::AccessDenied => "access_denied",
            ErrorCode::Silence => "silence",
            ErrorCode::NoFrames => "no_frames",
            ErrorCode::Discontinuity => "discontinuity",
            ErrorCode::Timeout => "timeout",
            ErrorCode::BrokenSource => "broken_source",
            ErrorCode::OutputExists => "output_exists",
            ErrorCode::IncompletePublication => "incomplete_publication",
            ErrorCode::IoError => "io_error",
            ErrorCode::NegativeVerdict => "negative_verdict",
            ErrorCode::InsufficientHistory => "insufficient_history",
            ErrorCode::NotWatching => "not_watching",
            ErrorCode::AlreadyWatching => "already_watching",
            ErrorCode::Interrupted => "interrupted",
            ErrorCode::Internal => "internal",
        }
    }

    /// Parses a stable JSON name.
    pub fn from_name(name: &str) -> Option<ErrorCode> {
        ErrorCode::ALL
            .into_iter()
            .find(|code| code.as_str() == name)
    }

    /// Process exit status for this code: 2 usage, 3 negative verdict,
    /// 130 interrupt, 1 for every other runtime failure.
    pub fn exit_status(self) -> u8 {
        match self {
            ErrorCode::InvalidInput => 2,
            ErrorCode::NegativeVerdict => 3,
            ErrorCode::Interrupted => 130,
            _ => 1,
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A failure with a stable code, a human message, an optional remedy and the
/// paths or target it concerns.
#[derive(Debug, Clone, PartialEq)]
pub struct HearError(Box<Details>);

/// The contents of a [`HearError`], which gives access to every field.
#[derive(Debug, Clone, PartialEq)]
pub struct Details {
    pub code: ErrorCode,
    pub message: String,
    pub hint: Option<String>,
    /// Paths the failure concerns, such as an existing destination.
    pub paths: Vec<PathBuf>,
    /// Outputs that were already published before the failure.
    pub committed: Vec<PathBuf>,
    pub target: Option<CaptureTarget>,
    /// Applications that matched an ambiguous name.
    pub candidates: Vec<Application>,
    /// How much a watch holds, when a snapshot asked for more.
    pub available_seconds: Option<f64>,
    /// When a sound began, if a deadline passed only after that.
    pub sound_at_seconds: Option<f64>,
}

impl Deref for HearError {
    type Target = Details;

    fn deref(&self) -> &Details {
        &self.0
    }
}

impl HearError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        HearError(Box::new(Details {
            code,
            message: message.into(),
            hint: None,
            paths: Vec::new(),
            committed: Vec::new(),
            target: None,
            candidates: Vec::new(),
            available_seconds: None,
            sound_at_seconds: None,
        }))
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        HearError::new(ErrorCode::InvalidInput, message)
    }

    pub fn io(context: impl fmt::Display, error: &std::io::Error) -> Self {
        let hint = match error.kind() {
            std::io::ErrorKind::StorageFull => "Free disk space and retry.",
            std::io::ErrorKind::PermissionDenied => "Choose a writable location.",
            _ => "Check the path and retry.",
        };
        HearError::new(ErrorCode::IoError, format!("{context}: {error}")).with_hint(hint)
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.0.hint = Some(hint.into());
        self
    }

    pub fn with_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.0.paths.push(path.into());
        self
    }

    pub fn with_committed(mut self, committed: Vec<PathBuf>) -> Self {
        self.0.committed = committed;
        self
    }

    pub fn with_target(mut self, target: CaptureTarget) -> Self {
        self.0.target = Some(target);
        self
    }

    pub fn with_candidates(mut self, candidates: Vec<Application>) -> Self {
        self.0.candidates = candidates;
        self
    }

    pub fn with_available_seconds(mut self, seconds: f64) -> Self {
        self.0.available_seconds = Some(seconds);
        self
    }

    pub fn with_sound_at(mut self, seconds: f64) -> Self {
        self.0.sound_at_seconds = Some(seconds);
        self
    }

    pub fn exit_status(&self) -> u8 {
        self.code.exit_status()
    }
}

impl fmt::Display for HearError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HearError {}

pub type Result<T> = std::result::Result<T, HearError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_match_serde() {
        for code in ErrorCode::ALL {
            assert_eq!(ErrorCode::from_name(code.as_str()), Some(code));
            let json = serde_json::to_string(&code).unwrap();
            assert_eq!(json, format!("\"{}\"", code.as_str()));
        }
    }

    #[test]
    fn exit_statuses() {
        assert_eq!(ErrorCode::InvalidInput.exit_status(), 2);
        assert_eq!(ErrorCode::NegativeVerdict.exit_status(), 3);
        assert_eq!(ErrorCode::Interrupted.exit_status(), 130);
        assert_eq!(ErrorCode::Silence.exit_status(), 1);
    }
}
