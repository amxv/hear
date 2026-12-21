//! The file formats hear writes, chosen by extension.

use std::path::Path;

use crate::error::{HearError, Result};

/// One output format and how FFmpeg makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    /// File name extension in lower case.
    pub extension: &'static str,
    /// Name of FFmpeg's encoder.
    pub(super) encoder: &'static str,
    /// Name of FFmpeg's container writer.
    pub(super) muxer: &'static str,
    pub(super) bitrate: Option<&'static str>,
}

const fn format(
    extension: &'static str,
    encoder: &'static str,
    muxer: &'static str,
    bitrate: Option<&'static str>,
) -> Format {
    Format {
        extension,
        encoder,
        muxer,
        bitrate,
    }
}

/// Every format, the default first.
pub const FORMATS: [Format; 9] = [
    format("wav", "pcm_s16le", "wav", None),
    format("mp3", "libmp3lame", "mp3", Some("192k")),
    format("m4a", "aac", "ipod", Some("192k")),
    format("aac", "aac", "adts", Some("192k")),
    format("flac", "flac", "flac", None),
    format("ogg", "libvorbis", "ogg", None),
    format("opus", "libopus", "opus", None),
    format("webm", "libopus", "webm", None),
    format("aiff", "pcm_s16be", "aiff", None),
];

impl Format {
    /// The format a path's extension names. Letter case does not matter.
    pub fn of(path: &Path) -> Result<Format> {
        let extension = path
            .extension()
            .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        FORMATS
            .into_iter()
            .find(|format| format.extension == extension)
            .ok_or_else(|| {
                let known: Vec<&str> = FORMATS.iter().map(|format| format.extension).collect();
                HearError::invalid(format!(
                    "{} does not name a supported format",
                    path.display()
                ))
                .with_hint(format!("End the output path in .{}.", known.join(", .")))
                .with_path(path)
            })
    }

    /// Whether this is WAV, which hear reads and records without other tools.
    pub fn is_wav(self) -> bool {
        self.extension == "wav"
    }
}
