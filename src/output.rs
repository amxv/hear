//! Every byte `hear` prints: text for people, one JSON object, or JSON events.
//!
//! Results go to stdout. Errors go to stderr, except with `--events`, where
//! the stream on stdout ends with its own error event. The JSON shapes are
//! those of [`crate::events`] and of the results in `hear_core`. Text for
//! people comes from [`crate::text`].

use std::ffi::OsString;
use std::io::{self, IsTerminal, Write};

use hear_core::{ErrorCode, HearError, Result, SCHEMA_VERSION};
use serde::Serialize;

use crate::events::{Event, Failure};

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

/// The last event of a stream.
#[derive(Serialize)]
struct Terminal<'a, T> {
    event: &'static str,
    #[serde(flatten)]
    body: &'a T,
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

    /// The form requested by arguments that failed to parse. The JSON of
    /// `monitor` is a stream of events.
    pub fn from_raw_args(args: &[OsString]) -> Self {
        let json = crate::cli::has_flag(args, "--json");
        let monitor = args.get(1).is_some_and(|command| command == "monitor");
        let events = crate::cli::has_flag(args, "--events") || (json && monitor);
        Output::new(json, events)
    }

    /// Prints an event if the caller asked for them.
    pub fn event(self, event: &Event) -> Result<()> {
        match self {
            Output::Events => print_line(event),
            Output::Human | Output::Json => Ok(()),
        }
    }

    /// Tells a person at the terminal what is going on.
    pub fn notice(self, text: &str) {
        if self == Output::Human && io::stderr().is_terminal() {
            let _ = writeln!(io::stderr(), "{text}");
        }
    }

    /// Prints the result of a command.
    pub fn result<T: Serialize>(self, result: &T, text: impl FnOnce(&T) -> String) -> Result<()> {
        match self {
            Output::Events => write_stdout(&complete_event(result)?),
            Output::Json => print_line(result),
            Output::Human => write_stdout(text(result).as_bytes()),
        }
    }

    /// Prints a failure. Nothing more can be done if this fails too.
    pub fn failure(self, error: &HearError) {
        match self {
            Output::Events => {
                let printed = error_event(error).and_then(|line| write_stdout(&line));
                if printed.is_err() {
                    let _ = writeln!(io::stderr(), "hear: {error}");
                }
            }
            Output::Json => {
                if let Ok(line) = json_line(&Failure::from(error)) {
                    let _ = io::stderr().write_all(&line);
                }
            }
            Output::Human => {
                let _ = io::stderr().write_all(crate::text::failure(error).as_bytes());
            }
        }
    }
}

/// The line that ends a stream of events after a success.
pub fn complete_event<T: Serialize>(result: &T) -> Result<Vec<u8>> {
    json_line(&Terminal {
        event: "complete",
        body: result,
    })
}

/// The line that ends a stream of events after a failure.
pub fn error_event(error: &HearError) -> Result<Vec<u8>> {
    json_line(&Terminal {
        event: "error",
        body: &Failure::from(error),
    })
}

/// One JSON object with the schema version, ended by a newline.
pub fn json_line<T: Serialize>(body: &T) -> Result<Vec<u8>> {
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
