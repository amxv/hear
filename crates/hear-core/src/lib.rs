//! Reusable audio capture core for the `hear` CLI.
//!
//! The library owns capture target descriptions, the [`CaptureSession`]
//! lifecycle, normalized PCM conversion, WAV clip writing and atomic
//! publication. It has no dependency on a terminal, argument parser or child
//! process, so other front ends can drive it directly.
//!
//! Frame positions are counted in frames and converted to seconds only at the
//! reporting boundary.

pub mod block;
pub mod cancel;
pub mod error;
pub mod levels;
pub mod normalize;
pub mod publish;
pub mod record;
pub mod report;
pub mod session;
pub mod target;
pub mod time;
pub mod writer;

#[cfg(feature = "native")]
mod native;
#[cfg(feature = "replay")]
pub mod replay;

pub use block::{AudioBlock, SampleFormat, StreamFormat};
pub use cancel::CancelToken;
pub use error::{ErrorCode, HearError, Result};
pub use record::{Destination, RecordObserver, RecordRequest};
pub use report::{CaptureReport, ChannelLevel, Clip, Levels};
pub use session::{CaptureSession, SessionEvent};
pub use target::{CaptureTarget, TargetKind, TargetScope, TargetSelector};

/// Version of every JSON object and event the CLI emits.
pub const SCHEMA_VERSION: u32 = 1;

/// Sample rate of every normalized recording, in Hz.
pub const OUTPUT_SAMPLE_RATE: u32 = 48_000;

/// Shortest fixed recording, in seconds.
pub const MIN_RECORD_SECONDS: f64 = 0.01;

/// Longest fixed recording, in seconds.
pub const MAX_RECORD_SECONDS: f64 = 1_200.0;

/// Longest automatic mono WAV file, in seconds (keeps each file under 50 MiB).
pub const AUTO_MONO_FILE_SECONDS: u64 = 540;

/// Longest automatic stereo WAV file, in seconds (keeps each file under 50 MiB).
pub const AUTO_STEREO_FILE_SECONDS: u64 = 270;
