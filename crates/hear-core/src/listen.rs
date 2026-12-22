//! Waiting for a sound, testing a claim about audio and watching its levels.

use std::path::Path;

use crate::analyze::{Analyzer, Change, Threshold, Window};
use crate::block::StreamFormat;
use crate::cancel::CancelToken;
use crate::error::{ErrorCode, HearError, Result};
use crate::levels::LevelMeter;
use crate::live::{Feed, LevelReading, Observer, Step, check_wait, with_session};
use crate::media;
use crate::report::ChannelLevel;
use crate::session::CaptureSession;
use crate::time::{frames_to_seconds, seconds_to_frames};

/// Windows of 20 ms per level reading: just under four readings per second.
const WINDOWS_PER_READING: u32 = 13;
/// Levels that differ less than this from the last reading are not repeated.
const SAME_DB: f64 = 0.5;
/// Unchanged levels are repeated after this many readings, about 5 s. That
/// shows that the source is alive, and finds out when nobody reads any more.
const REPEAT_AFTER: u32 = 19;

/// A sound that was waited for.
#[derive(Debug, Clone, PartialEq)]
pub struct Heard {
    /// When the sound began.
    pub at_seconds: f64,
    /// How long it took to notice, since the source was armed.
    pub seconds: f64,
    /// Levels of the beginning of the sound.
    pub channels: Vec<ChannelLevel>,
}

/// What is claimed about audio.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Claim {
    /// It contains sound above a threshold.
    Audible(Threshold),
    /// No channel stays at digital full scale.
    NoClipping,
}

/// A claim that was tested.
#[derive(Debug, Clone, PartialEq)]
pub struct Tested {
    pub holds: bool,
    /// Where the sound or the clipping that decided it began.
    pub at_seconds: Option<f64>,
    /// How much was observed.
    pub seconds: f64,
    /// Levels of everything observed.
    pub channels: Vec<ChannelLevel>,
}

/// Checks a request to wait before any source is opened.
pub fn check_limit(seconds: f64) -> Result<()> {
    check_wait(seconds)
}

/// Waits up to `timeout` seconds for a sound.
pub fn wait(
    session: &mut dyn CaptureSession,
    timeout: f64,
    threshold: Threshold,
    cancel: &CancelToken,
    observer: &mut dyn Observer,
) -> Result<Heard> {
    let test = observe(
        session,
        Claim::Audible(threshold),
        timeout,
        cancel,
        observer,
    )?;
    match test.found {
        Some((at, levels)) => Ok(Heard {
            at_seconds: frames_to_seconds(at, test.rate),
            seconds: frames_to_seconds(test.all.frames(), test.rate),
            channels: levels.report().channels,
        }),
        None => Err(HearError::new(
            ErrorCode::Timeout,
            format!("No sound began within {timeout} seconds"),
        )
        .with_hint("Start playback after the ready event, or allow more time with --timeout.")
        .with_target(session.target().clone())),
    }
}

/// Tests a claim on up to `within` seconds of live audio. Ends as soon as the
/// claim is decided.
pub fn test_live(
    session: &mut dyn CaptureSession,
    claim: Claim,
    within: f64,
    cancel: &CancelToken,
    observer: &mut dyn Observer,
) -> Result<Tested> {
    Ok(observe(session, claim, within, cancel, observer)?.verdict())
}

/// Tests a claim on a whole file. A file that FFmpeg reports as damaged cannot
/// be tested.
pub fn test_file(path: &Path, claim: Claim, cancel: &CancelToken) -> Result<Tested> {
    let mut test = None;
    media::decode(path, cancel, |format, samples| {
        test.get_or_insert_with(|| Test::new(format, claim))
            .push(samples, false);
    })?;
    let mut test = test.ok_or_else(|| {
        HearError::new(
            ErrorCode::Unsupported,
            format!("{} contains no audio", path.display()),
        )
        .with_hint("Choose a file that contains audio.")
        .with_path(path)
    })?;
    test.finish();
    Ok(test.verdict())
}

fn observe(
    session: &mut dyn CaptureSession,
    claim: Claim,
    seconds: f64,
    cancel: &CancelToken,
    observer: &mut dyn Observer,
) -> Result<Test> {
    check_wait(seconds)?;
    with_session(session, |session| {
        let format = session.format();
        let channels = usize::from(format.channels);
        let mut test = Test::new(format, claim);
        let mut left = seconds_to_frames(seconds, format.sample_rate);
        observer.ready(session.target(), format)?;
        let mut feed = Feed::new(session, cancel);
        while left > 0 {
            let block = feed.block()?;
            let frames = left.min(block.frames() as u64);
            left -= frames;
            if test.push(&block.samples[..frames as usize * channels], true) {
                if let (Claim::Audible(_), Some((at, _))) = (claim, &test.found) {
                    observer.sound(frames_to_seconds(*at, format.sample_rate))?;
                }
                return Ok(test);
            }
        }
        // Clipping may hide in the unfinished last window.
        test.finish();
        Ok(test)
    })
}

/// A claim being tested, on live audio or a file.
struct Test {
    claim: Claim,
    rate: u32,
    analyzer: Analyzer,
    windows: Vec<Window>,
    all: LevelMeter,
    /// Where the sound or clipping began that decides the claim, and its levels.
    found: Option<(u64, LevelMeter)>,
}

impl Test {
    fn new(format: StreamFormat, claim: Claim) -> Self {
        let threshold = match claim {
            Claim::Audible(threshold) => threshold,
            Claim::NoClipping => Threshold::default(),
        };
        Test {
            claim,
            rate: format.sample_rate,
            analyzer: Analyzer::new(format, threshold),
            windows: Vec::new(),
            all: LevelMeter::new(format.channels),
            found: None,
        }
    }

    /// Adds frames and returns whether the claim is decided. With `stop`,
    /// nothing after the deciding window is counted.
    fn push(&mut self, samples: &[f32], stop: bool) -> bool {
        self.windows.clear();
        self.analyzer.push(samples, &mut self.windows);
        for window in std::mem::take(&mut self.windows) {
            self.add(window);
            if stop && self.found.is_some() {
                break;
            }
        }
        self.found.is_some()
    }

    fn finish(&mut self) {
        if let Some(window) = self.analyzer.finish() {
            self.add(window);
        }
    }

    fn add(&mut self, window: Window) {
        self.all.merge(&window.levels);
        if self.found.is_some() {
            return;
        }
        self.found = match self.claim {
            Claim::Audible(_) => match window.change {
                Some(Change::Sound { at, levels }) => Some((at, levels)),
                _ => None,
            },
            Claim::NoClipping => window.clipped_at.map(|at| (at, window.levels)),
        };
    }

    fn verdict(&self) -> Tested {
        Tested {
            holds: match self.claim {
                Claim::Audible(_) => self.found.is_some(),
                Claim::NoClipping => self.found.is_none(),
            },
            at_seconds: self
                .found
                .as_ref()
                .map(|(at, _)| frames_to_seconds(*at, self.rate)),
            seconds: frames_to_seconds(self.all.frames(), self.rate),
            channels: self.all.report().channels,
        }
    }
}

/// Reports levels and changes until it is cancelled or the source fails, so it
/// always returns an error.
///
/// Readings come at most four times per second of audio. One that says the same
/// as the last is left out, unless a change came between them or 5 s passed.
/// Lost frames are reported and end the reading in progress.
pub fn monitor(
    session: &mut dyn CaptureSession,
    threshold: Threshold,
    cancel: &CancelToken,
    observer: &mut dyn Observer,
) -> Result<std::convert::Infallible> {
    with_session(session, |session| {
        let format = session.format();
        let rate = format.sample_rate;
        let mut analyzer = Analyzer::new(format, threshold);
        let mut windows = Vec::new();
        let mut period = Period::new(format);
        observer.ready(session.target(), format)?;
        let mut feed = Feed::new(session, cancel);
        loop {
            match feed.next()? {
                Step::Loss { at_frame, frames } => {
                    analyzer.resume_at(at_frame + frames.unwrap_or(0));
                    period = Period::new(format);
                    observer.loss(frames_to_seconds(at_frame, rate), frames)?;
                }
                Step::Block(block) => {
                    analyzer.push(&block.samples, &mut windows);
                    for window in windows.drain(..) {
                        match &window.change {
                            Some(Change::Sound { at, .. }) => {
                                observer.sound(frames_to_seconds(*at, rate))?;
                                period.last = None;
                            }
                            Some(Change::Quiet { at }) => {
                                observer.quiet(frames_to_seconds(*at, rate))?;
                                period.last = None;
                            }
                            None => {}
                        }
                        if let Some(reading) = period.add(&window, rate) {
                            observer.level(&reading)?;
                        }
                    }
                }
            }
        }
    })
}

/// Joins windows into readings and leaves out repeats.
struct Period {
    windows: u32,
    start: u64,
    levels: LevelMeter,
    audible: bool,
    clipping: bool,
    last: Option<LevelReading>,
    left_out: u32,
}

impl Period {
    fn new(format: StreamFormat) -> Self {
        Period {
            windows: 0,
            start: 0,
            levels: LevelMeter::new(format.channels),
            audible: false,
            clipping: false,
            last: None,
            left_out: 0,
        }
    }

    fn add(&mut self, window: &Window, rate: u32) -> Option<LevelReading> {
        if self.windows == 0 {
            self.start = window.start;
        }
        self.windows += 1;
        self.levels.merge(&window.levels);
        self.audible |= window.loud;
        self.clipping |= window.clipped_at.is_some();
        if self.windows < WINDOWS_PER_READING {
            return None;
        }
        let empty = self.levels.empty();
        let levels = std::mem::replace(&mut self.levels, empty);
        let reading = LevelReading {
            at_seconds: frames_to_seconds(self.start, rate),
            seconds: frames_to_seconds(levels.frames(), rate),
            channels: levels.report().channels,
            audible: std::mem::take(&mut self.audible),
            clipping: std::mem::take(&mut self.clipping),
        };
        self.windows = 0;
        if self.left_out + 1 < REPEAT_AFTER
            && self.last.as_ref().is_some_and(|last| same(last, &reading))
        {
            self.left_out += 1;
            return None;
        }
        self.left_out = 0;
        self.last = Some(reading.clone());
        Some(reading)
    }
}

fn same(last: &LevelReading, now: &LevelReading) -> bool {
    let near = |a: Option<f64>, b: Option<f64>| match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => (a - b).abs() < SAME_DB,
        _ => false,
    };
    last.audible == now.audible
        && last.clipping == now.clipping
        && last
            .channels
            .iter()
            .zip(&now.channels)
            .all(|(a, b)| near(a.peak_dbfs, b.peak_dbfs) && near(a.rms_dbfs, b.rms_dbfs))
}
