//! Finds where sound begins and ends and where a signal clips.
//!
//! Live sources and files go through the same [`Analyzer`]. It measures the
//! original channels in windows of 20 ms that are counted in frames, so the
//! result does not depend on how the frames were split into blocks.
//!
//! - Sound begins when any channel is above the [`Threshold`] for two windows in
//!   a row. It is placed at the first sample that reaches the threshold.
//! - A window is quiet when every channel is 5 dB or more below the threshold.
//!   Windows in between neither start a sound nor count as quiet.
//! - Clipping is three samples in a row at digital full scale in one channel.
//!   That is a sign of a problem, not a test for every audible distortion.

use crate::block::StreamFormat;
use crate::error::{HearError, Result};
use crate::levels::LevelMeter;

/// RMS level above which a window contains sound.
pub const DEFAULT_THRESHOLD_DB: f64 = -50.0;
/// How far below the threshold for sound quiet begins.
const QUIET_BELOW_DB: f64 = 5.0;
/// Windows per second of audio.
const WINDOWS_PER_SECOND: u32 = 50;
/// Loud windows in a row that make a sound.
const ONSET_WINDOWS: u32 = 2;
/// Quiet windows in a row after which a source is reported quiet. Shorter
/// pauses, as in speech, are not.
const QUIET_WINDOWS: u64 = 25;
/// Samples in a row at full scale that count as clipping.
const CLIPPED_SAMPLES: u32 = 3;
/// The largest positive value of 16-bit audio.
const FULL_SCALE: f32 = 32_767.0 / 32_768.0;

/// The RMS level in dBFS above which a channel carries sound.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Threshold(f64);

impl Default for Threshold {
    fn default() -> Self {
        Threshold(DEFAULT_THRESHOLD_DB)
    }
}

impl Threshold {
    pub fn new(db: f64) -> Result<Self> {
        if (-100.0..=0.0).contains(&db) {
            return Ok(Threshold(db));
        }
        Err(
            HearError::invalid(format!("The threshold must be -100 to 0 dBFS, got {db}"))
                .with_hint("Choose a level such as -50, or -30 for loud sound only."),
        )
    }

    fn sound(self) -> f64 {
        amplitude(self.0)
    }

    fn quiet(self) -> f64 {
        amplitude(self.0 - QUIET_BELOW_DB)
    }
}

fn amplitude(db: f64) -> f64 {
    10_f64.powf(db / 20.0)
}

/// A change between sound and quiet. Positions are source frames.
#[derive(Debug, Clone)]
pub enum Change {
    /// Sound began. Carries the levels of the windows that show it.
    Sound { at: u64, levels: LevelMeter },
    /// Every channel has been quiet for half a second.
    Quiet { at: u64 },
}

/// The measurements of 20 ms.
#[derive(Debug, Clone)]
pub struct Window {
    pub start: u64,
    pub levels: LevelMeter,
    /// Whether any channel is above the threshold for sound.
    pub loud: bool,
    /// Where the current quiet stretch began, if this window is part of one.
    pub quiet_since: Option<u64>,
    /// Where the first clipping that ended up long enough in this window began.
    pub clipped_at: Option<u64>,
    pub change: Option<Change>,
}

impl Window {
    /// The frame after the last one.
    pub fn end(&self) -> u64 {
        self.start + self.levels.frames()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Nothing is known yet, at the start and after lost frames.
    Unknown,
    Sound,
    Quiet,
}

/// Splits frames into windows and follows sound, quiet and clipping.
pub struct Analyzer {
    channels: usize,
    window_frames: u64,
    threshold: Threshold,
    state: State,
    /// The window being filled.
    start: u64,
    levels: LevelMeter,
    clipped_at: Option<u64>,
    first_loud: Option<u64>,
    /// The frame after the last sample that is not quiet.
    last_audible: Option<u64>,
    /// Samples at full scale in a row, per channel.
    clipped: Vec<u32>,
    /// The loud windows up to now: their number, first loud frame and levels.
    onset: Option<(u32, u64, LevelMeter)>,
    quiet_since: Option<u64>,
}

impl Analyzer {
    pub fn new(format: StreamFormat, threshold: Threshold) -> Self {
        Analyzer {
            channels: usize::from(format.channels.max(1)),
            window_frames: u64::from(format.sample_rate / WINDOWS_PER_SECOND).max(1),
            threshold,
            state: State::Unknown,
            start: 0,
            levels: LevelMeter::new(format.channels),
            clipped_at: None,
            first_loud: None,
            last_audible: None,
            clipped: vec![0; usize::from(format.channels.max(1))],
            onset: None,
            quiet_since: None,
        }
    }

    /// Adds interleaved frames and appends every window they complete.
    pub fn push(&mut self, samples: &[f32], windows: &mut Vec<Window>) {
        let mut rest = samples;
        while rest.len() >= self.channels {
            let room = (self.window_frames - self.levels.frames()) as usize;
            let frames = room.min(rest.len() / self.channels);
            let (now, later) = rest.split_at(frames * self.channels);
            self.measure(now);
            rest = later;
            if self.levels.frames() == self.window_frames {
                windows.push(self.complete());
            }
        }
    }

    /// The unfinished last window. It is too short to judge its loudness.
    pub fn finish(&mut self) -> Option<Window> {
        (self.levels.frames() > 0).then(|| Window {
            start: self.start,
            levels: self.take_levels(),
            loud: false,
            quiet_since: None,
            clipped_at: self.clipped_at.take(),
            change: None,
        })
    }

    /// Continues at `frame` after lost frames. Nothing measured before them is
    /// connected to what follows.
    pub fn resume_at(&mut self, frame: u64) {
        self.take_levels();
        self.start = frame;
        self.state = State::Unknown;
        self.clipped_at = None;
        self.first_loud = None;
        self.last_audible = None;
        self.clipped.fill(0);
        self.onset = None;
        self.quiet_since = None;
    }

    fn take_levels(&mut self) -> LevelMeter {
        std::mem::replace(&mut self.levels, LevelMeter::new(self.channels as u16))
    }

    fn measure(&mut self, samples: &[f32]) {
        let sound = self.threshold.sound() as f32;
        let quiet = self.threshold.quiet() as f32;
        let first = self.start + self.levels.frames();
        for (frame, values) in (first..).zip(samples.chunks_exact(self.channels)) {
            for (value, clipped) in values.iter().zip(&mut self.clipped) {
                let magnitude = value.abs();
                if magnitude >= sound && self.first_loud.is_none() {
                    self.first_loud = Some(frame);
                }
                if magnitude >= quiet {
                    self.last_audible = Some(frame + 1);
                }
                if magnitude >= FULL_SCALE {
                    *clipped += 1;
                    if *clipped == CLIPPED_SAMPLES {
                        self.clipped_at
                            .get_or_insert(frame + 1 - u64::from(CLIPPED_SAMPLES));
                    }
                } else {
                    *clipped = 0;
                }
            }
        }
        self.levels.push(samples);
    }

    fn complete(&mut self) -> Window {
        let start = self.start;
        let levels = self.take_levels();
        let end = start + levels.frames();
        self.start = end;
        let first_loud = self.first_loud.take();
        let loud = levels.any_above(self.threshold.sound());
        let quiet = levels.all_below(self.threshold.quiet());
        let mut change = None;

        if loud {
            let onset = self
                .onset
                .get_or_insert_with(|| (0, first_loud.unwrap_or(start), levels.empty()));
            onset.0 += 1;
            onset.2.merge(&levels);
            if onset.0 == ONSET_WINDOWS && self.state != State::Sound {
                self.state = State::Sound;
                change = Some(Change::Sound {
                    at: onset.1,
                    levels: onset.2.clone(),
                });
            }
        } else {
            self.onset = None;
        }

        if quiet {
            // A sound ends inside the window before the first quiet one.
            let ended = self.last_audible.map_or(start, |frame| frame.min(start));
            let since = *self.quiet_since.get_or_insert(ended);
            if end - since >= QUIET_WINDOWS * self.window_frames && self.state != State::Quiet {
                self.state = State::Quiet;
                change = Some(Change::Quiet { at: since });
            }
        } else {
            self.quiet_since = None;
        }

        Window {
            start,
            levels,
            loud,
            quiet_since: self.quiet_since,
            clipped_at: self.clipped_at.take(),
            change,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::SampleFormat;

    fn format(sample_rate: u32, channels: u16) -> StreamFormat {
        StreamFormat {
            sample_rate,
            channels,
            sample_format: SampleFormat::F32,
        }
    }

    /// One channel: silence, a tone between two frames, silence.
    fn tone(rate: u32, amplitude: f32, from: usize, to: usize, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|frame| {
                if (from..to).contains(&frame) {
                    let time = (frame - from) as f32 / rate as f32;
                    (std::f32::consts::TAU * 997.0 * time).cos() * amplitude
                } else {
                    0.0
                }
            })
            .collect()
    }

    fn analyze(format: StreamFormat, samples: &[f32], block: usize) -> Vec<Window> {
        let mut analyzer = Analyzer::new(format, Threshold::default());
        let mut windows = Vec::new();
        for block in samples.chunks(block * usize::from(format.channels)) {
            analyzer.push(block, &mut windows);
        }
        windows.extend(analyzer.finish());
        windows
    }

    fn changes(windows: &[Window]) -> Vec<(&'static str, u64)> {
        windows
            .iter()
            .filter_map(|window| match window.change.as_ref()? {
                Change::Sound { at, .. } => Some(("sound", *at)),
                Change::Quiet { at } => Some(("quiet", *at)),
            })
            .collect()
    }

    #[test]
    fn onset_and_end_are_exact_at_any_block_size_and_rate() {
        for rate in [22_050_usize, 44_100, 48_000, 96_000] {
            let (from, to) = (rate + 123, 2 * rate + 45);
            let samples = tone(rate as u32, 0.25, from, to, 4 * rate);
            for block in [1, 7, 441, 480, 4096, 4 * rate] {
                let found = changes(&analyze(format(rate as u32, 1), &samples, block));
                let [("quiet", 0), ("sound", began), ("quiet", ended)] = found[..] else {
                    panic!("{rate} {block}: {found:?}");
                };
                assert_eq!(began as usize, from, "{rate} Hz, blocks of {block}");
                // The tone may cross zero at its end.
                assert!((to - 2..=to).contains(&(ended as usize)), "{ended} {to}");
            }
        }
    }

    #[test]
    fn a_click_is_not_a_sound_and_a_short_pause_is_not_quiet() {
        let mut samples = tone(48_000, 0.5, 48_000, 48_100, 96_000);
        assert_eq!(
            changes(&analyze(format(48_000, 1), &samples, 480)),
            [("quiet", 0)]
        );
        samples = tone(48_000, 0.5, 0, 96_000, 96_000);
        samples[30_000..45_000].fill(0.0);
        assert_eq!(
            changes(&analyze(format(48_000, 1), &samples, 480)),
            [("sound", 0)]
        );
    }

    #[test]
    fn levels_between_the_thresholds_are_neither_sound_nor_quiet() {
        // RMS of -52 dBFS.
        let samples = tone(48_000, 0.00355, 0, 96_000, 96_000);
        let windows = analyze(format(48_000, 1), &samples, 480);
        assert_eq!(changes(&windows), []);
        assert!(windows.iter().all(|window| window.quiet_since.is_none()));
    }

    #[test]
    fn one_loud_channel_is_enough_even_when_the_mix_cancels() {
        let mono = tone(48_000, 0.25, 4_800, 24_000, 24_000);
        for (left, right) in [(1.0, -1.0), (0.0, 1.0)] {
            let stereo: Vec<f32> = mono
                .iter()
                .flat_map(|value| [value * left, value * right])
                .collect();
            let found = changes(&analyze(format(48_000, 2), &stereo, 333));
            assert_eq!(found.last(), Some(&("sound", 4_800)));
        }
    }

    #[test]
    fn clipping_needs_three_samples_in_one_channel() {
        let clipped = |values: &[(usize, usize, f32)], block| {
            let mut samples = vec![0.1_f32; 2 * 48_100];
            for &(frame, channel, value) in values {
                samples[frame * 2 + channel] = value;
            }
            analyze(format(48_000, 2), &samples, block)
                .iter()
                .find_map(|window| window.clipped_at)
        };
        let run = [(959, 1, 1.0), (960, 1, 1.0), (961, 1, 1.0)];
        for block in [1, 2, 480, 960, 48_000] {
            // Across the boundary of a block and of a window.
            assert_eq!(clipped(&run, block), Some(959));
            assert_eq!(clipped(&run[..2], block), None);
            // Three samples, but in two channels.
            let split = [(959, 1, 1.0), (960, 0, 1.0), (961, 1, 1.0)];
            assert_eq!(clipped(&split, block), None);
            let pcm16 = run.map(|(frame, channel, _)| (frame, channel, 32_767.0 / 32_768.0));
            assert_eq!(clipped(&pcm16, block), Some(959));
            let below = run.map(|(frame, channel, _)| (frame, channel, 0.9999));
            assert_eq!(clipped(&below, block), None);
        }
        // In the unfinished last window.
        let end = [(48_097, 0, -1.0), (48_098, 0, -1.0), (48_099, 0, -1.0)];
        assert_eq!(clipped(&end, 100), Some(48_097));
    }

    #[test]
    fn nothing_is_carried_over_a_gap() {
        let mut analyzer = Analyzer::new(format(48_000, 1), Threshold::default());
        let mut windows = Vec::new();
        analyzer.push(&vec![0.0; 20_000], &mut windows);
        analyzer.push(&[1.0; 2], &mut windows);
        analyzer.resume_at(30_000);
        windows.clear();
        analyzer.push(&[1.0], &mut windows);
        analyzer.push(&vec![0.0; 30_000], &mut windows);
        assert_eq!(windows[0].start, 30_000);
        assert!(windows.iter().all(|window| window.clipped_at.is_none()));
        assert_eq!(changes(&windows), [("quiet", 30_001)]);
    }

    #[test]
    fn threshold_limits() {
        assert!(Threshold::new(-30.0).is_ok());
        for db in [0.1, -100.1, f64::NAN] {
            assert!(Threshold::new(db).is_err());
        }
    }
}
