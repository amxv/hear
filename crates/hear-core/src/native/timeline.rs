//! Finds sound that PipeWire played and hear did not receive.
//!
//! When hear is held up, by a busy machine or a stopped process, PipeWire goes on
//! without it and the library reports nothing: the next packet just follows the
//! last one. But every packet carries the time of its cycle in the audio graph,
//! which runs evenly to within microseconds. A packet that is later than the
//! frames before it explain has something missing in front of it.
//!
//! What is missing is not always lost. An application may have paused, and a
//! sound card stalls for a moment when a program changes its block size. In both
//! cases nothing was played.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use capture::{PacketAnchor, ReadResult};

use super::reader::Gap;
use crate::error::{HearError, Result};

const NANOS: i64 = 1_000_000_000;
/// Shortest delay that counts. Blocks last from 1.3 ms, and no sound card varied
/// by as much as 1 ms.
const SHORTEST: i64 = 1_000_000;
/// How far a delay may differ from whole blocks and still be missed blocks.
const TOLERANCE: i64 = 150_000;
/// A sound card's clock differs from the system's by less than one part in this.
const DRIFT: i64 = 1000;

/// The start of a packet as the graph knows it.
#[derive(Clone, Copy)]
struct Packet {
    time: i64,
    /// Frames received before this packet.
    position: u64,
    frames: u64,
}

impl Packet {
    fn of(anchor: &PacketAnchor) -> Option<Self> {
        Some(Packet {
            time: i64::try_from(anchor.header.timestamp?.ticks).ok()?,
            position: anchor.header.sample_position?,
            frames: anchor.header.frames as u64,
        })
    }
}

/// Follows the packets of one stream.
pub(super) struct Timeline {
    rate: i64,
    /// An output runs all the time. An application does not.
    continuous: bool,
    last: Option<Packet>,
    /// Graph time of frame zero, going by the packets so far. The library may
    /// split a packet into parts with one time, so this is the latest estimate
    /// of a cycle, lowered over time to follow the drift of the clock.
    origin: i64,
    pulse: Pulse,
}

impl Timeline {
    pub(super) fn new(rate: u32, continuous: bool) -> Result<Self> {
        Ok(Timeline {
            rate: i64::from(rate),
            continuous,
            last: None,
            origin: 0,
            pulse: Pulse::start()?,
        })
    }

    /// What is missing before the samples of `read`, or within them.
    pub(super) fn missing(&mut self, read: &ReadResult) -> Option<Gap> {
        let packets = [&read.first_packet, &read.last_packet];
        let mut frames = 0;
        let mut lost = false;
        for packet in packets.into_iter().flatten().filter_map(Packet::of) {
            let before = self.last;
            let delay = self.delay(packet);
            if delay == 0 {
                continue;
            }
            frames += (delay * self.rate / NANOS) as u64;
            let blocks = [before.map_or(0, |last| last.frames), packet.frames];
            lost |= self.continuous
                && blocks
                    .iter()
                    .any(|&frames| is_whole(delay, self.nanos(frames)))
                || self.pulse.was_held(Duration::from_nanos(delay as u64));
        }
        match (frames, lost) {
            (0, _) => None,
            (_, true) => Some(Gap::Lost(frames)),
            (_, false) => Some(Gap::Silence(frames)),
        }
    }

    fn nanos(&self, frames: u64) -> i64 {
        (i128::from(frames) * i128::from(NANOS) / i128::from(self.rate)) as i64
    }

    /// How much later than expected `packet` starts, in nanoseconds, or zero.
    fn delay(&mut self, packet: Packet) -> i64 {
        let origin = packet.time - self.nanos(packet.position);
        let Some(last) = self.last.replace(packet) else {
            self.origin = origin;
            return 0;
        };
        let delay = origin - self.origin;
        let drift = (packet.time - last.time).max(0) / DRIFT;
        self.origin = origin.max(self.origin - drift);
        if delay >= SHORTEST { delay } else { 0 }
    }
}

fn is_whole(delay: i64, block: i64) -> bool {
    if block == 0 {
        return false;
    }
    let rest = delay % block;
    delay + TOLERANCE >= block && rest.min(block - rest) <= TOLERANCE
}

/// A thread that sleeps for short times and notes when it wakes up late, which
/// happens when the process is held up.
struct Pulse {
    late: Arc<Mutex<VecDeque<(Instant, Duration)>>>,
    stop: Arc<AtomicBool>,
}

impl Pulse {
    const BEAT: Duration = Duration::from_millis(10);
    const LATE: Duration = Duration::from_millis(5);
    /// How long a packet may wait in queues before it is looked at.
    const QUEUED: Duration = Duration::from_millis(500);

    fn start() -> Result<Self> {
        let pulse = Pulse {
            late: Arc::default(),
            stop: Arc::default(),
        };
        let (late, stop) = (Arc::clone(&pulse.late), Arc::clone(&pulse.stop));
        std::thread::Builder::new()
            .name("hear-pulse".to_owned())
            .spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let begun = Instant::now();
                    std::thread::sleep(Self::BEAT);
                    let by = begun.elapsed().saturating_sub(Self::BEAT);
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
        // The process may have woken up only now.
        std::thread::sleep(Self::BEAT);
        let late = self.late.lock().unwrap_or_else(PoisonError::into_inner);
        let held: Duration = late
            .iter()
            .filter(|(ended, _)| ended.elapsed() <= delay + Self::QUEUED)
            .map(|&(_, by)| by)
            .sum();
        !held.is_zero() && (held + Self::BEAT) * 2 >= delay
    }
}

impl Drop for Pulse {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MILLI: i64 = 1_000_000;

    /// Delays found in packets given as (graph time in ms, frames), at 48 kHz.
    fn delays(packets: &[(f64, u64)]) -> Vec<i64> {
        let mut timeline = Timeline::new(48_000, true).unwrap();
        let mut position = 0;
        packets
            .iter()
            .map(|&(time, frames)| {
                let packet = Packet {
                    time: 5 * NANOS + (time * 1e6) as i64,
                    position,
                    frames,
                };
                position += frames;
                timeline.delay(packet)
            })
            .collect()
    }

    #[test]
    fn even_packets_have_no_delay() {
        // Blocks of 480 frames, then of 960, on a clock that is 200 ppm slow.
        let mut time = 0.0;
        let packets: Vec<(f64, u64)> = (0..20_000)
            .map(|i| {
                let frames = if i % 500 < 250 { 480 } else { 960 };
                let packet = (time, frames);
                time += frames as f64 / 48.0 * 1.0002;
                packet
            })
            .collect();
        assert!(delays(&packets).iter().all(|&delay| delay == 0));
    }

    #[test]
    fn a_split_packet_is_no_delay() {
        let packets = [
            (0.0, 480),
            (0.0, 480),
            (20.0, 480),
            (20.0, 480),
            (40.0, 480),
        ];
        assert_eq!(delays(&packets), [0; 5]);
    }

    #[test]
    fn missed_blocks_are_whole() {
        let found = delays(&[(0.0, 480), (10.0, 480), (50.0, 480), (60.0, 480)]);
        assert_eq!(found, [0, 0, 30 * MILLI, 0]);
        assert!(is_whole(found[2], 10 * MILLI));
        assert!(is_whole(MILLI * 4 / 3, MILLI * 4 / 3));
        for (delay, block) in [(28 * MILLI, 10 * MILLI), (2 * MILLI, 10 * MILLI), (5, 0)] {
            assert!(!is_whole(delay, block), "{delay} of {block}");
        }
    }

    #[test]
    fn a_running_process_is_not_held() {
        let pulse = Pulse::start().unwrap();
        assert!(!pulse.was_held(Duration::from_secs(1)));
        let late = (Instant::now(), Duration::from_millis(300));
        pulse.late.lock().unwrap().push_back(late);
        assert!(pulse.was_held(Duration::from_millis(320)));
        assert!(!pulse.was_held(Duration::from_secs(5)));
    }
}
