//! Streaming PCM16 WAV clips that roll over on exact frame boundaries.

use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;

use hound::{SampleFormat, WavSpec, WavWriter};

use crate::OUTPUT_SAMPLE_RATE;
use crate::error::{ErrorCode, HearError, Result};
use crate::publish::Staging;

/// Size of a canonical PCM WAV header written by hound.
pub const WAV_HEADER_BYTES: u64 = 44;

/// A finished staged WAV file and its place in the source timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedClip {
    pub path: PathBuf,
    pub frames: u64,
    pub start_frame: u64,
    pub channels: u16,
}

impl StagedClip {
    /// Exact file size of this clip.
    pub fn bytes(&self) -> u64 {
        WAV_HEADER_BYTES + self.frames * u64::from(self.channels) * 2
    }
}

struct OpenClip {
    writer: WavWriter<BufWriter<File>>,
    path: PathBuf,
    frames: u64,
    start_frame: u64,
}

/// Writes interleaved PCM16 into one or more staged WAV files.
///
/// With `max_frames` set, a new file starts exactly every `max_frames`
/// frames, so the files are contiguous and lose no samples. Nothing is held
/// in memory beyond the writer's buffer.
pub struct ClipWriter {
    channels: u16,
    max_frames: Option<u64>,
    current: Option<OpenClip>,
    done: Vec<StagedClip>,
    /// Position of the next frame in the source timeline.
    position: u64,
}

impl ClipWriter {
    pub fn new(channels: u16, max_frames: Option<u64>) -> Self {
        ClipWriter {
            channels,
            max_frames: max_frames.filter(|&frames| frames > 0),
            current: None,
            done: Vec::new(),
            position: 0,
        }
    }

    /// Places the first frame at `frame` in the source timeline.
    pub fn start_at(&mut self, frame: u64) {
        self.position = frame;
    }

    /// Appends interleaved frames, creating files in `staging`. `samples.len()`
    /// must be a whole number of frames.
    pub fn write(&mut self, staging: &Staging, samples: &[i16]) -> Result<()> {
        let channels = usize::from(self.channels);
        let mut rest = samples;
        while rest.len() >= channels {
            if self.current.is_none() {
                self.open_next(staging)?;
            }
            let Some(clip) = self.current.as_mut() else {
                break;
            };
            let room = self
                .max_frames
                .map_or(u64::MAX, |max| max - clip.frames)
                .min((rest.len() / channels) as u64) as usize;
            let (now, later) = rest.split_at(room * channels);
            let mut samples = clip.writer.get_i16_writer(now.len() as u32);
            for &sample in now {
                samples.write_sample(sample);
            }
            samples
                .flush()
                .map_err(|error| wav_error(&clip.path, error))?;
            clip.frames += room as u64;
            self.position += room as u64;
            rest = later;
            if self.max_frames == Some(clip.frames) {
                self.close_current()?;
            }
        }
        Ok(())
    }

    /// Finalizes the open file and returns every staged clip in order.
    pub fn finish(mut self) -> Result<Vec<StagedClip>> {
        self.close_current()?;
        Ok(std::mem::take(&mut self.done))
    }

    fn open_next(&mut self, staging: &Staging) -> Result<()> {
        let name = format!("part-{}.wav", self.done.len() + 1);
        let (path, file) = staging.create_file(&name)?;
        let spec = WavSpec {
            channels: self.channels,
            sample_rate: OUTPUT_SAMPLE_RATE,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let writer = WavWriter::new(BufWriter::with_capacity(1 << 16, file), spec)
            .map_err(|error| wav_error(&path, error))?;
        self.current = Some(OpenClip {
            writer,
            path,
            frames: 0,
            start_frame: self.position,
        });
        Ok(())
    }

    fn close_current(&mut self) -> Result<()> {
        if let Some(clip) = self.current.take() {
            clip.writer
                .finalize()
                .map_err(|error| wav_error(&clip.path, error))?;
            self.done.push(StagedClip {
                path: clip.path,
                frames: clip.frames,
                start_frame: clip.start_frame,
                channels: self.channels,
            });
        }
        Ok(())
    }
}

fn wav_error(path: &std::path::Path, error: hound::Error) -> HearError {
    match error {
        hound::Error::IoError(error) => {
            HearError::io(format_args!("Cannot write {}", path.display()), &error)
        }
        other => HearError::new(
            ErrorCode::Internal,
            format!("Cannot write {}: {other}", path.display()),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rolls_over_on_exact_frames_and_sizes_match() {
        let root = tempfile::tempdir().unwrap();
        let staging = Staging::create_in(root.path()).unwrap();
        let mut writer = ClipWriter::new(2, Some(1000));
        let samples: Vec<i16> = (0..2500 * 2).map(|i| (i % 30_000) as i16).collect();
        for chunk in samples.chunks(2 * 333) {
            writer.write(&staging, chunk).unwrap();
        }
        let clips = writer.finish().unwrap();
        let frames: Vec<u64> = clips.iter().map(|clip| clip.frames).collect();
        assert_eq!(frames, vec![1000, 1000, 500]);
        let starts: Vec<u64> = clips.iter().map(|clip| clip.start_frame).collect();
        assert_eq!(starts, vec![0, 1000, 2000]);
        let mut joined = Vec::new();
        for clip in &clips {
            assert_eq!(std::fs::metadata(&clip.path).unwrap().len(), clip.bytes());
            let mut reader = hound::WavReader::open(&clip.path).unwrap();
            assert_eq!(reader.spec().sample_rate, 48_000);
            joined.extend(reader.samples::<i16>().map(|sample| sample.unwrap()));
        }
        assert_eq!(joined, samples);
    }
}
