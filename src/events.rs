//! The JSON shapes of live commands besides a finished recording.
//!
//! With `--events`, a live command prints one event per line: `ready` first,
//! then what it observes, then exactly one terminal event. The terminal event
//! is `complete`, which carries the same fields as the command's `--json`
//! result, or `error`. Positions are seconds since the source was armed.
//!
//! `schemas/hear-v1.schema.json` describes every shape. Add to them, never
//! rename.

use std::path::PathBuf;

use hear_core::live::LevelReading;
use hear_core::{
    Application, CaptureTarget, ChannelLevel, ErrorCode, HearError, OUTPUT_SAMPLE_RATE,
    StreamFormat,
};
use serde::{Deserialize, Serialize};

/// Any event but the terminal ones.
#[derive(Debug, Serialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum Event<'a> {
    /// The source is armed. Playback started now is heard.
    Ready(Ready<'a>),
    /// Sound began.
    Sound(Moment),
    /// Every channel became quiet.
    Quiet(Moment),
    /// Levels measured over a period.
    Level(Level<'a>),
    /// The source lost frames. Nothing is known about what they contained.
    Loss(Loss),
}

/// What an armed command listens to and the limits it runs under. A limit that
/// does not apply to the command is left out.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ready<'a> {
    pub target: &'a CaptureTarget,
    pub source: StreamFormat,
    /// The PCM a command saves or streams.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<OutputFormat>,
    /// Length of a fixed recording.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_seconds: Option<f64>,
    /// How long the command waits for what it was asked to observe.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<f64>,
    /// Length of the history a watch keeps.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buffer_seconds: Option<f64>,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Moment {
    pub at_seconds: f64,
}

/// Levels of the original channels over `seconds`, starting at `at_seconds`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Level<'a> {
    pub at_seconds: f64,
    pub seconds: f64,
    pub channels: &'a [ChannelLevel],
    /// Whether any channel was above the threshold for sound.
    pub audible: bool,
    /// Whether any channel stayed at full scale for several samples.
    pub clipping: bool,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Loss {
    pub at_seconds: f64,
    /// Lost frames at the source's rate, when the number is known.
    pub frames: Option<u64>,
}

/// The result of waiting for a sound.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Detection<'a> {
    pub target: &'a CaptureTarget,
    pub source: StreamFormat,
    /// When the sound began.
    pub at_seconds: f64,
    /// How long the command listened.
    pub seconds: f64,
    /// Levels of the beginning of the sound.
    pub channels: &'a [ChannelLevel],
}

/// What an assertion claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Assertion {
    Audible,
    NoClipping,
}

/// The result of an assertion that could be tested. A failed one goes to
/// stdout like a passed one, with exit status 3.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Verdict<'a> {
    pub assertion: Assertion,
    pub passed: bool,
    /// Where the deciding sound or clipping began, if there was any.
    pub at_seconds: Option<f64>,
    /// How much was observed.
    pub seconds: f64,
    /// Levels of everything observed.
    pub channels: &'a [ChannelLevel],
    /// The live source, when the assertion had one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<&'a CaptureTarget>,
    /// The file, when the assertion was about one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<&'a PathBuf>,
}

/// A watch and what it has done so far. The result of a watch that was stopped,
/// and of the command that stopped it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchSummary {
    /// The process that watches.
    pub pid: u32,
    pub target: CaptureTarget,
    pub source: StreamFormat,
    /// Length of the history it keeps.
    pub buffer_seconds: f64,
    /// How long it has listened.
    pub seconds: f64,
    /// How often the source lost audio, which discarded the history before it.
    pub losses: u64,
}

/// A running watch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Watching {
    #[serde(flatten)]
    pub summary: WatchSummary,
    /// How much of the history can be saved now.
    pub available_seconds: f64,
}

/// The answer to whether a watch runs.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchStatus {
    pub watching: bool,
    #[serde(flatten)]
    pub watch: Option<Watching>,
}

/// Why a command failed.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Failure<'a> {
    code: ErrorCode,
    message: &'a str,
    hint: Option<&'a str>,
    #[serde(skip_serializing_if = "<[PathBuf]>::is_empty")]
    paths: &'a [PathBuf],
    #[serde(skip_serializing_if = "<[PathBuf]>::is_empty")]
    committed: &'a [PathBuf],
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<&'a CaptureTarget>,
    #[serde(skip_serializing_if = "<[Application]>::is_empty")]
    candidates: &'a [Application],
    #[serde(skip_serializing_if = "Option::is_none")]
    available_seconds: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sound_at_seconds: Option<f64>,
}

impl<'a> From<&'a HearError> for Failure<'a> {
    fn from(error: &'a HearError) -> Self {
        Failure {
            code: error.code,
            message: &error.message,
            hint: error.hint.as_deref(),
            paths: &error.paths,
            committed: &error.committed,
            target: error.target.as_ref(),
            candidates: &error.candidates,
            available_seconds: error.available_seconds,
            sound_at_seconds: error.sound_at_seconds,
        }
    }
}

impl<'a> Ready<'a> {
    /// A command without limits.
    pub fn new(target: &'a CaptureTarget, source: StreamFormat) -> Self {
        Ready {
            target,
            source,
            output: None,
            requested_seconds: None,
            timeout_seconds: None,
            buffer_seconds: None,
        }
    }

    /// A command that saves 48 kHz PCM.
    pub fn saving(target: &'a CaptureTarget, source: StreamFormat, channels: u16) -> Self {
        Ready {
            output: Some(OutputFormat {
                sample_rate: OUTPUT_SAMPLE_RATE,
                channels,
            }),
            ..Ready::new(target, source)
        }
    }
}

impl<'a> From<&'a LevelReading> for Level<'a> {
    fn from(reading: &'a LevelReading) -> Self {
        Level {
            at_seconds: reading.at_seconds,
            seconds: reading.seconds,
            channels: &reading.channels,
            audible: reading.audible,
            clipping: reading.clipping,
        }
    }
}
