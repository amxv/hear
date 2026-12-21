//! The fixed-duration recorder.
//!
//! It drives an armed [`CaptureSession`] through the normalized PCM path into
//! a [`Sink`], enforces startup and stall deadlines, honors cancellation and
//! saves only a complete recording.

use std::time::{Duration, Instant};

use crate::block::StreamFormat;
use crate::cancel::CancelToken;
use crate::error::{ErrorCode, HearError, Result};
use crate::levels::LevelMeter;
use crate::normalize::Normalizer;
use crate::report::{CaptureReport, Levels};
use crate::session::{CaptureSession, SessionEvent};
use crate::sink::{Destination, Prepared, Sink, interrupted};
use crate::target::CaptureTarget;
use crate::time::{frames_to_seconds, seconds_to_frames};
use crate::{MAX_RECORD_SECONDS, MIN_RECORD_SECONDS, OUTPUT_SAMPLE_RATE};

/// Default wait for the first frame after the source is armed.
pub const STARTUP_DEADLINE: Duration = Duration::from_secs(5);
/// Default longest gap between frames once audio is flowing.
pub const STALL_DEADLINE: Duration = Duration::from_secs(5);
/// How often the recorder checks cancellation and deadlines while idle.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// A validated recording request.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordRequest {
    pub seconds: f64,
    /// Output channels: 1 (default) or 2 with `--stereo`.
    pub channels: u16,
    pub destination: Destination,
    pub startup_deadline: Duration,
    pub stall_deadline: Duration,
}

impl RecordRequest {
    /// Validates the duration and builds a request with default deadlines.
    pub fn new(seconds: f64, channels: u16, destination: Destination) -> Result<Self> {
        if !(MIN_RECORD_SECONDS..=MAX_RECORD_SECONDS).contains(&seconds) {
            return Err(HearError::invalid(format!(
                "Recording length must be {MIN_RECORD_SECONDS} to {MAX_RECORD_SECONDS} seconds, got {seconds}"
            ))
            .with_hint("Choose a duration from 0.01 to 1200 seconds."));
        }
        Ok(RecordRequest {
            seconds,
            channels,
            destination,
            startup_deadline: STARTUP_DEADLINE,
            stall_deadline: STALL_DEADLINE,
        })
    }

    /// Output frames to record.
    pub fn frames(&self) -> u64 {
        seconds_to_frames(self.seconds, OUTPUT_SAMPLE_RATE).max(1)
    }

    /// Checks the destination before any source is opened.
    pub fn prepare(&self, cancel: &CancelToken) -> Result<Prepared> {
        self.destination.prepare(self.channels, cancel)
    }
}

/// Receives lifecycle notifications while a recording runs.
pub trait RecordObserver {
    /// The source is armed and recording starts with the next frame. An error
    /// ends the recording, for example when the event consumer has gone away.
    fn ready(
        &mut self,
        target: &CaptureTarget,
        source: StreamFormat,
        request: &RecordRequest,
    ) -> Result<()>;
}

/// Records `request` from an armed session and saves it.
///
/// The session is stopped before anything is published. On any error, including
/// cancellation, nothing is saved.
pub fn record(
    request: &RecordRequest,
    prepared: Prepared,
    session: &mut dyn CaptureSession,
    cancel: &CancelToken,
    observer: &mut dyn RecordObserver,
) -> Result<CaptureReport> {
    let target = session.target().clone();
    let source = session.format();
    let result = capture(request, prepared, session, cancel, observer, source);
    session.stop();
    let (sink, levels) = result.map_err(|error| attach_target(error, &target))?;
    let frames = sink.frames();
    let clips = sink.save(cancel)?;
    Ok(CaptureReport {
        clips,
        target,
        source,
        requested_seconds: request.seconds,
        seconds: frames_to_seconds(frames, OUTPUT_SAMPLE_RATE),
        frames,
        levels,
        lost_frames: 0,
    })
}

fn capture(
    request: &RecordRequest,
    prepared: Prepared,
    session: &mut dyn CaptureSession,
    cancel: &CancelToken,
    observer: &mut dyn RecordObserver,
    source: StreamFormat,
) -> Result<(Sink, Levels)> {
    let mut normalizer = Normalizer::new(source, request.channels)?;
    let mut meter = LevelMeter::new(source.channels);
    let mut sink = prepared.start()?;
    let channels = usize::from(request.channels);
    let wanted = request.frames();
    let mut converted: Vec<i16> = Vec::new();
    let mut audible = false;

    observer.ready(session.target(), source, request)?;
    let armed_at = Instant::now();
    let mut last_frame_at: Option<Instant> = None;

    while sink.frames() < wanted {
        if cancel.is_cancelled() {
            return Err(interrupted());
        }
        match session.next_event(Instant::now() + POLL_INTERVAL) {
            SessionEvent::Block(block) => {
                if block.samples.is_empty() {
                    continue;
                }
                last_frame_at = Some(Instant::now());
                meter.push(&block.samples);
                converted.clear();
                normalizer.push(&block.samples, &mut converted);
                let remaining = (wanted - sink.frames()) as usize;
                let take = (converted.len() / channels).min(remaining) * channels;
                let kept = &converted[..take];
                audible |= kept.iter().any(|&sample| sample != 0);
                sink.write(kept, cancel)?;
            }
            SessionEvent::Loss { at_frame, frames } => {
                let count =
                    frames.map_or_else(|| "an unknown number of".to_owned(), |n| n.to_string());
                return Err(HearError::new(
                    ErrorCode::Discontinuity,
                    format!(
                        "The source lost {count} frames at {:.3} s",
                        frames_to_seconds(at_frame, source.sample_rate)
                    ),
                )
                .with_hint("The system could not keep up. Close busy applications and retry."));
            }
            SessionEvent::Ended => {
                return Err(HearError::new(
                    ErrorCode::BrokenSource,
                    format!(
                        "The source ended after {:.3} of {} seconds",
                        frames_to_seconds(sink.frames(), OUTPUT_SAMPLE_RATE),
                        request.seconds
                    ),
                )
                .with_hint("Check that the output device is still available and retry."));
            }
            SessionEvent::Failed(error) => return Err(error),
            SessionEvent::Idle => match last_frame_at {
                None if armed_at.elapsed() >= request.startup_deadline => {
                    return Err(HearError::new(
                        ErrorCode::NoFrames,
                        format!(
                            "The source armed but delivered no audio within {} seconds",
                            request.startup_deadline.as_secs_f64()
                        ),
                    )
                    .with_hint("Check that the output device is running and retry."));
                }
                Some(at) if at.elapsed() >= request.stall_deadline => {
                    return Err(HearError::new(
                        ErrorCode::BrokenSource,
                        format!(
                            "The source stopped delivering audio for {} seconds",
                            request.stall_deadline.as_secs_f64()
                        ),
                    )
                    .with_hint("Check that the output device is still available and retry."));
                }
                _ => {}
            },
        }
    }
    let levels = meter.report();
    if !audible && request.channels == 1 && levels.mono_cancellation {
        return Err(HearError::new(
            ErrorCode::Silence,
            "The source channels cancel each other in mono",
        )
        .with_hint("Record both channels with --stereo."));
    }
    if !audible {
        return Err(HearError::new(
            ErrorCode::Silence,
            "The recording contains only digital silence",
        )
        .with_hint(
            "Start playback before or right after the ready signal. If something was playing, check that this terminal may capture system audio.",
        ));
    }
    Ok((sink, levels))
}

fn attach_target(error: HearError, target: &CaptureTarget) -> HearError {
    if error.target.is_some() {
        error
    } else {
        error.with_target(target.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn rejects_out_of_range_durations() {
        let dir = Destination::Automatic {
            dir: PathBuf::from("/tmp"),
        };
        assert!(RecordRequest::new(0.009, 1, dir.clone()).is_err());
        assert!(RecordRequest::new(1200.001, 1, dir.clone()).is_err());
        assert!(RecordRequest::new(0.01, 1, dir.clone()).is_ok());
        assert!(RecordRequest::new(1200.0, 1, dir).is_ok());
    }
}
