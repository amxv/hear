//! Peak and RMS measurement on original source channels.

use crate::report::{ChannelLevel, Levels};

/// Mix RMS this far below the loudest channel counts as mono cancellation.
const CANCELLATION_DB: f64 = 20.0;
/// Channels quieter than this never count as cancelled sound.
const CANCELLATION_FLOOR_DBFS: f64 = -50.0;

/// Accumulates per-channel peak and RMS and the RMS of the mono mix.
#[derive(Debug, Clone)]
pub struct LevelMeter {
    peak: Vec<f32>,
    sum_squares: Vec<f64>,
    mix_sum_squares: f64,
    frames: u64,
}

impl LevelMeter {
    pub fn new(channels: u16) -> Self {
        let channels = usize::from(channels.max(1));
        LevelMeter {
            peak: vec![0.0; channels],
            sum_squares: vec![0.0; channels],
            mix_sum_squares: 0.0,
            frames: 0,
        }
    }

    /// Adds interleaved frames.
    pub fn push(&mut self, samples: &[f32]) {
        let channels = self.peak.len();
        for frame in samples.chunks_exact(channels) {
            let mut mix = 0.0_f64;
            for (channel, &sample) in frame.iter().enumerate() {
                let magnitude = sample.abs();
                if magnitude > self.peak[channel] {
                    self.peak[channel] = magnitude;
                }
                let value = f64::from(sample);
                self.sum_squares[channel] += value * value;
                mix += value;
            }
            mix /= channels as f64;
            self.mix_sum_squares += mix * mix;
            self.frames += 1;
        }
    }

    /// A meter for the same channels that has measured nothing.
    pub fn empty(&self) -> LevelMeter {
        LevelMeter::new(self.peak.len() as u16)
    }

    /// Adds what another meter measured on the same channels.
    pub fn merge(&mut self, other: &LevelMeter) {
        for (peak, &more) in self.peak.iter_mut().zip(&other.peak) {
            *peak = peak.max(more);
        }
        for (sum, &more) in self.sum_squares.iter_mut().zip(&other.sum_squares) {
            *sum += more;
        }
        self.mix_sum_squares += other.mix_sum_squares;
        self.frames += other.frames;
    }

    /// Frames measured so far.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Whether the RMS of any channel is above `amplitude`.
    pub fn any_above(&self, amplitude: f64) -> bool {
        let limit = amplitude * amplitude * self.frames as f64;
        self.sum_squares.iter().any(|&sum| sum > limit)
    }

    /// Whether the RMS of every channel is below `amplitude`.
    pub fn all_below(&self, amplitude: f64) -> bool {
        let limit = amplitude * amplitude * self.frames as f64;
        self.sum_squares.iter().all(|&sum| sum < limit)
    }

    pub fn report(&self) -> Levels {
        let frames = self.frames.max(1) as f64;
        let channels: Vec<ChannelLevel> = self
            .peak
            .iter()
            .zip(&self.sum_squares)
            .map(|(&peak, &sum)| ChannelLevel {
                peak_dbfs: dbfs(f64::from(peak)),
                rms_dbfs: dbfs((sum / frames).sqrt()),
            })
            .collect();
        let loudest = channels
            .iter()
            .filter_map(|level| level.rms_dbfs)
            .fold(f64::NEG_INFINITY, f64::max);
        let mix = dbfs((self.mix_sum_squares / frames).sqrt()).unwrap_or(f64::NEG_INFINITY);
        let mono_cancellation = channels.len() > 1
            && loudest > CANCELLATION_FLOOR_DBFS
            && mix < loudest - CANCELLATION_DB;
        Levels {
            channels,
            mono_cancellation,
        }
    }
}

/// Converts a linear amplitude to dBFS, rounded to 0.01 dB; `None` at zero.
pub fn dbfs(amplitude: f64) -> Option<f64> {
    if amplitude > 0.0 && amplitude.is_finite() {
        // Adding zero turns -0.0, just below full scale, into 0.0.
        Some((20.0 * amplitude.log10() * 100.0).round() / 100.0 + 0.0)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digital_zero_is_null() {
        let mut meter = LevelMeter::new(1);
        meter.push(&[0.0; 64]);
        let levels = meter.report();
        assert_eq!(levels.channels[0].peak_dbfs, None);
        assert_eq!(levels.channels[0].rms_dbfs, None);
        assert!(!levels.mono_cancellation);
    }

    #[test]
    fn full_scale_square_is_zero_dbfs() {
        let mut meter = LevelMeter::new(1);
        let samples: Vec<f32> = (0..100)
            .map(|i| if i % 2 == 0 { 1.0 } else { -1.0 })
            .collect();
        meter.push(&samples);
        let levels = meter.report();
        assert_eq!(levels.channels[0].peak_dbfs, Some(0.0));
        assert_eq!(levels.channels[0].rms_dbfs, Some(0.0));
    }

    #[test]
    fn opposite_phase_stereo_cancels_in_mono() {
        let mut meter = LevelMeter::new(2);
        let samples: Vec<f32> = (0..4800)
            .flat_map(|i| {
                let value = (i as f32 * 0.05).sin() * 0.5;
                [value, -value]
            })
            .collect();
        meter.push(&samples);
        let levels = meter.report();
        assert!(levels.mono_cancellation);
        assert!(levels.channels[0].rms_dbfs.unwrap() > -10.0);
    }
}
