//! Every byte `hear` prints: text for people, one JSON object, or JSON events.
//!
//! The JSON shapes are described by `schemas/hear-v1.schema.json`. Results go
//! to stdout. Errors go to stderr, except with `--events`, where the stream on
//! stdout ends with its own error event.

use std::ffi::OsString;
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;

use hear_core::{
    CaptureReport, CaptureTarget, Clip, ErrorCode, HearError, OUTPUT_SAMPLE_RATE, RecordRequest,
    Result, SCHEMA_VERSION, StreamFormat,
};
use serde::Serialize;

/// How this invocation reports itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    Human,
    Json,
    Events,
}

/// A top-level JSON object.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Versioned<T> {
    schema_version: u32,
    #[serde(flatten)]
    body: T,
}

/// One line of an event stream.
#[derive(Serialize)]
#[serde(tag = "event", rename_all = "camelCase")]
enum Event<'a> {
    /// The source is armed. Playback started now is recorded.
    Ready(Ready<'a>),
    /// Terminal: every clip is published.
    Complete(&'a CaptureReport),
    /// Terminal: the command failed.
    Error(Failure<'a>),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Ready<'a> {
    target: &'a CaptureTarget,
    source: StreamFormat,
    output: OutputFormat,
    requested_seconds: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OutputFormat {
    sample_rate: u32,
    channels: u16,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Failure<'a> {
    code: ErrorCode,
    message: &'a str,
    hint: Option<&'a str>,
    #[serde(skip_serializing_if = "<[PathBuf]>::is_empty")]
    paths: &'a [PathBuf],
    #[serde(skip_serializing_if = "<[PathBuf]>::is_empty")]
    committed: &'a [PathBuf],
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<&'a CaptureTarget>,
}

impl<'a> From<&'a HearError> for Failure<'a> {
    fn from(error: &'a HearError) -> Self {
        Failure {
            code: error.code,
            message: &error.message,
            hint: error.hint.as_deref(),
            paths: &error.paths,
            committed: &error.committed,
            target: error.target.as_deref(),
        }
    }
}

impl Output {
    pub fn new(json: bool, events: bool) -> Self {
        if events {
            Output::Events
        } else if json {
            Output::Json
        } else {
            Output::Human
        }
    }

    /// The form requested by arguments that failed to parse.
    pub fn from_raw_args(args: &[OsString]) -> Self {
        Output::new(
            crate::cli::has_flag(args, "--json"),
            crate::cli::has_flag(args, "--events"),
        )
    }

    /// Announces an armed source.
    pub fn ready(
        self,
        target: &CaptureTarget,
        source: StreamFormat,
        request: &RecordRequest,
    ) -> Result<()> {
        match self {
            Output::Events => print_line(&Event::Ready(Ready {
                target,
                source,
                output: OutputFormat {
                    sample_rate: OUTPUT_SAMPLE_RATE,
                    channels: request.channels,
                },
                requested_seconds: request.seconds,
            })),
            Output::Human if io::stderr().is_terminal() => {
                let _ = writeln!(
                    io::stderr(),
                    "Recording {} s from {}. Press Ctrl-C to cancel.",
                    request.seconds,
                    target.name
                );
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Prints a finished recording.
    pub fn report(self, report: &CaptureReport) -> Result<()> {
        let printed = match self {
            Output::Events => print_line(&Event::Complete(report)),
            Output::Json => print_line(report),
            Output::Human => write_stdout(human(report).as_bytes()),
        };
        // The recording exists even when its description cannot be delivered.
        printed.map_err(|error| {
            error.with_committed(report.clips.iter().map(|clip| clip.path.clone()).collect())
        })
    }

    /// Prints a failure. Nothing more can be done if this fails too.
    pub fn failure(self, error: &HearError) {
        let failure = Failure::from(error);
        match self {
            Output::Events => {
                if print_line(&Event::Error(failure)).is_err() {
                    let _ = writeln!(io::stderr(), "hear: {error}");
                }
            }
            Output::Json => {
                if let Ok(line) = json_line(&failure) {
                    let _ = io::stderr().write_all(&line);
                }
            }
            Output::Human => {
                let mut text = format!("hear: {error}\n");
                if let Some(hint) = &error.hint {
                    text.push_str(&format!("hint: {hint}\n"));
                }
                for path in &error.committed {
                    text.push_str(&format!("saved: {}\n", path.display()));
                }
                let _ = io::stderr().write_all(text.as_bytes());
            }
        }
    }
}

fn json_line<T: Serialize>(body: &T) -> Result<Vec<u8>> {
    let mut line = serde_json::to_vec(&Versioned {
        schema_version: SCHEMA_VERSION,
        body,
    })
    .map_err(|error| HearError::new(ErrorCode::Internal, format!("Cannot encode JSON: {error}")))?;
    line.push(b'\n');
    Ok(line)
}

fn print_line<T: Serialize>(body: &T) -> Result<()> {
    write_stdout(&json_line(body)?)
}

fn write_stdout(bytes: &[u8]) -> Result<()> {
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(bytes)
        .and_then(|()| stdout.flush())
        .map_err(|error| {
            HearError::new(
                ErrorCode::IoError,
                format!("Cannot write to standard output: {error}"),
            )
            .with_hint("Keep the reader of hear's output open until it exits.")
        })
}

/// Paths first, one per line, then a summary.
fn human(report: &CaptureReport) -> String {
    let mut text = String::new();
    for clip in &report.clips {
        text.push_str(&format!("{}\n", clip.path.display()));
    }
    let bytes = report.clips.iter().map(|clip| clip.bytes).sum();
    let mut summary = vec![format!("{:.3} s", report.seconds), size(bytes)];
    if report.clips.len() > 1 {
        summary.insert(0, format!("{} files", report.clips.len()));
    }
    if let Some(Clip {
        sample_rate,
        channels,
        codec,
        ..
    }) = report.clips.first()
    {
        summary.push(format!("{sample_rate} Hz"));
        summary.push(if *channels == 1 { "mono" } else { "stereo" }.to_owned());
        summary.push(codec.clone());
    }
    let peak = report
        .levels
        .channels
        .iter()
        .filter_map(|channel| channel.peak_dbfs)
        .reduce(f64::max);
    if let Some(peak) = peak {
        summary.push(format!("peak {peak:.1} dBFS"));
    }
    text.push_str(&summary.join(" · "));
    text.push('\n');
    if report.levels.mono_cancellation && report.clips.iter().all(|clip| clip.channels == 1) {
        text.push_str("The channels largely cancel in mono. Retry with --stereo.\n");
    }
    text
}

fn size(bytes: u64) -> String {
    let bytes = bytes as f64;
    if bytes < 1024.0 * 1024.0 {
        format!("{:.1} KiB", bytes / 1024.0)
    } else {
        format!("{:.1} MiB", bytes / (1024.0 * 1024.0))
    }
}
