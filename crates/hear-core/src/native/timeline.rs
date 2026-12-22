//! Finds sound that played and that hear did not receive.
//!
//! When hear is held up, by a busy machine or a stopped process, the audio system
//! goes on without it and the library reports nothing: the next packet just
//! follows the last one. But every packet carries the time of its cycle, and an
//! output runs evenly. A packet that is later than the frames before it explain
//! has something missing in front of it.
//!
//! What is missing is not always lost. An application may have paused, and a
//! sound card stalls for a moment when a program changes its block size. In both
//! cases nothing was played.

use std::ops::Range;
use std::time::Duration;

use capture::{PacketAnchor, ReadResult};

use super::holds::Holds;
use super::reader::Gap;

const NANOS: i64 = 1_000_000_000;
/// Shortest delay that counts. PipeWire's blocks last from 1.3 ms, and neither
/// there nor on a Mac did the times vary by as much as 1 ms. On Windows, where a
/// block lasts 10 ms, nobody has measured that.
const SHORTEST: i64 = if cfg!(windows) { 5_000_000 } else { 1_000_000 };
/// How far a delay may differ from whole blocks and still be missed blocks.
const TOLERANCE: i64 = 150_000;
/// A sound card's clock differs from the system's by less than one part in this.
const DRIFT: i64 = 1000;

/// The start of a packet as the audio system knows it.
#[derive(Clone, Copy)]
struct Packet {
    time: i64,
    /// Frames received before this packet.
    position: u64,
    frames: u64,
}

/// Something missing within what was read.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Missing {
    /// It is behind the first of these frames and before the last. There are any
    /// only if the read had more than two packets.
    pub between: Range<usize>,
    pub gap: Gap,
}

/// Follows the packets of one stream.
pub(super) struct Timeline {
    rate: i64,
    /// An output runs all the time. An application does not.
    continuous: bool,
    /// Frames read so far, for a system that does not count them itself.
    read: u64,
    last: Option<Packet>,
    /// Time of frame zero, going by the packets so far. The library may split a
    /// packet into parts with one time, so this is the latest estimate of a cycle,
    /// lowered over time to follow the drift of the clock.
    origin: i64,
}

impl Timeline {
    pub(super) fn new(rate: u32, continuous: bool) -> Self {
        Timeline {
            rate: i64::from(rate),
            continuous,
            read: 0,
            last: None,
            origin: 0,
        }
    }

    /// What is missing before the samples of `read` or within them. `None` if the
    /// packets do not tell.
    pub(super) fn missing(&mut self, read: &ReadResult, holds: &Holds) -> Option<Vec<Missing>> {
        let mut found = Vec::new();
        // The first packet has nothing before it to compare with.
        let mut known = self.last.is_some();
        let mut end = 0;
        for anchor in [&read.first_packet, &read.last_packet]
            .into_iter()
            .flatten()
        {
            let before = self.last;
            let packet = self.packet(anchor);
            let delay = packet.map_or(0, |packet| self.delay(packet));
            known &= packet.is_some();
            let start = std::mem::replace(&mut end, anchor.output_offset + anchor.frames);
            if delay == 0 {
                continue;
            }
            let blocks = [before, packet].map(|packet| packet.map_or(0, |packet| packet.frames));
            // hear misses whole blocks on PipeWire. A sound card that stalls there, or a
            // stream that starts, delays everything by a time of its own.
            let blocks = blocks.map(|block| self.nanos(block));
            let whole = |&block: &i64| is_whole(delay, block);
            let (missed, long) = if cfg!(target_os = "linux") {
                let shortest = blocks[0].min(blocks[1]);
                (blocks.iter().any(whole), delay + TOLERANCE >= shortest)
            } else {
                (true, true)
            };
            let lost = self.continuous && missed
                || long && holds.explain(duration(delay), duration(blocks[1]));
            if cfg!(windows) && !lost {
                continue;
            }
            let frames = ((delay * self.rate + NANOS / 2) / NANOS) as u64;
            found.push(Missing {
                between: start.min(anchor.output_offset)..anchor.output_offset,
                gap: if lost {
                    Gap::Lost(frames)
                } else {
                    Gap::Silence(frames)
                },
            });
        }
        self.read += read.frames as u64;
        let known = known && read.frames > 0 && (!cfg!(windows) || !found.is_empty());
        known.then_some(found)
    }

    /// Frames the library itself reported as lost.
    pub(super) fn skip(&mut self, frames: u64) {
        self.read += frames;
    }

    fn packet(&self, anchor: &PacketAnchor) -> Option<Packet> {
        let stamp = anchor.header.timestamp?;
        let nanos = u128::from(stamp.ticks) * NANOS as u128 / u128::from(stamp.ticks_per_second);
        // Windows counts what an output played, not what was received.
        let counted = if cfg!(windows) {
            None
        } else {
            anchor.header.sample_position
        };
        let received = self.read + anchor.output_offset as u64;
        Some(Packet {
            time: i64::try_from(nanos).ok()?,
            position: counted.or_else(|| received.checked_sub(anchor.packet_offset as u64))?,
            frames: anchor.header.frames as u64,
        })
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

fn duration(nanos: i64) -> Duration {
    Duration::from_nanos(nanos.unsigned_abs())
}

fn is_whole(delay: i64, block: i64) -> bool {
    if block == 0 {
        return false;
    }
    let rest = delay % block;
    delay + TOLERANCE >= block && rest.min(block - rest) <= TOLERANCE
}

#[cfg(test)]
mod tests {
    use super::super::holds::tests::holds;
    use super::*;

    const MILLI: i64 = 1_000_000;

    /// Delays found in packets given as (graph time in ms, frames), at 48 kHz.
    fn delays(packets: &[(f64, u64)]) -> Vec<i64> {
        let mut timeline = Timeline::new(48_000, true);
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

    /// What one read found that got two packets of 480 frames at 48 kHz, the first
    /// at once and the second `late` ms after it should come. The packet before
    /// them ended when they begin.
    fn found(continuous: bool, holds: &Holds, late: u64) -> Option<Vec<Missing>> {
        use capture::core::storage::CopyStats;
        use capture::{PartialReason, Provenance, Stamp};
        let anchor = |millis: u64, offset: usize| {
            Some(PacketAnchor {
                header: capture::Header {
                    sequence: 1,
                    segment: 1,
                    generation: 1,
                    frames: 480,
                    sample_position: None,
                    timestamp: Some(Stamp {
                        // Windows counts in units of 100 ns.
                        ticks: (5000 + millis) * 10_000,
                        ticks_per_second: 10_000_000,
                        clock_domain: 1,
                        provenance: Provenance::Native,
                        uncertainty_ns: None,
                    }),
                },
                packet_offset: 0,
                output_offset: offset,
                frames: 480,
            })
        };
        let read = |frames, first_packet, last_packet| ReadResult {
            frames,
            chunks: Vec::new(),
            first_packet,
            last_packet,
            reason: PartialReason::Complete,
            control: None,
            copies: CopyStats::default(),
        };
        let mut timeline = Timeline::new(48_000, continuous);
        let first = read(480, anchor(0, 0), anchor(0, 0));
        assert_eq!(timeline.missing(&first, holds), None);
        timeline.missing(&read(960, anchor(10, 0), anchor(20 + late, 480)), holds)
    }

    fn gap(gap: Gap) -> Option<Vec<Missing>> {
        let between = 480..480;
        Some(vec![Missing { between, gap }])
    }

    #[test]
    fn a_hold_makes_a_gap_a_loss_in_its_place() {
        let (fine, held) = (holds(&[], &[]), holds(&[], &[40]));
        for continuous in [false, true] {
            let found = found(continuous, &held, 40);
            assert_eq!(found, gap(Gap::Lost(1920)));
        }
        if cfg!(windows) {
            // There the times are not trusted without a hold.
            assert_eq!(found(false, &fine, 40), None);
        } else {
            assert_eq!(found(false, &fine, 0), Some(Vec::new()));
            assert_eq!(found(false, &fine, 40), gap(Gap::Silence(1920)));
            // An output plays all the time.
            assert_eq!(found(true, &fine, 40), gap(Gap::Lost(1920)));
        }
    }

    #[test]
    fn a_delay_shorter_than_a_block_is_no_missed_block_on_pipewire() {
        let found = found(false, &holds(&[], &[8]), 6);
        if cfg!(target_os = "linux") {
            assert_eq!(found, gap(Gap::Silence(288)));
        } else {
            assert_eq!(found, gap(Gap::Lost(288)));
        }
    }
}
