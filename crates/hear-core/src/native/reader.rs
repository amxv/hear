//! The thread between the capture library and the consumer of a session.
//!
//! The library's queue holds a few milliseconds. This thread empties it into a
//! bounded channel holding several seconds, so a slow disk cannot lose frames,
//! and applies the idle rule of [`crate::session`].

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};

use super::idle::{Check, Idle};
use crate::block::{AudioBlock, StreamFormat};
use crate::error::{ErrorCode, HearError};

/// Blocks held for a slow consumer: at least four seconds of audio.
pub(super) const QUEUED_BLOCKS: usize = 200;

/// What the reader thread sends. Losses and the final error keep their place
/// among the blocks.
pub(super) enum Message {
    Block(AudioBlock),
    Loss { at_frame: u64, frames: Option<u64> },
    Failed(HearError),
}

/// An opened source as the reader sees it.
pub(super) trait Source: Send {
    /// Waits a short time for audio and replaces `samples` with it.
    fn read(&mut self, samples: &mut Vec<f32>) -> Read;
}

/// What one read brought besides samples.
#[derive(Default)]
pub(super) struct Read {
    /// Time missing before the samples, by the clock of the source. `None` if that
    /// says nothing.
    pub missing: Option<Gap>,
    /// hear was held up for long before this read ended.
    pub held_up: bool,
    /// Frames lost after the samples: `Some(None)` when their number is unknown.
    pub lost: Option<Option<u64>>,
    /// The source delivers nothing further, and why.
    pub end: Option<HearError>,
}

/// How a source was found when the session opened.
pub(super) enum Start {
    /// Not looked at. Audio that arrives soon is frame zero.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    Unknown,
    /// It delivered these samples, which are frame zero.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Playing(Vec<f32>, Read),
    /// It delivered nothing, so the time until its first audio is silence, however
    /// short.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Idle,
}

pub(super) struct Reader<S> {
    pub source: S,
    pub start: Start,
    /// Digital silence says nothing about the source, which may be gone. It is
    /// held back until a check that began after it arrived confirms the target.
    pub doubt_zeros: bool,
    pub format: StreamFormat,
    pub queue: Queue,
    pub check: Check,
    pub stop: Arc<AtomicBool>,
}

impl<S: Source> Reader<S> {
    pub(super) fn run(mut self) {
        let mut idle = Idle::new(self.format.sample_rate, Arc::clone(&self.check));
        let mut samples = Vec::new();
        let mut first = None;
        match self.start {
            Start::Unknown => {}
            Start::Playing(audio, read) => {
                samples = audio;
                first = Some(read);
            }
            Start::Idle => idle.idle = true,
        }
        // Frames of digital silence held back.
        let mut held = 0;
        // A loss of unknown length was reported and not passed on yet.
        let mut broken = false;
        while !self.stop.load(Ordering::Acquire) {
            let read = first.take().unwrap_or_else(|| {
                samples.clear();
                self.source.read(&mut samples)
            });
            if read.held_up {
                idle.held_up();
            }
            // The source may know the length after all.
            if std::mem::take(&mut broken) && !matches!(read.missing, Some(Gap::Lost(_))) {
                self.queue.loss(None);
            }
            let frames = samples.len() as u64 / u64::from(self.format.channels);
            let position = self.queue.position + held;
            let doubtful = self.doubt_zeros && samples.iter().all(|&sample| sample == 0.0);
            if frames > 0 {
                let confirmed = idle.confirmed;
                let by_clock = if doubtful {
                    idle.interrupted(frames, position)
                } else {
                    idle.resumed(frames, position)
                };
                let gap = Gap::between(by_clock, read.missing, confirmed, idle.unwatched);
                if doubtful {
                    match gap {
                        Gap::Silence(missing) => held += missing + frames,
                        Gap::Lost(missing) => {
                            // Zeros that no check confirmed are lost with it.
                            idle.forget_check();
                            self.queue.loss(Some(held + missing));
                            held = frames;
                        }
                    }
                } else {
                    // Audio proves the target alive, and everything before it.
                    self.queue.silence(self.format, std::mem::take(&mut held));
                    match gap {
                        Gap::Silence(frames) => self.queue.silence(self.format, frames),
                        Gap::Lost(frames) => self.queue.loss(Some(frames)),
                    }
                    self.queue.block(self.format, samples.clone());
                }
                idle.arrived(self.queue.position + held);
            }
            if frames == 0 || doubtful {
                match idle.waiting(self.queue.position, held) {
                    Ok(confirmed) => {
                        held -= confirmed.held;
                        let silent = confirmed.held + confirmed.idle;
                        if confirmed.idle > 0 && idle.unwatched {
                            idle.unwatched = false;
                            self.queue.loss(Some(silent));
                        } else {
                            self.queue.silence(self.format, silent);
                        }
                    }
                    Err(error) => return self.queue.finish(error),
                }
            }
            // A source that starts, or plays again after idle time, may mark
            // the break before its first audio. It played nothing in between.
            let resuming = idle.confirmed || self.queue.position + held == 0;
            if let Some(frames) = read.lost
                && !(resuming && frames.is_none())
            {
                // Zeros that no check confirmed are lost with it.
                let unproven = std::mem::take(&mut held);
                if unproven > 0 {
                    idle.forget_check();
                    self.queue.loss(Some(unproven));
                }
                match frames {
                    Some(_) => self.queue.loss(frames),
                    None => broken = true,
                }
            }
            if let Some(error) = read.end {
                if broken {
                    self.queue.loss(None);
                }
                return self.queue.finish(error);
            }
        }
    }
}

/// Frames that stand for time in which nothing arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Gap {
    /// The target played nothing.
    Silence(u64),
    /// It may have played something that did not arrive.
    Lost(u64),
}

impl Gap {
    fn frames(self) -> u64 {
        match self {
            Gap::Silence(frames) | Gap::Lost(frames) => frames,
        }
    }

    /// The time still to be delivered before audio that arrived after an idle time
    /// `by_clock`, if there was one, and after `missing`, if the source knows. Part
    /// of it was already delivered if a check `confirmed` it. It is a loss if any
    /// of them says so or if hear was held up and left the target `unwatched`.
    fn between(
        by_clock: Option<Gap>,
        missing: Option<Gap>,
        confirmed: bool,
        unwatched: bool,
    ) -> Gap {
        let gap = match (by_clock, missing) {
            (Some(rest), Some(_)) if confirmed => rest,
            (_, Some(gap)) | (Some(gap), None) => gap,
            (None, None) => Gap::Silence(0),
        };
        let lost = |gap| matches!(gap, Some(Gap::Lost(_)));
        if gap.frames() > 0 && (unwatched || lost(by_clock) || lost(missing)) {
            Gap::Lost(gap.frames())
        } else {
            gap
        }
    }
}

/// The sending end of the channel. When the consumer falls behind, whole
/// blocks are dropped and counted, never waited for.
pub(super) struct Queue {
    sender: SyncSender<Message>,
    position: u64,
    lost: u64,
    /// The pending loss includes an unknown number of frames.
    uncounted: bool,
}

impl Queue {
    pub(super) fn new(sender: SyncSender<Message>) -> Self {
        Queue {
            sender,
            position: 0,
            lost: 0,
            uncounted: false,
        }
    }

    fn block(&mut self, format: StreamFormat, samples: Vec<f32>) {
        let frames = samples.len() as u64 / u64::from(format.channels);
        if self.lost > 0 || self.uncounted {
            let message = Message::Loss {
                at_frame: self.position - self.lost,
                frames: (!self.uncounted).then_some(self.lost),
            };
            if self.sender.try_send(message).is_err() {
                self.drop_frames(frames);
                return;
            }
            self.lost = 0;
            self.uncounted = false;
        }
        let message = Message::Block(AudioBlock {
            format,
            start_frame: self.position,
            samples,
        });
        match self.sender.try_send(message) {
            Ok(()) => self.position += frames,
            Err(TrySendError::Full(_)) => self.drop_frames(frames),
            // The session is stopping.
            Err(TrySendError::Disconnected(_)) => {}
        }
    }

    /// Delivers `frames` of silence in blocks of at most 100 ms.
    fn silence(&mut self, format: StreamFormat, mut frames: u64) {
        let longest = u64::from(format.sample_rate / 10).max(1);
        while frames > 0 {
            let now = frames.min(longest);
            self.block(
                format,
                vec![0.0; now as usize * usize::from(format.channels)],
            );
            frames -= now;
        }
    }

    fn drop_frames(&mut self, frames: u64) {
        self.position += frames;
        self.lost += frames;
    }

    /// Records a loss the library reported at the current position.
    fn loss(&mut self, frames: Option<u64>) {
        let message = Message::Loss {
            at_frame: self.position,
            frames,
        };
        self.position += frames.unwrap_or(0);
        // A full channel reports this together with its own loss.
        if self.sender.try_send(message).is_err() {
            self.lost += frames.unwrap_or(0);
            self.uncounted |= frames.is_none();
        }
    }

    /// Sends the last message, waiting for room. A stopping session drops its
    /// receiver, which ends the wait.
    fn finish(&mut self, error: HearError) {
        let _ = self.sender.send(Message::Failed(error));
    }
}

pub(super) fn broken(reason: impl std::fmt::Display) -> HearError {
    HearError::new(
        ErrorCode::BrokenSource,
        format!("Audio capture failed: {reason}"),
    )
    .with_hint("Check the output device and retry.")
}

#[cfg(test)]
mod tests;
