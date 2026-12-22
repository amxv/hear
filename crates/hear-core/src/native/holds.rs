//! Notices when hear itself was held up, by a busy machine or because someone
//! stopped it, and may have missed what its target played.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::platform;
use super::receiver::{Receiver, own_wait};
use crate::error::{HearError, Result};

/// A hold this long is one also while nothing arrives. Nobody can then say what
/// a quiet target did meanwhile.
const LONG: Duration = Duration::from_millis(100);
/// How long audio may wait in the library's queue before it is read.
const QUEUED: Duration = Duration::from_millis(50);
/// A long pause of an application counts as one unless the receiving thread was held
/// up for nearly a block, or nearly this where blocks are shorter.
const BLOCK: Duration = Duration::from_millis(10);

pub(super) struct Holds {
    pulse: Pulse,
    receiver: Receiver,
    /// How long the receiving thread was kept waiting lately, and when that was
    /// noticed.
    waits: VecDeque<(Instant, Duration)>,
    /// When the last read ended, and the last one that brought audio.
    read: Instant,
    audio: Instant,
}

impl Holds {
    /// `receiver` is what the system tells about the library's thread that takes
    /// the audio from it.
    pub(super) fn new(receiver: Receiver, rate: u32) -> Result<Self> {
        let now = Instant::now();
        Ok(Holds {
            pulse: Pulse::start(rate)?,
            receiver,
            waits: VecDeque::new(),
            read: now,
            audio: now,
        })
    }

    /// Call after every read. Returns whether hear was held up for long since the
    /// one before.
    pub(super) fn note(&mut self) -> bool {
        let since = std::mem::replace(&mut self.read, Instant::now());
        let waited = self.receiver.waited();
        while (self.waits.front()).is_some_and(|&(at, _)| at + QUEUED < self.audio) {
            self.waits.pop_front();
        }
        if !waited.is_zero() {
            self.waits.push_back((self.read, waited));
        }
        // Two threads that are late at once were stopped with the whole process.
        waited >= LONG || self.read - since >= LONG && self.pulse.longest(since) >= LONG
    }

    /// Whether hear was held up in the `delay` before audio in blocks of the
    /// length `block` that was just read, so that it may have missed some.
    pub(super) fn explain(&self, delay: Duration, block: Duration) -> bool {
        // The thread waits only while there is something to receive, and it misses a
        // block only if one wait is about as long. Measured on a busy machine with
        // blocks of 11 ms, no shorter one lost anything that the output had.
        let waits = self.waits.iter().map(|&(_, waited)| waited);
        let waited = waits.max().unwrap_or_default();
        waited * 10 >= delay.min(block.max(BLOCK)) * 9 || self.pulse.was_held(delay)
    }

    /// Audio was read, and what was missing before it is settled.
    pub(super) fn settle(&mut self) {
        self.audio = self.read;
    }
}

/// A thread that sleeps for short times and notes when it wakes up late, which
/// happens when the process is held up. Where the system tells that this thread only
/// waited for a processor, that says nothing about the others.
struct Pulse {
    late: Arc<Mutex<VecDeque<(Instant, Duration)>>>,
    stop: Arc<AtomicBool>,
}

impl Pulse {
    const BEAT: Duration = Duration::from_millis(10);
    /// How late an ordinary thread may be. macOS runs this one like an audio thread.
    const LATE: Duration = Duration::from_millis(if cfg!(target_os = "macos") { 1 } else { 5 });
    /// How long a packet may wait in queues before it is looked at.
    const QUEUED: Duration = Duration::from_millis(500);

    fn start(rate: u32) -> Result<Self> {
        let pulse = Pulse {
            late: Arc::default(),
            stop: Arc::default(),
        };
        let (late, stop) = (Arc::clone(&pulse.late), Arc::clone(&pulse.stop));
        std::thread::Builder::new()
            .name("hear-pulse".to_owned())
            .spawn(move || {
                platform::prioritize(rate);
                let mut waited = own_wait();
                while !stop.load(Ordering::Relaxed) {
                    let begun = Instant::now();
                    std::thread::sleep(Self::BEAT);
                    let mut by = begun.elapsed().saturating_sub(Self::BEAT);
                    if let Some(before) = waited {
                        waited = own_wait();
                        by = by.saturating_sub(waited.unwrap_or_default().saturating_sub(before));
                    }
                    if by >= Self::LATE {
                        let mut late = late.lock().unwrap_or_else(PoisonError::into_inner);
                        late.push_back((Instant::now(), by));
                        if late.len() > 100 {
                            late.pop_front();
                        }
                    }
                }
            })
            .map_err(|error| HearError::io("Cannot start a thread", &error))?;
        Ok(pulse)
    }

    /// Whether the process was held up for much of a delay just noticed.
    fn was_held(&self, delay: Duration) -> bool {
        let held: Duration = self
            .noted()
            .iter()
            .filter(|(ended, _)| ended.elapsed() <= delay + Self::QUEUED)
            .map(|&(_, by)| by)
            .sum();
        !held.is_zero() && (held + Self::BEAT) * 2 >= delay
    }

    /// The longest hold that ended after `since`, with the beat it began in.
    fn longest(&self, since: Instant) -> Duration {
        let ends = self.noted();
        let held = ends.iter().filter(|(ended, _)| *ended >= since);
        held.map(|&(_, by)| by + Self::BEAT)
            .max()
            .unwrap_or_default()
    }

    fn noted(&self) -> Vec<(Instant, Duration)> {
        // The process may have woken up only now.
        std::thread::sleep(Self::BEAT);
        let late = self.late.lock().unwrap_or_else(PoisonError::into_inner);
        late.iter().copied().collect()
    }
}

impl Drop for Pulse {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    const fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    /// Holds in milliseconds: how long the receiving thread waited, and how late
    /// the pulse was.
    pub(in super::super) fn holds(waits: &[u64], late: &[u64]) -> Holds {
        let holds = Holds::new(Receiver::default(), 48_000).unwrap();
        let noted = |list: &[u64]| list.iter().map(|&by| (Instant::now(), ms(by))).collect();
        *holds.pulse.late.lock().unwrap() = noted(late);
        Holds {
            waits: noted(waits),
            ..holds
        }
    }

    #[test]
    fn a_gap_is_explained_by_the_thread_that_receives() {
        // As measured on PipeWire, in blocks of 512 frames.
        for (delay, waited) in [(11, 10), (43, 52), (181, 192), (587, 592)] {
            assert!(holds(&[waited], &[]).explain(ms(delay), ms(11)), "{delay}");
        }
        // A hold at the edge of a long pause.
        assert!(holds(&[20], &[]).explain(ms(60_000), ms(11)));
        // An application that pauses leaves the thread nothing to wait for.
        assert!(!holds(&[], &[]).explain(ms(100), ms(11)));
        // Short waits add up while it does.
        assert!(!holds(&[2; 60], &[]).explain(ms(6000), ms(11)));
        assert!(!holds(&[7], &[]).explain(ms(100), ms(21)));
        // With short blocks a short wait is enough, but only for a short gap.
        assert!(holds(&[3], &[]).explain(ms(3), ms(1)));
        assert!(!holds(&[3], &[]).explain(ms(100), ms(1)));
    }

    #[test]
    fn a_gap_is_explained_by_a_process_that_was_held() {
        assert!(!holds(&[], &[]).explain(ms(1000), ms(11)));
        assert!(holds(&[], &[300]).explain(ms(320), ms(11)));
        assert!(!holds(&[], &[300]).explain(ms(5000), ms(11)));
    }

    #[test]
    fn only_a_long_hold_of_the_whole_process_counts_while_nothing_arrives() {
        let mut running = holds(&[], &[]);
        std::thread::sleep(ms(10));
        assert!(!running.note());
        // Another thread was late, but not the one that reads.
        let mut other = holds(&[], &[300]);
        assert!(!other.note());
        let mut stopped = holds(&[], &[]);
        std::thread::sleep(ms(150));
        *stopped.pulse.late.lock().unwrap() = [(Instant::now(), ms(140))].into();
        assert!(stopped.note());
    }
}
