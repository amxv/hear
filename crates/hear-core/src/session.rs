//! The capture session lifecycle shared by every backend.
//!
//! A session is opened from a [`TargetSelector`]. A successfully opened
//! session is *armed*: the source is pinned and running, and the caller may
//! announce readiness before any audible sample arrives. The caller then
//! pulls [`SessionEvent`]s until it has what it needs and calls
//! [`CaptureSession::stop`]. Dropping a session also releases the source.
//!
//! # Idle sources
//!
//! An application or output that plays nothing may deliver no frames at all.
//! While its target is alive, that time still passes: a session delivers it as
//! ordinary blocks of silence, so positions follow the clock and a fixed take
//! ends on schedule. A session delivers such silence only up to a moment at
//! which it confirmed that the target still exists and is quiet, and that the
//! audio service still answers. The same goes for digital silence from a system
//! that also delivers it for a target that is gone. It never covers time in which
//! hear itself was held up: that is a loss. A target that is gone ends the session
//! as `target_lost`, and one whose state is unknown delivers [`SessionEvent::Idle`]
//! until the caller's own limit. If audio returns after a longer doubt, the time
//! between is a loss.

use std::time::Instant;

use crate::block::{AudioBlock, StreamFormat};
use crate::cancel::CancelToken;
use crate::error::{HearError, Result};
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
    /// The source failed or its target is gone (`target_lost`). The session
    /// delivers nothing further.
    Failed(HearError),
    /// Nothing arrived before the deadline, not even confirmed silence. This
    /// says nothing about what the source played.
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

/// Prepares this process for native capture. Call it first in `main`, before any
/// thread or signal handler: on Linux it starts the program again, with the same
/// process ID and arguments, because PipeWire reads how to treat hear's streams
/// from the environment.
pub fn prepare_process() {
    #[cfg(feature = "native")]
    crate::native::prepare_process();
}

/// Opens and arms a session for `selector`.
///
/// This can take as long as someone needs to answer a permission prompt, so
/// `cancel` ends the wait.
///
/// Test builds with the `replay` feature use the deterministic replay source
/// when `HEAR_TEST_SOURCE` is set. Otherwise the native backend is used.
pub fn open(selector: &TargetSelector, cancel: &CancelToken) -> Result<Box<dyn CaptureSession>> {
    #[cfg(feature = "replay")]
    if let Some(spec) = crate::replay::spec_from_env() {
        return crate::replay::open(&spec?, selector);
    }
    open_native(selector, cancel)
}

#[cfg(feature = "native")]
fn open_native(selector: &TargetSelector, cancel: &CancelToken) -> Result<Box<dyn CaptureSession>> {
    crate::native::open(selector, cancel)
}

#[cfg(not(feature = "native"))]
fn open_native(
    _selector: &TargetSelector,
    _cancel: &CancelToken,
) -> Result<Box<dyn CaptureSession>> {
    Err(no_native_capture())
}

#[cfg(not(feature = "native"))]
pub(crate) fn no_native_capture() -> HearError {
    HearError::new(
        crate::error::ErrorCode::Unsupported,
        "This build of hear has no native audio capture",
    )
    .with_hint("Install a release build of hear.")
}
