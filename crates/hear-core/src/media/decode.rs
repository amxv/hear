//! Reading the samples of a media file.

use std::path::Path;
use std::process::Stdio;

use super::export::{KEEP_TIME, explain};
use super::tools::{Running, Tool, next_piece};
use super::{check_input, file_url};
use crate::block::{SampleFormat, StreamFormat};
use crate::cancel::CancelToken;
use crate::error::{ErrorCode, HearError, Result};

/// Bytes of the AU header hear reads.
const HEADER_BYTES: usize = 24;
/// The AU number for big-endian 32-bit float samples.
const FLOAT_ENCODING: u32 = 6;

/// Decodes the first audio stream of a local file at its own rate and channels
/// and hands the interleaved samples to `each` in order.
///
/// FFmpeg reads on after damage and still succeeds, so anything it complains
/// about is an error here: what is missing cannot be judged.
pub(crate) fn decode(
    path: &Path,
    cancel: &CancelToken,
    mut each: impl FnMut(StreamFormat, &[f32]),
) -> Result<()> {
    check_input(path)?;
    let mut command = Tool::ffmpeg()?.command();
    command
        .args(["-nostdin", "-v", "error", "-protocol_whitelist", "file"])
        .arg("-i")
        .arg(file_url(path))
        .args(["-map", "0:a:0", "-af", KEEP_TIME])
        // AU is the simplest container that states the rate and channels.
        .args(["-c:a", "pcm_f32be", "-f", "au", "pipe:1"])
        .stdout(Stdio::piped());
    let (running, pieces) = Running::start_streaming(command)?;
    let mut bytes = Vec::new();
    let mut format = None;
    let mut samples = Vec::new();
    while let Some(piece) = next_piece(&pieces, cancel)? {
        bytes.extend_from_slice(&piece);
        if format.is_none() {
            let Some((found, offset)) = header(&bytes)? else {
                continue;
            };
            bytes.drain(..offset);
            format = Some(found);
        }
        let Some(format) = format else { continue };
        let frame = usize::from(format.channels) * size_of::<f32>();
        let whole = bytes.len() / frame * frame;
        samples.clear();
        samples.extend(
            bytes[..whole]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|value| f32::from_be_bytes(*value)),
        );
        bytes.drain(..whole);
        if !samples.is_empty() {
            each(format, &samples);
        }
    }
    let finished = running.wait(cancel)?;
    if !finished.status.success() {
        return Err(explain(&finished, path, &[], cancel));
    }
    if !finished.stderr.trim().is_empty() {
        return Err(HearError::new(
            ErrorCode::BrokenSource,
            format!(
                "Parts of {} are damaged: {}",
                path.display(),
                finished.complaint()
            ),
        )
        .with_hint("Use a complete copy of the file.")
        .with_path(path));
    }
    Ok(())
}

/// Reads the header once all of it has arrived. Returns where the samples
/// start.
fn header(bytes: &[u8]) -> Result<Option<(StreamFormat, usize)>> {
    let (words, _) = bytes.as_chunks::<4>();
    let Some([magic, offset, _, encoding, rate, channels]) = words.first_chunk::<6>() else {
        return Ok(None);
    };
    let offset = u32::from_be_bytes(*offset) as usize;
    let sample_rate = u32::from_be_bytes(*rate);
    let channels = u32::from_be_bytes(*channels) as u16;
    if magic != b".snd"
        || u32::from_be_bytes(*encoding) != FLOAT_ENCODING
        || offset < HEADER_BYTES
        || sample_rate == 0
        || channels == 0
    {
        return Err(HearError::new(
            ErrorCode::Internal,
            "Cannot understand FFmpeg's output",
        ));
    }
    let format = StreamFormat {
        sample_rate,
        channels,
        sample_format: SampleFormat::F32,
    };
    Ok((bytes.len() >= offset).then_some((format, offset)))
}
