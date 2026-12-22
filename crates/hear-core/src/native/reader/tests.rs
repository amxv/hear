use std::sync::mpsc::sync_channel;
use std::time::{Duration, Instant};

use super::super::idle::Doubt;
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

/// Reads given in advance, one every 10 ms, and nothing after them.
struct Script(Vec<(Vec<f32>, Read)>);

impl Source for Script {
    fn read(&mut self, samples: &mut Vec<f32>) -> Read {
        std::thread::sleep(Duration::from_millis(10));
        if self.0.is_empty() {
            return Read::default();
        }
        let (audio, read) = self.0.remove(0);
        *samples = audio;
        read
    }
}

fn audio(value: f32, missing: Option<Gap>) -> (Vec<f32>, Read) {
    let read = Read {
        missing,
        ..Read::default()
    };
    (vec![value; 20], read)
}

const FOLLOWS: Option<Gap> = Some(Gap::Silence(0));

#[test]
fn audio_queued_before_a_hold_stays_before_the_loss() {
    /// Holds the reader up for 400 ms after five blocks.
    struct Held(Script);
    impl Source for Held {
        fn read(&mut self, samples: &mut Vec<f32>) -> Read {
            if self.0.0.len() == 4 {
                std::thread::sleep(Duration::from_millis(400));
                // The time ran out before the queue was looked at.
                self.0.0.remove(0);
                return Read {
                    held_up: true,
                    ..Read::default()
                };
            }
            self.0.read(samples)
        }
    }
    let mut reads: Vec<_> = (0..6).map(|_| audio(0.5, FOLLOWS)).collect();
    reads.extend([
        audio(0.5, FOLLOWS),
        audio(0.5, Some(Gap::Lost(390))),
        audio(0.5, FOLLOWS),
    ]);
    let messages = run_with(false, Held(Script(reads)), 550, Arc::new(|_| Ok(())));
    assert_eq!(losses(&messages)[0], (60, Some(390)));
}

#[test]
fn silence_is_not_claimed_for_a_time_in_which_hear_was_held_up() {
    /// Delivers nothing, and holds the reader up once for 300 ms.
    struct Quiet(u32);
    impl Source for Quiet {
        fn read(&mut self, _: &mut Vec<f32>) -> Read {
            self.0 += 1;
            let held_up = self.0 == 60;
            std::thread::sleep(Duration::from_millis(if held_up { 300 } else { 10 }));
            Read {
                held_up,
                ..Read::default()
            }
        }
    }
    let messages = run_with(false, Quiet(0), 1700, Arc::new(|_| Ok(())));
    let found = losses(&messages);
    let [(at, Some(frames))] = found[..] else {
        panic!("{found:?}");
    };
    // It covers the hold, and at most the time since the last check besides.
    assert!((300..=660).contains(&at), "loss at {at}");
    assert!((300..=900).contains(&frames), "lost {frames}");
    assert!(at + frames >= 880, "loss at {at} of {frames}");
}

#[test]
fn a_loss_among_zeros_is_one() {
    let reads = vec![
        audio(0.5, None),
        audio(0.0, FOLLOWS),
        audio(0.0, Some(Gap::Lost(50))),
        audio(0.0, Some(Gap::Silence(30))),
        audio(0.5, FOLLOWS),
    ];
    let messages = run(Script(reads), 150, Arc::new(|_| Ok(())));
    // The zeros before it that no check confirmed go with it.
    assert_eq!(losses(&messages)[0], (10, Some(60)));
    let Some(Message::Block(last)) = messages.last() else {
        panic!("expected audio");
    };
    assert_eq!(last.start_frame, 120);
}

#[test]
fn a_break_is_counted_if_the_source_knows_its_length() {
    let broken = |missing| {
        let (samples, read) = audio(0.5, FOLLOWS);
        let lost = Some(None);
        let reads = vec![(samples, Read { lost, ..read }), audio(0.5, missing)];
        losses(&run(Script(reads), 100, Arc::new(|_| Ok(()))))
    };
    assert_eq!(broken(Some(Gap::Lost(70))), [(10, Some(70))]);
    assert_eq!(broken(None), [(10, None)]);
}
