//! How long the system kept the thread waiting that receives the audio.
//!
//! PipeWire wakes that thread once per block. While an application pauses it
//! wakes nobody. A thread that had to wait for a processor therefore missed
//! something, and one that did not had nothing to miss. Only Linux tells this
//! about a single thread. Elsewhere nothing is found and no wait is reported.

use std::collections::BTreeSet;
use std::fs;
use std::time::Duration;

const THREADS: &str = "/proc/self/task";
const OWN: &str = "/proc/thread-self/schedstat";

/// The threads of this process.
#[derive(Default)]
pub(super) struct Threads(BTreeSet<u32>);

impl Threads {
    pub(super) fn now() -> Self {
        let threads = fs::read_dir(THREADS).into_iter().flatten().flatten();
        Threads(
            threads
                .filter_map(|thread| thread.file_name().to_str()?.parse().ok())
                .collect(),
        )
    }
}

/// The threads that the library started for a capture, one of which receives.
#[derive(Default)]
pub(super) struct Receiver(Vec<Thread>);

struct Thread {
    id: u32,
    now: Schedule,
    /// How often it ran before the capture began.
    before: u64,
}

/// What `/proc/PID/task/TID/schedstat` says, in nanoseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Schedule {
    ran: u64,
    waited: u64,
    times: u64,
}

impl Receiver {
    /// The threads that were started after `before`.
    pub(super) fn since(before: &Threads) -> Self {
        let now = Threads::now().0;
        let started = now.difference(&before.0).filter_map(|&id| {
            let now = schedule(id)?;
            let before = now.times;
            Some(Thread { id, now, before })
        });
        Receiver(started.collect())
    }

    /// How long the receiving thread was kept waiting since the last call. Time in
    /// which it ran counts as well, because a virtual processor can be taken away
    /// from a thread that runs.
    pub(super) fn waited(&mut self) -> Duration {
        let mut busiest = (0, 0);
        self.0.retain_mut(|thread| {
            let Some(now) = schedule(thread.id) else {
                return false;
            };
            let last = std::mem::replace(&mut thread.now, now);
            let waited = (now.waited + now.ran).saturating_sub(last.waited + last.ran);
            // Old versions of PipeWire give the thread no name, but the others of the
            // library run less often.
            busiest = busiest.max((now.times.saturating_sub(thread.before), waited));
            true
        });
        Duration::from_nanos(busiest.1)
    }
}

/// How long the calling thread has ever waited for a processor, if the system says.
pub(super) fn own_wait() -> Option<Duration> {
    let now = parse(&fs::read_to_string(OWN).ok()?)?;
    Some(Duration::from_nanos(now.waited))
}

fn schedule(thread: u32) -> Option<Schedule> {
    parse(&fs::read_to_string(format!("{THREADS}/{thread}/schedstat")).ok()?)
}

fn parse(line: &str) -> Option<Schedule> {
    let mut fields = line.split_whitespace().map(|field| field.parse().ok());
    Some(Schedule {
        ran: fields.next()??,
        waited: fields.next()??,
        times: fields.next()??,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_schedule_is_read() {
        let expected = Schedule {
            ran: 6_779_331,
            waited: 2_279_318,
            times: 55,
        };
        assert_eq!(parse("6779331 2279318 55\n"), Some(expected));
        assert_eq!(parse("6779331 2279318"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_busiest_new_thread_is_followed() {
        use std::time::Instant;
        let before = Threads::now();
        // One wakes up often and then works, the other sleeps.
        let (begin, begun) = std::sync::mpsc::channel::<()>();
        let busy = std::thread::spawn(move || {
            for _ in 0..50 {
                std::thread::sleep(Duration::from_millis(1));
            }
            let _ = begun.recv();
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(100) {}
            std::thread::sleep(Duration::from_millis(300));
        });
        let idle = std::thread::spawn(|| std::thread::sleep(Duration::from_millis(600)));
        let mut receiver = Receiver::since(&before);
        std::thread::sleep(Duration::from_millis(150));
        receiver.waited();
        begin.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(250));
        let waited = receiver.waited();
        assert!(waited >= Duration::from_millis(80), "{waited:?}");
        busy.join().unwrap();
        idle.join().unwrap();
        // Threads that ended are forgotten.
        assert_eq!(receiver.waited(), Duration::ZERO);
        assert!(
            receiver
                .0
                .iter()
                .all(|thread| schedule(thread.id).is_some())
        );
    }
}
