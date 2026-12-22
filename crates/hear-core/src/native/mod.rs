//! Native output and application capture. The only module that names the
//! capture library.
//!
//! `capture-system-or-process-audio` opens the audio service of each system:
//! PipeWire (loaded at run time), Core Audio process taps or WASAPI loopback.
//! It has its own realtime callback and hands over a few milliseconds of audio
//! through a small queue, which the thread in [`reader`] empties.
//!
//! What differs between the systems lives in one file per system. A target is
//! resolved once and opened by its identifier, or by its process ID and start
//! time. Changing the default output afterwards does not move the recording.

mod holds;
mod idle;
mod reader;
mod receiver;
mod timeline;

#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(windows, path = "windows.rs")]
mod platform;

use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use capture::{
    BackendId, Backends, CapabilityError, CaptureManager, CaptureRequest, Control, Discovery,
    Failure, Format, OnFormatChange, OnRootExit, PartialReason, PermissionPolicy, ProcessScope,
    SampleType, Stop,
};

use crate::block::{SampleFormat, StreamFormat};
use crate::cancel::CancelToken;
use crate::catalog::{self, Application, Device};
use crate::error::{ErrorCode, HearError, Result};
use crate::session::{CaptureSession, SessionEvent};
use crate::target::{CaptureTarget, TargetKind, TargetScope, TargetSelector};
use crate::worker;
use holds::Holds;
use idle::Alive;
use reader::{Gap, Message, QUEUED_BLOCKS, Queue, Read, Reader, Source, broken};
use receiver::{Receiver as Receiving, Threads};
use timeline::Timeline;

/// Audio moved from the library in one read, in milliseconds.
const BLOCK_MILLIS: u32 = 20;
/// Longest wait for a full block, which also bounds the reaction to a stop.
const READ_TIMEOUT: Duration = Duration::from_millis(50);
/// How long opening may take. On macOS that includes answering a permission prompt.
const OPEN_LIMIT: Duration = Duration::from_secs(if cfg!(target_os = "macos") { 60 } else { 10 });
/// How long the audio service may take to list what it has.
const LIST_LIMIT: Duration = Duration::from_secs(10);
/// How long the library may take to release its native objects.
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(2);
/// Longest wait for the first audio of an output, which PipeWire delivers all the
/// time.
#[cfg(target_os = "linux")]
const OUTPUT_LIMIT: Duration = Duration::from_secs(2);
/// The same for an application that plays. One that opened a stream and never
/// started it also counts as playing, and must not wait for long.
#[cfg(target_os = "linux")]
const APPLICATION_LIMIT: Duration = Duration::from_millis(500);

/// Call first in `main`. On Linux this starts the program again.
pub(crate) fn prepare_process() {
    #[cfg(target_os = "linux")]
    platform::prepare_process();
}

pub(crate) fn open(
    selector: &TargetSelector,
    cancel: &CancelToken,
) -> Result<Box<dyn CaptureSession>> {
    let selector = selector.clone();
    guarded(OPEN_LIMIT, cancel, move || open_now(&selector))
}

/// Every output device.
pub(crate) fn devices() -> Result<Vec<Device>> {
    guarded(LIST_LIMIT, &CancelToken::new(), devices_now)
}

/// Every application the audio service knows, playing or not.
pub(crate) fn applications() -> Result<Vec<Application>> {
    guarded(LIST_LIMIT, &CancelToken::new(), applications_now)
}

/// Runs `work` with a time limit. While a permission prompt is open, macOS answers
/// no program that starts to use audio, and the library waits for ever for a
/// PipeWire server that hangs. On Windows it has limits of its own.
fn guarded<T: Send + 'static>(
    limit: Duration,
    cancel: &CancelToken,
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    if cfg!(windows) {
        work()
    } else {
        within(limit, cancel, work)
    }
}

/// Runs `work` on a thread of its own and stops waiting for it after `limit` or
/// when cancelled. The first call into Core Audio can already block, so no other
/// thread may make one. A session that opens too late is closed.
fn within<T: Send + 'static>(
    limit: Duration,
    cancel: &CancelToken,
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    worker::start("hear-open", work)?
        .wait(Instant::now() + limit, cancel)?
        .unwrap_or_else(|| Err(no_answer()))
}

fn no_answer() -> HearError {
    // The prompt may be another program's, and it outlives that program.
    let (code, hint) = if cfg!(target_os = "macos") {
        (
            ErrorCode::AccessDenied,
            "Look for a macOS prompt that asks to record system audio, perhaps for another program, and answer it. Then retry.",
        )
    } else {
        (
            ErrorCode::BrokenSource,
            "Restart the audio service or sign in again, then retry.",
        )
    };
    HearError::new(code, "The audio service does not answer").with_hint(hint)
}

fn open_now(selector: &TargetSelector) -> Result<Box<dyn CaptureSession>> {
    let discovery = discovery()?;
    let (native_target, target) = match selector {
        TargetSelector::DefaultOutput => {
            let id = discovery
                .default_output_device_id()
                .map_err(audio_error)?
                .ok_or_else(no_output)?;
            output(&discovery, TargetKind::DefaultOutput, &id)?
        }
        TargetSelector::Device(id) => output(&discovery, TargetKind::Device, id)?,
        TargetSelector::Application(name) => {
            let running = running(&discovery)?;
            let listed: Vec<Application> = running.iter().map(|(app, _)| app.clone()).collect();
            let pid = catalog::find_program(&listed, name, || programs(&discovery))?;
            process(&discovery, running, pid)?
        }
        TargetSelector::Pid(pid) => process(&discovery, running(&discovery)?, *pid)?,
    };
    #[cfg(target_os = "macos")]
    platform::permit(target.kind).map_err(|error| error.with_target(target.clone()))?;
    let alive = alive(&native_target, &target);
    #[cfg(windows)]
    let service = platform::ServiceWatch::start()?;
    #[cfg(windows)]
    let alive = service.extend(alive);
    #[cfg(target_os = "macos")]
    let check = platform::idle_check(Arc::clone(&alive), &native_target, &discovery)?;
    #[cfg(target_os = "linux")]
    let check = platform::idle_check(Arc::clone(&alive), target.pid);
    #[cfg(windows)]
    let check: idle::Check = {
        let alive = Arc::clone(&alive);
        Arc::new(move |_| alive())
    };
    let threads = Threads::now();
    let manager = CaptureManager::open(request(native_target)?)
        .map_err(|error| open_error(&error, target.kind).with_target(target.clone()))?;
    let native = manager
        .output_format()
        .cloned()
        .ok_or_else(|| broken("the source reported no format"))?;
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
    let frames = (format.sample_rate * BLOCK_MILLIS / 1000).max(1) as usize;
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut source = Library {
        manager,
        bytes: vec![0; frames * native.bytes_per_frame()],
        frames,
        native,
        format: format.sample_format,
        alive,
        #[cfg(windows)]
        service,
        #[cfg(target_os = "linux")]
        family: platform::Family::new(target.pid),
        timeline: Timeline::new(format.sample_rate, platform::is_continuous(target.kind)),
        holds: Holds::new(Receiving::since(&threads), format.sample_rate)?,
        packet: frames,
        rest: None,
    };
    #[cfg(target_os = "linux")]
    let start =
        await_audio(&mut source, target.pid).map_err(|error| error.with_target(target.clone()))?;
    #[cfg(not(target_os = "linux"))]
    let start = reader::Start::Unknown;
    let reader = Reader {
        source,
        start,
        doubt_zeros: cfg!(target_os = "macos"),
        format,
        queue: Queue::new(sender),
        check,
        stop: Arc::clone(&stop),
    };
    let thread = std::thread::Builder::new()
        .name("hear-capture".to_owned())
        .spawn(move || {
            platform::prioritize(format.sample_rate);
            reader.run();
        })
        .map_err(|error| HearError::io("Cannot start the capture thread", &error))?;
    Ok(Box::new(NativeSession {
        target,
        format,
        receiver,
        stop,
        thread: Some(thread),
    }))
}

/// Waits until a source that plays really delivers audio, so that a session is
/// armed when it opens. PipeWire links a running stream only after a moment, and a
/// sound that began before that would be missed.
#[cfg(target_os = "linux")]
fn await_audio(source: &mut Library, process: Option<u32>) -> Result<reader::Start> {
    let limit = match process {
        None => OUTPUT_LIMIT,
        Some(pid) if platform::plays(pid)? => APPLICATION_LIMIT,
        Some(_) => return Ok(reader::Start::Idle),
    };
    let deadline = Instant::now() + limit;
    let mut samples = Vec::new();
    while Instant::now() < deadline {
        let read = source.read(&mut samples);
        if let Some(error) = read.end {
            return Err(error);
        }
        if !samples.is_empty() {
            return Ok(reader::Start::Playing(samples, read));
        }
    }
    if process.is_some() {
        return Ok(reader::Start::Idle);
    }
    Err(HearError::new(
        ErrorCode::NoFrames,
        "The output delivers no audio, not even silence",
    )
    .with_hint("Check that the session manager of PipeWire, such as WirePlumber, is running."))
}

fn request(target: capture::CaptureTarget) -> Result<CaptureRequest> {
    Ok(CaptureRequest::single(target)
        .with_backends(backends()?)
        .with_on_format_change(OnFormatChange::Fail)
        // Never prompts for the microphone or the screen.
        .with_permission_policy(PermissionPolicy::CheckOnly))
}

fn devices_now() -> Result<Vec<Device>> {
    let discovery = discovery()?;
    let default = discovery.default_output_device_id().map_err(audio_error)?;
    let devices = discovery.output_devices().map_err(audio_error)?;
    Ok(devices
        .iter()
        .filter_map(|device| {
            let id = device.clean_device_id()?;
            Some(Device {
                id: id.to_owned(),
                name: device.name().map_or(id, |name| name).to_owned(),
                default: default.as_deref() == Some(id),
                backend: platform::BACKEND.as_str().to_owned(),
            })
        })
        .collect())
}

fn applications_now() -> Result<Vec<Application>> {
    Ok(running(&discovery()?)?
        .into_iter()
        .filter(|(_, target)| target.active_audio().is_some())
        .map(|(application, _)| application)
        .collect())
}

/// Every running application, whether or not it uses audio yet, except hear.
///
/// The library counts a program that another one started from its folder, or from
/// a folder above or below, as part of that one and lists only the first.
fn running(discovery: &Discovery) -> Result<Vec<(Application, capture::CaptureTarget)>> {
    let targets = discovery.applications(false, true).map_err(audio_error)?;
    Ok(described(targets).collect())
}

/// Every running process by itself, and whether it uses audio.
fn programs(discovery: &Discovery) -> Result<Vec<(Application, bool)>> {
    let targets = discovery.processes(false, true).map_err(audio_error)?;
    Ok(described(targets)
        .map(|(program, target)| (program, target.active_audio().is_some()))
        .collect())
}

fn described(
    targets: Vec<capture::CaptureTarget>,
) -> impl Iterator<Item = (Application, capture::CaptureTarget)> {
    targets.into_iter().filter_map(|target| {
        let pid = target.pid().filter(|&pid| pid != std::process::id())?;
        #[cfg(target_os = "linux")]
        if !platform::is_application(pid) {
            return None;
        }
        Some((application(&target, pid), target))
    })
}

fn application(target: &capture::CaptureTarget, pid: u32) -> Application {
    Application {
        name: target
            .name()
            .map_or_else(|| format!("Process {pid}"), |name| name.to_string()),
        pid,
        id: target.app_id().map(|id| id.to_string()),
        playing: target.active_audio() == Some(true),
        backend: platform::BACKEND.as_str().to_owned(),
        aliases: platform::aliases(target),
    }
}

/// Resolves an output device that exists right now.
fn output(
    discovery: &Discovery,
    kind: TargetKind,
    id: &str,
) -> Result<(capture::CaptureTarget, CaptureTarget)> {
    let device = discovery
        .output_devices()
        .map_err(audio_error)?
        .into_iter()
        .find(|device| device.clean_device_id() == Some(id));
    let Some(device) = device else {
        return Err(match kind {
            TargetKind::DefaultOutput => no_output(),
            _ => catalog::no_device(id),
        });
    };
    let target = CaptureTarget {
        kind,
        scope: TargetScope::DeviceMix,
        name: device.name().map_or(id, |name| name).to_owned(),
        id: Some(id.to_owned()),
        pid: None,
        backend: platform::BACKEND.as_str().to_owned(),
    };
    Ok((device, target))
}

/// Resolves a running process and its children, pinned to its start time.
fn process(
    discovery: &Discovery,
    running: Vec<(Application, capture::CaptureTarget)>,
    pid: u32,
) -> Result<(capture::CaptureTarget, CaptureTarget)> {
    let known = running.into_iter().find(|(app, _)| app.pid == pid);
    let (application, native) = match known {
        Some(known) => known,
        // A helper process of an application.
        None => {
            let process = discovery
                .process(pid, ProcessScope::Tree, OnRootExit::Stop)
                .map_err(|error| match error {
                    CapabilityError::NoSuchProcess | CapabilityError::InvalidTarget => {
                        catalog::no_process(pid)
                    }
                    other => audio_error(other),
                })?;
            (application(&process, pid), process)
        }
    };
    #[cfg(target_os = "linux")]
    platform::check_application(pid, &application.name)?;
    let target = CaptureTarget {
        kind: TargetKind::Application,
        scope: TargetScope::ProcessTree,
        name: application.name,
        id: None,
        pid: Some(pid),
        backend: application.backend,
    };
    Ok((native, target))
}

/// Asks the audio service whether the target is still there. This opens a new
/// connection, so a service that has stopped cannot answer for it.
fn alive(native: &capture::CaptureTarget, target: &CaptureTarget) -> Alive {
    let device = target.id.clone();
    let process = target.pid.zip(native.process_start_time());
    Arc::new(move || {
        let stopped = |_| broken("the audio service stopped");
        let discovery = Discovery::with_backends(backends()?).map_err(stopped)?;
        let devices = discovery.output_devices().map_err(stopped)?;
        if let Some((pid, started)) = process {
            return match discovery.process(pid, ProcessScope::Tree, OnRootExit::Stop) {
                Ok(now) if now.process_start_time() == Some(started) => Ok(()),
                _ => Err(exited()),
            };
        }
        if devices
            .iter()
            .any(|found| found.clean_device_id() == device.as_deref())
        {
            return Ok(());
        }
        Err(
            HearError::new(ErrorCode::TargetLost, "The output device disappeared")
                .with_hint("Reconnect the device or choose another output, then retry."),
        )
    })
}

fn exited() -> HearError {
    HearError::new(ErrorCode::TargetLost, "The application exited")
        .with_hint("Keep the application running until the recording ends, then retry.")
}

fn discovery() -> Result<Discovery> {
    #[cfg(windows)]
    platform::require_service()?;
    #[cfg(target_os = "linux")]
    platform::require_access()?;
    Discovery::with_backends(backends()?).map_err(audio_error)
}

/// One backend per system. The library's own fallbacks, PulseAudio and
/// ScreenCaptureKit, are switched off.
fn backends() -> Result<Backends> {
    Backends::new(
        Some(vec![BackendId::Wasapi]),
        Some(vec![BackendId::PipeWire]),
        Some(vec![BackendId::CoreAudio]),
    )
    .map_err(|error| audio_error(error.into()))
}

/// The opened library session.
struct Library {
    manager: CaptureManager,
    native: Arc<Format>,
    format: SampleFormat,
    frames: usize,
    bytes: Vec<u8>,
    alive: Alive,
    #[cfg(windows)]
    service: platform::ServiceWatch,
    #[cfg(target_os = "linux")]
    family: platform::Family,
    timeline: Timeline,
    holds: Holds,
    /// How many frames to read at once: those of one packet, so that something
    /// missing between two is found in its place.
    packet: usize,
    /// The second part of what was read last, after something missing within it.
    rest: Option<(Vec<f32>, Read)>,
}

impl Source for Library {
    fn read(&mut self, samples: &mut Vec<f32>) -> Read {
        if let Some((rest, read)) = self.rest.take() {
            *samples = rest;
            return read;
        }
        #[cfg(windows)]
        if let Some(error) = self.service.lost() {
            return Read {
                end: Some(error),
                ..Read::default()
            };
        }
        #[cfg(target_os = "linux")]
        if let Err(error) = self.family.check() {
            return Read {
                end: Some(error),
                ..Read::default()
            };
        }
        let read = match self
            .manager
            .read_into(&mut self.bytes, self.packet, READ_TIMEOUT)
        {
            Ok(read) => read,
            Err(error) => {
                return Read {
                    end: Some(broken(format_args!("{error:?}"))),
                    ..Read::default()
                };
            }
        };
        let channels = usize::from(self.native.channels());
        let filled = read.frames * self.native.bytes_per_frame();
        decode(&self.bytes[..filled], self.format, samples);
        let control = read.control.as_ref();
        let end = if control.is_some_and(|control| control.format != self.native) {
            Some(broken("its audio format changed"))
        } else {
            match read.reason {
                PartialReason::Eof => Some(self.ended("the audio service closed it")),
                PartialReason::Failure(Failure::QueueOverflow | Failure::PoolExhaustion) => Some(
                    HearError::new(ErrorCode::Discontinuity, "The source lost audio").with_hint(
                        "The system could not keep up. Close busy applications and retry.",
                    ),
                ),
                PartialReason::Failure(_) => Some(self.ended("the audio service failed")),
                _ => None,
            }
        };
        if let Some(packet) = read.last_packet {
            // Packets can be as short as a millisecond, too short to read each alone.
            self.packet = packet.header.frames.clamp(self.frames / 4, self.frames);
        }
        let held_up = self.holds.note();
        let lost = control.and_then(lost_frames);
        let found = self.timeline.missing(&read, &self.holds);
        self.timeline.skip(lost.flatten().unwrap_or(0));
        if read.frames > 0 {
            self.holds.settle();
        }
        let mut last = Read {
            missing: found.as_ref().map(|_| Gap::Silence(0)),
            held_up,
            lost,
            end,
        };
        for missing in found.into_iter().flatten() {
            let Range { start, end } = missing.between;
            if end == 0 {
                last.missing = Some(missing.gap);
                continue;
            }
            // Of three packets the one in the middle could be on either side, so a
            // loss takes it along.
            let after = samples.split_off(end * channels);
            let gap = match missing.gap {
                Gap::Silence(frames) => Gap::Silence(frames),
                Gap::Lost(frames) => {
                    samples.truncate(start * channels);
                    Gap::Lost(frames + (end - start) as u64)
                }
            };
            let first = Read {
                missing: last.missing,
                held_up,
                ..Read::default()
            };
            last.missing = Some(gap);
            self.rest = Some((after, last));
            return first;
        }
        last
    }
}

impl Library {
    /// The library reports a target that is gone and a stopped audio service
    /// alike, so ask which it was.
    fn ended(&self, otherwise: &str) -> HearError {
        match (self.alive)() {
            Ok(()) => broken(otherwise),
            Err(error) => error,
        }
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        self.manager.stop(Stop::Abort);
        self.manager.wait_cleanup(CLEANUP_TIMEOUT);
    }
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

/// Appends little-endian PCM to `samples`, scaled to `[-1.0, 1.0]`.
fn decode(bytes: &[u8], format: SampleFormat, samples: &mut Vec<f32>) {
    fn convert<const N: usize>(
        bytes: &[u8],
        samples: &mut Vec<f32>,
        value: impl Fn([u8; N]) -> f32,
    ) {
        samples.extend(bytes.as_chunks().0.iter().map(|&sample| value(sample)));
    }
    match format {
        SampleFormat::F32 => convert(bytes, samples, f32::from_le_bytes),
        SampleFormat::I16 => convert(bytes, samples, |b| {
            f32::from(i16::from_le_bytes(b)) / 32_768.0
        }),
        SampleFormat::I24 => convert(bytes, samples, |[a, b, c]| {
            i32::from_le_bytes([0, a, b, c]) as f32 / 2_147_483_648.0
        }),
        SampleFormat::I32 => convert(bytes, samples, |b| {
            i32::from_le_bytes(b) as f32 / 2_147_483_648.0
        }),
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
            Err(RecvTimeoutError::Disconnected) => SessionEvent::Ended,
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

/// A failure to reach the audio service, before a target is involved.
fn audio_error(error: CapabilityError) -> HearError {
    open_error(&error, TargetKind::DefaultOutput)
}

fn open_error(error: &CapabilityError, kind: TargetKind) -> HearError {
    let application = kind == TargetKind::Application;
    let (code, hint) = match error {
        CapabilityError::PermissionDenied => (
            ErrorCode::AccessDenied,
            "Allow system audio recording for the app that runs hear, then retry.",
        ),
        CapabilityError::ClientLibraryUnavailable { .. } => (
            ErrorCode::MissingDependency,
            "Install the client library of the system's audio service.",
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
        | CapabilityError::TargetNotShareableApplication
        | CapabilityError::NotImplemented
            if application =>
        {
            (
                ErrorCode::Unsupported,
                "This system cannot record one application alone. Record a whole output instead.",
            )
        }
        CapabilityError::UnsupportedScope
        | CapabilityError::UnsupportedTargetKind
        | CapabilityError::UnsupportedFormat
        | CapabilityError::NotImplemented => (
            ErrorCode::Unsupported,
            "Choose another output device and retry.",
        ),
        CapabilityError::InvalidTarget => (
            ErrorCode::TargetNotFound,
            "Check that the source still exists and retry.",
        ),
        CapabilityError::NoSuchProcess
        | CapabilityError::PidReused
        | CapabilityError::DeviceUnavailable
        | CapabilityError::StaleNativeObject(_) => (
            ErrorCode::TargetLost,
            "The source disappeared while hear was opening it. Find it again and retry.",
        ),
        _ => (
            ErrorCode::BrokenSource,
            "Check the output device and retry.",
        ),
    };
    HearError::new(code, format!("Cannot capture audio: {error}"))
        .with_hint(platform::hint(error).unwrap_or(hint))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopping_releases_a_reader_that_waits_for_room() {
        let (sender, receiver) = sync_channel(0);
        let mut session = NativeSession {
            target: CaptureTarget {
                kind: TargetKind::DefaultOutput,
                scope: TargetScope::DeviceMix,
                name: "test".to_owned(),
                id: None,
                pid: None,
                backend: "test".to_owned(),
            },
            format: StreamFormat {
                sample_rate: 1000,
                channels: 2,
                sample_format: SampleFormat::F32,
            },
            receiver,
            stop: Arc::default(),
            thread: None,
        };
        session.thread = Some(std::thread::spawn(move || {
            let _ = sender.send(Message::Failed(broken("test")));
        }));
        session.stop();
        assert!(matches!(
            session.next_event(Instant::now()),
            SessionEvent::Ended
        ));
    }

    #[test]
    fn a_blocked_audio_service_holds_nobody() {
        let blocked = || {
            std::thread::sleep(Duration::from_secs(30));
            Ok(())
        };
        let begun = Instant::now();
        let limit = Duration::from_millis(100);
        assert!(within(limit, &CancelToken::new(), blocked).is_err());
        let cancel = CancelToken::new();
        cancel.cancel();
        let error = within(OPEN_LIMIT, &cancel, blocked).unwrap_err();
        assert_eq!(error.code, ErrorCode::Interrupted);
        assert!(begun.elapsed() < Duration::from_secs(5));
        assert_eq!(within(OPEN_LIMIT, &cancel, || Ok(7)).ok(), Some(7));
    }

    #[test]
    fn decodes_every_native_encoding() {
        for (bytes, format, expected) in [
            (0.25_f32.to_le_bytes().to_vec(), SampleFormat::F32, 0.25),
            (
                (-16_384_i16).to_le_bytes().to_vec(),
                SampleFormat::I16,
                -0.5,
            ),
            (vec![0, 0, 0xC0], SampleFormat::I24, -0.5),
            ((1_i32 << 30).to_le_bytes().to_vec(), SampleFormat::I32, 0.5),
        ] {
            let mut samples = Vec::new();
            decode(&bytes, format, &mut samples);
            assert_eq!(samples, [expected]);
        }
    }
}
