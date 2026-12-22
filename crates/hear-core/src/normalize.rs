//! The normalized PCM path: channel mapping and resampling to 48 kHz, and
//! quantization to PCM16 for files.
//!
//! Mono output averages every source channel. Stereo output keeps the first
//! two channels, duplicating a mono source. Rates other than 48 kHz pass
//! through rubato's synchronous FFT resampler, whose start-up delay is
//! trimmed so output frame `n` lines up with source time `n / 48000`.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Indexing, Resampler};

use crate::OUTPUT_SAMPLE_RATE;
use crate::block::StreamFormat;
use crate::error::{ErrorCode, HearError, Result};

/// Input frames per resampler call.
const RESAMPLE_CHUNK: usize = 1024;

/// Converts source blocks into interleaved samples at 48 kHz.
pub struct Normalizer {
    in_channels: usize,
    out_channels: usize,
    mapped: Vec<f32>,
    resampling: Option<Resampling>,
}

struct Resampling {
    fft: Fft<f32>,
    in_rate: u32,
    pending: Vec<f32>,
    output: Vec<f32>,
    skip: usize,
    input_frames: u64,
    emitted: u64,
}

impl Normalizer {
    /// Prepares a converter from `input` to 48 kHz with `out_channels` (1 or 2).
    pub fn new(input: StreamFormat, out_channels: u16) -> Result<Self> {
        if input.channels == 0 || input.sample_rate == 0 {
            return Err(HearError::new(
                ErrorCode::BrokenSource,
                format!(
                    "The source reported an unusable format ({} channels at {} Hz)",
                    input.channels, input.sample_rate
                ),
            ));
        }
        if !(1..=2).contains(&out_channels) {
            return Err(HearError::invalid("Recordings are mono or stereo"));
        }
        let out = usize::from(out_channels);
        let resampling = if input.sample_rate == OUTPUT_SAMPLE_RATE {
            None
        } else {
            let fft = Fft::<f32>::new(
                input.sample_rate as usize,
                OUTPUT_SAMPLE_RATE as usize,
                RESAMPLE_CHUNK,
                out,
                FixedSync::Input,
            )
            .map_err(|error| {
                HearError::new(
                    ErrorCode::Unsupported,
                    format!("Cannot resample {} Hz audio: {error}", input.sample_rate),
                )
            })?;
            let skip = fft.output_delay();
            let output = vec![0.0; fft.output_frames_max() * out];
            Some(Resampling {
                fft,
                in_rate: input.sample_rate,
                pending: Vec::with_capacity(RESAMPLE_CHUNK * 2 * out),
                output,
                skip,
                input_frames: 0,
                emitted: 0,
            })
        };
        Ok(Normalizer {
            in_channels: usize::from(input.channels),
            out_channels: out,
            mapped: Vec::new(),
            resampling,
        })
    }

    pub fn out_channels(&self) -> u16 {
        self.out_channels as u16
    }

    /// Converts interleaved source frames, appending frames to `out`.
    /// Resampled output lags the input by less than one chunk until
    /// [`Normalizer::finish`] flushes it.
    pub fn push(&mut self, samples: &[f32], out: &mut Vec<f32>) {
        self.mapped.clear();
        map_channels(
            samples,
            self.in_channels,
            self.out_channels,
            &mut self.mapped,
        );
        match &mut self.resampling {
            None => out.extend_from_slice(&self.mapped),
            Some(resampling) => {
                resampling.input_frames += (self.mapped.len() / self.out_channels) as u64;
                resampling.pending.extend_from_slice(&self.mapped);
                resampling.drain(self.out_channels, out, false);
            }
        }
    }

    /// Flushes buffered frames at the end of a finite source so the output
    /// holds `round(input_frames * 48000 / rate)` frames.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        if let Some(resampling) = &mut self.resampling {
            resampling.drain(self.out_channels, out, true);
        }
    }
}

impl Resampling {
    fn drain(&mut self, channels: usize, out: &mut Vec<f32>, flush: bool) {
        let expected = (self.input_frames as f64 * f64::from(OUTPUT_SAMPLE_RATE)
            / f64::from(self.in_rate))
        .round() as u64;
        // Each flush call yields at least one chunk of delayed output, so a
        // few calls always reach `expected`; the bound guards against a stall.
        let mut flush_calls = 0;
        loop {
            let need = self.fft.input_frames_next();
            let available = self.pending.len() / channels;
            let partial = if available >= need {
                None
            } else if flush && self.emitted < expected && flush_calls < 8 {
                flush_calls += 1;
                Some(available)
            } else {
                break;
            };
            let frames = partial.unwrap_or(need);
            let mut padded;
            let input: &[f32] = if partial.is_some() {
                padded = self.pending.clone();
                padded.resize(need * channels, 0.0);
                &padded
            } else {
                &self.pending[..need * channels]
            };
            let capacity = self.output.len() / channels;
            let (Ok(input_adapter), Ok(mut output_adapter)) = (
                InterleavedSlice::new(input, channels, need),
                InterleavedSlice::new_mut(&mut self.output, channels, capacity),
            ) else {
                break;
            };
            let indexing = partial.map(|len| Indexing::new().partial_len(len));
            let Ok((_, produced)) = self.fft.process_into_buffer(
                &input_adapter,
                &mut output_adapter,
                indexing.as_ref(),
            ) else {
                break;
            };
            self.pending.drain(..frames * channels);
            let skip = self.skip.min(produced);
            self.skip -= skip;
            let mut usable = produced - skip;
            if flush {
                usable = usable.min((expected - self.emitted) as usize);
            }
            out.extend_from_slice(&self.output[skip * channels..(skip + usable) * channels]);
            self.emitted += usable as u64;
            if flush && self.emitted >= expected {
                break;
            }
        }
    }
}

/// Maps interleaved frames from `in_channels` to `out_channels` (1 or 2).
pub fn map_channels(samples: &[f32], in_channels: usize, out_channels: usize, out: &mut Vec<f32>) {
    for frame in samples.chunks_exact(in_channels) {
        match (out_channels, in_channels) {
            (1, 1) => out.push(frame[0]),
            (1, n) => out.push(frame.iter().sum::<f32>() / n as f32),
            (_, 1) => out.extend_from_slice(&[frame[0], frame[0]]),
            _ => out.extend_from_slice(&frame[..2]),
        }
    }
}

/// Rounds a `[-1.0, 1.0]` sample to PCM16, clamping out-of-range values.
/// Non-finite samples become zero.
pub fn quantize(sample: f32) -> i16 {
    if !sample.is_finite() {
        return 0;
    }
    (sample * 32768.0).round().clamp(-32768.0, 32767.0) as i16
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::SampleFormat;

    fn format(rate: u32, channels: u16) -> StreamFormat {
        StreamFormat {
            sample_rate: rate,
            channels,
            sample_format: SampleFormat::F32,
        }
    }

    #[test]
    fn quantize_is_exact_for_pcm16_values() {
        for value in [-32768_i16, -1, 0, 1, 12345, 32767] {
            assert_eq!(quantize(f32::from(value) / 32768.0), value);
        }
        assert_eq!(quantize(2.0), 32767);
        assert_eq!(quantize(-2.0), -32768);
        assert_eq!(quantize(f32::NAN), 0);
    }

    #[test]
    fn mono_averages_and_stereo_keeps_first_pair() {
        let mut out = Vec::new();
        map_channels(&[0.5, -0.5, 0.25, 0.25], 2, 1, &mut out);
        assert_eq!(out, vec![0.0, 0.25]);
        out.clear();
        map_channels(&[0.1, 0.2, 0.3], 3, 2, &mut out);
        assert_eq!(out, vec![0.1, 0.2]);
        out.clear();
        map_channels(&[0.4], 1, 2, &mut out);
        assert_eq!(out, vec![0.4, 0.4]);
    }

    #[test]
    fn passthrough_at_48k_is_bit_exact() {
        let mut normalizer = Normalizer::new(format(48_000, 1), 1).unwrap();
        let input: Vec<f32> = (0..1000)
            .map(|i| f32::from(i as i16 - 500) / 32768.0)
            .collect();
        let mut out = Vec::new();
        normalizer.push(&input, &mut out);
        normalizer.finish(&mut out);
        let expected: Vec<i16> = (0..1000).map(|i| i as i16 - 500).collect();
        let out: Vec<i16> = out.iter().map(|&sample| quantize(sample)).collect();
        assert_eq!(out, expected);
    }

    #[test]
    fn resampled_tone_keeps_length_and_frequency() {
        for rate in [44_100_u32, 96_000, 22_050] {
            let seconds = 1.5;
            let frames = (f64::from(rate) * seconds) as usize;
            let input: Vec<f32> = (0..frames)
                .flat_map(|n| {
                    let value = (2.0 * std::f64::consts::PI * 1000.0 * n as f64 / f64::from(rate))
                        .sin() as f32
                        * 0.5;
                    [value, value]
                })
                .collect();
            let mut normalizer = Normalizer::new(format(rate, 2), 1).unwrap();
            let mut out = Vec::new();
            for chunk in input.chunks(2 * 333) {
                normalizer.push(chunk, &mut out);
            }
            normalizer.finish(&mut out);
            assert_eq!(out.len(), 72_000, "rate {rate}");
            // Count zero crossings in the steady middle: 1 kHz gives 2000 per second.
            let middle: Vec<i16> = out[12_000..60_000]
                .iter()
                .map(|&sample| quantize(sample))
                .collect();
            let crossings = middle
                .windows(2)
                .filter(|pair| (pair[0] < 0) != (pair[1] < 0))
                .count();
            assert!(
                (1990..=2010).contains(&crossings),
                "rate {rate}: {crossings} crossings"
            );
            let peak = middle.iter().map(|s| s.unsigned_abs()).max().unwrap();
            assert!(
                (15_500..=17_200).contains(&peak),
                "rate {rate}: peak {peak}"
            );
        }
    }
}
