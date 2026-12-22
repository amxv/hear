//! The thread between the capture library and the consumer of a session.
//!
//! The library's queue holds a few milliseconds. This thread empties it into a
//! bounded channel holding several seconds, so a slow disk cannot lose frames,
//! and applies the idle rule of [`crate::session`].

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use crate::block::{AudioBlock, StreamFormat};
use crate::error::{ErrorCode, HearError, Result};

/// Blocks held for a slow consumer: at least four seconds of audio.
pub(super) const QUEUED_BLOCKS: usize = 200;
/// How far delivery may fall behind the clock before the source counts as idle.
/// Longer than any buffer of the three audio systems.
const IDLE_AFTER: Duration = Duration::from_millis(200);
/// Idle time left undelivered for audio that is already on its way.
const IDLE_MARGIN: Duration = Duration::from_millis(50);
/// How often a quiet target is checked at first. A check asks the system about
/// every running process, so the longer the target is quiet, the rarer they get.
/// Silence waits for them, so none comes later than this or [`PATIENCE`] says.
const CHECK_INTERVAL: Duration = Duration::from_millis(250);
/// The longest time between two checks.
pub(super) const LONGEST_INTERVAL: Duration = Duration::from_secs(1);
/// The part of the quiet time so far that may pass until the next check.
const PATIENCE: u32 = 8;
/// How long a target may look busy without delivering anything. A player that
/// has just started needs a moment.
const DOUBT_LIMIT: Duration = Duration::from_millis(500);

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
    /// Time missing before the samples, although the source did not seem idle.
    pub missing: Option<Gap>,
    /// Frames lost after the samples: `Some(None)` when their number is unknown.
    pub lost: Option<Option<u64>>,
    /// The source delivers nothing further, and why.
    pub end: Option<HearError>,
}

/// Confirms that a target still exists and its audio service answers. It may
/// take long.
pub(super) type Alive = Arc<dyn Fn() -> Result<()> + Send + Sync>;

/// Confirms that a target from which no sound comes is really silent. It runs on
/// a thread of its own.
pub(super) type Check = Arc<dyn Fn(&Doubt) -> Result<()> + Send + Sync>;

/// What a [`Check`] is asked about.
pub(super) struct Doubt {
    /// Digital silence arrives, not nothing at all.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub zeros: bool,
    /// When the last sound arrived, or the session began.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub last_sound: Instant,
    /// Gone when nobody waits for the answer any more.
    asked: Weak<()>,
    remains: Cell<bool>,
}

impl Doubt {
    /// Says that the target is alive and may still be playing. Nothing is then
    /// confirmed as silence.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(super) fn remain(&self) {
        self.remains.set(true);
    }

    /// Something else arrived meanwhile, so the answer is not needed.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(super) fn is_settled(&self) -> bool {
        self.asked.strong_count() == 0
    }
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
        while !self.stop.load(Ordering::Acquire) {
            let read = first.take().unwrap_or_else(|| {
                samples.clear();
                self.source.read(&mut samples)
            });
            let frames = samples.len() as u64 / u64::from(self.format.channels);
            let position = self.queue.position + held;
            let doubtful = self.doubt_zeros && samples.iter().all(|&sample| sample == 0.0);
            if frames > 0 && !doubtful {
                // Audio proves the target alive, and everything before it.
                let held = std::mem::take(&mut held);
                let gap = match (idle.resumed(frames, position), read.missing) {
                    // The source was not idle, although it looked like it.
                    (Some(Gap::Silence(frames)), Some(Gap::Lost(_))) => Gap::Lost(frames),
                    (resumed, missing) => resumed.or(missing).unwrap_or(Gap::Silence(0)),
                };
                match gap {
                    Gap::Silence(frames) => self.queue.silence(self.format, held + frames),
                    Gap::Lost(frames) => {
                        self.queue.silence(self.format, held);
                        self.queue.loss(Some(frames));
                    }
                }
                self.queue.block(self.format, samples.clone());
            } else {
                if frames > 0 {
                    held += idle.interrupted(frames, position) + frames;
                }
                match idle.waiting(self.queue.position, held) {
                    Ok(confirmed) => {
                        held -= confirmed.held;
                        self.queue
                            .silence(self.format, confirmed.held + confirmed.idle);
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
                    idle.pending = None;
                    self.queue.loss(Some(unproven));
                }
                self.queue.loss(frames);
            }
            if let Some(error) = read.end {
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

/// Silence that a check confirmed, in frames.
#[derive(Default)]
struct Confirmed {
    /// Frames that were held back.
    held: u64,
    /// Frames for time in which nothing arrived.
    idle: u64,
}

/// A check in progress.
struct Pending {
    started: Instant,
    /// Whether nothing at all arrived when it started. Frames end such a check.
    about_idle: bool,
    /// Frames held back when it started, which it can confirm.
    held: u64,
    /// Whether the target is certainly quiet.
    answer: Receiver<Result<bool>>,
    _asked: Arc<()>,
}

/// Decides how many frames of silence stand for time in which a live target
/// delivered nothing, and confirms silence that was held back.
struct Idle {
    rate: u32,
    /// The moment of frame zero.
    origin: Instant,
    last_sound: Instant,
    check: Check,
    /// Set while the source counts as idle.
    idle: bool,
    /// Set once a check found the target alive in this idle time. Before that,
    /// hear itself may have been held up while the source played.
    confirmed: bool,
    /// Since when the checks cannot say that the target is quiet.
    doubted: Option<Instant>,
    next_check: Instant,
    pending: Option<Pending>,
}

impl Idle {
    fn new(rate: u32, check: Check) -> Self {
        let now = Instant::now();
        Idle {
            rate,
            origin: now,
            last_sound: now,
            check,
            idle: false,
            confirmed: false,
            doubted: None,
            next_check: now,
            pending: None,
        }
    }

    /// How long the next check may wait. A target in doubt is soon asked again.
    fn interval(&self, now: Instant) -> Duration {
        if self.doubted.is_some() {
            return CHECK_INTERVAL;
        }
        let quiet = now.saturating_duration_since(self.last_sound);
        (quiet / PATIENCE).clamp(CHECK_INTERVAL, LONGEST_INTERVAL)
    }

    /// Frames missing between `position` and the clock at `moment`.
    fn behind(&self, moment: Instant, position: u64) -> u64 {
        let elapsed = moment.saturating_duration_since(self.origin);
        ((elapsed.as_secs_f64() * f64::from(self.rate)) as u64).saturating_sub(position)
    }

    /// Audio arrived. It proves the target alive, so the rest of an idle time
    /// before it is silence, unless the checks doubted that for long. `None` when
    /// the source was not idle.
    fn resumed(&mut self, frames: u64, position: u64) -> Option<Gap> {
        self.pending = None;
        self.last_sound = Instant::now();
        let was_idle = self.idle;
        let doubted = self.doubted;
        let missing = self.interrupted(frames, position);
        if missing > 0 && doubted.is_some_and(|since| since.elapsed() >= DOUBT_LIMIT) {
            return Some(Gap::Lost(missing));
        }
        was_idle.then_some(Gap::Silence(missing))
    }

    /// Frames arrived that prove nothing. Returns the idle time before them.
    fn interrupted(&mut self, frames: u64, position: u64) -> u64 {
        self.confirmed = false;
        self.doubted = None;
        if !std::mem::take(&mut self.idle) {
            return 0;
        }
        // A check in progress was asked about a source that delivers nothing.
        self.pending = None;
        self.behind(Instant::now(), position + frames)
    }

    /// No audio arrived after `position` except `held` frames held back. Returns
    /// the silence confirmed since the last call, or why the target is gone.
    fn waiting(&mut self, position: u64, held: u64) -> Result<Confirmed> {
        let now = Instant::now();
        let limit = (IDLE_AFTER.as_secs_f64() * f64::from(self.rate)) as u64;
        if !self.idle && self.behind(now, position + held) >= limit {
            self.idle = true;
            self.next_check = now;
        }
        if let Some(pending) = &self.pending
            && let Ok(result) = pending.answer.try_recv()
        {
            let Pending {
                started,
                about_idle,
                held,
                ..
            } = *pending;
            self.pending = None;
            if !result? {
                self.doubted.get_or_insert(now);
                return Ok(Confirmed::default());
            }
            self.doubted = None;
            self.confirmed |= about_idle;
            let until = started.checked_sub(IDLE_MARGIN).unwrap_or(started);
            return Ok(Confirmed {
                held,
                idle: if about_idle {
                    self.behind(until, position + held)
                } else {
                    0
                },
            });
        }
        if !self.idle && held < limit {
            return Ok(Confirmed::default());
        }
        if self.pending.is_none() && now >= self.next_check {
            self.next_check = now + self.interval(now);
            let (sender, answer) = sync_channel(1);
            let check = Arc::clone(&self.check);
            let asked = Arc::new(());
            let doubt = Doubt {
                zeros: !self.idle,
                last_sound: self.last_sound,
                asked: Arc::downgrade(&asked),
                remains: Cell::new(false),
            };
            std::thread::Builder::new()
                .name("hear-check".to_owned())
                .spawn(move || {
                    let _ = sender.send(check(&doubt).map(|()| !doubt.remains.get()));
                })
                .map_err(|error| HearError::io("Cannot check the source", &error))?;
            self.pending = Some(Pending {
                started: now,
                about_idle: self.idle,
                held,
                answer,
                _asked: asked,
            });
        }
        Ok(Confirmed::default())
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
mod tests {
    use super::*;
    use crate::block::SampleFormat;

    const FORMAT: StreamFormat = StreamFormat {
        sample_rate: 1000,
        channels: 2,
        sample_format: SampleFormat::F32,
    };

    fn start_of(message: Message) -> u64 {
        match message {
            Message::Block(block) => block.start_frame,
            Message::Loss { at_frame, .. } => panic!("loss at {at_frame}"),
            Message::Failed(error) => panic!("{error}"),
        }
    }

    #[test]
    fn a_slow_consumer_sees_its_loss_in_place() {
        let (sender, receiver) = sync_channel(2);
        let mut queue = Queue::new(sender);
        for _ in 0..5 {
            queue.block(FORMAT, vec![0.5; 20]);
        }
        assert_eq!(start_of(receiver.try_recv().unwrap()), 0);
        assert_eq!(start_of(receiver.try_recv().unwrap()), 10);
        assert!(receiver.try_recv().is_err());
        queue.block(FORMAT, vec![0.5; 20]);
        assert!(matches!(
            receiver.try_recv().unwrap(),
            Message::Loss {
                at_frame: 20,
                frames: Some(30)
            }
        ));
        assert_eq!(start_of(receiver.try_recv().unwrap()), 50);
    }

    #[test]
    fn a_source_loss_advances_the_position() {
        let (sender, receiver) = sync_channel(8);
        let mut queue = Queue::new(sender);
        queue.block(FORMAT, vec![0.5; 20]);
        queue.loss(Some(7));
        queue.block(FORMAT, vec![0.5; 20]);
        queue.finish(broken("test"));
        assert_eq!(start_of(receiver.try_recv().unwrap()), 0);
        assert!(matches!(
            receiver.try_recv().unwrap(),
            Message::Loss {
                at_frame: 10,
                frames: Some(7)
            }
        ));
        assert_eq!(start_of(receiver.try_recv().unwrap()), 17);
        assert!(matches!(receiver.try_recv().unwrap(), Message::Failed(_)));
    }

    /// Plays between two moments of its life and delivers nothing otherwise.
    struct Player {
        opened: Instant,
        plays: std::ops::Range<u64>,
        /// Where it plays digital silence.
        zeros: std::ops::Range<u64>,
        delivered: u64,
    }

    impl Source for Player {
        fn read(&mut self, samples: &mut Vec<f32>) -> Read {
            std::thread::sleep(Duration::from_millis(10));
            let now = self.opened.elapsed().as_millis() as u64;
            if now >= self.plays.start && self.delivered < self.plays.end {
                let from = self.delivered.max(self.plays.start);
                let to = now.min(self.plays.end);
                for frame in from..to {
                    let value = if self.zeros.contains(&frame) {
                        0.0
                    } else {
                        0.5
                    };
                    samples.extend([value, value]);
                }
                self.delivered = to;
            }
            Read::default()
        }
    }

    impl Player {
        fn new(plays: std::ops::Range<u64>, zeros: std::ops::Range<u64>) -> Self {
            Player {
                opened: Instant::now(),
                plays,
                zeros,
                delivered: 0,
            }
        }
    }

    /// Runs a player for `millis` and returns every message.
    fn play(plays: std::ops::Range<u64>, millis: u64, check: Check) -> Vec<Message> {
        run(Player::new(plays, 0..0), millis, check)
    }

    /// Runs a source on a system whose zeros need a check, as on macOS.
    fn run(source: impl Source + 'static, millis: u64, check: Check) -> Vec<Message> {
        run_with(true, source, millis, check)
    }

    fn run_with(
        doubt_zeros: bool,
        source: impl Source + 'static,
        millis: u64,
        check: Check,
    ) -> Vec<Message> {
        run_from(Start::Unknown, doubt_zeros, source, millis, check)
    }

    fn run_from(
        start: Start,
        doubt_zeros: bool,
        source: impl Source + 'static,
        millis: u64,
        check: Check,
    ) -> Vec<Message> {
        let (sender, receiver) = sync_channel(QUEUED_BLOCKS);
        let stop = Arc::new(AtomicBool::new(false));
        let reader = Reader {
            source,
            start,
            doubt_zeros,
            format: FORMAT,
            queue: Queue::new(sender),
            check,
            stop: Arc::clone(&stop),
        };
        let thread = std::thread::spawn(move || reader.run());
        std::thread::sleep(Duration::from_millis(millis));
        stop.store(true, Ordering::Release);
        thread.join().unwrap();
        receiver.iter().collect()
    }

    /// One value per frame, after checking that the blocks are contiguous.
    fn timeline(messages: Vec<Message>) -> Vec<f32> {
        let mut frames = Vec::new();
        for message in messages {
            let Message::Block(block) = message else {
                panic!("only blocks expected");
            };
            assert_eq!(block.start_frame, frames.len() as u64);
            frames.extend(block.samples.iter().step_by(2));
        }
        frames
    }

    #[test]
    fn a_live_idle_target_delivers_silence_on_time() {
        // One frame is one millisecond.
        let frames = timeline(play(700..1000, 1600, Arc::new(|_| Ok(()))));
        let onset = frames.iter().position(|&sample| sample != 0.0).unwrap();
        assert!((680..=760).contains(&onset), "onset at {onset}");
        assert_eq!(frames.iter().filter(|&&sample| sample != 0.0).count(), 300);
        assert!((1200..=1600).contains(&frames.len()), "{}", frames.len());
    }

    #[test]
    fn the_first_audio_has_its_place() {
        let early = Start::Playing(vec![0.25; 40], Read::default());
        for (start, expected) in [
            (Start::Idle, 80..=130),
            (Start::Unknown, 0..=0),
            (early, 20..=20),
        ] {
            let player = Player::new(100..400, 0..0);
            let check: Check = Arc::new(|_| Ok(()));
            let frames = timeline(run_from(start, false, player, 300, check));
            let onset = frames.iter().position(|&sample| sample == 0.5).unwrap();
            assert!(expected.contains(&onset), "onset at {onset}");
        }
    }

    /// Marks a break of unknown length before the audio at each moment, as
    /// WASAPI does when a stream starts or resumes.
    struct Marked {
        player: Player,
        breaks: Vec<u64>,
    }

    impl Source for Marked {
        fn read(&mut self, samples: &mut Vec<f32>) -> Read {
            let now = self.player.opened.elapsed().as_millis() as u64;
            if self.breaks.first().is_some_and(|&at| now >= at) {
                self.breaks.remove(0);
                return Read {
                    lost: Some(None),
                    ..Read::default()
                };
            }
            self.player.read(samples)
        }
    }

    fn marked(breaks: &[u64], plays: std::ops::Range<u64>, millis: u64) -> Vec<Message> {
        let player = Player::new(plays, 0..0);
        let breaks = breaks.to_vec();
        run(Marked { player, breaks }, millis, Arc::new(|_| Ok(())))
    }

    #[test]
    fn a_break_at_the_start_or_after_idle_time_loses_nothing() {
        let frames = timeline(marked(&[0], 0..300, 250));
        assert!(frames.iter().all(|&sample| sample != 0.0));
        // The first audio comes late, after confirmed silence.
        let frames = timeline(marked(&[680], 700..1000, 1300));
        let onset = frames.iter().position(|&sample| sample != 0.0).unwrap();
        assert!((680..=760).contains(&onset), "onset at {onset}");
    }

    fn unknown_losses(messages: &[Message]) -> Vec<u64> {
        messages
            .iter()
            .filter_map(|message| match message {
                Message::Loss { at_frame, frames } => {
                    assert_eq!(*frames, None);
                    Some(*at_frame)
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_break_between_audio_is_a_loss() {
        let losses = unknown_losses(&marked(&[150], 0..400, 350));
        assert_eq!(losses.len(), 1);
        assert!((100..=160).contains(&losses[0]), "loss at {}", losses[0]);
    }

    /// Plays all the time, but the system holds hear up for 400 ms.
    struct Stalled {
        reads: u32,
    }

    impl Source for Stalled {
        fn read(&mut self, samples: &mut Vec<f32>) -> Read {
            self.reads += 1;
            let lost = self.reads == 6;
            if lost {
                std::thread::sleep(Duration::from_millis(400));
            } else {
                std::thread::sleep(Duration::from_millis(20));
                samples.resize(40, 0.5);
            }
            Read {
                lost: lost.then_some(None),
                ..Read::default()
            }
        }
    }

    #[test]
    fn a_break_after_a_stall_is_a_loss() {
        let messages = run(Stalled { reads: 0 }, 700, Arc::new(|_| Ok(())));
        assert_eq!(unknown_losses(&messages), [100]);
    }

    #[test]
    fn checks_get_rarer_the_longer_a_target_is_quiet() {
        let mut idle = Idle::new(1000, Arc::new(|_| Ok(())));
        let after = |idle: &Idle, seconds| {
            let interval = idle.interval(idle.last_sound + Duration::from_secs(seconds));
            interval.as_millis()
        };
        assert_eq!(
            [0, 2, 4, 8, 600].map(|s| after(&idle, s)),
            [250, 250, 500, 1000, 1000]
        );
        idle.doubted = Some(Instant::now());
        assert_eq!(after(&idle, 600), 250);
    }

    #[test]
    fn silence_is_never_invented_without_an_answer() {
        let hung = |_: &Doubt| {
            std::thread::sleep(Duration::from_secs(60));
            Ok(())
        };
        let unsure = |doubt: &Doubt| {
            doubt.remain();
            Ok(())
        };
        for check in [Arc::new(hung) as Check, Arc::new(unsure)] {
            let frames = timeline(play(0..200, 900, check));
            assert_eq!(frames.len(), 200);
        }
    }

    #[test]
    fn a_doubtful_gap_is_silence_when_short_and_lost_when_long() {
        for (begin, lost) in [(400, false), (1200, true)] {
            let unsure = |doubt: &Doubt| {
                doubt.remain();
                Ok(())
            };
            let found = losses(&play(begin..1500, 1600, Arc::new(unsure)));
            assert_eq!(!found.is_empty(), lost, "audio from {begin} ms");
            if let [(at, Some(frames))] = found[..] {
                assert_eq!(at, 0);
                assert!((begin - 20..=begin + 60).contains(&frames), "{frames}");
            }
        }
    }

    /// Delivers audio, then nothing for 400 ms, and then says what it missed.
    struct Held {
        opened: Instant,
        reads: u32,
        /// How the audio after the pause is marked.
        missing: Gap,
        lost: Option<Option<u64>>,
    }

    impl Source for Held {
        fn read(&mut self, samples: &mut Vec<f32>) -> Read {
            std::thread::sleep(Duration::from_millis(10));
            let now = self.opened.elapsed().as_millis() as u64;
            if now > 100 && now < 500 {
                return Read::default();
            }
            samples.resize(20, 0.5);
            self.reads += u32::from(now >= 500);
            if self.reads != 1 {
                return Read::default();
            }
            Read {
                missing: Some(self.missing),
                lost: self.lost,
                ..Read::default()
            }
        }
    }

    fn held(missing: Gap, lost: Option<Option<u64>>) -> Vec<(u64, Option<u64>)> {
        let source = Held {
            opened: Instant::now(),
            reads: 0,
            missing,
            lost,
        };
        let unsure = |doubt: &Doubt| {
            doubt.remain();
            Ok(())
        };
        losses(&run_with(false, source, 700, Arc::new(unsure)))
    }

    #[test]
    fn sound_known_to_be_missed_is_a_counted_loss_in_its_place() {
        // Although the source looked idle for long enough to be checked.
        let found = held(Gap::Lost(390), None);
        let [(at, Some(frames))] = found[..] else {
            panic!("{found:?}");
        };
        assert!((60..=110).contains(&at), "loss at {at}");
        assert!((380..=460).contains(&frames), "lost {frames}");
        assert_eq!(held(Gap::Silence(390), None), []);
    }

    #[test]
    fn a_break_after_unconfirmed_idle_time_is_a_loss() {
        let found = held(Gap::Silence(390), Some(None));
        assert!(matches!(found[..], [(_, None)]), "{found:?}");
    }

    #[test]
    fn missed_sound_and_unconfirmed_zeros_keep_their_order() {
        /// Sound, zeros, and sound after some that was missed.
        struct Mixed(u32);
        impl Source for Mixed {
            fn read(&mut self, samples: &mut Vec<f32>) -> Read {
                std::thread::sleep(Duration::from_millis(10));
                self.0 += 1;
                let value = if (4..=6).contains(&self.0) { 0.0 } else { 0.5 };
                samples.resize(20, value);
                Read {
                    missing: (self.0 == 7).then_some(Gap::Lost(50)),
                    ..Read::default()
                }
            }
        }
        let messages = run(Mixed(0), 150, Arc::new(|_| Ok(())));
        assert_eq!(losses(&messages), [(60, Some(50))]);
    }

    #[test]
    fn doubtful_zeros_pass_when_confirmed_and_keep_their_length() {
        let frames = timeline(run(
            Player::new(0..1500, 200..900),
            1600,
            Arc::new(|_| Ok(())),
        ));
        assert_eq!(frames.len(), 1500);
        let zeros = frames.iter().enumerate().filter(|(_, s)| **s == 0.0);
        assert!(zeros.map(|(at, _)| at as u64).eq(200..900));
        // Still silent at the end, up to the last check.
        let frames = timeline(run(
            Player::new(0..1500, 200..1500),
            1500,
            Arc::new(|_| Ok(())),
        ));
        assert!((1000..1500).contains(&frames.len()), "{}", frames.len());
    }

    #[test]
    fn a_source_that_starts_with_zeros_is_not_judged_as_idle() {
        // Fails a source that delivers nothing, but not at once.
        let patient = |doubt: &Doubt| {
            for _ in 0..50 {
                if doubt.zeros || doubt.is_settled() {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(HearError::new(ErrorCode::Unsupported, "elsewhere"))
        };
        let frames = timeline(run(
            Player::new(400..1500, 400..1200),
            1600,
            Arc::new(patient),
        ));
        let onset = frames.iter().position(|&sample| sample != 0.0).unwrap();
        assert!((1180..=1260).contains(&onset), "onset at {onset}");
    }

    #[test]
    fn doubtful_zeros_of_a_vanished_target_are_not_silence() {
        let lost = |_: &Doubt| Err(HearError::new(ErrorCode::TargetLost, "gone"));
        let mut messages = run(Player::new(0..900, 200..900), 900, Arc::new(lost));
        let Some(Message::Failed(error)) = messages.pop() else {
            panic!("expected a failure");
        };
        assert_eq!(error.code, ErrorCode::TargetLost);
        // The last block with sound may end in zeros.
        assert!((200..240).contains(&timeline(messages).len()));
    }

    #[test]
    fn zeros_pass_at_once_where_they_need_no_check() {
        let lost = |_: &Doubt| Err(HearError::new(ErrorCode::TargetLost, "gone"));
        let player = Player::new(0..900, 200..900);
        let frames = timeline(run_with(false, player, 800, Arc::new(lost)));
        assert!(frames.len() > 700, "{}", frames.len());
    }

    /// Checks that blocks and losses are contiguous and returns the losses.
    fn losses(messages: &[Message]) -> Vec<(u64, Option<u64>)> {
        let mut position = 0;
        let mut losses = Vec::new();
        for message in messages {
            match message {
                Message::Block(block) => {
                    assert_eq!(block.start_frame, position);
                    position += block.frames() as u64;
                }
                Message::Loss { at_frame, frames } => {
                    assert_eq!(*at_frame, position);
                    position += frames.unwrap_or(0);
                    losses.push((*at_frame, *frames));
                }
                Message::Failed(error) => panic!("{error}"),
            }
        }
        losses
    }

    #[test]
    fn a_break_in_unconfirmed_zeros_loses_them_too() {
        // The check that runs during the break must not confirm them later.
        let slow = |_: &Doubt| {
            std::thread::sleep(Duration::from_millis(150));
            Ok(())
        };
        let player = Player::new(0..1500, 200..1500);
        let breaks = vec![450];
        let messages = run(Marked { player, breaks }, 1400, Arc::new(slow));
        let losses = losses(&messages);
        let [(at, Some(zeros)), (after, None)] = losses[..] else {
            panic!("{losses:?}");
        };
        assert!((180..=220).contains(&at), "loss at {at}");
        assert!((200..=290).contains(&zeros), "lost {zeros}");
        assert_eq!(after, at + zeros);
    }

    #[test]
    fn confirmed_zeros_are_no_idle_time() {
        // They arrive, so a break between them is a loss.
        let player = Player::new(0..1500, 200..1500);
        let breaks = vec![900];
        let messages = run(Marked { player, breaks }, 1100, Arc::new(|_| Ok(())));
        let unknown = losses(&messages);
        let unknown = unknown.iter().filter(|(_, frames)| frames.is_none());
        assert_eq!(unknown.count(), 1);
    }

    #[test]
    fn a_break_after_idle_time_may_be_followed_by_zeros() {
        let player = Player::new(700..1400, 700..1000);
        let breaks = vec![680];
        let messages = run(Marked { player, breaks }, 1500, Arc::new(|_| Ok(())));
        let frames = timeline(messages);
        let onset = frames.iter().position(|&sample| sample != 0.0).unwrap();
        assert!((980..=1060).contains(&onset), "onset at {onset}");
    }

    #[test]
    fn a_vanished_target_ends_the_source() {
        let lost = |_: &Doubt| Err(HearError::new(ErrorCode::TargetLost, "gone"));
        let mut messages = play(0..200, 900, Arc::new(lost));
        let Some(Message::Failed(error)) = messages.pop() else {
            panic!("expected a failure");
        };
        assert_eq!(error.code, ErrorCode::TargetLost);
        assert_eq!(timeline(messages).len(), 200);
    }
}
