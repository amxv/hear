//! File operations: describing, cutting and converting media, and compressed
//! recording.
//!
//! FFmpeg and ffprobe, installed by the user, do the media work. Codec names
//! and options appear only in [`format`]. Both programs may open local files
//! only.

mod encoder;
mod export;
mod format;
mod probe;
mod tools;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;

use crate::cancel::CancelToken;
use crate::error::{ErrorCode, HearError, Result};
use crate::report::Clip;

pub(crate) use encoder::{Encoder, find as find_encoder};
pub use export::{Exported, MAX_RANGES, Range, convert, cut};
pub use format::{FORMATS, Format};
pub(crate) use tools::Tool;

/// Facts about the first audio stream of a file.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaInfo {
    /// Absolute path of the file.
    pub path: PathBuf,
    pub bytes: u64,
    /// Length, when the file states or allows one.
    pub seconds: Option<f64>,
    /// Exact frame count, known for lossless audio.
    pub frames: Option<u64>,
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u16,
    /// Title, artist and similar tags the file carries.
    pub tags: BTreeMap<String, String>,
}

impl MediaInfo {
    /// Describes a finished file as the clip that will be published at `path`.
    fn into_clip(self, path: &Path, start_seconds: f64) -> Result<Clip> {
        let seconds = self.seconds.ok_or_else(|| {
            HearError::new(
                ErrorCode::Internal,
                format!("Cannot measure the length of {}", path.display()),
            )
        })?;
        Ok(Clip {
            path: path.to_path_buf(),
            bytes: self.bytes,
            seconds,
            frames: self.frames,
            codec: self.codec,
            sample_rate: self.sample_rate,
            channels: self.channels,
            tags: self.tags,
            start_seconds,
        })
    }
}

/// Describes the first audio stream of a local file.
pub fn info(path: &Path, cancel: &CancelToken) -> Result<MediaInfo> {
    check_input(path)?;
    probe::probe(&Tool::ffprobe()?, path, cancel)
}

/// Describes files hear just wrote. WAV needs no ffprobe.
pub(crate) struct Facts(Option<Tool>);

impl Facts {
    /// Finds ffprobe if any of the formats needs it, before work starts.
    pub(crate) fn for_formats(formats: &[Format]) -> Result<Facts> {
        if formats.iter().all(|format| format.is_wav()) {
            return Ok(Facts(None));
        }
        Tool::ffprobe().map(|ffprobe| Facts(Some(ffprobe)))
    }

    /// Describes every file, side by side. There are at most [`MAX_RANGES`].
    pub(crate) fn of_all(
        &self,
        files: &[PathBuf],
        formats: &[Format],
        cancel: &CancelToken,
    ) -> Result<Vec<MediaInfo>> {
        std::thread::scope(|scope| {
            let readers: Vec<_> = files
                .iter()
                .zip(formats)
                .map(|(file, format)| scope.spawn(move || self.of(file, *format, cancel)))
                .collect();
            readers
                .into_iter()
                .map(|reader| {
                    reader.join().unwrap_or_else(|_| {
                        Err(HearError::new(ErrorCode::Internal, "Reading a file failed"))
                    })
                })
                .collect()
        })
    }

    pub(crate) fn of(
        &self,
        file: &Path,
        format: Format,
        cancel: &CancelToken,
    ) -> Result<MediaInfo> {
        match &self.0 {
            Some(ffprobe) if !format.is_wav() => probe::probe(ffprobe, file, cancel),
            _ => probe::wav(file),
        }
    }

    /// The clip for a finished recording that goes to `path`.
    pub(crate) fn clip(
        &self,
        staged: &Path,
        format: Format,
        path: &Path,
        cancel: &CancelToken,
    ) -> Result<Clip> {
        self.of(staged, format, cancel)?.into_clip(path, 0.0)
    }
}

impl Format {
    /// Adds the encoder and container options of one FFmpeg output.
    fn apply(self, command: &mut Command) {
        command.args(["-c:a", self.encoder]);
        if let Some(bitrate) = self.bitrate {
            command.args(["-b:a", bitrate]);
        }
        command.args(["-f", self.muxer]);
    }
}

fn check_input(path: &Path) -> Result<()> {
    let problem = match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => return Ok(()),
        Ok(_) => "is not a regular file".to_owned(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => "does not exist".to_owned(),
        Err(error) => format!("cannot be read: {error}"),
    };
    Err(
        HearError::invalid(format!("Input {} {problem}", path.display()))
            .with_hint("Choose an existing local audio or video file.")
            .with_path(path),
    )
}

/// A path as an FFmpeg URL, so that no character in it has another meaning.
fn file_url(path: &Path) -> OsString {
    let mut url = OsString::from("file:");
    url.push(path);
    url
}
