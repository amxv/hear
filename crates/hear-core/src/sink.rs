//! Where captured audio is saved: WAV files, or one compressed file.
//!
//! Everything that can be wrong with a destination is found by
//! [`Destination::prepare`], before a source opens. A [`Sink`] then takes 48 kHz
//! PCM16. Nothing exists under its final name until [`Sink::save`] succeeds,
//! and dropping a sink removes everything it wrote.

use std::path::{Path, PathBuf};

use crate::cancel::CancelToken;
use crate::error::{ErrorCode, HearError, Result};
use crate::media::{Encoder, Facts, Format, Tool, find_encoder};
use crate::publish::{self, Publication, Staging};
use crate::report::{Clip, Levels};
use crate::time::frames_to_seconds;
use crate::writer::{ClipWriter, StagedClip};
use crate::{AUTO_MONO_FILE_SECONDS, AUTO_STEREO_FILE_SECONDS, OUTPUT_SAMPLE_RATE};

/// Where a recording goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    /// Generated `hear-<id>.wav` names in `dir`, split into files of at most
    /// 540 s (mono) or 270 s (stereo).
    Automatic { dir: PathBuf },
    /// Exactly one user-named file, however long, in the format its extension
    /// names.
    File(PathBuf),
}

impl Destination {
    /// Checks the destination, finds the tools its format needs and creates the
    /// private staging directory next to it.
    pub fn prepare(&self, channels: u16, cancel: &CancelToken) -> Result<Prepared> {
        let (dir, tools) = match self {
            Destination::Automatic { dir } => {
                publish::check_directory(dir)?;
                (dir.as_path(), None)
            }
            Destination::File(path) => {
                let format = Format::of(path)?;
                publish::check_destination(path)?;
                let tools = if format.is_wav() {
                    None
                } else {
                    Some(Compression {
                        ffmpeg: find_encoder(format, cancel)?,
                        facts: Facts::for_formats(&[format])?,
                        format,
                    })
                };
                (path.parent().unwrap_or(Path::new("")), tools)
            }
        };
        Ok(Prepared {
            staging: Staging::create_in(dir)?,
            destination: self.clone(),
            channels,
            tools,
        })
    }

    /// Largest frame count per automatic file, or `None` for a named file.
    pub fn frames_per_file(&self, channels: u16) -> Option<u64> {
        let seconds = match (self, channels) {
            (Destination::File(_), _) => return None,
            (Destination::Automatic { .. }, 1) => AUTO_MONO_FILE_SECONDS,
            (Destination::Automatic { .. }, _) => AUTO_STEREO_FILE_SECONDS,
        };
        Some(seconds * u64::from(OUTPUT_SAMPLE_RATE))
    }
}

struct Compression {
    ffmpeg: Tool,
    facts: Facts,
    format: Format,
}

/// A checked destination, ready for a source to open.
pub struct Prepared {
    staging: Staging,
    destination: Destination,
    channels: u16,
    tools: Option<Compression>,
}

impl Prepared {
    /// Starts saving. Compressed formats start their encoder here.
    pub fn start(self) -> Result<Sink> {
        let Prepared {
            staging,
            destination,
            channels,
            tools,
        } = self;
        let output = match tools {
            None => Output::Wav(ClipWriter::new(
                channels,
                destination.frames_per_file(channels),
            )),
            Some(tools) => {
                let name = format!("part-1.{}", tools.format.extension);
                let (path, _) = staging.create_file(&name)?;
                Output::Compressed {
                    encoder: Encoder::start(&tools.ffmpeg, tools.format, channels, &path)?,
                    tools,
                    path,
                }
            }
        };
        Ok(Sink {
            output,
            staging,
            destination,
            channels,
            frames: 0,
            start_frame: 0,
        })
    }
}

// The encoder comes before its file, and the staging directory of a sink after
// both: dropping stops the program before its directory is removed.
enum Output {
    Wav(ClipWriter),
    Compressed {
        encoder: Encoder,
        tools: Compression,
        path: PathBuf,
    },
}

/// Takes interleaved 48 kHz PCM16 and saves it as clips.
pub struct Sink {
    output: Output,
    staging: Staging,
    destination: Destination,
    channels: u16,
    frames: u64,
    start_frame: u64,
}

impl Sink {
    /// Says that the first frame to be written is `frame` of the source, for a
    /// recording that starts later than its source.
    pub fn start_at(&mut self, frame: u64) {
        self.start_frame = frame;
        if let Output::Wav(writer) = &mut self.output {
            writer.start_at(frame);
        }
    }

    /// Frames written so far.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Appends whole interleaved frames.
    pub fn write(&mut self, samples: &[i16], cancel: &CancelToken) -> Result<()> {
        if samples.is_empty() {
            return Ok(());
        }
        match &mut self.output {
            Output::Wav(writer) => writer.write(&self.staging, samples)?,
            Output::Compressed { encoder, .. } => encoder.write(samples, cancel)?,
        }
        self.frames += (samples.len() / usize::from(self.channels)) as u64;
        Ok(())
    }

    /// Completes every file and publishes them together, in order.
    pub fn save(self, cancel: &CancelToken) -> Result<Vec<Clip>> {
        let (staged, clips) = match self.output {
            Output::Wav(writer) => {
                let staged = writer.finish()?;
                let clips = staged
                    .iter()
                    .zip(destinations(&self.destination, staged.len()))
                    .map(|(staged, path)| wav_clip(staged, path))
                    .collect::<Vec<_>>();
                let files = staged.into_iter().map(|clip| clip.path).collect();
                (files, clips)
            }
            Output::Compressed {
                encoder,
                tools,
                path,
            } => {
                encoder.finish(cancel)?;
                let Destination::File(destination) = &self.destination else {
                    return Err(HearError::new(
                        ErrorCode::Internal,
                        "Only named recordings are compressed",
                    ));
                };
                let start = frames_to_seconds(self.start_frame, OUTPUT_SAMPLE_RATE);
                let info = tools.facts.of(&path, tools.format, cancel)?;
                let clip = info.into_clip(destination, start)?;
                (vec![path], vec![clip])
            }
        };
        if cancel.is_cancelled() {
            return Err(interrupted());
        }
        let items: Vec<Publication> = staged
            .into_iter()
            .zip(&clips)
            .map(|(staged, clip): (PathBuf, &Clip)| Publication {
                staged,
                destination: clip.path.clone(),
            })
            .collect();
        publish::publish(&items)?;
        Ok(clips)
    }
}

fn destinations(destination: &Destination, count: usize) -> Vec<PathBuf> {
    match destination {
        Destination::File(path) => vec![path.clone()],
        Destination::Automatic { dir } if count == 1 => {
            vec![automatic_path(dir)]
        }
        Destination::Automatic { dir } => {
            let id = publish::random_id();
            (1..=count)
                .map(|index| dir.join(format!("hear-{id}-{index}.wav")))
                .collect()
        }
    }
}

/// A fresh generated name for one WAV file in `dir`.
pub fn automatic_path(dir: &Path) -> PathBuf {
    dir.join(format!("hear-{}.wav", publish::random_id()))
}

fn wav_clip(staged: &StagedClip, path: PathBuf) -> Clip {
    Clip {
        path,
        bytes: staged.bytes(),
        seconds: frames_to_seconds(staged.frames, OUTPUT_SAMPLE_RATE),
        frames: Some(staged.frames),
        codec: "pcm_s16le".to_owned(),
        sample_rate: OUTPUT_SAMPLE_RATE,
        channels: staged.channels,
        tags: Default::default(),
        start_seconds: frames_to_seconds(staged.start_frame, OUTPUT_SAMPLE_RATE),
    }
}

/// Why a silent mono file is not what the source played, if that is so.
/// `levels` are those before the downmix to `channels`.
pub(crate) fn cancelled_in_mono(channels: u16, levels: &Levels) -> Option<HearError> {
    (channels == 1 && levels.mono_cancellation).then(|| {
        HearError::new(
            ErrorCode::Silence,
            "The source channels cancel each other in mono",
        )
        .with_hint("Record both channels with --stereo.")
    })
}

pub(crate) fn interrupted() -> HearError {
    HearError::new(
        ErrorCode::Interrupted,
        "Recording interrupted; nothing was saved",
    )
    .with_hint("Run the command again to record.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_files_fit_the_listener_cap() {
        let cap = 50 * 1024 * 1024;
        let automatic = Destination::Automatic {
            dir: PathBuf::from("/tmp"),
        };
        for channels in [1_u16, 2] {
            let frames = automatic.frames_per_file(channels).unwrap();
            let bytes = crate::writer::WAV_HEADER_BYTES + frames * u64::from(channels) * 2;
            assert!(
                bytes + 512 * 1024 < cap,
                "{channels} channels: {bytes} bytes"
            );
        }
    }
}
