//! Raw PCM for another program, as it is captured.

use std::time::Duration;

use crate::OUTPUT_SAMPLE_RATE;
use crate::cancel::CancelToken;
use crate::error::Result;
use crate::live::{Feed, Observer, with_session};
use crate::normalize::Normalizer;
use crate::pump::{Pump, Reader};
use crate::session::CaptureSession;

/// Channels of a stream. A mono source is on both.
pub const STREAM_CHANNELS: u16 = 2;
/// Bytes that may wait for the reader: one second.
pub const STREAM_QUEUE_BYTES: usize =
    OUTPUT_SAMPLE_RATE as usize * STREAM_CHANNELS as usize * size_of::<f32>();
/// How long the reader may take for what is left when a stream ends.
const DRAIN_LIMIT: Duration = Duration::from_millis(500);

/// Writes 48 kHz stereo as interleaved little-endian `f32` samples until the
/// reader closes its end, which is success.
///
/// Raw samples cannot mark a gap, so lost frames end the stream, as does a
/// reader that takes nothing for 5 s. Everything before that is delivered.
pub fn stream(
    session: &mut dyn CaptureSession,
    pump: Pump,
    cancel: &CancelToken,
    observer: &mut dyn Observer,
) -> Result<()> {
    let result = with_session(session, |session| {
        let mut normalizer = Normalizer::new(session.format(), STREAM_CHANNELS)?;
        let mut samples = Vec::new();
        observer.ready(session.target(), session.format())?;
        let mut feed = Feed::new(session, cancel);
        loop {
            let block = feed.block()?;
            samples.clear();
            normalizer.push(&block.samples, &mut samples);
            if samples.is_empty() {
                continue;
            }
            let bytes = samples.iter().flat_map(|value| value.to_le_bytes());
            if pump.send(bytes.collect(), cancel)? == Reader::Gone {
                return Ok(());
            }
        }
    });
    // Why the stream ended matters more than whether the reader took the rest.
    let _ = pump.finish(DRAIN_LIMIT);
    result
}
