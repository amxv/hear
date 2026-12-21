//! Native output capture. The only module that names the capture library.
//!
//! `capture-system-or-process-audio` opens the audio service of each system:
//! PipeWire (loaded at run time), Core Audio process taps or WASAPI loopback.
//! It has its own realtime callback and hands over a few milliseconds of audio
//! through a small queue. A reader thread empties that queue into a bounded
//! channel holding several seconds, so a slow disk cannot lose frames.
//!
//! The default output is resolved once and opened by its identifier. Changing
//! the default afterwards does not move the recording.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use capture::{
    BackendId, Backends, CapabilityError, CaptureManager, CaptureRequest, Control, Discovery,
    Failure, Format, OnFormatChange, PartialReason, PermissionPolicy, SampleType, Stop,
};

use crate::block::{AudioBlock, SampleFormat, StreamFormat};
use crate::error::{ErrorCode, HearError, Result};
use crate::session::{CaptureSession, SessionEvent, unsupported_selector};
use crate::target::{CaptureTarget, TargetKind, TargetScope, TargetSelector};

/// Audio moved from the library in one read, in milliseconds.
const BLOCK_MILLIS: u32 = 20;
/// Blocks held for a slow consumer: at least four seconds of audio.
const QUEUED_BLOCKS: usize = 200;
/// Longest wait for a full block, which also bounds the reaction to a stop.
const READ_TIMEOUT: Duration = Duration::from_millis(50);
/// How long the library may take to release its native objects.
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) fn open(selector: &TargetSelector) -> Result<Box<dyn CaptureSession>> {
    if *selector != TargetSelector::DefaultOutput {
        return Err(unsupported_selector(selector));
    }
    let device = default_output()?;
    let target = CaptureTarget {
        kind: TargetKind::DefaultOutput,
        scope: TargetScope::DeviceMix,
        name: device
            .name()
            .map_or_else(|| "Default output".to_owned(), |name| name.to_string()),
        id: device.clean_device_id().map(str::to_owned),
        pid: None,
        backend: BACKEND.as_str().to_owned(),
    };
    let request = CaptureRequest::single(device)
        .with_backends(backends()?)
        .with_on_format_change(OnFormatChange::Fail)
        // Never prompts for the microphone or the screen.
        .with_permission_policy(PermissionPolicy::CheckOnly);
    let manager = CaptureManager::open(request).map_err(open_error)?;
    let native = manager
        .output_format()
        .cloned()
        .ok_or_else(|| HearError::new(ErrorCode::BrokenSource, "The output reported no format"))?;
    let format = StreamFormat {
        sample_rate: native.rate(),
        channels: native.channels(),
        sample_format: match native.sample() {
            SampleType::F32 => SampleFormat::F32,
            SampleType::I16 => SampleFormat::I16,
            SampleType::I24 => SampleFormat::I24,
            SampleType::I32 => SampleFormat::I32,
        },
    };
    // From here on every frame is kept, before the caller announces readiness.
    manager.arm();
    let (sender, receiver) = sync_channel(QUEUED_BLOCKS);
    let stop = Arc::new(AtomicBool::new(false));
    let reader = Reader {
        manager,
        native,
        format,
        device: target.id.clone(),
        queue: Queue::new(sender),
        stop: Arc::clone(&stop),
    };
    let thread = std::thread::Builder::new()
        .name("hear-capture".to_owned())
        .spawn(move || reader.run())
        .map_err(|error| HearError::io("Cannot start the capture thread", &error))?;
    Ok(Box::new(NativeSession {
        target,
        format,
        receiver,
        stop,
        thread: Some(thread),
    }))
}

const BACKEND: BackendId = if cfg!(target_os = "macos") {
    BackendId::CoreAudio
} else if cfg!(windows) {
    BackendId::Wasapi
} else {
    BackendId::PipeWire
};

/// One backend per system. The library's own fallbacks, PulseAudio and
/// ScreenCaptureKit, are switched off.
fn backends() -> Result<Backends> {
    Backends::new(
        Some(vec![BackendId::Wasapi]),
        Some(vec![BackendId::PipeWire]),
        Some(vec![BackendId::CoreAudio]),
    )
    .map_err(|error| open_error(error.into()))
}

/// The output device that is the default right now.
fn default_output() -> Result<capture::CaptureTarget> {
    let discovery = Discovery::with_backends(backends()?).map_err(open_error)?;
    let id = discovery
        .default_output_device_id()
        .map_err(open_error)?
        .ok_or_else(no_output)?;
    discovery
        .output_devices()
        .map_err(open_error)?
        .into_iter()
        .find(|device| device.clean_device_id() == Some(&*id))
        .ok_or_else(no_output)
}

/// What the reader thread sends. Losses and the final error keep their place
/// among the blocks.
enum Message {
    Block(AudioBlock),
    Loss { at_frame: u64, frames: Option<u64> },
    Failed(HearError),
    Ended,
}

struct Reader {
    manager: CaptureManager,
    native: Arc<Format>,
    format: StreamFormat,
    device: Option<String>,
    queue: Queue,
    stop: Arc<AtomicBool>,
}

impl Reader {
    fn run(mut self) {
        let frames = (self.format.sample_rate * BLOCK_MILLIS / 1000).max(1) as usize;
        let mut bytes = vec![0_u8; frames * self.native.bytes_per_frame()];
        while !self.stop.load(Ordering::Acquire) {
            let read = match self.manager.read_into(&mut bytes, frames, READ_TIMEOUT) {
                Ok(read) => read,
                Err(error) => {
                    self.queue
                        .finish(Message::Failed(broken(format!("{error:?}"))));
                    break;
                }
            };
            if read.frames > 0 {
                let filled = read.frames * self.native.bytes_per_frame();
                let samples = decode(&bytes[..filled], self.format.sample_format);
                self.queue.block(self.format, samples);
            }
            if let Some(control) = &read.control {
                if control.format != self.native {
                    self.queue
                        .finish(Message::Failed(broken("its audio format changed".into())));
                    break;
                }
                if let Some(frames) = lost_frames(control) {
                    self.queue.loss(frames);
                }
            }
            match read.reason {
                PartialReason::Eof => {
                    self.queue.finish(Message::Ended);
                    break;
                }
                PartialReason::Failure(failure) => {
                    let error = self.failure(failure);
                    self.queue.finish(Message::Failed(error));
                    break;
                }
                _ => {}
            }
        }
        self.manager.stop(Stop::Abort);
        self.manager.wait_cleanup(CLEANUP_TIMEOUT);
    }

    /// The library reports a removed device and a stopped audio service alike,
    /// so look whether the device is still there.
    fn failure(&self, failure: Failure) -> HearError {
        if matches!(failure, Failure::QueueOverflow | Failure::PoolExhaustion) {
            return HearError::new(ErrorCode::Discontinuity, "The source lost audio")
                .with_hint("The system could not keep up. Close busy applications and retry.");
        }
        let devices = backends()
            .and_then(|backends| Discovery::with_backends(backends).map_err(open_error))
            .and_then(|discovery| discovery.output_devices().map_err(open_error));
        match devices {
            Ok(devices)
                if !devices
                    .iter()
                    .any(|device| device.clean_device_id() == self.device.as_deref()) =>
            {
                HearError::new(ErrorCode::TargetLost, "The output device disappeared")
                    .with_hint("Reconnect the device or choose another output, then retry.")
            }
            Ok(_) => broken("the audio service closed it".into()),
            Err(_) => broken("the audio service stopped".into()),
        }
    }
}

fn broken(reason: String) -> HearError {
    HearError::new(
        ErrorCode::BrokenSource,
        format!("Audio capture failed: {reason}"),
    )
    .with_hint("Check the output device and retry.")
}

/// Frames a boundary reports lost: `None` for no loss, `Some(None)` when the
/// library does not know how many.
fn lost_frames(control: &Control) -> Option<Option<u64>> {
    let entries = control.losses.entries();
    if entries.is_empty() {
        return None;
    }
    let unknown = entries.iter().any(|loss| loss.unknown);
    Some((!unknown).then(|| entries.iter().map(|loss| loss.known_frames).sum()))
}

/// Converts little-endian PCM to samples in `[-1.0, 1.0]`.
fn decode(bytes: &[u8], format: SampleFormat) -> Vec<f32> {
    match format {
        SampleFormat::F32 => samples(bytes, f32::from_le_bytes),
        SampleFormat::I16 => samples(bytes, |b| f32::from(i16::from_le_bytes(b)) / 32_768.0),
        SampleFormat::I24 => samples(bytes, |[a, b, c]| {
            i32::from_le_bytes([0, a, b, c]) as f32 / 2_147_483_648.0
        }),
        SampleFormat::I32 => samples(bytes, |b| i32::from_le_bytes(b) as f32 / 2_147_483_648.0),
    }
}

fn samples<const N: usize>(bytes: &[u8], convert: impl Fn([u8; N]) -> f32) -> Vec<f32> {
    bytes
        .as_chunks()
        .0
        .iter()
        .map(|&sample| convert(sample))
        .collect()
}

/// The sending end of the channel. When the consumer falls behind, whole
/// blocks are dropped and counted, never waited for.
struct Queue {
    sender: SyncSender<Message>,
    position: u64,
    lost: u64,
    /// The pending loss includes an unknown number of frames.
    uncounted: bool,
}

impl Queue {
    fn new(sender: SyncSender<Message>) -> Self {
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
    fn finish(&mut self, message: Message) {
        let _ = self.sender.send(message);
    }
}

struct NativeSession {
    target: CaptureTarget,
    format: StreamFormat,
    receiver: Receiver<Message>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl CaptureSession for NativeSession {
    fn target(&self) -> &CaptureTarget {
        &self.target
    }

    fn format(&self) -> StreamFormat {
        self.format
    }

    fn next_event(&mut self, deadline: Instant) -> SessionEvent {
        let wait = deadline.saturating_duration_since(Instant::now());
        match self.receiver.recv_timeout(wait) {
            Ok(Message::Block(block)) => SessionEvent::Block(block),
            Ok(Message::Loss { at_frame, frames }) => SessionEvent::Loss { at_frame, frames },
            Ok(Message::Failed(error)) => SessionEvent::Failed(error),
            Err(RecvTimeoutError::Timeout) => SessionEvent::Idle,
            Ok(Message::Ended) | Err(RecvTimeoutError::Disconnected) => SessionEvent::Ended,
        }
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Unblocks a reader that waits to deliver its last message.
        self.receiver = sync_channel(0).1;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for NativeSession {
    fn drop(&mut self) {
        self.stop();
    }
}

fn no_output() -> HearError {
    HearError::new(
        ErrorCode::TargetNotFound,
        "There is no default output device",
    )
    .with_hint("Connect or enable an audio output and retry.")
}

fn open_error(error: CapabilityError) -> HearError {
    let message = format!("Cannot capture audio: {error}");
    let (code, hint) = match &error {
        CapabilityError::PermissionDenied => (
            ErrorCode::AccessDenied,
            "Allow system audio recording for the app that runs hear, then retry.",
        ),
        CapabilityError::ClientLibraryUnavailable { .. } => (
            ErrorCode::MissingDependency,
            "Install PipeWire 0.3.65 or later. hear needs its client library, libpipewire-0.3.",
        ),
        CapabilityError::ServerUnavailable => (
            ErrorCode::Unsupported,
            "Run hear in a desktop session where the system audio service is running.",
        ),
        CapabilityError::BackendVersionTooOld { .. } => (
            ErrorCode::Unsupported,
            "Update the operating system or its audio service.",
        ),
        CapabilityError::UnsupportedScope
        | CapabilityError::UnsupportedTargetKind
        | CapabilityError::UnsupportedFormat
        | CapabilityError::NotImplemented => (
            ErrorCode::Unsupported,
            "Choose another output device and retry.",
        ),
        CapabilityError::InvalidTarget | CapabilityError::NoSuchProcess => (
            ErrorCode::TargetNotFound,
            "Check that the source still exists and retry.",
        ),
        CapabilityError::PidReused | CapabilityError::StaleNativeObject(_) => (
            ErrorCode::TargetLost,
            "The process was replaced. Find the application again and retry.",
        ),
        _ => (
            ErrorCode::BrokenSource,
            "Check the output device and retry.",
        ),
    };
    HearError::new(code, message).with_hint(hint)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMAT: StreamFormat = StreamFormat {
        sample_rate: 1000,
        channels: 2,
        sample_format: SampleFormat::F32,
    };

    fn session(blocks: usize) -> (Queue, NativeSession) {
        let (sender, receiver) = sync_channel(blocks);
        let session = NativeSession {
            target: CaptureTarget {
                kind: TargetKind::DefaultOutput,
                scope: TargetScope::DeviceMix,
                name: "test".to_owned(),
                id: None,
                pid: None,
                backend: "test".to_owned(),
            },
            format: FORMAT,
            receiver,
            stop: Arc::default(),
            thread: None,
        };
        (Queue::new(sender), session)
    }

    fn next(session: &mut NativeSession) -> SessionEvent {
        session.next_event(Instant::now())
    }

    fn start_of(event: SessionEvent) -> u64 {
        match event {
            SessionEvent::Block(block) => block.start_frame,
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn a_slow_consumer_sees_its_loss_in_place() {
        let (mut queue, mut session) = session(2);
        for _ in 0..5 {
            queue.block(FORMAT, vec![0.5; 20]);
        }
        assert_eq!(start_of(next(&mut session)), 0);
        assert_eq!(start_of(next(&mut session)), 10);
        assert!(matches!(next(&mut session), SessionEvent::Idle));
        queue.block(FORMAT, vec![0.5; 20]);
        assert!(matches!(
            next(&mut session),
            SessionEvent::Loss {
                at_frame: 20,
                frames: Some(30)
            }
        ));
        assert_eq!(start_of(next(&mut session)), 50);
    }

    #[test]
    fn a_source_loss_advances_the_position() {
        let (mut queue, mut session) = session(8);
        queue.block(FORMAT, vec![0.5; 20]);
        queue.loss(Some(7));
        queue.block(FORMAT, vec![0.5; 20]);
        queue.finish(Message::Failed(broken("test".to_owned())));
        assert_eq!(start_of(next(&mut session)), 0);
        assert!(matches!(
            next(&mut session),
            SessionEvent::Loss {
                at_frame: 10,
                frames: Some(7)
            }
        ));
        assert_eq!(start_of(next(&mut session)), 17);
        assert!(matches!(next(&mut session), SessionEvent::Failed(_)));
    }

    #[test]
    fn stopping_releases_a_reader_that_waits_for_room() {
        let (mut queue, mut session) = session(1);
        queue.block(FORMAT, vec![0.5; 20]);
        session.thread = Some(std::thread::spawn(move || queue.finish(Message::Ended)));
        session.stop();
        assert!(matches!(next(&mut session), SessionEvent::Ended));
    }

    #[test]
    fn decodes_every_native_encoding() {
        assert_eq!(decode(&0.25_f32.to_le_bytes(), SampleFormat::F32), [0.25]);
        assert_eq!(
            decode(&(-16_384_i16).to_le_bytes(), SampleFormat::I16),
            [-0.5]
        );
        assert_eq!(decode(&[0, 0, 0xC0], SampleFormat::I24), [-0.5]);
        assert_eq!(
            decode(&(1_i32 << 30).to_le_bytes(), SampleFormat::I32),
            [0.5]
        );
    }
}
