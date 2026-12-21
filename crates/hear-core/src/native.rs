//! Native output capture through cpal. No cpal type leaves this module.
//!
//! The realtime callback only converts samples and copies whole callbacks
//! into a preallocated lock-free ring. When the ring is full it drops the
//! callback and counts the frames; the loss travels through a second ring as
//! a mark at its exact position, so the consumer sees it in order.
//!
//! Every backend starts on the default output. cpal can follow a changed
//! default device, so a route change ends the session as `target_lost`
//! instead of silently recording a different device.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, SizedSample};
use rtrb::{Consumer, Producer, RingBuffer};

use crate::block::{AudioBlock, SampleFormat, StreamFormat};
use crate::error::{ErrorCode, HearError, Result};
use crate::session::{CaptureSession, SessionEvent, unsupported_selector};
use crate::target::{CaptureTarget, TargetKind, TargetScope, TargetSelector};

/// Seconds of audio the ring holds before a slow consumer loses frames.
const RING_SECONDS: usize = 2;
/// Loss marks that can wait for the consumer.
const MARKS: usize = 64;
/// Largest block handed to the consumer, in milliseconds.
const BLOCK_MILLIS: usize = 20;
/// How often a waiting consumer looks for new frames.
const WAIT_INTERVAL: Duration = Duration::from_millis(5);
/// How long the OS may take to open the stream.
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) fn open(selector: &TargetSelector) -> Result<Box<dyn CaptureSession>> {
    if *selector != TargetSelector::DefaultOutput {
        return Err(unsupported_selector(selector));
    }
    let output = default_output()?;
    let config = output
        .config
        .map_err(|error| open_error("read the output format", &error))?;
    let format = StreamFormat {
        sample_rate: config.sample_rate(),
        channels: config.channels(),
        sample_format: sample_format(config.sample_format())?,
    };
    let target = CaptureTarget {
        kind: TargetKind::DefaultOutput,
        scope: TargetScope::DeviceMix,
        name: output.name,
        id: output.id,
        pid: None,
        backend: output.backend.to_owned(),
    };
    let (shared, sink, receiver) = channel(format);
    let stream = build(&output.device, config, shared, sink)
        .map_err(|error| open_error("open the output", &error))?;
    stream
        .play()
        .map_err(|error| open_error("start capture", &error))?;
    Ok(Box::new(NativeSession {
        target,
        receiver,
        stream: Some(stream),
    }))
}

struct Output {
    device: cpal::Device,
    config: std::result::Result<cpal::SupportedStreamConfig, cpal::Error>,
    name: String,
    id: Option<String>,
    backend: &'static str,
}

/// PipeWire exposes the default sink's monitor as a separate input-capable
/// device. Its `default_output_device` cannot be captured.
#[cfg(target_os = "linux")]
fn default_output() -> Result<Output> {
    let host = cpal::host_from_id(cpal::HostId::PipeWire).map_err(|error| {
        HearError::new(
            ErrorCode::Unsupported,
            format!("No PipeWire session is available: {error}"),
        )
        .with_hint("Run hear inside a desktop session with PipeWire running.")
    })?;
    let device = host
        .devices()
        .map_err(|error| open_error("list outputs", &error))?
        .find(|device| device.id().is_ok_and(|id| id.id() == "sink_default"))
        .ok_or_else(no_output)?;
    Ok(Output {
        config: device.default_input_config(),
        // The monitor alias follows the default and identifies no device.
        name: "Default output".to_owned(),
        id: None,
        backend: "pipewire",
        device,
    })
}

/// Core Audio and WASAPI record an output device when an input stream is
/// built on it. cpal opens the *inputs* of a device that has both, which
/// would be a microphone, so such a device is refused.
#[cfg(not(target_os = "linux"))]
fn default_output() -> Result<Output> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or_else(no_output)?;
    let name = device
        .description()
        .map_or_else(|_| "Default output".to_owned(), |d| d.name().to_owned());
    if device.supports_input() {
        return Err(HearError::new(
            ErrorCode::Unsupported,
            format!("{name} also has a microphone, so its output cannot be isolated yet"),
        )
        .with_hint("Select an output device without inputs, such as the built-in speakers."));
    }
    Ok(Output {
        config: device.default_output_config(),
        name,
        id: device.id().ok().map(|id| id.id().to_owned()),
        backend: if cfg!(target_os = "macos") {
            "coreaudio"
        } else {
            "wasapi"
        },
        device,
    })
}

fn no_output() -> HearError {
    HearError::new(
        ErrorCode::TargetNotFound,
        "There is no default output device",
    )
    .with_hint("Connect or enable an audio output and retry.")
}

fn sample_format(format: cpal::SampleFormat) -> Result<SampleFormat> {
    Ok(match format {
        cpal::SampleFormat::I8 => SampleFormat::I8,
        cpal::SampleFormat::I16 => SampleFormat::I16,
        cpal::SampleFormat::I24 => SampleFormat::I24,
        cpal::SampleFormat::I32 => SampleFormat::I32,
        cpal::SampleFormat::I64 => SampleFormat::I64,
        cpal::SampleFormat::U8 => SampleFormat::U8,
        cpal::SampleFormat::U16 => SampleFormat::U16,
        cpal::SampleFormat::U24 => SampleFormat::U24,
        cpal::SampleFormat::U32 => SampleFormat::U32,
        cpal::SampleFormat::U64 => SampleFormat::U64,
        cpal::SampleFormat::F32 => SampleFormat::F32,
        cpal::SampleFormat::F64 => SampleFormat::F64,
        other => {
            return Err(HearError::new(
                ErrorCode::Unsupported,
                format!("The output uses the unsupported sample format {other}"),
            ));
        }
    })
}

fn build(
    device: &cpal::Device,
    config: cpal::SupportedStreamConfig,
    shared: Arc<Shared>,
    sink: Sink,
) -> std::result::Result<cpal::Stream, cpal::Error> {
    match config.sample_format() {
        cpal::SampleFormat::I8 => build_as::<i8>(device, config, shared, sink),
        cpal::SampleFormat::I16 => build_as::<i16>(device, config, shared, sink),
        cpal::SampleFormat::I24 => build_as::<cpal::I24>(device, config, shared, sink),
        cpal::SampleFormat::I32 => build_as::<i32>(device, config, shared, sink),
        cpal::SampleFormat::I64 => build_as::<i64>(device, config, shared, sink),
        cpal::SampleFormat::U8 => build_as::<u8>(device, config, shared, sink),
        cpal::SampleFormat::U16 => build_as::<u16>(device, config, shared, sink),
        cpal::SampleFormat::U24 => build_as::<cpal::U24>(device, config, shared, sink),
        cpal::SampleFormat::U32 => build_as::<u32>(device, config, shared, sink),
        cpal::SampleFormat::U64 => build_as::<u64>(device, config, shared, sink),
        cpal::SampleFormat::F64 => build_as::<f64>(device, config, shared, sink),
        _ => build_as::<f32>(device, config, shared, sink),
    }
}

fn build_as<T>(
    device: &cpal::Device,
    config: cpal::SupportedStreamConfig,
    shared: Arc<Shared>,
    mut sink: Sink,
) -> std::result::Result<cpal::Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    device.build_input_stream::<T, _, _>(
        config.config(),
        move |data, _| sink.push(data),
        move |error| shared.report(&error),
        Some(OPEN_TIMEOUT),
    )
}

/// Frames lost just before delivered frame `at`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Mark {
    at: u64,
    frames: Option<u64>,
}

/// State the error callback shares with both ends of the ring.
#[derive(Default)]
struct Shared {
    /// The backend saw an overrun of unknown size.
    xrun: AtomicBool,
    failed: AtomicBool,
    failure: Mutex<Option<HearError>>,
}

impl Shared {
    fn report(&self, error: &cpal::Error) {
        let failure = match error.kind() {
            ErrorKind::Xrun => {
                self.xrun.store(true, Ordering::Release);
                return;
            }
            // Capture works without realtime priority.
            ErrorKind::RealtimeDenied => return,
            ErrorKind::DeviceChanged => HearError::new(
                ErrorCode::TargetLost,
                "The default output changed during capture",
            )
            .with_hint("Retry to capture the new default output."),
            ErrorKind::DeviceNotAvailable => HearError::new(
                ErrorCode::TargetLost,
                format!("The output device disappeared: {error}"),
            )
            .with_hint("Reconnect the device or choose another output, then retry."),
            ErrorKind::PermissionDenied => access_denied(error),
            _ => HearError::new(
                ErrorCode::BrokenSource,
                format!("Audio capture failed: {error}"),
            )
            .with_hint("Check the output device and retry."),
        };
        self.failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert(failure);
        self.failed.store(true, Ordering::Release);
    }
}

fn channel(format: StreamFormat) -> (Arc<Shared>, Sink, Receiver) {
    let channels = usize::from(format.channels.max(1));
    let rate = format.sample_rate as usize;
    let (samples_in, samples_out) = RingBuffer::new(rate * channels * RING_SECONDS);
    let (marks_in, marks_out) = RingBuffer::new(MARKS);
    let shared = Arc::new(Shared::default());
    let sink = Sink {
        samples: samples_in,
        marks: marks_in,
        shared: Arc::clone(&shared),
        channels,
        delivered: 0,
        lost: 0,
        gap: false,
    };
    let receiver = Receiver {
        samples: samples_out,
        marks: marks_out,
        shared: Arc::clone(&shared),
        format,
        channels,
        block_samples: (rate * BLOCK_MILLIS / 1000).max(1) * channels,
        read: 0,
        lost: 0,
    };
    (shared, sink, receiver)
}

/// The realtime end: never blocks, allocates or performs I/O.
struct Sink {
    samples: Producer<f32>,
    marks: Producer<Mark>,
    shared: Arc<Shared>,
    channels: usize,
    delivered: u64,
    lost: u64,
    gap: bool,
}

impl Sink {
    fn push<T: Copy>(&mut self, data: &[T])
    where
        f32: FromSample<T>,
    {
        let frames = data.len() / self.channels;
        if frames == 0 {
            return;
        }
        // An overrun before the first frame is not part of the recording.
        if self.shared.xrun.swap(false, Ordering::AcqRel) && self.delivered > 0 {
            self.gap = true;
        }
        // The mark goes in before the samples that follow the loss, so a
        // consumer that sees those samples also sees the mark.
        if self.samples.slots() < frames * self.channels || !self.mark_loss() {
            self.lost += frames as u64;
            return;
        }
        if let Ok(chunk) = self.samples.write_chunk_uninit(frames * self.channels) {
            chunk.fill_from_iter(data.iter().map(|&sample| f32::from_sample_(sample)));
            self.delivered += frames as u64;
        }
    }

    /// Publishes a pending loss. False when the marks ring is full.
    fn mark_loss(&mut self) -> bool {
        if self.lost == 0 && !self.gap {
            return true;
        }
        let mark = Mark {
            at: self.delivered,
            frames: (!self.gap).then_some(self.lost),
        };
        if self.marks.push(mark).is_err() {
            return false;
        }
        self.lost = 0;
        self.gap = false;
        true
    }
}

/// The consumer end of the ring.
struct Receiver {
    samples: Consumer<f32>,
    marks: Consumer<Mark>,
    shared: Arc<Shared>,
    format: StreamFormat,
    channels: usize,
    block_samples: usize,
    /// Frames read from the ring.
    read: u64,
    /// Known lost frames, which also advance the reported position.
    lost: u64,
}

impl Receiver {
    fn next_event(&mut self, deadline: Instant) -> SessionEvent {
        loop {
            // Read the failure flag and the sample count before the marks:
            // whatever was written before them is then visible too.
            let failed = self.shared.failed.load(Ordering::Acquire);
            let mut available = self.samples.slots();
            if let Ok(&mark) = self.marks.peek() {
                if mark.at == self.read {
                    let _ = self.marks.pop();
                    let at_frame = self.read + self.lost;
                    self.lost += mark.frames.unwrap_or(0);
                    return SessionEvent::Loss {
                        at_frame,
                        frames: mark.frames,
                    };
                }
                available = available.min((mark.at - self.read) as usize * self.channels);
            }
            let take = available.min(self.block_samples);
            if take > 0
                && let Ok(chunk) = self.samples.read_chunk(take)
            {
                let start_frame = self.read + self.lost;
                self.read += (take / self.channels) as u64;
                return SessionEvent::Block(AudioBlock {
                    format: self.format,
                    start_frame,
                    samples: chunk.into_iter().collect(),
                });
            }
            if failed {
                let failure = self
                    .shared
                    .failure
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                return match failure {
                    Some(error) => SessionEvent::Failed(error),
                    None => SessionEvent::Ended,
                };
            }
            let now = Instant::now();
            if now >= deadline {
                return SessionEvent::Idle;
            }
            std::thread::sleep(WAIT_INTERVAL.min(deadline - now));
        }
    }
}

struct NativeSession {
    target: CaptureTarget,
    receiver: Receiver,
    stream: Option<cpal::Stream>,
}

impl CaptureSession for NativeSession {
    fn target(&self) -> &CaptureTarget {
        &self.target
    }

    fn format(&self) -> StreamFormat {
        self.receiver.format
    }

    fn next_event(&mut self, deadline: Instant) -> SessionEvent {
        if self.stream.is_none() {
            return SessionEvent::Ended;
        }
        self.receiver.next_event(deadline)
    }

    fn stop(&mut self) {
        // Dropping the stream joins cpal's worker and releases the OS objects.
        self.stream = None;
    }
}

fn open_error(action: &str, error: &cpal::Error) -> HearError {
    match error.kind() {
        ErrorKind::PermissionDenied => access_denied(error),
        ErrorKind::DeviceNotAvailable => no_output(),
        ErrorKind::HostUnavailable => HearError::new(
            ErrorCode::Unsupported,
            format!("The system audio service is not available: {error}"),
        )
        .with_hint("Start the audio service and retry."),
        ErrorKind::UnsupportedConfig | ErrorKind::UnsupportedOperation => {
            HearError::new(ErrorCode::Unsupported, format!("Cannot {action}: {error}"))
                .with_hint("Choose another output device and retry.")
        }
        _ => HearError::new(ErrorCode::BrokenSource, format!("Cannot {action}: {error}"))
            .with_hint("Check the output device and retry."),
    }
}

fn access_denied(error: &cpal::Error) -> HearError {
    HearError::new(
        ErrorCode::AccessDenied,
        format!("The system refused access to audio output: {error}"),
    )
    .with_hint("Allow system audio recording for the app that runs hear, then retry.")
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMAT: StreamFormat = StreamFormat {
        sample_rate: 1000,
        channels: 2,
        sample_format: SampleFormat::F32,
    };

    fn next(receiver: &mut Receiver) -> SessionEvent {
        receiver.next_event(Instant::now())
    }

    #[test]
    fn overflow_is_reported_in_order_with_its_length() {
        let (_shared, mut sink, mut receiver) = channel(FORMAT);
        sink.push(&[0.25_f32; 3000]);
        sink.push(&[0.5_f32; 2000]);
        let mut before = 0;
        while before < 1500 {
            match next(&mut receiver) {
                SessionEvent::Block(block) => {
                    assert_eq!(block.start_frame, before);
                    before += block.frames() as u64;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        assert!(matches!(next(&mut receiver), SessionEvent::Idle));
        sink.push(&[0.75_f32; 20]);
        assert!(matches!(
            next(&mut receiver),
            SessionEvent::Loss {
                at_frame: 1500,
                frames: Some(1000)
            }
        ));
        match next(&mut receiver) {
            SessionEvent::Block(block) => {
                assert_eq!(block.start_frame, 2500);
                assert_eq!(block.samples, vec![0.75; 20]);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn overrun_counts_only_after_the_first_frame() {
        let (shared, mut sink, mut receiver) = channel(FORMAT);
        shared.report(&ErrorKind::Xrun.into());
        sink.push(&[0.5_f32; 4]);
        assert!(matches!(next(&mut receiver), SessionEvent::Block(_)));
        shared.report(&ErrorKind::Xrun.into());
        sink.push(&[0.5_f32; 4]);
        assert!(matches!(
            next(&mut receiver),
            SessionEvent::Loss {
                at_frame: 2,
                frames: None
            }
        ));
        assert!(matches!(next(&mut receiver), SessionEvent::Block(_)));
    }

    #[test]
    fn failure_follows_the_frames_before_it() {
        let (shared, mut sink, mut receiver) = channel(FORMAT);
        shared.report(&ErrorKind::RealtimeDenied.into());
        sink.push(&[0.5_f32; 4]);
        shared.report(&ErrorKind::DeviceChanged.into());
        shared.report(&ErrorKind::StreamInvalidated.into());
        assert!(matches!(next(&mut receiver), SessionEvent::Block(_)));
        match next(&mut receiver) {
            SessionEvent::Failed(error) => assert_eq!(error.code, ErrorCode::TargetLost),
            other => panic!("unexpected {other:?}"),
        }
    }
}
