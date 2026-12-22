//! What every live operation shares: the notifications it gives while it runs
//! and how it takes audio from a session.

use std::time::{Duration, Instant};

use crate::MAX_RECORD_SECONDS;
use crate::block::{AudioBlock, StreamFormat};
use crate::cancel::CancelToken;
use crate::error::{ErrorCode, HearError, Result};
use crate::report::ChannelLevel;
use crate::session::{CaptureSession, SessionEvent};
use crate::target::CaptureTarget;
use crate::time::frames_to_seconds;

/// How long an armed source may take to deliver its first frame.
const STARTUP_DEADLINE: Duration = Duration::from_secs(5);
/// How long a running source may deliver nothing before the operation fails.
pub(crate) const STALL_DEADLINE: Duration = Duration::from_secs(5);
/// How often cancellation and deadlines are checked while nothing arrives.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Shortest and default time to wait for a sound or for silence, in seconds.
pub const MIN_WAIT_SECONDS: f64 = 0.1;
pub const DEFAULT_WAIT_SECONDS: f64 = 60.0;

/// Levels of the original channels over a short period.
#[derive(Debug, Clone, PartialEq)]
pub struct LevelReading {
    pub at_seconds: f64,
    pub seconds: f64,
    pub channels: Vec<ChannelLevel>,
    /// Whether any channel was above the threshold for sound.
    pub audible: bool,
    pub clipping: bool,
}

/// Is told what a live operation does while it runs. Positions are seconds
/// since the source was armed. An error ends the operation, for example when
/// nobody reads the notifications any more.
pub trait Observer {
    /// The source is armed and the next frame counts.
    fn ready(&mut self, target: &CaptureTarget, source: StreamFormat) -> Result<()>;

    /// Sound began.
    fn sound(&mut self, _at_seconds: f64) -> Result<()> {
        Ok(())
    }

    /// Every channel became quiet.
    fn quiet(&mut self, _at_seconds: f64) -> Result<()> {
        Ok(())
    }

    fn level(&mut self, _reading: &LevelReading) -> Result<()> {
        Ok(())
    }

    /// The source lost frames, and the operation goes on.
    fn loss(&mut self, _at_seconds: f64, _frames: Option<u64>) -> Result<()> {
        Ok(())
    }
}

/// Runs an operation on a session, releases the source and names the target in
/// any error.
pub(crate) fn with_session<T>(
    session: &mut dyn CaptureSession,
    operation: impl FnOnce(&mut dyn CaptureSession) -> Result<T>,
) -> Result<T> {
    let result = operation(session);
    session.stop();
    result.map_err(|error| {
        if error.target.is_some() {
            error
        } else {
            error.with_target(session.target().clone())
        }
    })
}

/// Checks how long an operation may wait for what it is asked to observe.
pub(crate) fn check_wait(seconds: f64) -> Result<()> {
    if (MIN_WAIT_SECONDS..=MAX_RECORD_SECONDS).contains(&seconds) {
        return Ok(());
    }
    Err(HearError::invalid(format!(
        "The time to wait must be {MIN_WAIT_SECONDS} to {MAX_RECORD_SECONDS} seconds, got {seconds}"
    ))
    .with_hint("Choose a time such as 5, 30s or 2:00."))
}

/// What a source did next.
pub(crate) enum Step {
    Block(AudioBlock),
    Loss { at_frame: u64, frames: Option<u64> },
}

/// Takes audio from a session. Everything after which nothing more can come is
/// an error: cancellation, a failure, an end, and a source that stays away for
/// so long that its silence proves nothing.
pub(crate) struct Feed<'a> {
    session: &'a mut dyn CaptureSession,
    cancel: &'a CancelToken,
    waiting_since: Instant,
    started: bool,
    frames: u64,
}

impl<'a> Feed<'a> {
    /// Starts the deadlines. Announce readiness first.
    pub(crate) fn new(session: &'a mut dyn CaptureSession, cancel: &'a CancelToken) -> Self {
        Feed {
            session,
            cancel,
            waiting_since: Instant::now(),
            started: false,
            frames: 0,
        }
    }

    pub(crate) fn next(&mut self) -> Result<Step> {
        loop {
            if self.cancel.is_cancelled() {
                return Err(HearError::new(ErrorCode::Interrupted, "Interrupted"));
            }
            match self.session.next_event(Instant::now() + POLL_INTERVAL) {
                SessionEvent::Block(block) if block.samples.is_empty() => {}
                SessionEvent::Block(block) => {
                    self.started = true;
                    self.waiting_since = Instant::now();
                    self.frames += block.frames() as u64;
                    return Ok(Step::Block(block));
                }
                SessionEvent::Loss { at_frame, frames } => {
                    self.waiting_since = Instant::now();
                    return Ok(Step::Loss { at_frame, frames });
                }
                SessionEvent::Failed(error) => return Err(error),
                SessionEvent::Ended => {
                    let seconds = frames_to_seconds(self.frames, self.session.format().sample_rate);
                    return Err(broken(format!(
                        "The source ended after {seconds:.3} seconds"
                    )));
                }
                SessionEvent::Idle => self.check_deadline()?,
            }
        }
    }

    /// The next audio, for operations that cannot go on after a loss.
    pub(crate) fn block(&mut self) -> Result<AudioBlock> {
        match self.next()? {
            Step::Block(block) => Ok(block),
            Step::Loss { at_frame, frames } => {
                Err(lost(at_frame, frames, self.session.format().sample_rate))
            }
        }
    }

    fn check_deadline(&self) -> Result<()> {
        let waited = self.waiting_since.elapsed();
        if !self.started && waited >= STARTUP_DEADLINE {
            return Err(HearError::new(
                ErrorCode::NoFrames,
                format!(
                    "The source armed but delivered no audio within {} seconds",
                    STARTUP_DEADLINE.as_secs()
                ),
            )
            .with_hint("Check that the output device is running and retry."));
        }
        if self.started && waited >= STALL_DEADLINE {
            return Err(broken(format!(
                "The source stopped delivering audio for {} seconds",
                STALL_DEADLINE.as_secs()
            )));
        }
        Ok(())
    }
}

fn broken(message: String) -> HearError {
    HearError::new(ErrorCode::BrokenSource, message)
        .with_hint("Check that the output device is still available and retry.")
}

fn lost(at_frame: u64, frames: Option<u64>, rate: u32) -> HearError {
    let count = frames.map_or_else(|| "an unknown number of".to_owned(), |n| n.to_string());
    HearError::new(
        ErrorCode::Discontinuity,
        format!(
            "The source lost {count} frames at {:.3} s",
            frames_to_seconds(at_frame, rate)
        ),
    )
    .with_hint("The system could not keep up. Close busy applications and retry.")
}
