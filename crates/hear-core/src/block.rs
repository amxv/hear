//! Interleaved audio frames as they leave a capture session.

use serde::{Deserialize, Serialize};

/// Native sample encoding of a source. Blocks always carry `f32` samples;
/// this records what the device delivered before conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SampleFormat {
    I16,
    I24,
    I32,
    F32,
}

/// Rate, channel count and native encoding of a stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamFormat {
    pub sample_rate: u32,
    pub channels: u16,
    pub sample_format: SampleFormat,
}

/// Complete interleaved frames with a monotonic position.
///
/// `samples` holds `frames() * format.channels` values in `[-1.0, 1.0]`.
/// `start_frame` is the block's position in the source's own sample rate,
/// counted from the first delivered frame. Lost frames of known length advance
/// it, so a gap between blocks is visible in the positions.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioBlock {
    pub format: StreamFormat,
    pub start_frame: u64,
    pub samples: Vec<f32>,
}

impl AudioBlock {
    pub fn frames(&self) -> usize {
        self.samples.len() / usize::from(self.format.channels.max(1))
    }
}
