//! How other hear commands reach a running `hear watch`.
//!
//! One process per user owns the endpoint: a local socket, or a named pipe on
//! Windows, that only this user can reach. Nothing listens on a network and
//! nothing outlives the owner. A client sends one [`Request`] as a line of JSON
//! and gets one [`Reply`] line, followed by the samples if it asked for some. No
//! request carries a path: the client saves what it receives itself.
//!
//! - `endpoint`: where the endpoint is and who may own and use it.
//! - `link`: a connection whose other end can never block hear.
//! - `server`, `client`: the two ends of the conversation.

mod client;
mod endpoint;
mod link;
mod server;

use hear_core::{CaptureTarget, ErrorCode, HearError, StreamFormat};
use serde::{Deserialize, Serialize};

pub use client::{last, status, stop};
pub use endpoint::{Claim, claim};
pub use server::{Ending, Server};

use crate::events::{WatchSummary, Watching};

/// Changes when an older or newer hear could misunderstand a message.
const PROTOCOL: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "camelCase")]
enum Request {
    Status,
    /// The newest frames, as of the moment the request arrives.
    Last {
        frames: u64,
    },
    /// Answered once the source is released.
    Stop,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "camelCase")]
enum Reply {
    Status(Watching),
    Excerpt(ExcerptHead),
    Stopped(WatchSummary),
    Refused(Refusal),
}

/// Announces `frames` frames of interleaved little-endian 48 kHz stereo PCM16.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExcerptHead {
    target: CaptureTarget,
    source: StreamFormat,
    start_frame: u64,
    frames: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Refusal {
    code: ErrorCode,
    message: String,
    hint: Option<String>,
    available_seconds: Option<f64>,
}

impl From<&HearError> for Refusal {
    fn from(error: &HearError) -> Self {
        Refusal {
            code: error.code,
            message: error.message.clone(),
            hint: error.hint.clone(),
            available_seconds: error.available_seconds,
        }
    }
}

impl From<Refusal> for HearError {
    fn from(refusal: Refusal) -> Self {
        let mut error = HearError::new(refusal.code, refusal.message);
        if let Some(hint) = refusal.hint {
            error = error.with_hint(hint);
        }
        match refusal.available_seconds {
            Some(seconds) => error.with_available_seconds(seconds),
            None => error,
        }
    }
}

/// A message and the protocol it belongs to.
#[derive(Debug, Serialize, Deserialize)]
struct Versioned<T> {
    protocol: u32,
    #[serde(flatten)]
    body: T,
}

fn encode<T: Serialize>(body: T) -> hear_core::Result<Vec<u8>> {
    let message = Versioned {
        protocol: PROTOCOL,
        body,
    };
    let mut line = serde_json::to_vec(&message).map_err(|error| {
        HearError::new(ErrorCode::Internal, format!("Cannot encode JSON: {error}"))
    })?;
    line.push(b'\n');
    Ok(line)
}

fn decode<T: for<'a> Deserialize<'a>>(line: &[u8]) -> hear_core::Result<T> {
    match serde_json::from_slice::<Versioned<T>>(line) {
        Ok(message) if message.protocol == PROTOCOL => Ok(message.body),
        _ => Err(HearError::new(
            ErrorCode::Unsupported,
            "The running watch belongs to a different version of hear",
        )
        .with_hint("End it with Ctrl-C and start it again with this version.")),
    }
}
