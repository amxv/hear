//! Results of a capture: published clips, levels and the source used.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Serialize;

use crate::block::StreamFormat;
use crate::target::CaptureTarget;

/// A finalized file with measured media facts and its source interval.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Clip {
    /// Absolute path of the published file.
    pub path: PathBuf,
    /// Size of the file on disk.
    pub bytes: u64,
    /// Measured length of the file.
    pub seconds: f64,
    /// Exact frame count. Unknown for lossy formats.
    pub frames: Option<u64>,
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u16,
    /// Title, artist and similar tags the file carries. Recordings have none.
    pub tags: BTreeMap<String, String>,
    /// Offset of the first frame from the start of the source, in seconds.
    pub start_seconds: f64,
}

/// Level of one original source channel. Logarithmic values are `null` at
/// digital zero.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelLevel {
    pub peak_dbfs: Option<f64>,
    pub rms_dbfs: Option<f64>,
}

/// Levels measured on the original channels before any downmix.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Levels {
    pub channels: Vec<ChannelLevel>,
    /// True when the channels carried sound that largely cancelled in the
    /// mono downmix. Retry with `--stereo`.
    pub mono_cancellation: bool,
}

/// Ordered clips, observed levels, the selected source and measured losses.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureReport {
    pub clips: Vec<Clip>,
    pub target: CaptureTarget,
    /// Format the source delivered before normalization.
    pub source: StreamFormat,
    /// The length asked for. `None` when silence ended the recording.
    pub requested_seconds: Option<f64>,
    /// Recorded length: `frames` at 48 kHz.
    pub seconds: f64,
    /// Recorded frames across all clips.
    pub frames: u64,
    pub levels: Levels,
    /// Frames the source reported lost. Recordings fail on any loss, so a
    /// published report always has zero.
    pub lost_frames: u64,
    /// When the sound began that started a recording until silence, in seconds
    /// since the source was armed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sound_at_seconds: Option<f64>,
    /// When the silence began that ended it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub silence_at_seconds: Option<f64>,
}
