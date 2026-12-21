//! The capture session lifecycle shared by every backend.
//!
//! A session is opened from a [`TargetSelector`]. A successfully opened
//! session is *armed*: the source is pinned and running, and the caller may
//! announce readiness before any audible sample arrives. The caller then
//! pulls [`SessionEvent`]s until it has what it needs and calls
//! [`CaptureSession::stop`]. Dropping a session also releases the source.

use std::time::Instant;

use crate::block::{AudioBlock, StreamFormat};
use crate::error::{ErrorCode, HearError, Result};
use crate::target::{CaptureTarget, TargetSelector};

/// One step of a running session.
#[derive(Debug)]
pub enum SessionEvent {
    /// Complete interleaved frames, in order.
    Block(AudioBlock),
    /// Frames were lost at position `at_frame`. `frames` is the count when
    /// known. The next block starts after a loss of known length.
    Loss { at_frame: u64, frames: Option<u64> },
    /// The source ended cleanly (only finite sources such as replay end).
    Ended,
    /// The source failed; the session delivers nothing further.
    Failed(HearError),
    /// Nothing arrived before the deadline.
    Idle,
}

/// One pinned source with an explicit ready, frame, loss and stop lifecycle.
///
/// Sessions are `Send` so a worker thread can own one.
pub trait CaptureSession: Send {
    /// The resolved source and its effective scope.
    fn target(&self) -> &CaptureTarget;
    /// The format of every block this session delivers.
    fn format(&self) -> StreamFormat;
    /// Waits for the next event, returning [`SessionEvent::Idle`] at `deadline`.
    fn next_event(&mut self, deadline: Instant) -> SessionEvent;
    /// Releases the source. Safe to call more than once.
    fn stop(&mut self);
}

/// Opens and arms a session for `selector`.
///
/// Test builds with the `replay` feature use the deterministic replay source
/// when `HEAR_TEST_SOURCE` is set. Otherwise the native backend is used.
pub fn open(selector: &TargetSelector) -> Result<Box<dyn CaptureSession>> {
    #[cfg(feature = "replay")]
    if let Some(spec) = crate::replay::spec_from_env() {
        return crate::replay::open(&spec?, selector);
    }
    open_native(selector)
}

#[cfg(feature = "native")]
fn open_native(selector: &TargetSelector) -> Result<Box<dyn CaptureSession>> {
    crate::native::open(selector)
}

#[cfg(not(feature = "native"))]
fn open_native(_selector: &TargetSelector) -> Result<Box<dyn CaptureSession>> {
    Err(HearError::new(
        ErrorCode::Unsupported,
        "This build of hear has no native audio capture",
    )
    .with_hint("Install a release build of hear."))
}

/// The error for selectors the current build cannot honor yet.
pub fn unsupported_selector(selector: &TargetSelector) -> HearError {
    let what = match selector {
        TargetSelector::DefaultOutput => "default output capture",
        TargetSelector::Device(_) => "--device selection",
        TargetSelector::Application(_) => "--app selection",
        TargetSelector::Pid(_) => "--pid selection",
    };
    HearError::new(
        ErrorCode::Unsupported,
        format!("{what} is not supported on this platform yet"),
    )
    .with_hint("Record the default output by omitting --device, --app and --pid.")
}
