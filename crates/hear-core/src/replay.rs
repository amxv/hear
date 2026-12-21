//! Deterministic replay source for tests (feature `replay`).
//!
//! Selected by the `HEAR_TEST_SOURCE` environment variable in builds that
//! enable the feature; release and dist builds never contain it. The value
//! is a comma-separated list of `key=value` settings:
//!
//! | Key | Default | Meaning |
//! |---|---|---|
//! | `wave` | `sine` | `sine`, `ramp` (frame-exact marker stream), `silence` or `antiphase` |
//! | `file` | | Replay this WAV file instead of a generated wave |
//! | `rate` | `48000` | Source sample rate in Hz |
//! | `channels` | `1` | Source channels |
//! | `freq` | `440` | Sine frequency in Hz |
//! | `amp` | `0.5` | Sine amplitude, 0 to 1 |
//! | `block` | `480` | Frames per block |
//! | `pace` | `fast` | `fast` delivers at once, `realtime` at the source rate |
//! | `start_delay_ms` | `0` | Wait before the first frame |
//! | `seconds` | unlimited | End the source after this many seconds |
//! | `loss_at` | | Lose 10 ms of frames at this second |
//! | `sound_from` | `0` | Play silence before this second |
//! | `sound_until` | | Play silence from this second on |
//! | `fail_at` | | Fail at this second |
//! | `fail_code` | `broken_source` | The error code of that failure, such as `target_lost` |
//! | `stall_at` | | Stop delivering frames at this second, as a dead source does |
//! | `open_error` | | Fail to open with this error code, such as `access_denied` |
//!
//! The `ramp` wave sets frame `n`, channel `c` to the PCM16 value
//! `((n * 7 + c * 13) mod 65536) - 32768`, so every saved frame can be checked
//! exactly against its source position.
//!
//! Every spec offers the same targets: the outputs `replay` (the default) and
//! `replay-2`, and the applications `Player` (process 4001, playing), `Quiet`
//! (4002, not playing) and two called `Twin` (4003 and 4004). Each one plays
//! the configured wave.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::block::{AudioBlock, SampleFormat, StreamFormat};
use crate::catalog::{Application, Device, find_application, find_device, no_process};
use crate::error::{ErrorCode, HearError, Result};
use crate::session::{CaptureSession, SessionEvent};
use crate::target::{CaptureTarget, TargetKind, TargetScope, TargetSelector};

/// Environment variable that selects the replay source in test builds.
pub const ENV_VAR: &str = "HEAR_TEST_SOURCE";

/// Generated signal shapes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Wave {
    Sine,
    Ramp,
    Silence,
    Antiphase,
}

/// Parsed replay settings.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplaySpec {
    pub wave: Wave,
    pub file: Option<PathBuf>,
    pub rate: u32,
    pub channels: u16,
    pub freq: f64,
    pub amp: f64,
    pub block: usize,
    pub realtime: bool,
    pub start_delay: Duration,
    pub seconds: Option<f64>,
    pub loss_at: Option<f64>,
    pub sound_from: f64,
    pub sound_until: Option<f64>,
    pub fail_at: Option<f64>,
    pub fail_code: ErrorCode,
    pub stall_at: Option<f64>,
    pub open_error: Option<ErrorCode>,
}

/// Reads and parses `HEAR_TEST_SOURCE`, if set.
pub fn spec_from_env() -> Option<Result<ReplaySpec>> {
    std::env::var(ENV_VAR)
        .ok()
        .map(|value| ReplaySpec::parse(&value))
}

impl ReplaySpec {
    pub fn parse(text: &str) -> Result<ReplaySpec> {
        let bad = |detail: String| HearError::invalid(format!("Invalid {ENV_VAR}: {detail}"));
        let mut spec = ReplaySpec {
            wave: Wave::Sine,
            file: None,
            rate: 48_000,
            channels: 1,
            freq: 440.0,
            amp: 0.5,
            block: 480,
            realtime: false,
            start_delay: Duration::ZERO,
            seconds: None,
            loss_at: None,
            sound_from: 0.0,
            sound_until: None,
            fail_at: None,
            fail_code: ErrorCode::BrokenSource,
            stall_at: None,
            open_error: None,
        };
        for item in text.split(',').filter(|item| !item.is_empty()) {
            let (key, value) = item
                .split_once('=')
                .ok_or_else(|| bad(format!("expected key=value, got {item:?}")))?;
            let number = |value: &str| -> Result<f64> {
                value
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite() && *n >= 0.0)
                    .ok_or_else(|| bad(format!("{key} must be a non-negative number")))
            };
            let code = |value: &str| {
                ErrorCode::from_name(value)
                    .ok_or_else(|| bad(format!("unknown error code {value:?}")))
            };
            match key {
                "wave" => {
                    spec.wave = match value {
                        "sine" => Wave::Sine,
                        "ramp" => Wave::Ramp,
                        "silence" => Wave::Silence,
                        "antiphase" => Wave::Antiphase,
                        _ => return Err(bad(format!("unknown wave {value:?}"))),
                    }
                }
                "file" => spec.file = Some(PathBuf::from(value)),
                "rate" => spec.rate = number(value)? as u32,
                "channels" => spec.channels = number(value)? as u16,
                "freq" => spec.freq = number(value)?,
                "amp" => spec.amp = number(value)?.min(1.0),
                "block" => spec.block = (number(value)? as usize).max(1),
                "pace" => {
                    spec.realtime = match value {
                        "fast" => false,
                        "realtime" => true,
                        _ => return Err(bad(format!("unknown pace {value:?}"))),
                    }
                }
                "start_delay_ms" => spec.start_delay = Duration::from_millis(number(value)? as u64),
                "seconds" => spec.seconds = Some(number(value)?),
                "loss_at" => spec.loss_at = Some(number(value)?),
                "fail_at" => spec.fail_at = Some(number(value)?),
                "stall_at" => spec.stall_at = Some(number(value)?),
                "sound_from" => spec.sound_from = number(value)?,
                "sound_until" => spec.sound_until = Some(number(value)?),
                "fail_code" => spec.fail_code = code(value)?,
                "open_error" => spec.open_error = Some(code(value)?),
                _ => return Err(bad(format!("unknown key {key:?}"))),
            }
        }
        if spec.rate == 0 || spec.channels == 0 {
            return Err(bad("rate and channels must be positive".to_owned()));
        }
        Ok(spec)
    }

    fn check_open(&self) -> Result<()> {
        match self.open_error {
            None => Ok(()),
            Some(code) => Err(HearError::new(
                code,
                format!("Replay source refused to open ({code})"),
            )
            .with_hint("This failure was requested by HEAR_TEST_SOURCE.")),
        }
    }

    pub fn devices(&self) -> Result<Vec<Device>> {
        self.check_open()?;
        let device = |id: &str, name: &str, default| Device {
            id: id.to_owned(),
            name: name.to_owned(),
            default,
            backend: "replay".to_owned(),
        };
        Ok(vec![
            device("replay", "Replay source", true),
            device("replay-2", "Second replay source", false),
        ])
    }

    pub fn applications(&self) -> Result<Vec<Application>> {
        self.check_open()?;
        let application = |name: &str, pid, playing| Application {
            name: name.to_owned(),
            pid,
            id: Some(format!("test.{}", name.to_lowercase())),
            playing,
            backend: "replay".to_owned(),
            aliases: Vec::new(),
        };
        Ok(vec![
            application("Player", 4001, true),
            application("Quiet", 4002, false),
            application("Twin", 4003, false),
            application("Twin", 4004, false),
        ])
    }

    fn resolve(&self, selector: &TargetSelector) -> Result<CaptureTarget> {
        let devices = self.devices()?;
        let applications = self.applications()?;
        let device = |device: &Device, kind| CaptureTarget {
            kind,
            scope: TargetScope::DeviceMix,
            name: device.name.clone(),
            id: Some(device.id.clone()),
            pid: None,
            backend: device.backend.clone(),
        };
        let application = |application: &Application| CaptureTarget {
            kind: TargetKind::Application,
            scope: TargetScope::ProcessTree,
            name: application.name.clone(),
            id: None,
            pid: Some(application.pid),
            backend: application.backend.clone(),
        };
        match selector {
            TargetSelector::DefaultOutput => Ok(device(&devices[0], TargetKind::DefaultOutput)),
            TargetSelector::Device(id) => {
                find_device(&devices, id).map(|found| device(found, TargetKind::Device))
            }
            TargetSelector::Application(name) => {
                find_application(&applications, name).map(application)
            }
            TargetSelector::Pid(pid) => applications
                .iter()
                .find(|application| application.pid == *pid)
                .map(application)
                .ok_or_else(|| no_process(*pid)),
        }
    }
}

/// The PCM16 value of the ramp marker stream at frame `n`, channel `c`.
pub fn ramp_value(frame: u64, channel: u16) -> i16 {
    ((frame.wrapping_mul(7).wrapping_add(u64::from(channel) * 13) % 65_536) as i64 - 32_768) as i16
}

enum Samples {
    Generated,
    File(Vec<f32>),
}

/// A session that replays a generated wave or a WAV file.
pub struct ReplaySession {
    spec: ReplaySpec,
    target: CaptureTarget,
    format: StreamFormat,
    samples: Samples,
    position: u64,
    opened_at: Instant,
    loss_reported: bool,
    stopped: bool,
}

/// Opens a replay session for one of the targets every spec offers.
pub fn open(spec: &ReplaySpec, selector: &TargetSelector) -> Result<Box<dyn CaptureSession>> {
    let target = spec.resolve(selector)?;
    let mut spec = spec.clone();
    let (samples, sample_format) = match &spec.file {
        Some(path) => {
            let mut reader = hound::WavReader::open(path).map_err(|error| {
                HearError::invalid(format!(
                    "Cannot read replay file {}: {error}",
                    path.display()
                ))
            })?;
            let wav = reader.spec();
            spec.rate = wav.sample_rate;
            spec.channels = wav.channels;
            let (values, format): (Vec<f32>, SampleFormat) =
                match (wav.sample_format, wav.bits_per_sample) {
                    (hound::SampleFormat::Float, 32) => (
                        reader.samples::<f32>().map(|s| s.unwrap_or(0.0)).collect(),
                        SampleFormat::F32,
                    ),
                    (hound::SampleFormat::Int, 16) => (
                        reader
                            .samples::<i16>()
                            .map(|s| f32::from(s.unwrap_or(0)) / 32_768.0)
                            .collect(),
                        SampleFormat::I16,
                    ),
                    (hound::SampleFormat::Int, bits) => {
                        let scale = 2_f32.powi(i32::from(bits) - 1);
                        (
                            reader
                                .samples::<i32>()
                                .map(|s| s.unwrap_or(0) as f32 / scale)
                                .collect(),
                            SampleFormat::I32,
                        )
                    }
                    (format, bits) => {
                        return Err(HearError::invalid(format!(
                            "Unsupported replay WAV encoding {format:?} {bits}-bit"
                        )));
                    }
                };
            (Samples::File(values), format)
        }
        None => (Samples::Generated, SampleFormat::F32),
    };
    let format = StreamFormat {
        sample_rate: spec.rate,
        channels: spec.channels,
        sample_format,
    };
    Ok(Box::new(ReplaySession {
        spec,
        target,
        format,
        samples,
        position: 0,
        opened_at: Instant::now(),
        loss_reported: false,
        stopped: false,
    }))
}

impl ReplaySession {
    fn frame_at(&self, seconds: Option<f64>) -> Option<u64> {
        seconds.map(|s| (s * f64::from(self.spec.rate)).round() as u64)
    }

    fn total_frames(&self) -> Option<u64> {
        let generated = self.frame_at(self.spec.seconds);
        match &self.samples {
            Samples::File(values) => {
                let file = (values.len() / usize::from(self.spec.channels)) as u64;
                Some(generated.map_or(file, |limit| limit.min(file)))
            }
            Samples::Generated => generated,
        }
    }

    fn sample(&self, frame: u64, channel: u16) -> f32 {
        let second = frame as f64 / f64::from(self.spec.rate);
        if second < self.spec.sound_from
            || self.spec.sound_until.is_some_and(|until| second >= until)
        {
            return 0.0;
        }
        match self.spec.wave {
            Wave::Silence => 0.0,
            Wave::Ramp => f32::from(ramp_value(frame, channel)) / 32_768.0,
            Wave::Sine | Wave::Antiphase => {
                let t = frame as f64 / f64::from(self.spec.rate);
                let value = (std::f64::consts::TAU * self.spec.freq * t).sin() * self.spec.amp;
                if self.spec.wave == Wave::Antiphase && channel % 2 == 1 {
                    -value as f32
                } else {
                    value as f32
                }
            }
        }
    }

    fn wait_until(deadline: Instant, due: Instant) -> bool {
        let now = Instant::now();
        if due <= now {
            return true;
        }
        std::thread::sleep(due.min(deadline) - now);
        due <= deadline
    }
}

impl CaptureSession for ReplaySession {
    fn target(&self) -> &CaptureTarget {
        &self.target
    }

    fn format(&self) -> StreamFormat {
        self.format
    }

    fn next_event(&mut self, deadline: Instant) -> SessionEvent {
        if self.stopped {
            return SessionEvent::Ended;
        }
        let rate = f64::from(self.spec.rate);
        let start = self.opened_at + self.spec.start_delay;
        let due = if self.spec.realtime {
            start + Duration::from_secs_f64(self.position as f64 / rate)
        } else {
            start
        };
        if !Self::wait_until(deadline, due) {
            return SessionEvent::Idle;
        }
        if let Some(at) = self.frame_at(self.spec.fail_at)
            && self.position >= at
        {
            self.stopped = true;
            return SessionEvent::Failed(
                HearError::new(self.spec.fail_code, "Replay source failed")
                    .with_hint("This failure was requested by HEAR_TEST_SOURCE."),
            );
        }
        if let Some(at) = self.frame_at(self.spec.loss_at)
            && self.position >= at
            && !self.loss_reported
        {
            self.loss_reported = true;
            let at_frame = self.position;
            let frames = u64::from(self.spec.rate / 100);
            self.position += frames;
            return SessionEvent::Loss {
                at_frame,
                frames: Some(frames),
            };
        }
        if let Some(at) = self.frame_at(self.spec.stall_at)
            && self.position >= at
        {
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
            return SessionEvent::Idle;
        }
        let mut frames = self.spec.block as u64;
        for limit in [
            self.total_frames(),
            self.frame_at(self.spec.fail_at),
            self.frame_at(self.spec.stall_at),
        ]
        .into_iter()
        .flatten()
        {
            if limit > self.position {
                frames = frames.min(limit - self.position);
            }
        }
        if let Some(total) = self.total_frames()
            && self.position >= total
        {
            return SessionEvent::Ended;
        }
        let channels = self.spec.channels;
        let samples = match &self.samples {
            Samples::File(values) => {
                let from = self.position as usize * usize::from(channels);
                let to = from + frames as usize * usize::from(channels);
                values[from..to].to_vec()
            }
            Samples::Generated => (self.position..self.position + frames)
                .flat_map(|frame| (0..channels).map(move |channel| (frame, channel)))
                .map(|(frame, channel)| self.sample(frame, channel))
                .collect(),
        };
        let block = AudioBlock {
            format: self.format,
            start_frame: self.position,
            samples,
        };
        self.position += frames;
        SessionEvent::Block(block)
    }

    fn stop(&mut self) {
        self.stopped = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_settings() {
        let spec =
            ReplaySpec::parse("wave=ramp,rate=44100,channels=2,seconds=3,pace=realtime").unwrap();
        assert_eq!(spec.wave, Wave::Ramp);
        assert_eq!(spec.rate, 44_100);
        assert_eq!(spec.channels, 2);
        assert_eq!(spec.seconds, Some(3.0));
        assert!(spec.realtime);
        assert!(ReplaySpec::parse("rate=-1").is_err());
        assert!(ReplaySpec::parse("bogus=1").is_err());
        assert!(ReplaySpec::parse("open_error=nope").is_err());
    }

    #[test]
    fn delivers_contiguous_blocks_then_ends() {
        let spec = ReplaySpec::parse("wave=ramp,seconds=0.03,block=500").unwrap();
        let mut session = open(&spec, &TargetSelector::DefaultOutput).unwrap();
        let mut next = 0;
        loop {
            match session.next_event(Instant::now() + Duration::from_millis(10)) {
                SessionEvent::Block(block) => {
                    assert_eq!(block.start_frame, next);
                    assert_eq!(
                        crate::normalize::quantize(block.samples[0]),
                        ramp_value(next, 0)
                    );
                    next += block.frames() as u64;
                }
                SessionEvent::Ended => break,
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(next, 1440);
    }
}
