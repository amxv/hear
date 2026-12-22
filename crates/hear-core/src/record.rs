//! Recording to files: a fixed length, or from a sound until silence.

use crate::analyze::{Analyzer, Change, Threshold};
use crate::block::StreamFormat;
use crate::cancel::CancelToken;
use crate::error::{ErrorCode, HearError, Result};
use crate::levels::LevelMeter;
use crate::live::{Feed, Observer, check_wait, with_session};
use crate::normalize::{Normalizer, quantize};
use crate::report::{CaptureReport, Levels};
use crate::session::CaptureSession;
use crate::sink::{Destination, Prepared, Sink, interrupted};
use crate::time::{frames_to_seconds, seconds_to_frames};
use crate::{MAX_RECORD_SECONDS, MIN_RECORD_SECONDS, OUTPUT_SAMPLE_RATE};

/// Audio kept from before a sound, in output frames: 250 ms.
const PRE_ROLL_FRAMES: u64 = OUTPUT_SAMPLE_RATE as u64 / 4;
/// Audio held while waiting for a sound. A sound is noticed up to 60 ms after
/// it began.
const HELD_FRAMES: usize = OUTPUT_SAMPLE_RATE as usize / 2;

/// When a recording ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Length {
    /// After this many seconds.
    Fixed(f64),
    /// It starts 250 ms before a sound and ends once every channel was quiet
    /// for `silence` seconds, which are part of it.
    UntilSilence {
        silence: f64,
        /// Most seconds from arming the source to the end of the silence.
        timeout: f64,
        threshold: Threshold,
    },
}

/// A validated recording request.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordRequest {
    pub length: Length,
    /// Output channels: 1 (default) or 2 with `--stereo`.
    pub channels: u16,
    pub destination: Destination,
}

impl RecordRequest {
    pub fn new(length: Length, channels: u16, destination: Destination) -> Result<Self> {
        match length {
            Length::Fixed(seconds) => {
                if !(MIN_RECORD_SECONDS..=MAX_RECORD_SECONDS).contains(&seconds) {
                    return Err(HearError::invalid(format!(
                        "Recording length must be {MIN_RECORD_SECONDS} to {MAX_RECORD_SECONDS} seconds, got {seconds}"
                    ))
                    .with_hint("Choose a duration from 0.01 to 1200 seconds."));
                }
            }
            Length::UntilSilence {
                silence, timeout, ..
            } => {
                check_wait(silence)?;
                check_wait(timeout)?;
                if silence >= timeout {
                    return Err(HearError::invalid(format!(
                        "{silence} seconds of silence cannot pass within a timeout of {timeout} seconds"
                    ))
                    .with_hint("Choose a longer --timeout or a shorter silence."));
                }
            }
        }
        Ok(RecordRequest {
            length,
            channels,
            destination,
        })
    }

    /// Checks the destination before any source is opened.
    pub fn prepare(&self, cancel: &CancelToken) -> Result<Prepared> {
        self.destination.prepare(self.channels, cancel)
    }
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
    observer: &mut dyn Observer,
) -> Result<CaptureReport> {
    let source = session.format();
    let take = with_session(session, |session| {
        let mut take = Take::new(source, request.channels, prepared.start()?)?;
        observer.ready(session.target(), source)?;
        let mut feed = Feed::new(session, cancel);
        match request.length {
            Length::Fixed(seconds) => take.fixed(seconds, &mut feed, cancel),
            Length::UntilSilence {
                silence,
                timeout,
                threshold,
            } => {
                let limits = Limits {
                    silence,
                    timeout,
                    threshold,
                };
                take.until_silence(&limits, &mut feed, cancel, observer)
            }
        }
        .map_err(|error| match error.code {
            ErrorCode::Interrupted => interrupted(),
            _ => error,
        })?;
        take.check_audible()?;
        Ok(take)
    })?;
    let frames = take.sink.frames();
    let clips = take.sink.save(cancel)?;
    Ok(CaptureReport {
        clips,
        target: session.target().clone(),
        source,
        requested_seconds: match request.length {
            Length::Fixed(seconds) => Some(seconds),
            Length::UntilSilence { .. } => None,
        },
        seconds: frames_to_seconds(frames, OUTPUT_SAMPLE_RATE),
        frames,
        levels: take.levels.report(),
        lost_frames: 0,
        sound_at_seconds: take.sound_at,
        silence_at_seconds: take.silence_at,
    })
}

struct Limits {
    silence: f64,
    timeout: f64,
    threshold: Threshold,
}

/// A recording in progress.
struct Take {
    source: StreamFormat,
    channels: usize,
    normalizer: Normalizer,
    normalized: Vec<f32>,
    /// Converted audio that is not written yet.
    held: Vec<i16>,
    sink: Sink,
    levels: LevelMeter,
    /// Whether anything but digital silence was written.
    audible: bool,
    sound_at: Option<f64>,
    silence_at: Option<f64>,
}

impl Take {
    fn new(source: StreamFormat, channels: u16, sink: Sink) -> Result<Take> {
        Ok(Take {
            source,
            channels: usize::from(channels),
            normalizer: Normalizer::new(source, channels)?,
            normalized: Vec::new(),
            held: Vec::new(),
            sink,
            levels: LevelMeter::new(source.channels),
            audible: false,
            sound_at: None,
            silence_at: None,
        })
    }

    fn fixed(&mut self, seconds: f64, feed: &mut Feed, cancel: &CancelToken) -> Result<()> {
        let wanted = seconds_to_frames(seconds, OUTPUT_SAMPLE_RATE).max(1);
        while self.sink.frames() < wanted {
            let block = feed.block()?;
            self.levels.push(&block.samples);
            self.convert(&block.samples, false);
            self.write_until(wanted, cancel)?;
        }
        Ok(())
    }

    fn until_silence(
        &mut self,
        limits: &Limits,
        feed: &mut Feed,
        cancel: &CancelToken,
        observer: &mut dyn Observer,
    ) -> Result<()> {
        let rate = self.source.sample_rate;
        let silence = seconds_to_frames(limits.silence, rate).max(1);
        let mut left = seconds_to_frames(limits.timeout, rate);
        let mut analyzer = Analyzer::new(self.source, limits.threshold);
        let mut windows = Vec::new();
        // Output position of the first held frame, until the sound begins.
        let mut held_from = 0_u64;
        while left > 0 {
            let block = feed.block()?;
            let frames = left.min(block.frames() as u64);
            left -= frames;
            let samples = &block.samples[..frames as usize * usize::from(self.source.channels)];
            self.convert(samples, false);
            windows.clear();
            analyzer.push(samples, &mut windows);
            for window in &windows {
                match &window.change {
                    Some(Change::Sound { at, levels }) => {
                        observer.sound(frames_to_seconds(*at, rate))?;
                        if self.sound_at.is_none() {
                            self.sound_at = Some(frames_to_seconds(*at, rate));
                            self.levels = levels.clone();
                            let start = to_output(*at, rate).saturating_sub(PRE_ROLL_FRAMES);
                            let start = start.max(held_from);
                            self.held
                                .drain(..(start - held_from) as usize * self.channels);
                            held_from = start;
                            self.sink.start_at(start);
                            continue;
                        }
                    }
                    Some(Change::Quiet { at }) if self.sound_at.is_some() => {
                        observer.quiet(frames_to_seconds(*at, rate))?;
                    }
                    _ => {}
                }
                if self.sound_at.is_none() {
                    continue;
                }
                self.levels.merge(&window.levels);
                if let Some(since) = window.quiet_since
                    && window.end() - since >= silence
                {
                    self.silence_at = Some(frames_to_seconds(since, rate));
                    self.convert(&[], true);
                    return self.write_until(to_output(since + silence, rate) - held_from, cancel);
                }
            }
            if self.sound_at.is_some() {
                self.write_until(u64::MAX, cancel)?;
            } else {
                let extra = (self.held.len() / self.channels).saturating_sub(HELD_FRAMES);
                self.held.drain(..extra * self.channels);
                held_from += extra as u64;
            }
        }
        Err(timed_out(limits, self.sound_at))
    }

    /// Appends source frames to the held audio. `last` also takes what the
    /// resampler still holds.
    fn convert(&mut self, samples: &[f32], last: bool) {
        self.normalized.clear();
        self.normalizer.push(samples, &mut self.normalized);
        if last {
            self.normalizer.finish(&mut self.normalized);
        }
        self.held
            .extend(self.normalized.iter().map(|&sample| quantize(sample)));
    }

    /// Writes held audio until the recording is `total` frames long.
    fn write_until(&mut self, total: u64, cancel: &CancelToken) -> Result<()> {
        let held = self.held.len() / self.channels;
        let frames = (total - self.sink.frames()).min(held as u64) as usize;
        let samples = &self.held[..frames * self.channels];
        self.audible |= samples.iter().any(|&sample| sample != 0);
        self.sink.write(samples, cancel)?;
        self.held.clear();
        Ok(())
    }

    fn check_audible(&self) -> Result<()> {
        if self.audible {
            return Ok(());
        }
        let Levels {
            mono_cancellation, ..
        } = self.levels.report();
        if self.channels == 1 && mono_cancellation {
            return Err(HearError::new(
                ErrorCode::Silence,
                "The source channels cancel each other in mono",
            )
            .with_hint("Record both channels with --stereo."));
        }
        Err(HearError::new(
            ErrorCode::Silence,
            "The recording contains only digital silence",
        )
        .with_hint(
            "Start playback before or right after the ready signal. If something was playing, check that this terminal may capture system audio.",
        ))
    }
}

fn timed_out(limits: &Limits, sound_at: Option<f64>) -> HearError {
    let Limits {
        silence, timeout, ..
    } = limits;
    match sound_at {
        None => HearError::new(
            ErrorCode::Timeout,
            format!("No sound began within {timeout} seconds; nothing was saved"),
        )
        .with_hint("Start playback after the ready event, or allow more time with --timeout."),
        Some(at) => HearError::new(
            ErrorCode::Timeout,
            format!(
                "Sound began at {at:.3} s, but {silence} seconds of silence did not follow within {timeout} seconds; nothing was saved"
            ),
        )
        .with_hint("Allow more time with --timeout, or record a fixed length.")
        .with_sound_at(at),
    }
}

/// The output frame at the time of a source frame.
fn to_output(frame: u64, rate: u32) -> u64 {
    let scaled = u128::from(frame) * u128::from(OUTPUT_SAMPLE_RATE);
    ((scaled + u128::from(rate / 2)) / u128::from(rate)) as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn accepts(length: Length) -> bool {
        let dir = Destination::Automatic {
            dir: PathBuf::from("/tmp"),
        };
        RecordRequest::new(length, 1, dir).is_ok()
    }

    #[test]
    fn rejects_out_of_range_durations() {
        for (seconds, valid) in [
            (0.009, false),
            (0.01, true),
            (1200.0, true),
            (1200.001, false),
        ] {
            assert_eq!(accepts(Length::Fixed(seconds)), valid, "{seconds}");
        }
        for (silence, timeout, valid) in [
            (3.0, 60.0, true),
            (0.05, 60.0, false),
            (3.0, 1200.1, false),
            (5.0, 5.0, false),
        ] {
            let length = Length::UntilSilence {
                silence,
                timeout,
                threshold: Threshold::default(),
            };
            assert_eq!(accepts(length), valid, "{silence} {timeout}");
        }
    }
}
