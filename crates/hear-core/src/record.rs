//! The fixed-duration recorder.
//!
//! It validates the destination, drives an armed [`CaptureSession`] through
//! the normalized PCM path into staged WAV clips, enforces startup and stall
//! deadlines, honors cancellation and publishes the clips only after every
//! one is complete.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::block::StreamFormat;
use crate::cancel::CancelToken;
use crate::error::{ErrorCode, HearError, Result};
use crate::levels::LevelMeter;
use crate::normalize::Normalizer;
use crate::publish::{self, Publication, Staging};
use crate::report::{CaptureReport, Clip};
use crate::session::{CaptureSession, SessionEvent};
use crate::target::CaptureTarget;
use crate::time::{frames_to_seconds, seconds_to_frames};
use crate::writer::{ClipWriter, StagedClip};
use crate::{
    AUTO_MONO_FILE_SECONDS, AUTO_STEREO_FILE_SECONDS, MAX_RECORD_SECONDS, MIN_RECORD_SECONDS,
    OUTPUT_SAMPLE_RATE,
};

/// Default wait for the first frame after the source is armed.
pub const STARTUP_DEADLINE: Duration = Duration::from_secs(5);
/// Default longest gap between frames once audio is flowing.
pub const STALL_DEADLINE: Duration = Duration::from_secs(5);
/// How often the recorder checks cancellation and deadlines while idle.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Where a recording goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    /// Generated `hear-<id>.wav` names in `dir`, split into files of at most
    /// 540 s (mono) or 270 s (stereo).
    Automatic { dir: PathBuf },
    /// Exactly one user-named WAV file, however long.
    File(PathBuf),
}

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

    /// Largest frame count per automatic file, or `None` for a named file.
    pub fn frames_per_file(&self) -> Option<u64> {
        match self.destination {
            Destination::Automatic { .. } => {
                let seconds = if self.channels == 2 {
                    AUTO_STEREO_FILE_SECONDS
                } else {
                    AUTO_MONO_FILE_SECONDS
                };
                Some(seconds * u64::from(OUTPUT_SAMPLE_RATE))
            }
            Destination::File(_) => None,
        }
    }

    /// Checks the destination before any source is opened and creates the
    /// private staging directory next to it.
    pub fn prepare(&self) -> Result<Staging> {
        let dir = match &self.destination {
            Destination::Automatic { dir } => dir.clone(),
            Destination::File(path) => {
                if fs::symlink_metadata(path).is_ok() {
                    return Err(publish::output_exists(path));
                }
                path.parent().map(Path::to_path_buf).unwrap_or_default()
            }
        };
        if let Destination::File(path) = &self.destination {
            check_extension(path)?;
        }
        match fs::metadata(&dir) {
            Ok(metadata) if metadata.is_dir() => {}
            _ => {
                return Err(HearError::invalid(format!(
                    "Output directory {} does not exist",
                    dir.display()
                ))
                .with_hint("Create the directory first or choose another output path.")
                .with_path(&dir));
            }
        }
        Staging::create_in(&dir)
    }
}

/// Named recordings are WAV only until compressed export exists.
fn check_extension(path: &Path) -> Result<()> {
    const COMPRESSED: [&str; 8] = ["mp3", "m4a", "aac", "flac", "ogg", "opus", "webm", "aiff"];
    let extension = path
        .extension()
        .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if extension == "wav" {
        return Ok(());
    }
    let error = if COMPRESSED.contains(&extension.as_str()) {
        HearError::new(
            ErrorCode::Unsupported,
            format!("Recording to .{extension} is not supported yet"),
        )
    } else {
        HearError::invalid(format!(
            "{} does not name a supported recording format",
            path.display()
        ))
    };
    Err(error
        .with_hint("Use an output path that ends in .wav.")
        .with_path(path))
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

/// Records `request` from an armed session into `staging` and publishes it.
///
/// The session is stopped before publication. On any error, including
/// cancellation, nothing is published and staged files are removed when
/// `staging` drops.
pub fn record(
    request: &RecordRequest,
    staging: Staging,
    session: &mut dyn CaptureSession,
    cancel: &CancelToken,
    observer: &mut dyn RecordObserver,
) -> Result<CaptureReport> {
    let target = session.target().clone();
    let source = session.format();
    let result = capture(request, &staging, session, cancel, observer, source);
    session.stop();
    let (staged, levels) = result.map_err(|error| attach_target(error, &target))?;
    if cancel.is_cancelled() {
        return Err(interrupted());
    }
    let clips = publish_clips(request, &staged)?;
    let frames = clips.iter().map(|clip| clip.frames).sum();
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
    staging: &Staging,
    session: &mut dyn CaptureSession,
    cancel: &CancelToken,
    observer: &mut dyn RecordObserver,
    source: StreamFormat,
) -> Result<(Vec<StagedClip>, crate::report::Levels)> {
    let mut normalizer = Normalizer::new(source, request.channels)?;
    let mut meter = LevelMeter::new(source.channels);
    let mut writer = ClipWriter::new(staging, request.channels, request.frames_per_file());
    let channels = usize::from(request.channels);
    let wanted = request.frames();
    let mut converted: Vec<i16> = Vec::new();
    let mut audible = false;

    observer.ready(session.target(), source, request)?;
    let armed_at = Instant::now();
    let mut last_frame_at: Option<Instant> = None;

    while writer.total_frames() < wanted {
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
                let remaining = (wanted - writer.total_frames()) as usize;
                let take = (converted.len() / channels).min(remaining) * channels;
                let kept = &converted[..take];
                audible |= kept.iter().any(|&sample| sample != 0);
                writer.write(kept)?;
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
                        frames_to_seconds(writer.total_frames(), OUTPUT_SAMPLE_RATE),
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
    let staged = writer.finish()?;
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
    Ok((staged, levels))
}

fn publish_clips(request: &RecordRequest, staged: &[StagedClip]) -> Result<Vec<Clip>> {
    let destinations: Vec<PathBuf> = match &request.destination {
        Destination::File(path) => vec![path.clone()],
        Destination::Automatic { dir } => {
            let id = publish::random_id();
            if staged.len() == 1 {
                vec![dir.join(format!("hear-{id}.wav"))]
            } else {
                (1..=staged.len())
                    .map(|index| dir.join(format!("hear-{id}-{index}.wav")))
                    .collect()
            }
        }
    };
    let items: Vec<Publication> = staged
        .iter()
        .zip(&destinations)
        .map(|(clip, destination)| Publication {
            staged: clip.path.clone(),
            destination: destination.clone(),
        })
        .collect();
    publish::publish(&items)?;
    Ok(staged
        .iter()
        .zip(destinations)
        .map(|(clip, path)| Clip {
            path,
            bytes: clip.bytes(),
            seconds: frames_to_seconds(clip.frames, OUTPUT_SAMPLE_RATE),
            frames: clip.frames,
            codec: "pcm_s16le".to_owned(),
            sample_rate: OUTPUT_SAMPLE_RATE,
            channels: clip.channels,
            tags: BTreeMap::new(),
            start_seconds: frames_to_seconds(clip.start_frame, OUTPUT_SAMPLE_RATE),
        })
        .collect())
}

fn interrupted() -> HearError {
    HearError::new(
        ErrorCode::Interrupted,
        "Recording interrupted; nothing was saved",
    )
    .with_hint("Run the command again to record.")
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

    #[test]
    fn automatic_files_fit_the_listener_cap() {
        let cap = 50 * 1024 * 1024;
        for channels in [1_u16, 2] {
            let request = RecordRequest::new(
                1200.0,
                channels,
                Destination::Automatic {
                    dir: PathBuf::from("/tmp"),
                },
            )
            .unwrap();
            let frames = request.frames_per_file().unwrap();
            let bytes = crate::writer::WAV_HEADER_BYTES + frames * u64::from(channels) * 2;
            assert!(
                bytes + 512 * 1024 < cap,
                "{channels} channels: {bytes} bytes"
            );
        }
    }
}
