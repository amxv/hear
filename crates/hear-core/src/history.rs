//! The recent past of a source, kept in memory.
//!
//! [`watch`] fills a [`History`] of fixed length, and any other thread can take
//! an [`Excerpt`] of its newest part at any time. Taking one copies at most 100 ms
//! of audio, so it never holds up the source. An excerpt stays as it was however
//! long its reader takes: the audio it still needs is given up only by it.
//!
//! Nothing here touches a file until [`Excerpt::save`].

use std::collections::VecDeque;
use std::convert::Infallible;
use std::ops::Deref;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::OUTPUT_SAMPLE_RATE;
use crate::block::StreamFormat;
use crate::cancel::CancelToken;
use crate::error::{ErrorCode, HearError, Result};
use crate::levels::LevelMeter;
use crate::live::{Feed, Observer, Step, with_session};
use crate::normalize::{Normalizer, map_channels, quantize};
use crate::report::CaptureReport;
use crate::session::CaptureSession;
use crate::sink::{Prepared, cancelled_in_mono};
use crate::target::CaptureTarget;
use crate::time::{frames_to_seconds, seconds_to_frames, to_output_frame};

/// Channels of the history. A mono source is on both.
pub const HISTORY_CHANNELS: u16 = 2;
/// Shortest and longest history, in seconds.
pub const MIN_HISTORY_SECONDS: f64 = 1.0;
pub const MAX_HISTORY_SECONDS: f64 = 300.0;

const CHANNELS: usize = HISTORY_CHANNELS as usize;
/// Frames per piece: 100 ms. The history gives up its oldest audio in these.
const PIECE_FRAMES: usize = OUTPUT_SAMPLE_RATE as usize / 10;
const PIECE_SAMPLES: usize = PIECE_FRAMES * CHANNELS;

/// The newest 48 kHz stereo PCM16 of a source.
pub struct History {
    ring: Mutex<Ring>,
    /// Most frames an excerpt can have.
    frames: u64,
}

struct Ring {
    /// Complete pieces, oldest first.
    pieces: VecDeque<Arc<Vec<i16>>>,
    /// The piece being filled.
    open: Vec<i16>,
    /// Most complete pieces kept.
    limit: usize,
    /// Position after the newest frame, in output frames since the source was
    /// armed.
    end: u64,
    losses: u64,
}

/// What a history holds right now. Positions are seconds since the source was
/// armed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fill {
    pub available_seconds: f64,
    pub end_seconds: f64,
    /// How often the source lost audio. Each loss discarded what came before.
    pub losses: u64,
}

impl History {
    pub fn new(seconds: f64) -> Result<History> {
        if !(MIN_HISTORY_SECONDS..=MAX_HISTORY_SECONDS).contains(&seconds) {
            return Err(HearError::invalid(format!(
                "A watch keeps {MIN_HISTORY_SECONDS} to {MAX_HISTORY_SECONDS} seconds, got {seconds}"
            ))
            .with_hint("Choose a buffer such as 60, 90s or 5:00."));
        }
        let frames = seconds_to_frames(seconds, OUTPUT_SAMPLE_RATE);
        // One more than needed, because the oldest goes as a whole.
        let limit = (frames as usize).div_ceil(PIECE_FRAMES) + 1;
        Ok(History {
            ring: Mutex::new(Ring {
                pieces: VecDeque::with_capacity(limit),
                open: Vec::with_capacity(PIECE_SAMPLES),
                limit,
                end: 0,
                losses: 0,
            }),
            frames,
        })
    }

    pub fn seconds(&self) -> f64 {
        frames_to_seconds(self.frames, OUTPUT_SAMPLE_RATE)
    }

    pub fn fill(&self) -> Fill {
        let ring = self.lock();
        Fill {
            available_seconds: self.available(&ring),
            end_seconds: frames_to_seconds(ring.end, OUTPUT_SAMPLE_RATE),
            losses: ring.losses,
        }
    }

    /// The newest `frames` frames, up to this moment.
    pub fn last(&self, frames: u64) -> Result<Excerpt> {
        let ring = self.lock();
        if frames > ring.held().min(self.frames) {
            let available = self.available(&ring);
            return Err(insufficient(frames, available, self.seconds()));
        }
        let mut pieces: VecDeque<_> = ring.pieces.iter().cloned().collect();
        if !ring.open.is_empty() {
            pieces.push_back(Arc::new(ring.open.clone()));
        }
        let mut skip = (ring.held() - frames) as usize;
        while pieces
            .front()
            .is_some_and(|piece| piece.len() / CHANNELS <= skip)
        {
            skip -= pieces.pop_front().map_or(0, |piece| piece.len() / CHANNELS);
        }
        Ok(Excerpt {
            pieces,
            skip: skip * CHANNELS,
            start_frame: ring.end - frames,
            frames,
        })
    }

    /// Appends interleaved frames.
    fn push(&self, mut samples: &[i16]) {
        let mut ring = self.lock();
        ring.end += (samples.len() / CHANNELS) as u64;
        while !samples.is_empty() {
            let room = PIECE_SAMPLES - ring.open.len();
            let (now, later) = samples.split_at(room.min(samples.len()));
            ring.open.extend_from_slice(now);
            samples = later;
            if ring.open.len() == PIECE_SAMPLES {
                ring.complete_piece();
            }
        }
    }

    /// Discards everything, because audio is missing after it.
    fn lose(&self) {
        let mut ring = self.lock();
        ring.pieces.clear();
        ring.open.clear();
        ring.losses += 1;
    }

    /// Continues an empty history at `frame`.
    fn resume_at(&self, frame: u64) {
        self.lock().end = frame;
    }

    /// Rounded down, so that asking for this much succeeds.
    fn available(&self, ring: &Ring) -> f64 {
        let frames = ring.held().min(self.frames);
        (frames_to_seconds(frames, OUTPUT_SAMPLE_RATE) * 1000.0).floor() / 1000.0
    }

    fn lock(&self) -> MutexGuard<'_, Ring> {
        self.ring.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Ring {
    /// Frames held, all without a gap.
    fn held(&self) -> u64 {
        ((self.pieces.len() * PIECE_SAMPLES + self.open.len()) / CHANNELS) as u64
    }

    fn complete_piece(&mut self) {
        // The memory of the oldest piece is used again, unless an excerpt still
        // needs it.
        let next = if self.pieces.len() == self.limit {
            self.pieces
                .pop_front()
                .and_then(|oldest| Arc::try_unwrap(oldest).ok())
        } else {
            None
        };
        let mut next = next.unwrap_or_else(|| Vec::with_capacity(PIECE_SAMPLES));
        next.clear();
        let full = std::mem::replace(&mut self.open, next);
        self.pieces.push_back(Arc::new(full));
    }
}

fn insufficient(frames: u64, available: f64, buffer: f64) -> HearError {
    let asked = frames_to_seconds(frames, OUTPUT_SAMPLE_RATE);
    let hint = if asked > buffer {
        format!(
            "This watch keeps {buffer} seconds. Ask for less, or start one with a longer --buffer."
        )
    } else {
        "Ask for less, or wait until the watch has heard more.".to_owned()
    };
    HearError::new(
        ErrorCode::InsufficientHistory,
        format!("{asked} seconds were asked for, but the watch holds {available}"),
    )
    .with_hint(hint)
    .with_available_seconds(available)
}

/// A part of a history that no longer changes.
#[derive(Debug)]
pub struct Excerpt {
    pieces: VecDeque<Arc<Vec<i16>>>,
    /// Samples of the first piece that come before the excerpt.
    skip: usize,
    /// Position of the first frame, in output frames since the source was armed.
    pub start_frame: u64,
    pub frames: u64,
}

impl Excerpt {
    /// An excerpt that arrived from elsewhere as interleaved stereo.
    pub fn from_samples(samples: Vec<i16>, start_frame: u64) -> Excerpt {
        Excerpt {
            frames: (samples.len() / CHANNELS) as u64,
            pieces: VecDeque::from([Arc::new(samples)]),
            skip: 0,
            start_frame,
        }
    }

    /// Saves the excerpt like a recording of `source` from `target`.
    /// `channels` is what `prepared` was made for. Levels are those of the kept
    /// channels, before any downmix.
    pub fn save(
        self,
        prepared: Prepared,
        channels: u16,
        (target, source): (CaptureTarget, StreamFormat),
        cancel: &CancelToken,
    ) -> Result<CaptureReport> {
        let mut sink = prepared.start()?;
        sink.start_at(self.start_frame);
        // The two channels of a mono source are the same.
        let measured = source.channels.clamp(1, HISTORY_CHANNELS);
        let mut levels = LevelMeter::new(measured);
        let (mut original, mut mapped) = (Vec::new(), Vec::new());
        let mut output: Vec<i16> = Vec::new();
        let mut audible = false;
        for piece in self {
            original.clear();
            original.extend(piece.iter().map(|&sample| f32::from(sample) / 32_768.0));
            mapped.clear();
            map_channels(&original, CHANNELS, usize::from(measured), &mut mapped);
            levels.push(&mapped);
            mapped.clear();
            map_channels(&original, CHANNELS, usize::from(channels), &mut mapped);
            output.clear();
            output.extend(mapped.iter().map(|&sample| quantize(sample)));
            audible |= output.iter().any(|&sample| sample != 0);
            sink.write(&output, cancel)?;
        }
        let levels = levels.report();
        let frames = sink.frames();
        let seconds = frames_to_seconds(frames, OUTPUT_SAMPLE_RATE);
        if !audible {
            let error = cancelled_in_mono(channels, &levels).unwrap_or_else(|| {
                HearError::new(
                    ErrorCode::Silence,
                    format!("Nothing played in the last {seconds} seconds"),
                )
                .with_hint("Ask for more, or again once something has played.")
            });
            return Err(error.with_target(target));
        }
        Ok(CaptureReport {
            clips: sink.save(cancel)?,
            target,
            source,
            requested_seconds: Some(seconds),
            seconds,
            frames,
            levels,
            lost_frames: 0,
            sound_at_seconds: None,
            silence_at_seconds: None,
        })
    }
}

impl Iterator for Excerpt {
    type Item = Piece;

    /// The next part. What it needs is released with it.
    fn next(&mut self) -> Option<Piece> {
        let samples = self.pieces.pop_front()?;
        let skip = std::mem::take(&mut self.skip);
        Some(Piece { samples, skip })
    }
}

/// Interleaved samples of an excerpt.
pub struct Piece {
    samples: Arc<Vec<i16>>,
    skip: usize,
}

impl Deref for Piece {
    type Target = [i16];

    fn deref(&self) -> &[i16] {
        &self.samples[self.skip..]
    }
}

/// Keeps the newest audio of an armed session in `history` until something ends
/// it, which is always an error: cancellation, or a source that is gone.
///
/// Lost audio discards what came before it, so a history never hides a gap.
pub fn watch(
    session: &mut dyn CaptureSession,
    history: &History,
    cancel: &CancelToken,
    observer: &mut dyn Observer,
) -> Result<Infallible> {
    with_session(session, |session| {
        let format = session.format();
        let rate = format.sample_rate;
        let mut normalizer = Normalizer::new(format, HISTORY_CHANNELS)?;
        let mut normalized = Vec::new();
        let mut samples: Vec<i16> = Vec::new();
        let mut resuming = false;
        observer.ready(session.target(), format)?;
        let mut feed = Feed::new(session, cancel);
        loop {
            match feed.next()? {
                Step::Loss { at_frame, frames } => {
                    history.lose();
                    normalizer = Normalizer::new(format, HISTORY_CHANNELS)?;
                    resuming = true;
                    observer.loss(frames_to_seconds(at_frame, rate), frames)?;
                }
                Step::Block(block) => {
                    if resuming {
                        history.resume_at(to_output_frame(block.start_frame, rate));
                        resuming = false;
                    }
                    normalized.clear();
                    normalizer.push(&block.samples, &mut normalized);
                    samples.clear();
                    samples.extend(normalized.iter().map(|&sample| quantize(sample)));
                    history.push(&samples);
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frame `n` carries `n` across its two samples.
    fn marked(from: u64, frames: u64) -> Vec<i16> {
        (from..from + frames)
            .flat_map(|n| [(n >> 15) as i16, (n & 0x7fff) as i16])
            .collect()
    }

    fn collect(excerpt: Excerpt) -> Vec<i16> {
        excerpt.flat_map(|piece| piece.to_vec()).collect()
    }

    #[test]
    fn excerpts_are_exact_across_many_wraps() {
        let history = History::new(1.0).unwrap();
        let mut end = 0;
        // Block sizes that fall on and between piece boundaries.
        for block in [1, 479, 480, 4799, 4800, 4801, 13_000, 100_000]
            .into_iter()
            .cycle()
            .take(80)
        {
            history.push(&marked(end, block));
            end += block;
            for frames in [1, 4799, 4800, 4801, 47_999, 48_000] {
                if frames > end {
                    assert!(history.last(frames).is_err());
                    continue;
                }
                let excerpt = history.last(frames).unwrap();
                assert_eq!(excerpt.start_frame, end - frames);
                assert!(collect(excerpt) == marked(end - frames, frames), "{end}");
            }
            assert!(history.lock().pieces.len() <= 11);
        }
        assert!(end > 25 * 48_000);
        let error = history.last(48_001).unwrap_err();
        assert_eq!(error.code, ErrorCode::InsufficientHistory);
        assert_eq!(error.available_seconds, Some(1.0));
    }

    #[test]
    fn excerpts_outlive_what_the_history_gives_up() {
        let history = History::new(1.0).unwrap();
        history.push(&marked(0, 60_000));
        let kept = history.last(48_000).unwrap();
        let overlapping = history.last(24_000).unwrap();
        history.push(&marked(60_000, 480_000));
        history.lose();
        assert!(collect(kept) == marked(12_000, 48_000));
        assert!(collect(overlapping) == marked(36_000, 24_000));
    }

    #[test]
    fn a_full_history_uses_its_memory_again() {
        let history = History::new(1.0).unwrap();
        history.push(&marked(0, 100_000));
        let addresses = || {
            let ring = history.lock();
            let mut all: Vec<_> = ring.pieces.iter().map(|piece| piece.as_ptr()).collect();
            all.push(ring.open.as_ptr());
            all.sort();
            all
        };
        let before = addresses();
        history.push(&marked(100_000, 1_000_000));
        assert_eq!(addresses(), before);
    }

    #[test]
    fn a_loss_leaves_only_what_follows_it() {
        let history = History::new(2.0).unwrap();
        history.push(&marked(0, 90_000));
        history.lose();
        let fill = history.fill();
        assert_eq!((fill.available_seconds, fill.losses), (0.0, 1));
        assert_eq!(history.last(1).unwrap_err().available_seconds, Some(0.0));
        history.resume_at(90_480);
        history.push(&marked(90_480, 24_000));
        assert!(history.last(24_001).is_err());
        let excerpt = history.last(24_000).unwrap();
        assert_eq!(excerpt.start_frame, 90_480);
        assert!(collect(excerpt) == marked(90_480, 24_000));
    }

    #[test]
    fn length_is_bounded() {
        for seconds in [0.0, 0.9, 300.1, f64::NAN] {
            assert_eq!(
                History::new(seconds).err().map(|error| error.code),
                Some(ErrorCode::InvalidInput)
            );
        }
        assert_eq!(History::new(300.0).unwrap().seconds(), 300.0);
    }
}
