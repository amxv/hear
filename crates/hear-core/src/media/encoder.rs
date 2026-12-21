//! Compressed recording: PCM goes into FFmpeg as it is captured.

use std::io::Write;
use std::path::Path;
use std::process::Stdio;
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::time::{Duration, Instant};

use super::file_url;
use super::format::Format;
use super::tools::{Running, Tool, environment_error, interrupted, missing_encoder, run};
use crate::OUTPUT_SAMPLE_RATE;
use crate::cancel::CancelToken;
use crate::error::{ErrorCode, HearError, Result};

/// Blocks waiting for FFmpeg. Together with the queue of a capture session
/// they absorb a short stall.
const QUEUED_BLOCKS: usize = 100;
/// Longest wait for FFmpeg to take more audio.
const STALL_LIMIT: Duration = Duration::from_secs(5);

/// Checks that FFmpeg can write `format`, before anything is recorded.
pub(crate) fn find(format: Format, cancel: &CancelToken) -> Result<Tool> {
    let ffmpeg = Tool::ffmpeg()?;
    let mut command = ffmpeg.command();
    command
        .args(["-hide_banner", "-v", "quiet", "-encoders"])
        .stdout(Stdio::piped());
    let finished = run(command, cancel)?;
    let known = String::from_utf8_lossy(&finished.stdout)
        .lines()
        .any(|line| line.split_whitespace().nth(1) == Some(format.encoder));
    if known {
        Ok(ffmpeg)
    } else {
        Err(missing_encoder(format.encoder))
    }
}

/// A running FFmpeg that takes 48 kHz PCM16.
pub(crate) struct Encoder {
    /// Taken when FFmpeg is asked why it ended.
    running: Option<Running>,
    blocks: SyncSender<Vec<u8>>,
}

impl Encoder {
    /// Starts writing `staged`, an existing private file.
    pub(crate) fn start(
        ffmpeg: &Tool,
        format: Format,
        channels: u16,
        staged: &Path,
    ) -> Result<Encoder> {
        let mut command = ffmpeg.command();
        command
            .args(["-nostdin", "-v", "error", "-xerror"])
            .args(["-abort_on", "empty_output", "-y"])
            .args(["-protocol_whitelist", "pipe", "-f", "s16le"])
            .args(["-ar", &OUTPUT_SAMPLE_RATE.to_string()])
            .args(["-ac", &channels.to_string()])
            .args(["-i", "pipe:0", "-map", "0:a:0"]);
        format.apply(&mut command);
        command.arg(file_url(staged)).stdin(Stdio::piped());
        let mut running = Running::start(command)?;
        let stdin = running.take_stdin();
        let (blocks, queue) = sync_channel::<Vec<u8>>(QUEUED_BLOCKS);
        std::thread::spawn(move || {
            let Some(mut stdin) = stdin else { return };
            for block in queue {
                // A failed write means FFmpeg ended. Its exit tells why.
                if stdin.write_all(&block).is_err() {
                    return;
                }
            }
        });
        Ok(Encoder {
            running: Some(running),
            blocks,
        })
    }

    pub(crate) fn write(&mut self, samples: &[i16], cancel: &CancelToken) -> Result<()> {
        let mut block: Vec<u8> = samples
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect();
        let started = Instant::now();
        loop {
            match self.blocks.try_send(block) {
                Ok(()) => return Ok(()),
                Err(TrySendError::Disconnected(_)) => {
                    self.outcome(cancel)?;
                    return Err(stopped("FFmpeg ended during the recording"));
                }
                Err(TrySendError::Full(back)) => block = back,
            }
            if cancel.is_cancelled() {
                return Err(interrupted());
            }
            if started.elapsed() > STALL_LIMIT {
                return Err(stopped("FFmpeg stopped accepting audio"));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Ends the audio and waits until the file is complete.
    pub(crate) fn finish(mut self, cancel: &CancelToken) -> Result<()> {
        // Dropping the only sender closes FFmpeg's input.
        self.blocks = sync_channel(0).0;
        self.outcome(cancel)
    }

    /// Waits for FFmpeg to end and explains a failure.
    fn outcome(&mut self, cancel: &CancelToken) -> Result<()> {
        let Some(running) = self.running.take() else {
            return Err(stopped("FFmpeg ended during the recording"));
        };
        let finished = running.wait(cancel)?;
        if finished.status.success() {
            return Ok(());
        }
        Err(environment_error(&finished)
            .unwrap_or_else(|| stopped(&format!("FFmpeg failed: {}", finished.complaint()))))
    }
}

fn stopped(message: &str) -> HearError {
    HearError::new(ErrorCode::IoError, message)
        .with_hint("Retry, or record to a .wav file, which needs no FFmpeg.")
}
